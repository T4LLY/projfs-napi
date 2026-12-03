import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { fixture } from "./integration-helpers.mjs";

const api = await import(pathToFileURL(process.env.PROJFS_WINDOWS_TEST_ENTRY).href);

test("failed versioned start does not enable deltas or reset an existing generation", async () => {
  const current = await fixture();
  const missingRoot = join(current.parent, "missing-root");
  const backing = new api.VersionedFileBackingStore({ generation: "g1", entries: [] });
  let provider;
  try {
    await assert.rejects(api.createProvider({ root: missingRoot, backing }));
    assert.throws(() => backing.applyDelta({
      baseGeneration: "g1", generation: "g2", changes: [],
    }), { code: "unavailable" });
    assert.equal(backing.generation, "g1");

    provider = await api.createProvider({ root: current.root, backing });
    backing.applyDelta({ baseGeneration: "g1", generation: "g2", changes: [] });
    await assert.rejects(api.createProvider({ root: missingRoot, backing }));
    assert.equal(backing.generation, "g2");
    backing.applyDelta({ baseGeneration: "g2", generation: "g3", changes: [] });
    assert.equal(backing.generation, "g3");
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
