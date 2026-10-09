import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmod, readFile, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";

import { createProvider, fileEntry, fixture, getOnDiskFileState } from "./integration-helpers.mjs";

const entry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!entry) throw new Error("run Windows integration tests through npm run test:windows");
const { VersionedFileBackingStore } = await import(pathToFileURL(entry).href);
const renameClient = fileURLToPath(new URL("./notification-client.mjs", import.meta.url));
const execFileAsync = promisify(execFile);

test("renamed unhydrated placeholder retains content when its original path is reused", async () => {
  const current = await fixture();
  let provider;
  try {
    const original = Buffer.from("AAAA");
    const replacement = Buffer.from("BBBB");
    const oldSource = join(current.backing, "old.bin");
    const newSource = join(current.backing, "new.bin");
    await writeFile(oldSource, original);
    await writeFile(newSource, replacement);
    await chmod(oldSource, 0o444);
    await chmod(newSource, 0o444);

    const originalEntry = fileEntry(original, 0x11);
    const replacementEntry = fileEntry(replacement, 0x22);
    const backing = new VersionedFileBackingStore({
      generation: "g1",
      entries: [{ path: "original.txt", entry: originalEntry, sourcePath: oldSource }],
    });
    provider = await createProvider({ root: current.root, backing });

    const originalPath = join(current.root, "original.txt");
    const renamedPath = join(current.root, "renamed.txt");
    await stat(originalPath);
    const state = await getOnDiskFileState(originalPath);
    assert.equal(state.placeholder, true);
    assert.equal(state.hydratedPlaceholder, false);

    await execFileAsync(process.execPath, [renameClient, "rename", originalPath, renamedPath]);
    // Simulate a new canonical generation after the OS rename: new content at
    // the old name, and the same immutable old content at the renamed name.
    backing.applyDelta({
      baseGeneration: "g1",
      generation: "g2",
      changes: [
        { path: "original.txt", value: { entry: replacementEntry, sourcePath: newSource } },
        { path: "renamed.txt", value: {
          entry: {
            ...originalEntry,
            version: {
              providerId: new Uint8Array(128).fill(0x33),
              contentId: originalEntry.version.contentId,
            },
          },
          sourcePath: oldSource,
        } },
      ],
    });

    assert.deepEqual(await readFile(renamedPath), original);
    // The rename leaves a ProjFS tombstone at the old name. Publication to
    // the backing alone cannot make the replacement visible through it.
    assert.deepEqual(
      await provider.updateCachedItem("original.txt", replacementEntry, { allowTombstone: true }),
      { applied: true },
    );
    assert.deepEqual(await readFile(originalPath), replacement);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
