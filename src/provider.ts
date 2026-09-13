import type { BackingStore } from "./backing-store.js";
import { startBackingStore } from "./backing-store.js";
import { asProjFsError, ProjFsError } from "./errors.js";
import type { NativeProviderHandle } from "./native.js";

export interface ProviderOptions {
  /** Existing ProjFS virtualization root previously designated by Windows. */
  readonly root: string;
  readonly backing: BackingStore;
}

export interface Provider {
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

  try {
    const started = options.backing[startBackingStore](options.root);
    return new ProviderImpl(started.provider, started.retain);
  } catch (error) {
    throw asProjFsError(error, "failed to start ProjFS provider");
  }
}
