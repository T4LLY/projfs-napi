import type { BackingStartOptions, BackingStore, StartedBackingStore } from "./backing-store.js";
import { startBackingStore, startNativeProvider } from "./backing-store.js";
import type { Entry } from "./entry.js";
import { cloneEntry, toNativePlaceholder } from "./entry.js";
import { loadNativeBinding } from "./native.js";
import { mapDense, requireObject } from "./input-validation.js";
import { requireOptionalSourcePath, requireProviderRelativePath } from "./path-contracts.js";

export interface FileBackingEntry {
  readonly path: string;
  readonly entry: Entry;
  /** Local content source for ordinary projected files. */
  readonly sourcePath?: string;
}

export class FileBackingStore implements BackingStore {
  readonly #entries: readonly FileBackingEntry[];

  constructor(entries: readonly FileBackingEntry[]) {
    this.#entries = mapDense(entries, "backing entries", (entry) => {
      requireObject(entry, "backing entry");
      requireProviderRelativePath(entry.path, "backing entry path");
      requireOptionalSourcePath(entry.sourcePath);
      return {
        path: entry.path,
        entry: cloneEntry(entry.entry),
        sourcePath: entry.sourcePath,
      };
    });
  }

  [startBackingStore](root: string, options: BackingStartOptions): StartedBackingStore {
    const binding = loadNativeBinding();
    const native = new binding.NativeFileBacking(
      this.#entries.map((entry) => ({
        path: entry.path,
        placeholder: toNativePlaceholder(entry.entry),
        sourcePath: entry.sourcePath,
      })),
    );
    return {
      provider: startNativeProvider(native, root, options),
      retain: native,
    };
  }
}
