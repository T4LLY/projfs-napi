import assert from "node:assert/strict";
import { readFile, rm, utimes, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";

import {
  FileBackingStore,
  createProvider,
  fileEntry,
  fixture,
  getOnDiskFileState,
  waitFor,
} from "./integration-helpers.mjs";

test("cached-item mutation reports dirty metadata, tombstone, and read-only blockers", async () => {
  const current = await fixture();
  let provider;
  const content = Buffer.from("mutation state\n");
  const names = ["metadata.txt", "tombstone.txt", "readonly.txt"];

  try {
    const entries = [];
    for (let index = 0; index < names.length; index += 1) {
      const sourcePath = join(current.backing, `${index}.bin`);
      await writeFile(sourcePath, content);
      const entry = fileEntry(content, 0x50 + index);
      if (names[index] === "readonly.txt") {
        // PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY is specifically defined in terms
        // of the DOS read-only bit. Put that bit in the placeholder metadata
        // supplied by the provider instead of calling Node's chmod() after
        // materialization. On Windows chmod only manipulates writability and
        // libuv implements that through the read-only attribute; changing the
        // attribute after ProjFS has created the placeholder also dirties its
        // cached metadata. That introduces DIRTY_METADATA into a test whose
        // purpose is to isolate the READ_ONLY failure cause.
        entry.metadata.fileAttributes |= 0x00000001;
      }
      entries.push({
        path: names[index],
        entry,
        sourcePath,
      });
    }
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore(entries),
    });

    const metadataPath = join(current.root, "metadata.txt");
    await readFile(metadataPath);
    const changedTime = new Date("2020-01-02T03:04:05.000Z");
    await utimes(metadataPath, changedTime, changedTime);
    assert.equal((await getOnDiskFileState(metadataPath)).dirtyPlaceholder, true);
    const metadataBlocked = await provider.updateCachedItem(
      "metadata.txt",
      fileEntry(content, 0x61),
    );
    assert.equal(metadataBlocked.applied, false);
    assert.equal(metadataBlocked.blockers.dirtyMetadata, true);
    assert.deepEqual(
      await provider.updateCachedItem(
        "metadata.txt",
        fileEntry(content, 0x62),
        { allowDirtyMetadata: true },
      ),
      { applied: true },
    );

    const tombstonePath = join(current.root, "tombstone.txt");
    await readFile(tombstonePath);
    await rm(tombstonePath);
    const tombstoneBlocked = await provider.updateCachedItem(
      "tombstone.txt",
      fileEntry(content, 0x63),
    );
    assert.equal(tombstoneBlocked.applied, false);
    assert.equal(tombstoneBlocked.blockers.tombstone, true);
    assert.deepEqual(
      await provider.updateCachedItem(
        "tombstone.txt",
        fileEntry(content, 0x64),
        { allowTombstone: true },
      ),
      { applied: true },
    );

    const readOnlyPath = join(current.root, "readonly.txt");
    await readFile(readOnlyPath);
    const readOnlyBlocked = await provider.updateCachedItem(
      "readonly.txt",
      fileEntry(content, 0x65),
    );
    assert.equal(readOnlyBlocked.applied, false);
    assert.equal(readOnlyBlocked.blockers.readOnly, true);
    assert.deepEqual(
      await provider.updateCachedItem(
        "readonly.txt",
        fileEntry(content, 0x66),
        { allowReadOnly: true },
      ),
      { applied: true },
    );
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("diagnostic handler throws and rejects without changing provider behavior", async () => {
  const current = await fixture();
  let provider;
  const content = Buffer.from("diagnostics stay observational\n");
  const sourcePath = join(current.backing, "diagnostics.bin");
  let deliveries = 0;

  try {
    await writeFile(sourcePath, content);
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([{
        path: "diagnostics.txt",
        entry: fileEntry(content, 0x71),
        sourcePath,
      }]),
      diagnostics: {
        handler() {
          deliveries += 1;
          if (deliveries % 2 === 1) {
            throw new Error("intentional synchronous diagnostic failure");
          }
          return Promise.reject(new Error("intentional asynchronous diagnostic failure"));
        },
      },
    });

    assert.deepEqual(await readFile(join(current.root, "diagnostics.txt")), content);
    await waitFor(() => deliveries >= 2, "diagnostic handler was not exercised");
    assert.ok(provider.getInstanceInfo().writeAlignment > 0);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
