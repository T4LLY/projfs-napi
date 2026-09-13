import type { BackingStartOptions, BackingStore, StartedBackingStore } from "./backing-store.js";
import { startBackingStore } from "./backing-store.js";
import type { Entry } from "./entry.js";
import { toNativePlaceholder } from "./entry.js";
import { loadNativeBinding } from "./native.js";

export interface FileBackingEntry {
  readonly path: string;
  readonly entry: Entry;
  /** Local content source for ordinary projected files. */
  readonly sourcePath?: string;
}

export class FileBackingStore implements BackingStore {
  readonly #entries: readonly FileBackingEntry[];

  constructor(entries: readonly FileBackingEntry[]) {
    this.#entries = entries.map((entry) => ({
      path: entry.path,
      entry: {
        ...entry.entry,
        metadata: { ...entry.entry.metadata },
        version: {
          providerId: Uint8Array.from(entry.entry.version.providerId),
          contentId: Uint8Array.from(entry.entry.version.contentId),
        },
        extendedAttributes: entry.entry.extendedAttributes?.map((attribute) => ({
          ...attribute,
          value: Uint8Array.from(attribute.value),
        })),
        securityDescriptor: entry.entry.securityDescriptor === undefined
          ? undefined
          : Uint8Array.from(entry.entry.securityDescriptor),
        alternateDataStreams: entry.entry.alternateDataStreams?.map((stream) => ({ ...stream })),
      },
      sourcePath: entry.sourcePath,
    }));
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
