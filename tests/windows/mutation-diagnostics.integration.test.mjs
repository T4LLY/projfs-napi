import assert from "node:assert/strict";
import { chmod, readFile, rm, utimes, writeFile } from "node:fs/promises";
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
      entries.push({
        path: names[index],
        entry: fileEntry(content, 0x50 + index),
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
    await chmod(readOnlyPath, 0o444);
    try {
      // ProjectedFSLib documents `failureReason` as a code describing why an
      // update was blocked, but it does not promise that every simultaneous
      // PRJ_UPDATE_FAILURE_CAUSE_* condition is ORed into one result. On real
      // Windows, changing the DOS read-only attribute also makes this
      // placeholder metadata dirty, and PrjUpdateFileIfNeeded can report
      // DIRTY_METADATA before READ_ONLY. Permit dirty metadata in this probe
      // so the test observes the read-only blocker itself instead of relying
      // on undocumented aggregation/ordering of failure causes.
      const readOnlyBlocked = await provider.updateCachedItem(
        "readonly.txt",
        fileEntry(content, 0x65),
        { allowDirtyMetadata: true },
      );
      assert.equal(readOnlyBlocked.applied, false);
      assert.equal(readOnlyBlocked.blockers.readOnly, true);
      assert.deepEqual(
        await provider.updateCachedItem(
          "readonly.txt",
          fileEntry(content, 0x66),
          { allowDirtyMetadata: true, allowReadOnly: true },
        ),
        { applied: true },
      );
    } finally {
      await chmod(readOnlyPath, 0o666).catch(() => {});
    }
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
