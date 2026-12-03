import { runAwaitedCallback } from "./callback-context.js";
import { ProjFsError } from "./errors.js";
import {
  loadNativeBinding,
  type NativeNotificationHandlerHandle,
  type NativeNotificationHandlerResponse,
  type NativeNotificationKind,
  type NativeNotificationMapping,
  type NativeNotificationMaskMode,
  type NativeNotificationRequest,
} from "./native.js";

export type NotificationKind =
  | "fileOpened"
  | "newFileCreated"
  | "fileOverwritten"
  | "preDelete"
  | "preRename"
  | "preSetHardlink"
  | "fileRenamed"
  | "hardlinkCreated"
  | "fileHandleClosedNoModification"
  | "fileHandleClosedFileModified"
  | "fileHandleClosedFileDeleted"
  | "filePreConvertToFull";

export interface Notification {
  readonly kind: NotificationKind;
  readonly path: string;
  /** Empty when a rename/hardlink destination lies outside the virtualization root. */
  readonly destinationPath?: string;
  readonly isDirectory: boolean;
  readonly deletedWasModified?: boolean;
  readonly triggeringProcessId: number;
  readonly triggeringProcessImageFileName?: string;
}

export type NotificationSelection = "suppress" | readonly NotificationKind[];

export interface NotificationMapping {
  /** Path relative to the virtualization root. Empty means the root itself. */
  readonly root: string;
  readonly notifications: NotificationSelection;
}

export type NotificationMaskUpdate =
  | "useExisting"
  | "suppress"
  | readonly NotificationKind[];

export interface NotificationResponse {
  /** Signed 32-bit HRESULT returned to ProjFS. Omit for S_OK. */
  readonly hresult?: number;
  /** Optional per-item notification mask update. */
  readonly notificationMask?: NotificationMaskUpdate;
}

export type NotificationHandler = (
  notification: Notification,
) => void | NotificationResponse | Promise<void | NotificationResponse>;

export interface NotificationOptions {
  readonly handler: NotificationHandler;
  /** Omit to use ProjectedFSLib's documented default notification set. */
  readonly mappings?: readonly NotificationMapping[];
}

export interface PreparedNotificationRegistration {
  readonly handler: NativeNotificationHandlerHandle;
  readonly mappings: NativeNotificationMapping[];
  readonly observationFailureCount: () => bigint;
  readonly releaseEventLoop: () => void;
}

interface NotificationNativeHolder {
  nativeRef?: WeakRef<NativeNotificationHandlerHandle>;
}

interface NotificationFailureState {
  cachedNativeCount: bigint;
  handlerFailureCount: bigint;
}

const E_FAIL = -2147467259;

const nativeKinds: Record<NotificationKind, NativeNotificationKind> = {
  fileOpened: "FileOpened",
  newFileCreated: "NewFileCreated",
  fileOverwritten: "FileOverwritten",
  preDelete: "PreDelete",
  preRename: "PreRename",
  preSetHardlink: "PreSetHardlink",
  fileRenamed: "FileRenamed",
  hardlinkCreated: "HardlinkCreated",
  fileHandleClosedNoModification: "FileHandleClosedNoModification",
  fileHandleClosedFileModified: "FileHandleClosedFileModified",
  fileHandleClosedFileDeleted: "FileHandleClosedFileDeleted",
  filePreConvertToFull: "FilePreConvertToFull",
};

const publicKinds = Object.fromEntries(
  Object.entries(nativeKinds).map(([publicKind, nativeKind]) => [nativeKind, publicKind]),
) as Record<NativeNotificationKind, NotificationKind>;

const maskUpdateEligibleKinds: ReadonlySet<NativeNotificationKind> = new Set([
  "FileOpened",
  "NewFileCreated",
  "FileOverwritten",
  "FileRenamed",
]);

export function prepareNotificationRegistration(
  options: NotificationOptions | undefined,
): PreparedNotificationRegistration | undefined {
  if (options === undefined) {
    return undefined;
  }
  if (options === null || typeof options !== "object") {
    throw new ProjFsError("invalidArgument", "ProviderOptions.notifications must be an object");
  }
  if (typeof options.handler !== "function") {
    throw new ProjFsError(
      "invalidArgument",
      "ProviderOptions.notifications.handler must be a function",
    );
  }
  if (options.mappings !== undefined && !Array.isArray(options.mappings)) {
    throw new ProjFsError(
      "invalidArgument",
      "ProviderOptions.notifications.mappings must be an array when provided",
    );
  }

  const mappings = Array.from(options.mappings ?? [], toNativeMapping);
  const binding = loadNativeBinding();
  const holder: NotificationNativeHolder = {};
  const state: NotificationFailureState = { cachedNativeCount: 0n, handlerFailureCount: 0n };
  const native = new binding.NativeNotificationHandler(
    createNotificationCallback(options, holder, createFailureRecorder(state)),
  );
  holder.nativeRef = new WeakRef(native);
  return {
    handler: native,
    mappings,
    observationFailureCount: createObservationFailureCounter(holder, state),
    releaseEventLoop: createNotificationRelease(native, state),
  };
}

function createNotificationCallback(
  options: NotificationOptions,
  holder: NotificationNativeHolder,
  recordHandlerFailure: () => void,
): (request: NativeNotificationRequest) => void {
  const getNative = () => holder.nativeRef?.deref();
  return (request) => {
    settleNotification(request, options.handler, getNative, recordHandlerFailure);
  };
}

function createFailureRecorder(state: NotificationFailureState): () => void {
  return () => { state.handlerFailureCount += 1n; };
}

function createObservationFailureCounter(
  holder: NotificationNativeHolder,
  state: NotificationFailureState,
): () => bigint {
  return () => {
    const native = holder.nativeRef?.deref();
    if (native !== undefined) {
      cacheNativeFailureCount(native, state);
    }
    return state.cachedNativeCount + state.handlerFailureCount;
  };
}

function createNotificationRelease(
  native: NativeNotificationHandlerHandle,
  state: NotificationFailureState,
): () => void {
  return () => {
    cacheNativeFailureCount(native, state);
    native.releaseEventLoop();
  };
}

function cacheNativeFailureCount(
  native: NativeNotificationHandlerHandle,
  state: NotificationFailureState,
): void {
  const count = native.observationFailureCount();
  if (count > state.cachedNativeCount) {
    state.cachedNativeCount = count;
  }
}

function settleNotification(
  request: NativeNotificationRequest,
  handler: NotificationHandler,
  getNative: () => NativeNotificationHandlerHandle | undefined,
  recordHandlerFailure: () => void,
): void {
  void runAwaitedCallback(() => Promise.resolve()
    .then(() => handler(fromNativeNotification(request)))
    .then(
      (response) => completeNotification(request.requestId, request.kind, response, getNative, recordHandlerFailure),
      () => {
        recordHandlerFailure();
        completeNative(request.requestId, failureResponse(), getNative);
      },
    ));
}

function completeNotification(
  requestId: bigint,
  kind: NativeNotificationKind,
  response: void | NotificationResponse,
  getNative: () => NativeNotificationHandlerHandle | undefined,
  recordHandlerFailure: () => void,
): void {
  let nativeResponse: NativeNotificationHandlerResponse;
  try {
    nativeResponse = toNativeResponse(response);
  } catch {
    recordHandlerFailure();
    nativeResponse = failureResponse();
  }
  if (nativeResponse.maskMode !== undefined && !maskUpdateEligibleKinds.has(kind)) {
    recordHandlerFailure();
  }
  completeNative(requestId, nativeResponse, getNative);
}

function completeNative(
  requestId: bigint,
  response: NativeNotificationHandlerResponse,
  getNative: () => NativeNotificationHandlerHandle | undefined,
): void {
  try {
    getNative()?.resolveNotification(requestId, response);
  } catch {
    // Cancellation/shutdown may retire a pending notification before JavaScript
    // settles. The native command coordinator already owns that race.
  }
}

function fromNativeNotification(request: NativeNotificationRequest): Notification {
  return {
    kind: toPublicNotificationKind(request.kind),
    path: request.path,
    destinationPath: request.destinationPath,
    isDirectory: request.isDirectory,
    deletedWasModified: request.deletedWasModified,
    triggeringProcessId: request.triggeringProcessId,
    triggeringProcessImageFileName: request.triggeringProcessImageFileName,
  };
}

function toNativeMapping(mapping: NotificationMapping): NativeNotificationMapping {
  if (mapping === null || typeof mapping !== "object") {
    throw new ProjFsError("invalidArgument", "notification mappings must be objects");
  }
  if (typeof mapping.root !== "string") {
    throw new ProjFsError("invalidArgument", "notification mapping root must be a string");
  }
  if (mapping.notifications === "suppress") {
    return { root: mapping.root, mode: "Suppress", notifications: [] };
  }
  return {
    root: mapping.root,
    mode: "Events",
    notifications: toNativeKinds(mapping.notifications, "notification mapping"),
  };
}

function toNativeResponse(
  response: void | NotificationResponse,
): NativeNotificationHandlerResponse {
  if (response === undefined) {
    return { hresult: 0, notifications: [] };
  }
  if (response === null || typeof response !== "object") {
    throw new ProjFsError("invalidData", "notification handler must return an object or undefined");
  }

  const hresult = response.hresult ?? 0;
  if (!Number.isInteger(hresult) || hresult < -0x8000_0000 || hresult > 0x7fff_ffff) {
    throw new ProjFsError("invalidData", "notification hresult must be a signed 32-bit integer");
  }

  const update = response.notificationMask;
  if (update === undefined) {
    return { hresult, notifications: [] };
  }
  if (update === "useExisting") {
    return responseWithMask(hresult, "UseExisting", []);
  }
  if (update === "suppress") {
    return responseWithMask(hresult, "Suppress", []);
  }
  return responseWithMask(
    hresult,
    "Events",
    toNativeKinds(update, "notification mask update"),
  );
}

function responseWithMask(
  hresult: number,
  maskMode: NativeNotificationMaskMode,
  notifications: NativeNotificationKind[],
): NativeNotificationHandlerResponse {
  return { hresult, maskMode, notifications };
}

function failureResponse(): NativeNotificationHandlerResponse {
  return { hresult: E_FAIL, notifications: [] };
}

function toNativeKinds(
  kinds: readonly NotificationKind[],
  field: string,
): NativeNotificationKind[] {
  if (!Array.isArray(kinds)) {
    throw new ProjFsError("invalidArgument", `${field} must be an array or suppress`);
  }
  return kinds.map((kind) => {
    // Own-property check: inherited keys such as "toString" are not notification kinds.
    if (typeof kind !== "string" || !Object.hasOwn(nativeKinds, kind)) {
      throw new ProjFsError("invalidArgument", `${field} contains an unknown notification kind`);
    }
    return nativeKinds[kind as NotificationKind];
  });
}

export function toPublicNotificationKind(kind: NativeNotificationKind): NotificationKind {
  return publicKinds[kind];
}
