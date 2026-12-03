import assert from "node:assert/strict";
import { chmod, mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { createProvider, FileBackingStore, fileEntry, fixture } from "./integration-helpers.mjs";

const { VersionedFileBackingStore } = await import(
  pathToFileURL(process.env.PROJFS_WINDOWS_TEST_ENTRY).href
);

for (const versioned of [false, true]) {
  test(`${versioned ? "versioned" : "static"} source paths are fixed at native registration`, async () => {
    const current = await fixture();
    const originalCwd = process.cwd();
    let provider;
    try {
      const original = Buffer.from("AAAA");
      const unrelated = Buffer.from("BBBB");
      const deltaContent = Buffer.from("CCCC");
      const other = join(current.parent, "other");
      await mkdir(other);
      for (const [directory, name, content] of [
        [current.backing, "source.bin", original],
        [other, "source.bin", unrelated],
        [current.backing, "delta.bin", deltaContent],
        [other, "delta.bin", unrelated],
      ]) {
        const path = join(directory, name);
        await writeFile(path, content);
        await chmod(path, 0o444);
      }
      process.chdir(current.backing);
      const entries = [{ path: "original.txt", entry: fileEntry(original), sourcePath: "source.bin" }];
      const backing = versioned
        ? new VersionedFileBackingStore({ generation: "g1", entries })
        : new FileBackingStore(entries);
      provider = await createProvider({ root: current.root, backing });
      if (versioned) {
        backing.applyDelta({
          baseGeneration: "g1",
          generation: "g2",
          changes: [{
            path: "delta.txt",
            value: { entry: fileEntry(deltaContent, 2), sourcePath: "delta.bin" },
          }],
        });
      }
      process.chdir(other);
      assert.deepEqual(await readFile(join(current.root, "original.txt")), original);
      if (versioned) {
        assert.deepEqual(await readFile(join(current.root, "delta.txt")), deltaContent);
      }
    } finally {
      process.chdir(originalCwd);
      await provider?.close();
      await current.cleanup();
    }
  });
}
