import { ProjFsError } from "./errors.js";
import {
  loadNativeBinding,
  type NativeDiagnosticEvent,
  type NativeDiagnosticHandlerHandle,
  type NativeDiagnosticOperation,
  type NativeDiagnosticStage,
  type NativeNotificationKind,
} from "./native.js";
import type { NotificationKind } from "./notifications.js";

export type DiagnosticStage =
  | "nativeCallbackEntered"
  | "nativeCallbackReturned"
  | "providerRuntimeEntered"
  | "enumerationSessionFilled"
  | "backingDispatchPending"
  | "backingDispatchCompleted"
  | "notificationRuntimeEntered"
  | "notificationHandlerQueued"
  | "notificationCompletionReceived"
  | "notificationCompletionIssued"
  | "providerStartConfigured"
  | "providerStartCompleted";

export type DiagnosticOperation =
  | "startDirectoryEnumeration"
  | "endDirectoryEnumeration"
  | "getDirectoryEnumeration"
  | "getPlaceholderInfo"
  | "getFileData"
  | "queryFileName"
  | "notification"
  | "cancelCommand"
  | "startProvider";

/**
 * Best-effort provider trace event. Diagnostics are observational only: handler
 * failures are ignored and never change ProjFS callback results.
 */
export interface DiagnosticEvent {
  /** Native generation order. Sort by this value when callbacks run concurrently. */
  readonly sequence: bigint;
  readonly stage: DiagnosticStage;
  readonly operation: DiagnosticOperation;
  readonly commandId?: number;
  readonly path?: string;
  readonly hresult?: number;
  /** Number of backing entries observed by a completed directory enumeration. */
  readonly itemCount?: number;
  /** Native callback flags for the enumeration request. */
  readonly callbackFlags?: number;
  /** Search expression supplied for the enumeration callback, when present. */
  readonly searchExpression?: string;
  /** Backing entries that matched the captured search expression. */
  readonly matchedItemCount?: number;
  /** Matching entries successfully written to the ProjFS enumeration buffer. */
  readonly projectedItemCount?: number;
  /** Whether the native enumeration buffer reported insufficient capacity. */
  readonly bufferFull?: boolean;
  readonly notificationKind?: NotificationKind;
  /** Number of notification mappings passed to PrjStartVirtualizing. */
  readonly notificationMappingCount?: number;
  /** Raw PRJ_NOTIFY_TYPES mask for this notification mapping. */
  readonly notificationMask?: number;
  /** Whether PRJ_NOTIFICATION_CB was registered for the provider start. */
  readonly notificationCallbackRegistered?: boolean;
}

export type DiagnosticHandler = (
  event: DiagnosticEvent,
) => void | Promise<void>;

export interface DiagnosticOptions {
  readonly handler: DiagnosticHandler;
}

export interface PreparedDiagnostics {
  readonly handler: NativeDiagnosticHandlerHandle;
  readonly releaseEventLoop: () => void;
}

const stages: Record<NativeDiagnosticStage, DiagnosticStage> = {
  NativeCallbackEntered: "nativeCallbackEntered",
  NativeCallbackReturned: "nativeCallbackReturned",
  ProviderRuntimeEntered: "providerRuntimeEntered",
  EnumerationSessionFilled: "enumerationSessionFilled",
  BackingDispatchPending: "backingDispatchPending",
  BackingDispatchCompleted: "backingDispatchCompleted",
  NotificationRuntimeEntered: "notificationRuntimeEntered",
  NotificationHandlerQueued: "notificationHandlerQueued",
  NotificationCompletionReceived: "notificationCompletionReceived",
  NotificationCompletionIssued: "notificationCompletionIssued",
  ProviderStartConfigured: "providerStartConfigured",
  ProviderStartCompleted: "providerStartCompleted",
};

const operations: Record<NativeDiagnosticOperation, DiagnosticOperation> = {
  StartDirectoryEnumeration: "startDirectoryEnumeration",
  EndDirectoryEnumeration: "endDirectoryEnumeration",
  GetDirectoryEnumeration: "getDirectoryEnumeration",
  GetPlaceholderInfo: "getPlaceholderInfo",
  GetFileData: "getFileData",
  QueryFileName: "queryFileName",
  Notification: "notification",
  CancelCommand: "cancelCommand",
  StartProvider: "startProvider",
};

export function prepareDiagnostics(
  options: DiagnosticOptions | undefined,
): PreparedDiagnostics | undefined {
  if (options === undefined) {
    return undefined;
  }
  if (options === null || typeof options !== "object") {
    throw new ProjFsError("invalidArgument", "ProviderOptions.diagnostics must be an object");
  }
  if (typeof options.handler !== "function") {
    throw new ProjFsError(
      "invalidArgument",
      "ProviderOptions.diagnostics.handler must be a function",
    );
  }

  const binding = loadNativeBinding();
  const native = new binding.NativeDiagnosticHandler(createDiagnosticCallback(options));
  return {
    handler: native,
    releaseEventLoop: () => native.releaseEventLoop(),
  };
}

function createDiagnosticCallback(
  options: DiagnosticOptions,
): (event: NativeDiagnosticEvent) => void {
  return (event) => {
    try {
      void Promise.resolve(options.handler(fromNativeDiagnosticEvent(event))).catch(() => {});
    } catch {
      // Diagnostics must never alter provider behavior.
    }
  };
}

function fromNativeDiagnosticEvent(event: NativeDiagnosticEvent): DiagnosticEvent {
  return {
    sequence: event.sequence,
    stage: stages[event.stage],
    operation: operations[event.operation],
    commandId: event.commandId,
    path: event.path,
    hresult: event.hresult,
    itemCount: event.itemCount,
    callbackFlags: event.callbackFlags,
    searchExpression: event.searchExpression,
    matchedItemCount: event.matchedItemCount,
    projectedItemCount: event.projectedItemCount,
    bufferFull: event.bufferFull,
    notificationKind: event.notificationKind === undefined
      ? undefined
      : publicNotificationKind(event.notificationKind),
    notificationMappingCount: event.notificationMappingCount,
    notificationMask: event.notificationMask,
    notificationCallbackRegistered: event.notificationCallbackRegistered,
  };
}

function publicNotificationKind(kind: NativeNotificationKind): NotificationKind {
  switch (kind) {
    case "FileOpened": return "fileOpened";
    case "NewFileCreated": return "newFileCreated";
    case "FileOverwritten": return "fileOverwritten";
    case "PreDelete": return "preDelete";
    case "PreRename": return "preRename";
    case "PreSetHardlink": return "preSetHardlink";
    case "FileRenamed": return "fileRenamed";
    case "HardlinkCreated": return "hardlinkCreated";
    case "FileHandleClosedNoModification": return "fileHandleClosedNoModification";
    case "FileHandleClosedFileModified": return "fileHandleClosedFileModified";
    case "FileHandleClosedFileDeleted": return "fileHandleClosedFileDeleted";
    case "FilePreConvertToFull": return "filePreConvertToFull";
  }
}
