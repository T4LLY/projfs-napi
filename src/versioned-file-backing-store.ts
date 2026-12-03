import type { BackingStartOptions, BackingStore, StartedBackingStore } from "./backing-store.js";
import { startBackingStore, startNativeProvider } from "./backing-store.js";
import type { Entry } from "./entry.js";
import { cloneEntry, toNativePlaceholder } from "./entry.js";
import { ProjFsError } from "./errors.js";
import {
  loadNativeBinding,
  type NativeVersionedFileBackingChange,
  type NativeVersionedFileBackingHandle,
} from "./native.js";

export interface VersionedFileBackingValue {
  readonly entry: Entry;
  readonly sourcePath?: string;
}

export interface VersionedFileBackingEntry extends VersionedFileBackingValue {
  readonly path: string;
}

export interface VersionedFileBackingSnapshot {
  readonly generation: string;
  readonly entries: readonly VersionedFileBackingEntry[];
}

export interface VersionedFileBackingChange {
  readonly path: string;
  /** Omit to delete the projected path. */
  readonly value?: VersionedFileBackingValue;
}

export interface VersionedFileBackingDelta {
  readonly baseGeneration: string;
  readonly generation: string;
  readonly changes: readonly VersionedFileBackingChange[];
}

/**
 * Native local-file backing whose namespace can advance through immutable,
 * compare-and-swap generations while a provider is running.
 *
 * File data stays on the native local-file hydration path. Deltas are accepted
 * only when `baseGeneration` matches the currently published generation and
 * the target generation has never been published by this store. Content IDs
 * identify immutable file bytes across paths and generations; a delta does
 * not refresh cached placeholders. See the OpenSpec contract.
 */
export class VersionedFileBackingStore implements BackingStore {
  #state: { snapshot: VersionedFileBackingSnapshot } | { native: NativeVersionedFileBackingHandle };

  constructor(snapshot: VersionedFileBackingSnapshot) {
    requireGeneration(snapshot.generation, "snapshot generation");
    this.#state = {
      snapshot: {
        generation: snapshot.generation,
        entries: snapshot.entries.map(cloneVersionedEntry),
      },
    };
  }

  get generation(): string {
    return "native" in this.#state
      ? this.#state.native.generation
      : this.#state.snapshot.generation;
  }

  applyDelta(delta: VersionedFileBackingDelta): void {
    const state = this.#state;
    if (!("native" in state)) {
      throw new ProjFsError(
        "unavailable",
        "VersionedFileBackingStore can apply deltas only after a provider has started",
      );
    }
    const native = state.native;
    requireGeneration(delta.baseGeneration, "delta baseGeneration");
    requireGeneration(delta.generation, "delta generation");
    if (delta.baseGeneration !== native.generation) {
      throw new ProjFsError(
        "invalidData",
        `stale versioned file delta: expected base ${native.generation}, got ${delta.baseGeneration}`,
      );
    }
    if (delta.generation === delta.baseGeneration) {
      throw new ProjFsError("invalidData", "versioned file generation must advance");
    }
    if (!Array.isArray(delta.changes)) {
      throw new ProjFsError("invalidArgument", "delta changes must be an array");
    }
    // Convert before the native call so argument validation keeps its own error code.
    const changes = delta.changes.map(toNativeChange);

    try {
      native.applyDelta({
        baseGeneration: delta.baseGeneration,
        generation: delta.generation,
        changes,
      });
    } catch (error) {
      throw new ProjFsError(
        "native",
        error instanceof Error ? error.message : String(error),
        { cause: error },
      );
    }
  }

  [startBackingStore](root: string, options: BackingStartOptions): StartedBackingStore {
    const binding = loadNativeBinding();
    const state = this.#state;
    const native = "native" in state ? state.native : new binding.NativeVersionedFileBacking(
      state.snapshot.generation,
      state.snapshot.entries.map(toNativeEntry),
    );
    const provider = startNativeProvider(native, root, options);
    // The native handle owns the initial namespace after a successful start.
    // Keep the JS snapshot only while a failed first start can be retried.
    this.#state = { native };
    return { provider, retain: native };
  }
}

function cloneVersionedEntry(value: VersionedFileBackingEntry): VersionedFileBackingEntry {
  return {
    path: value.path,
    entry: cloneEntry(value.entry),
    sourcePath: value.sourcePath,
  };
}

function toNativeEntry(value: VersionedFileBackingEntry) {
  return {
    path: value.path,
    placeholder: toNativePlaceholder(value.entry),
    sourcePath: value.sourcePath,
  };
}

function toNativeChange(change: VersionedFileBackingChange): NativeVersionedFileBackingChange {
  if (change.value === undefined) {
    return { path: change.path };
  }
  return {
    path: change.path,
    entry: {
      path: change.path,
      placeholder: toNativePlaceholder(change.value.entry),
      sourcePath: change.value.sourcePath,
    },
  };
}

function requireGeneration(value: string, field: string): void {
  if (typeof value !== "string" || value.trim() === "") {
    throw new ProjFsError("invalidArgument", `${field} must be a non-empty string`);
  }
}
