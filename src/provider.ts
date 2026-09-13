import type { BackingStartOptions, BackingStore } from "./backing-store.js";
import { startBackingStore } from "./backing-store.js";
import { asProjFsError, ProjFsError } from "./errors.js";
import type { NativeProviderHandle } from "./native.js";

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
}

export interface VirtualizationInstanceInfo {
  /** Opaque 16-byte identifier assigned to this ProjFS virtualization instance. */
  readonly instanceId: Uint8Array;
  /** Alignment, in bytes, required for file-data writes to this instance. */
  readonly writeAlignment: number;
}

export interface Provider {
  /** Purge the ProjFS negative-path cache and return the number of removed entries. */
  clearNegativePathCache(): number;
  /** Return the identifier and write alignment of the running virtualization instance. */
  getInstanceInfo(): VirtualizationInstanceInfo;
  close(): Promise<void>;
}

class ProviderImpl implements Provider {
  #native: NativeProviderHandle | undefined;
  #retained: object | undefined;
  #closing: Promise<void> | undefined;

  constructor(native: NativeProviderHandle, retained: object) {
    this.#native = native;
    this.#retained = retained;
  }

  clearNegativePathCache(): number {
    const native = this.#native;
    if (native === undefined) {
      throw new ProjFsError("unavailable", "ProjFS provider is already closed");
    }
    try {
      return native.clearNegativePathCache();
    } catch (error) {
      throw asProjFsError(error, "failed to clear ProjFS negative-path cache");
    }
  }

  getInstanceInfo(): VirtualizationInstanceInfo {
    const native = this.#native;
    if (native === undefined) {
      throw new ProjFsError("unavailable", "ProjFS provider is already closed");
    }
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

  close(): Promise<void> {
    if (this.#closing !== undefined) {
      return this.#closing;
    }
    const native = this.#native;
    this.#native = undefined;
    this.#closing = Promise.resolve()
      .then(() => {
        native?.close();
      })
      .finally(() => {
        this.#retained = undefined;
      });
    return this.#closing;
  }
}

export async function createProvider(options: ProviderOptions): Promise<Provider> {
  if (typeof options.root !== "string" || options.root.length === 0) {
    throw new ProjFsError("invalidArgument", "ProviderOptions.root must be a non-empty path");
  }
  if (options.backing === null || typeof options.backing !== "object") {
    throw new ProjFsError("invalidArgument", "ProviderOptions.backing is required");
  }

  const startOptions: BackingStartOptions = {
    useNegativePathCache: optionalBoolean(options.negativePathCache, "negativePathCache"),
    poolThreadCount: optionalU32(options.poolThreadCount, "poolThreadCount"),
    concurrentThreadCount: optionalU32(options.concurrentThreadCount, "concurrentThreadCount"),
  };

  try {
    const started = options.backing[startBackingStore](options.root, startOptions);
    return new ProviderImpl(started.provider, started.retain);
  } catch (error) {
    throw asProjFsError(error, "failed to start ProjFS provider");
  }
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
