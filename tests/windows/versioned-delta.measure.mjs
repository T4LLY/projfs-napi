import assert from "node:assert/strict";
import { chmod, writeFile } from "node:fs/promises";
import { performance } from "node:perf_hooks";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { createProvider, fileEntry, fixture } from "./integration-helpers.mjs";

const { VersionedFileBackingStore } = await import(
  pathToFileURL(process.env.PROJFS_WINDOWS_TEST_ENTRY).href
);

function entryCount() {
  const count = Number(process.env.PROJFS_DELTA_MEASURE_ENTRIES ?? 4096);
  if (!Number.isSafeInteger(count) || count < 1 || count > 100000) {
    throw new Error("PROJFS_DELTA_MEASURE_ENTRIES must be an integer from 1 through 100000");
  }
  return count;
}

async function measure(backing, delta) {
  const rssBeforeBytes = process.memoryUsage.rss();
  const queuedAt = performance.now();
  const nextTurn = new Promise((resolve) => {
    setImmediate(() => resolve(performance.now() - queuedAt));
  });
  const start = performance.now();
  backing.applyDelta(delta);
  const applyMs = performance.now() - start;
  const rssAfterBytes = process.memoryUsage.rss();
  return { applyMs, nextTurnMs: await nextTurn, rssBeforeBytes, rssAfterBytes };
}

test("measure synchronous versioned delta publication and next event-loop turn", async () => {
  const count = entryCount();
  const sourceMode = process.env.PROJFS_DELTA_MEASURE_SOURCE_MODE ?? "shared";
  if (sourceMode !== "shared" && sourceMode !== "distinct") {
    throw new Error("PROJFS_DELTA_MEASURE_SOURCE_MODE must be shared or distinct");
  }
  const current = await fixture();
  const sourceCount = sourceMode === "shared" ? 1 : count;
  const sourcePaths = [];
  const bytes = Buffer.from("data");
  let provider;
  try {
    for (let index = 0; index < sourceCount; index++) {
      const sourcePath = join(current.backing, `data-${index}.bin`);
      sourcePaths.push(sourcePath);
      await writeFile(sourcePath, bytes);
      await chmod(sourcePath, 0o444);
    }
    const changes = Array.from({ length: count }, (_, index) => {
      const entry = fileEntry(bytes);
      // Distinct content IDs isolate index cost from pathological alias groups.
      new DataView(entry.version.contentId.buffer).setUint32(0, index, true);
      const sourcePath = sourcePaths[sourceMode === "shared" ? 0 : index];
      return { path: `entry-${index}.bin`, value: { entry, sourcePath } };
    });
    const backing = new VersionedFileBackingStore({ generation: "g1", entries: [] });
    provider = await createProvider({ root: current.root, backing });
    const insert = await measure(backing, {
      baseGeneration: "g1", generation: "g2", changes,
    });
    const replace = await measure(backing, {
      baseGeneration: "g2", generation: "g3", changes: changes.map(({ path, value }) => ({
        path, value: { ...value, entry: { ...value.entry, version: {
          ...value.entry.version, providerId: new Uint8Array(128).fill(2),
        } } },
      })),
    });
    const remove = await measure(backing, {
      baseGeneration: "g3", generation: "g4", changes: changes.map(({ path }) => ({ path })),
    });
    assert.equal(backing.generation, "g4");
    console.log(JSON.stringify({ entries: count, sourceMode, sourceCount, insert, replace, remove }));
  } finally {
    await provider?.close();
    for (const sourcePath of sourcePaths) {
      await chmod(sourcePath, 0o666).catch(() => {});
    }
    await current.cleanup();
  }
});
