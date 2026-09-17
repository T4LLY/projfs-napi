import type { BackingStartOptions, BackingStore, StartedBackingStore } from "./backing-store.js";
import { startBackingStore } from "./backing-store.js";
import type { Entry } from "./entry.js";
import { toNativePlaceholder } from "./entry.js";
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
 * only when `baseGeneration` matches the currently published generation.
 */
export class VersionedFileBackingStore implements BackingStore {
  readonly #snapshot: VersionedFileBackingSnapshot;
  #native: NativeVersionedFileBackingHandle | undefined;

  constructor(snapshot: VersionedFileBackingSnapshot) {
    requireGeneration(snapshot.generation, "snapshot generation");
    this.#snapshot = {
      generation: snapshot.generation,
      entries: snapshot.entries.map(cloneEntry),
    };
  }

  get generation(): string {
    return this.#native?.generation ?? this.#snapshot.generation;
  }

  applyDelta(delta: VersionedFileBackingDelta): void {
    const native = this.#native;
    if (native === undefined) {
      throw new ProjFsError(
        "unavailable",
        "VersionedFileBackingStore can apply deltas only after a provider has started",
      );
    }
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

    try {
      native.applyDelta({
        baseGeneration: delta.baseGeneration,
        generation: delta.generation,
        changes: delta.changes.map(toNativeChange),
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
    const native = this.#native ?? new binding.NativeVersionedFileBacking(
      this.#snapshot.generation,
      this.#snapshot.entries.map(toNativeEntry),
    );
    this.#native = native;
    const nativeOptions = {
      useNegativePathCache: options.useNegativePathCache,
      poolThreadCount: options.poolThreadCount,
      concurrentThreadCount: options.concurrentThreadCount,
    };
    return {
      provider: native.startProvider(
        root,
        nativeOptions,
        options.notificationHandler,
        options.notificationMappings,
        options.diagnosticHandler,
      ),
      retain: native,
    };
  }
}

function cloneEntry(value: VersionedFileBackingEntry): VersionedFileBackingEntry {
  return {
    path: value.path,
    entry: {
      ...value.entry,
      metadata: { ...value.entry.metadata },
      version: {
        providerId: Uint8Array.from(value.entry.version.providerId),
        contentId: Uint8Array.from(value.entry.version.contentId),
      },
      extendedAttributes: value.entry.extendedAttributes?.map((attribute) => ({
        ...attribute,
        value: Uint8Array.from(attribute.value),
      })),
      securityDescriptor: value.entry.securityDescriptor === undefined
        ? undefined
        : Uint8Array.from(value.entry.securityDescriptor),
      alternateDataStreams: value.entry.alternateDataStreams?.map((stream) => ({ ...stream })),
    },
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
