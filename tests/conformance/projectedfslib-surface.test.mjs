import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

const inventoryUrl = new URL(
  "../../conformance/projectedfslib-windows-sys-0.61.2.json",
  import.meta.url,
);
const cargoUrl = new URL("../../native/Cargo.toml", import.meta.url);

const expectedFunctions = [
  "PrjAllocateAlignedBuffer",
  "PrjClearNegativePathCache",
  "PrjCompleteCommand",
  "PrjDeleteFile",
  "PrjDoesNameContainWildCards",
  "PrjFileNameCompare",
  "PrjFileNameMatch",
  "PrjFillDirEntryBuffer",
  "PrjFillDirEntryBuffer2",
  "PrjFreeAlignedBuffer",
  "PrjGetOnDiskFileState",
  "PrjGetVirtualizationInstanceInfo",
  "PrjMarkDirectoryAsPlaceholder",
  "PrjStartVirtualizing",
  "PrjStopVirtualizing",
  "PrjUpdateFileIfNeeded",
  "PrjWriteFileData",
  "PrjWritePlaceholderInfo",
  "PrjWritePlaceholderInfo2",
];

const expectedCallbacks = [
  "PRJ_START_DIRECTORY_ENUMERATION_CB",
  "PRJ_END_DIRECTORY_ENUMERATION_CB",
  "PRJ_GET_DIRECTORY_ENUMERATION_CB",
  "PRJ_GET_PLACEHOLDER_INFO_CB",
  "PRJ_GET_FILE_DATA_CB",
  "PRJ_QUERY_FILE_NAME_CB",
  "PRJ_NOTIFICATION_CB",
  "PRJ_CANCEL_COMMAND_CB",
];

async function loadInventory() {
  return JSON.parse(await readFile(inventoryUrl, "utf8"));
}

function assertExplicitCoverage(entries, label) {
  for (const entry of entries) {
    const hasMapping = typeof entry.mapping === "string" && entry.mapping.length > 0;
    const hasGap = typeof entry.gap === "string" && entry.gap.length > 0;
    assert.notEqual(
      hasMapping,
      hasGap,
      `${label} ${entry.name ?? entry.id} must have exactly one of mapping or gap`,
    );
  }
}

test("inventory is pinned to the Cargo windows-sys baseline", async () => {
  const [inventory, cargo] = await Promise.all([
    loadInventory(),
    readFile(cargoUrl, "utf8"),
  ]);
  assert.equal(inventory.binding.crate, "windows-sys");
  assert.equal(inventory.binding.version, "0.61.2");
  assert.match(
    cargo,
    /windows-sys\s*=\s*\{\s*version\s*=\s*"=0\.61\.2"/,
    "changing the pinned binding requires updating the conformance inventory",
  );
});

test("inventory lists the complete callable ProjectedFileSystem surface", async () => {
  const inventory = await loadInventory();
  assert.equal(inventory.source.functionCount, expectedFunctions.length);
  assert.equal(inventory.source.callbackCount, expectedCallbacks.length);
  assert.deepEqual(
    inventory.functions.map(({ name }) => name),
    expectedFunctions,
  );
  assert.deepEqual(
    inventory.callbacks.map(({ name }) => name),
    expectedCallbacks,
  );
});

test("every inventoried capability is explicitly mapped or recorded as a gap", async () => {
  const inventory = await loadInventory();
  assertExplicitCoverage(inventory.functions, "function");
  assertExplicitCoverage(inventory.callbacks, "callback");
  assertExplicitCoverage(inventory.capabilityFamilies, "capability family");
});
