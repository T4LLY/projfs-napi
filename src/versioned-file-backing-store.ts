import type { BackingStartOptions, BackingStore, StartedBackingStore } from "./backing-store.js";
import { startBackingStore, startNativeProvider } from "./backing-store.js";
import type { Entry } from "./entry.js";
import { cloneEntry, toNativePlaceholder } from "./entry.js";
import { ProjFsError } from "./errors.js";
import { mapDense, requireObject } from "./input-validation.js";
import { requireOptionalSourcePath, requireProviderRelativePath } from "./path-contracts.js";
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
    requireObject(snapshot, "snapshot");
    requireGeneration(snapshot.generation, "snapshot generation");
    this.#state = {
      snapshot: {
        generation: snapshot.generation,
        entries: mapDense(snapshot.entries, "snapshot entries", cloneVersionedEntry),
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
    requireObject(delta, "delta");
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
    // Convert before the native call so argument validation keeps its own error code.
    const changes = mapDense(delta.changes, "delta changes", toNativeChange);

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
  requireObject(value, "snapshot entry");
  requireProviderRelativePath(value.path, "snapshot entry path");
  requireOptionalSourcePath(value.sourcePath);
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
  requireObject(change, "delta change");
  requireProviderRelativePath(change.path, "delta change path");
  if (change.value === undefined) {
    return { path: change.path };
  }
  requireObject(change.value, "delta change value");
  requireOptionalSourcePath(change.value.sourcePath);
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
