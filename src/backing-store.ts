import { runAwaitedCallback } from "./callback-context.js";
import type { DirectoryEntry, Entry } from "./entry.js";
import { toNativeDirectoryEntry, toNativePlaceholder } from "./entry.js";
import { ProjFsError } from "./errors.js";
import {
  loadNativeBinding,
  type NativeBackingError,
  type NativeBackingErrorKind,
  type NativeCallbackBackingHandle,
  type NativeDirectoryEnumerationRequest,
  type NativeDiagnosticHandlerHandle,
  type NativeFileReadRequest,
  type NativeNotificationHandlerHandle,
  type NativeNotificationMapping,
  type NativePlaceholderRequest,
  type NativeProviderHandle,
  type NativeProviderStartOptions,
} from "./native.js";

export interface FileReadRequest {
  readonly path: string;
  readonly byteOffset: bigint;
  readonly length: number;
}

export interface CallbackBackingStoreCallbacks {
  getPlaceholder(path: string): Entry | null | Promise<Entry | null>;
  enumerateDirectory(path: string): readonly DirectoryEntry[] | Promise<readonly DirectoryEntry[]>;
  readFile(request: FileReadRequest): Uint8Array | Promise<Uint8Array>;
}

export const startBackingStore: unique symbol = Symbol("projfs.startBackingStore");


export interface BackingStartOptions {
  readonly useNegativePathCache: boolean;
  readonly poolThreadCount: number;
  readonly concurrentThreadCount: number;
  readonly notificationHandler?: NativeNotificationHandlerHandle;
  readonly notificationMappings?: NativeNotificationMapping[];
  readonly diagnosticHandler?: NativeDiagnosticHandlerHandle;
}

export interface StartedBackingStore {
  readonly provider: NativeProviderHandle;
  /** Keep private adapter resources alive until Provider.close(). */
  readonly retain: object;
  /** Release any Node event-loop references after the provider is stopped. */
  readonly releaseEventLoop?: () => void;
}

export interface BackingStore {
  readonly [startBackingStore]: (
    root: string,
    options: BackingStartOptions,
  ) => StartedBackingStore;
}

/** Native backing handles share one provider-start signature. */
export interface NativeProviderStarter {
  startProvider(
    root: string,
    options: NativeProviderStartOptions,
    notificationHandler?: NativeNotificationHandlerHandle,
    notificationMappings?: NativeNotificationMapping[],
    diagnosticHandler?: NativeDiagnosticHandlerHandle,
  ): NativeProviderHandle;
}

/** Start a native provider from the shared backing-start options. */
export function startNativeProvider(
  native: NativeProviderStarter,
  root: string,
  options: BackingStartOptions,
): NativeProviderHandle {
  return native.startProvider(
    root,
    {
      useNegativePathCache: options.useNegativePathCache,
      poolThreadCount: options.poolThreadCount,
      concurrentThreadCount: options.concurrentThreadCount,
    },
    options.notificationHandler,
    options.notificationMappings,
    options.diagnosticHandler,
  );
}

export class CallbackBackingStore implements BackingStore {
  readonly #callbacks: CallbackBackingStoreCallbacks;

  constructor(callbacks: CallbackBackingStoreCallbacks) {
    this.#callbacks = callbacks;
  }

  [startBackingStore](root: string, options: BackingStartOptions): StartedBackingStore {
    const binding = loadNativeBinding();
    const holder: CallbackBackingNativeHolder = {};
    const native = new binding.NativeCallbackBacking(
      ...createCallbackBackingCallbacks(this.#callbacks, holder),
    );
    holder.nativeRef = new WeakRef(native);

    let provider: NativeProviderHandle;
    try {
      provider = startNativeProvider(native, root, options);
    } catch (error) {
      try {
        native.releaseEventLoop();
      } catch {
        // Preserve the provider-start error; cleanup cannot make a failed start usable.
      }
      throw error;
    }

    return {
      provider,
      retain: native,
      releaseEventLoop: createCallbackBackingRelease(native),
    };
  }
}

interface CallbackBackingNativeHolder {
  nativeRef?: WeakRef<NativeCallbackBackingHandle>;
}

function createCallbackBackingCallbacks(
  callbacks: CallbackBackingStoreCallbacks,
  holder: CallbackBackingNativeHolder,
): [
  (request: NativePlaceholderRequest) => void,
  (request: NativeDirectoryEnumerationRequest) => void,
  (request: NativeFileReadRequest) => void,
] {
  const getNative = () => holder.nativeRef?.deref();
  return [
    (request) => {
      settle(
        request.requestId,
        () => callbacks.getPlaceholder(request.path),
        (value) => getNative()?.resolvePlaceholder(
          request.requestId,
          value === null ? null : toNativePlaceholder(value),
        ),
        getNative,
      );
    },
    (request) => {
      settle(
        request.requestId,
        () => callbacks.enumerateDirectory(request.path),
        (entries) => {
          if (!Array.isArray(entries)) {
            throw new ProjFsError("invalidData", "enumerateDirectory must return an array");
          }
          getNative()?.resolveDirectory(
            request.requestId,
            Array.from(entries, toNativeDirectoryEntry),
          );
        },
        getNative,
      );
    },
    (request) => {
      settle(
        request.requestId,
        () => callbacks.readFile({
          path: request.path,
          byteOffset: request.byteOffset,
          length: request.length,
        }),
        (data) => {
          if (!(data instanceof Uint8Array)) {
            throw new ProjFsError("invalidData", "readFile must return Uint8Array");
          }
          getNative()?.resolveFileRead(request.requestId, Buffer.from(data));
        },
        getNative,
      );
    },
  ];
}

function createCallbackBackingRelease(native: NativeCallbackBackingHandle): () => void {
  return () => native.releaseEventLoop();
}

function settle<T>(
  requestId: bigint,
  invoke: () => T | Promise<T>,
  resolve: (value: T) => void,
  getNative: () => NativeCallbackBackingHandle | undefined,
): void {
  void runAwaitedCallback(() => Promise.resolve()
    .then(invoke)
    .then(resolve)
    .catch((error: unknown) => {
      try {
        getNative()?.reject(requestId, toNativeBackingError(error));
      } catch {
        // The native request may already have been cancelled or retired. There
        // is no second completion to issue from JavaScript in that case.
      }
    }));
}

function toNativeBackingError(error: unknown): NativeBackingError {
  if (error instanceof ProjFsError) {
    return {
      kind: backingKind(error.code),
      message: error.message,
    };
  }
  return {
    kind: "Other",
    message: error instanceof Error ? error.message : String(error),
  };
}

function backingKind(code: ProjFsError["code"]): NativeBackingErrorKind {
  switch (code) {
    case "notFound": return "NotFound";
    case "accessDenied": return "AccessDenied";
    case "invalidArgument":
    case "invalidData": return "InvalidData";
    case "cancelled": return "Cancelled";
    case "unavailable": return "Unavailable";
    case "native":
    case "other": return "Other";
  }
}
