import { requireOutsideAwaitedCallback } from "./callback-context.js";
import type { BackingStartOptions, BackingStore } from "./backing-store.js";
import { startBackingStore } from "./backing-store.js";
import type { Entry, PlaceholderVersion } from "./entry.js";
import type { DiagnosticOptions } from "./diagnostics.js";
import { prepareDiagnostics } from "./diagnostics.js";
import { toNativePlaceholder, toNativePlaceholderVersion } from "./entry.js";
import { asNativeOperationError, asProjFsError, ProjFsError } from "./errors.js";
import { loadNativeBinding, type NativeProviderHandle } from "./native.js";
import { requireFullWindowsPath, requireProviderRelativePath } from "./path-contracts.js";
import type { NotificationOptions } from "./notifications.js";
import { prepareNotificationRegistration } from "./notifications.js";
import type { CachedItemMutationPolicy, CachedItemMutationResult } from "./state.js";
import { fromNativeMutationResult, toNativeUpdatePolicy } from "./state.js";

export interface MarkDirectoryAsPlaceholderOptions {
  /** Full path to the ProjFS virtualization root. */
  readonly root: string;
  /**
   * Full path to an existing directory to convert into a directory placeholder.
   * Omit to designate `root` itself as the virtualization root.
   */
  readonly targetPath?: string;
  /** Optional provider-defined version information for the target placeholder. */
  readonly version?: PlaceholderVersion;
  /** Opaque 16-byte identifier for the virtualization instance. */
  readonly instanceId: Uint8Array;
}

/**
 * Designate a virtualization root or convert an existing directory beneath that
 * root into a ProjFS directory placeholder. This operation is independent from
 * createProvider/Provider.close lifetime and mirrors PrjMarkDirectoryAsPlaceholder.
 */
export function markDirectoryAsPlaceholder(options: MarkDirectoryAsPlaceholderOptions): void {
  requireFullWindowsPath(options.root, "root");
  if (options.targetPath !== undefined) {
    requireFullWindowsPath(options.targetPath, "targetPath");
  }
  if (!(options.instanceId instanceof Uint8Array) || options.instanceId.byteLength !== 16) {
    throw new ProjFsError("invalidArgument", "instanceId must contain exactly 16 bytes");
  }

  const version = options.version === undefined
    ? undefined
    : toNativePlaceholderVersion(options.version);

  try {
    loadNativeBinding().markDirectoryAsPlaceholder(
      options.root,
      options.targetPath,
      version?.providerId,
      version?.contentId,
      Buffer.from(options.instanceId),
    );
  } catch (error) {
    throw asProjFsError(error, "failed to mark ProjFS directory as a placeholder");
  }
}

export interface ProviderOptions {
  /** Existing ProjFS virtualization root previously designated by Windows. */
  readonly root: string;
  readonly backing: BackingStore;
  /** Enable ProjFS negative-path caching. Disabled by default. */
  readonly negativePathCache?: boolean;
  /** ProjFS callback worker-pool size. Zero or omitted uses the Windows default. */
  readonly poolThreadCount?: number;
  /** Maximum concurrent ProjFS callback workers. Zero or omitted uses the Windows default. */
  readonly concurrentThreadCount?: number;
  /** Optional filesystem-operation notifications delivered through the shared provider lifecycle. */
  readonly notifications?: NotificationOptions;
  /** Optional best-effort diagnostic trace. Diagnostic handler failures never change provider behavior. */
  readonly diagnostics?: DiagnosticOptions;
}

export interface VirtualizationInstanceInfo {
  /** Opaque 16-byte identifier assigned to this ProjFS virtualization instance. */
  readonly instanceId: Uint8Array;
  /** Alignment, in bytes, required for file-data writes to this instance. */
  readonly writeAlignment: number;
}

export interface Provider {
  /** Monotonic count of notification observations that failed before domain handling completed. */
  getNotificationObservationFailureCount(): bigint;
  /** Count of diagnostic events discarded by the best-effort delivery bridge. */
  getDiagnosticDroppedEventCount(): bigint;
  /** Purge the ProjFS negative-path cache and return the number of removed entries. */
  clearNegativePathCache(): number;
  /** Return the identifier and write alignment of the running virtualization instance. */
  getInstanceInfo(): VirtualizationInstanceInfo;
  /** Update a cached item using a path relative to the virtualization root. */
  updateCachedItem(
    path: string,
    entry: Entry,
    policy?: CachedItemMutationPolicy,
  ): Promise<CachedItemMutationResult>;
  /** Delete a cached item using a path relative to the virtualization root. */
  deleteCachedItem(
    path: string,
    policy?: CachedItemMutationPolicy,
  ): Promise<CachedItemMutationResult>;
  close(): Promise<void>;
}

class ProviderImpl implements Provider {
  #native: NativeProviderHandle | undefined;
  #retained: object | undefined;
  #releaseEventLoop: (() => void) | undefined;
  readonly #notificationObservationFailureCount: () => bigint;
  readonly #diagnosticDroppedEventCount: () => bigint;
  #closing: Promise<void> | undefined;

  constructor(
    native: NativeProviderHandle,
    retained: object,
    releaseEventLoop: () => void,
    notificationObservationFailureCount: () => bigint,
    diagnosticDroppedEventCount: () => bigint,
  ) {
    this.#native = native;
    this.#retained = retained;
    this.#releaseEventLoop = releaseEventLoop;
    this.#notificationObservationFailureCount = notificationObservationFailureCount;
    this.#diagnosticDroppedEventCount = diagnosticDroppedEventCount;
  }

  #requireNative(): NativeProviderHandle {
    const native = this.#native;
    if (native === undefined) {
      throw new ProjFsError("unavailable", "ProjFS provider is already closed");
    }
    return native;
  }

  getNotificationObservationFailureCount(): bigint {
    return this.#notificationObservationFailureCount();
  }

  getDiagnosticDroppedEventCount(): bigint {
    return this.#diagnosticDroppedEventCount();
  }

  clearNegativePathCache(): number {
    const native = this.#requireNative();
    try {
      return native.clearNegativePathCache();
    } catch (error) {
      throw asProjFsError(error, "failed to clear ProjFS negative-path cache");
    }
  }

  getInstanceInfo(): VirtualizationInstanceInfo {
    const native = this.#requireNative();
    try {
      const info = native.getInstanceInfo();
      if (!(info.instanceId instanceof Uint8Array) || info.instanceId.byteLength !== 16) {
        throw new ProjFsError("invalidData", "native ProjFS instance id must contain 16 bytes");
      }
      if (!Number.isInteger(info.writeAlignment) || info.writeAlignment <= 0) {
        throw new ProjFsError("invalidData", "native ProjFS write alignment must be a positive integer");
      }
      return {
        instanceId: Uint8Array.from(info.instanceId),
        writeAlignment: info.writeAlignment,
      };
    } catch (error) {
      throw asProjFsError(error, "failed to query ProjFS virtualization instance information");
    }
  }

  async updateCachedItem(
    path: string,
    entry: Entry,
    policy?: CachedItemMutationPolicy,
  ): Promise<CachedItemMutationResult> {
    requireOutsideAwaitedCallback("Provider.updateCachedItem()");
    const native = this.#requireNative();
    requireProviderRelativePath(path, "cached-item path");
    const nativePath = toNativeCachedItemPath(path);
    try {
      const result = await native.updateCachedItem(
        nativePath,
        toNativePlaceholder(entry),
        toNativeUpdatePolicy(policy),
      );
      return fromNativeMutationResult(result);
    } catch (error) {
      throw asNativeOperationError(error, "failed to update cached ProjFS item");
    }
  }

  async deleteCachedItem(
    path: string,
    policy?: CachedItemMutationPolicy,
  ): Promise<CachedItemMutationResult> {
    requireOutsideAwaitedCallback("Provider.deleteCachedItem()");
    const native = this.#requireNative();
    requireProviderRelativePath(path, "cached-item path");
    const nativePath = toNativeCachedItemPath(path);
    try {
      const result = await native.deleteCachedItem(nativePath, toNativeUpdatePolicy(policy));
      return fromNativeMutationResult(result);
    } catch (error) {
      throw asNativeOperationError(error, "failed to delete cached ProjFS item");
    }
  }

  close(): Promise<void> {
    // A completed shutdown cannot participate in a new wait cycle.
    if (this.#closing !== undefined && this.#retained === undefined) {
      return this.#closing;
    }
    try {
      requireOutsideAwaitedCallback("Provider.close()");
    } catch (error) {
      return Promise.reject(error);
    }
    if (this.#closing !== undefined) {
      return this.#closing;
    }
    const native = this.#native;
    this.#native = undefined;
    this.#closing = (async () => {
      try {
        await native?.drainOperations();
      } finally {
        try {
          native?.close();
        } finally {
          try {
            this.#releaseEventLoop?.();
          } finally {
            this.#releaseEventLoop = undefined;
            this.#retained = undefined;
          }
        }
      }
    })();
    return this.#closing;
  }
}

export async function createProvider(options: ProviderOptions): Promise<Provider> {
  requireFullWindowsPath(options.root, "ProviderOptions.root");
  if (options.backing === null || typeof options.backing !== "object") {
    throw new ProjFsError("invalidArgument", "ProviderOptions.backing is required");
  }

  let notifications: ReturnType<typeof prepareNotificationRegistration> = undefined;
  let diagnostics: ReturnType<typeof prepareDiagnostics> = undefined;

  try {
    notifications = prepareNotificationRegistration(options.notifications);
    diagnostics = prepareDiagnostics(options.diagnostics);
    const startOptions: BackingStartOptions = {
      useNegativePathCache: optionalBoolean(options.negativePathCache, "negativePathCache"),
      poolThreadCount: optionalU32(options.poolThreadCount, "poolThreadCount"),
      concurrentThreadCount: optionalU32(options.concurrentThreadCount, "concurrentThreadCount"),
      notificationHandler: notifications?.handler,
      notificationMappings: notifications?.mappings,
      diagnosticHandler: diagnostics?.handler,
    };
    const started = options.backing[startBackingStore](options.root, startOptions);
    return new ProviderImpl(
      started.provider,
      {
        backing: started.retain,
        notificationHandler: notifications?.handler,
        diagnosticHandler: diagnostics?.handler,
      },
      () => {
        try {
          started.releaseEventLoop?.();
        } finally {
          try {
            notifications?.releaseEventLoop();
          } finally {
            diagnostics?.releaseEventLoop();
          }
        }
      },
      notifications?.observationFailureCount ?? zeroCount,
      diagnostics?.droppedEventCount ?? zeroCount,
    );
  } catch (error) {
    try {
      notifications?.releaseEventLoop();
    } catch {
      // Preserve the provider-start error; cleanup cannot make a failed start usable.
    }
    try {
      diagnostics?.releaseEventLoop();
    } catch {
      // Diagnostics are observational and must not replace the provider-start error.
    }
    throw asProjFsError(error, "failed to start ProjFS provider");
  }
}

function zeroCount(): bigint {
  return 0n;
}

function toNativeCachedItemPath(path: string): string {
  return path.replace(/\//gu, "\\");
}

function optionalBoolean(value: boolean | undefined, field: string): boolean {
  if (value === undefined) {
    return false;
  }
  if (typeof value !== "boolean") {
    throw new ProjFsError("invalidArgument", `ProviderOptions.${field} must be a boolean`);
  }
  return value;
}

function optionalU32(value: number | undefined, field: string): number {
  if (value === undefined) {
    return 0;
  }
  if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff) {
    throw new ProjFsError(
      "invalidArgument",
      `ProviderOptions.${field} must be an unsigned 32-bit integer`,
    );
  }
  return value;
}
