import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

const inventoryUrl = new URL(
  "../../conformance/projectedfslib-windows-sys-0.61.2.json",
  import.meta.url,
);
const cargoUrl = new URL("../../native/Cargo.toml", import.meta.url);

const packageUrl = new URL("../../package.json", import.meta.url);
const openSpecTasksUrl = new URL(
  "../../openspec/changes/bootstrap-generic-projfs-package/tasks.md",
  import.meta.url,
);
const windowsIntegrationUrl = new URL(
  "../windows/projfs.integration.test.mjs",
  import.meta.url,
);
const windowsRunnerUrl = new URL("../windows/run.mjs", import.meta.url);
const fileBackedExampleUrl = new URL(
  "../../examples/file-backed/index.ts",
  import.meta.url,
);
const callbackExampleUrl = new URL(
  "../../examples/callback-provider/index.ts",
  import.meta.url,
);

const nativeLibUrl = new URL("../../native/src/lib.rs", import.meta.url);
const nativeLoaderUrl = new URL("../../src/native.ts", import.meta.url);
const nativeStateUrl = new URL("../../native/src/napi/state.rs", import.meta.url);
const nativeExecutorUrl = new URL("../../native/src/napi/executor.rs", import.meta.url);
const nativeProviderUrl = new URL("../../native/src/napi/provider.rs", import.meta.url);
const nativeNotificationUrl = new URL("../../native/src/napi/notification.rs", import.meta.url);
const nativeDiagnosticsUrl = new URL("../../native/src/napi/diagnostics.rs", import.meta.url);
const providerNotificationRuntimeUrl = new URL(
  "../../native/src/provider/notification_runtime.rs",
  import.meta.url,
);
const windowsProjfsUrl = new URL("../../native/src/windows/projfs.rs", import.meta.url);
const windowsPlaceholderUrl = new URL("../../native/src/windows/placeholder.rs", import.meta.url);
const providerLifecycleUrl = new URL("../../native/src/provider/lifecycle.rs", import.meta.url);
const publicProviderUrl = new URL("../../src/provider.ts", import.meta.url);
const publicEntryUrl = new URL("../../src/entry.ts", import.meta.url);
const publicNotificationsUrl = new URL("../../src/notifications.ts", import.meta.url);
const publicDiagnosticsUrl = new URL("../../src/diagnostics.ts", import.meta.url);
const publicStateUrl = new URL("../../src/state.ts", import.meta.url);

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

const phase17Mapped = [
  ["functions", "PrjClearNegativePathCache"],
  ["functions", "PrjStartVirtualizing"],
  ["callbacks", "PRJ_QUERY_FILE_NAME_CB"],
  ["capabilityFamilies", "start-virtualizing-flags"],
  ["capabilityFamilies", "start-virtualizing-thread-counts"],
];

test("phase 17 provider-start and query capabilities are mapped", async () => {
  const inventory = await loadInventory();
  for (const [collection, name] of phase17Mapped) {
    const key = collection === "capabilityFamilies" ? "id" : "name";
    const entry = inventory[collection].find((candidate) => candidate[key] === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }
});

const phase19Mapped = [
  ["functions", "PrjGetVirtualizationInstanceInfo"],
];

test("phase 19 virtualization instance information is mapped", async () => {
  const inventory = await loadInventory();
  for (const [collection, name] of phase19Mapped) {
    const entry = inventory[collection].find((candidate) => candidate.name === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }
});

const phase20Mapped = [
  ["functions", "PrjMarkDirectoryAsPlaceholder"],
];

test("phase 20 directory-placeholder marking is mapped", async () => {
  const inventory = await loadInventory();
  for (const [collection, name] of phase20Mapped) {
    const entry = inventory[collection].find((candidate) => candidate.name === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }
});

const phase21Mapped = [
  ["functions", "PrjGetOnDiskFileState"],
];

test("phase 21 on-disk state inspection is mapped through an async public boundary", async () => {
  const [inventory, nativeState, nativeExecutor, publicState] = await Promise.all([
    loadInventory(),
    readFile(nativeStateUrl, "utf8"),
    readFile(nativeExecutorUrl, "utf8"),
    readFile(publicStateUrl, "utf8"),
  ]);
  for (const [collection, name] of phase21Mapped) {
    const entry = inventory[collection].find((candidate) => candidate.name === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }
  assert.match(nativeState, /submit_native_operation\(move \|\|/);
  assert.match(nativeExecutor, /thread::available_parallelism\(\)/);
  assert.match(nativeExecutor, /mpsc::channel::<NativeJob>\(\)/);
  assert.match(nativeState, /create_deferred::<NativeOnDiskState, _>/);
  assert.doesNotMatch(nativeState, /AsyncTask/);
  assert.match(nativeState, /inspect_on_disk\(&path\)/);
  assert.match(publicState, /export async function getOnDiskFileState/);
});

const phase22Mapped = [
  ["functions", "PrjDeleteFile"],
  ["functions", "PrjUpdateFileIfNeeded"],
  ["capabilityFamilies", "file-state-and-update-flags"],
];

test("phase 22 cached-item mutation is mapped through leased async provider operations", async () => {
  const [inventory, nativeProvider, nativeExecutor, lifecycle, publicProvider, publicState] = await Promise.all([
    loadInventory(),
    readFile(nativeProviderUrl, "utf8"),
    readFile(nativeExecutorUrl, "utf8"),
    readFile(providerLifecycleUrl, "utf8"),
    readFile(publicProviderUrl, "utf8"),
    readFile(publicStateUrl, "utf8"),
  ]);
  for (const [collection, name] of phase22Mapped) {
    const key = collection === "capabilityFamilies" ? "id" : "name";
    const entry = inventory[collection].find((candidate) => candidate[key] === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }
  assert.match(nativeProvider, /pub fn update_cached_item/);
  assert.match(nativeProvider, /pub fn delete_cached_item/);
  assert.match(nativeProvider, /context_lease\(\)/);
  assert.match(nativeProvider, /submit_native_operation\(move \|\|/);
  assert.match(nativeExecutor, /NativeOperationExecutor/);
  assert.match(nativeProvider, /pub fn drain_operations/);
  assert.match(lifecycle, /begin_operation_drain/);
  assert.match(lifecycle, /operations\.wait_for_idle\(\)/);
  assert.match(
    lifecycle,
    /operations\.wait_for_idle\(\);[\s\S]*context\.begin_stop\(\)/,
    "shutdown must wait for leased provider operations before invalidating the context",
  );
  assert.match(publicProvider, /async updateCachedItem\(/);
  assert.match(publicProvider, /async deleteCachedItem\(/);
  assert.match(publicProvider, /await native\?\.drainOperations\(\)/);
  assert.match(
    publicProvider,
    /finally \{[\s\S]*native\?\.close\(\);[\s\S]*#retained = undefined/,
    "close must release the native provider even if operation draining rejects",
  );
  assert.match(publicState, /allowDirtyMetadata\?: boolean/);
  assert.match(publicState, /readonly applied: false; readonly blockers:/);
});

const phase23Mapped = [
  ["callbacks", "PRJ_NOTIFICATION_CB"],
  ["capabilityFamilies", "notification-values-and-masks"],
  ["capabilityFamilies", "complete-command-extended-parameters"],
];

test("phase 23 notifications use asynchronous command completion", async () => {
  const [
    inventory,
    nativeNotification,
    notificationRuntime,
    windowsProjfs,
    publicNotifications,
    publicProvider,
  ] = await Promise.all([
    loadInventory(),
    readFile(nativeNotificationUrl, "utf8"),
    readFile(providerNotificationRuntimeUrl, "utf8"),
    readFile(windowsProjfsUrl, "utf8"),
    readFile(publicNotificationsUrl, "utf8"),
    readFile(publicProviderUrl, "utf8"),
  ]);

  for (const [collection, name] of phase23Mapped) {
    const key = collection === "capabilityFamilies" ? "id" : "name";
    const entry = inventory[collection].find((candidate) => candidate[key] === name);
    assert.ok(entry, `${name} must remain in the conformance inventory`);
    assert.equal(typeof entry.mapping, "string", `${name} must have an implementation mapping`);
    assert.equal("gap" in entry, false, `${name} must not remain a support gap`);
  }


  assert.match(nativeNotification, /ThreadsafeFunctionCallMode::NonBlocking/);
  assert.match(nativeNotification, /NotificationDispatch::Pending/);
  assert.match(notificationRuntime, /register_async\(data\)/);
  assert.match(notificationRuntime, /NativeNotificationResponse::pending\(\)/);
  assert.match(notificationRuntime, /complete_notification_command/);
  assert.match(windowsProjfs, /PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION/);
  assert.match(windowsProjfs, /NotificationMask: mask\.raw\(\)/);
  assert.match(publicNotifications, /Promise\.resolve\(\)/);
  assert.match(publicNotifications, /export type NotificationMaskUpdate/);
  assert.match(publicProvider, /readonly notifications\?: NotificationOptions/);
  assert.match(publicProvider, /notificationHandler: notifications\?\.handler/);
});

test("phase 24 maps PRJ_PLACEHOLDER_INFO variable data without exposing native layouts", async () => {
  const [inventory, windowsPlaceholder, windowsProjfs, publicEntry] = await Promise.all([
    loadInventory(),
    readFile(windowsPlaceholderUrl, "utf8"),
    readFile(windowsProjfsUrl, "utf8"),
    readFile(publicEntryUrl, "utf8"),
  ]);

  const variableData = inventory.capabilityFamilies.find(
    ({ id }) => id === "placeholder-variable-data",
  );
  assert.ok(variableData, "PRJ_PLACEHOLDER_INFO variable data must remain inventoried");
  assert.equal(typeof variableData.mapping, "string");
  assert.equal("gap" in variableData, false);

  assert.match(publicEntry, /readonly extendedAttributes\?: readonly ExtendedAttribute\[\]/);
  assert.match(publicEntry, /readonly securityDescriptor\?: Uint8Array/);
  assert.match(publicEntry, /readonly alternateDataStreams\?: readonly AlternateDataStream\[\]/);
  assert.doesNotMatch(publicEntry, /FILE_FULL_EA_INFORMATION_HEADER_SIZE/);
  assert.doesNotMatch(publicEntry, /FILE_STREAM_INFORMATION_HEADER_SIZE/);

  assert.match(windowsPlaceholder, /offset_of!\(PRJ_PLACEHOLDER_INFO, VariableData\)/);
  assert.match(windowsPlaceholder, /FILE_NEED_EA/);
  assert.match(windowsPlaceholder, /align_up\(raw_size, 4\)/);
  assert.match(windowsPlaceholder, /align_up\(raw_size, 8\)/);
  assert.match(windowsPlaceholder, /raw\.EaInformation\.OffsetToFirstEa/);
  assert.match(windowsPlaceholder, /raw\.SecurityInformation\.OffsetToSecurityDescriptor/);
  assert.match(windowsPlaceholder, /raw\.StreamsInformation\.OffsetToFirstStreamInfo/);
  assert.match(windowsPlaceholder, /output\.extend\(":\$DATA"\.encode_utf16\(\)\)/);
  assert.match(windowsProjfs, /PlaceholderInfoBuffer::new\(file_basic_info, version, auxiliary\)/);
});

test("full-surface verification fails while any inventoried SDK capability remains a gap", async () => {
  const inventory = await loadInventory();
  for (const [label, entries] of [
    ["function", inventory.functions],
    ["callback", inventory.callbacks],
    ["capability family", inventory.capabilityFamilies],
  ]) {
    for (const entry of entries) {
      assert.equal(
        "gap" in entry,
        false,
        `${label} ${entry.name ?? entry.id} must be mapped before full-surface conformance passes`,
      );
      assert.equal(typeof entry.mapping, "string");
      assert.notEqual(entry.mapping.length, 0);
    }
  }
});

test("private TypeScript and Rust native API versions stay synchronized", async () => {
  const [nativeLib, nativeLoader] = await Promise.all([
    readFile(nativeLibUrl, "utf8"),
    readFile(nativeLoaderUrl, "utf8"),
  ]);

  const rustMatch = nativeLib.match(/NATIVE_API_VERSION:\s*u32\s*=\s*(\d+)\s*;/);
  const tsMatch = nativeLoader.match(/NATIVE_API_VERSION\s*=\s*(\d+)\s*;/);
  assert.ok(rustMatch, "Rust native API version constant must be present");
  assert.ok(tsMatch, "TypeScript native API version constant must be present");
  assert.equal(
    rustMatch[1],
    tsMatch[1],
    "changing the private native bridge requires bumping both Rust and TypeScript versions",
  );
});

test("phase 26 keeps real-Windows integration verification wired to the public API", async () => {
  const [packageJson, tasks, integration, runner] = await Promise.all([
    readFile(packageUrl, "utf8").then(JSON.parse),
    readFile(openSpecTasksUrl, "utf8"),
    readFile(windowsIntegrationUrl, "utf8"),
    readFile(windowsRunnerUrl, "utf8"),
  ]);

  assert.equal(packageJson.scripts["test:windows"], "node tests/windows/run.mjs");
  assert.match(tasks, /- \[x\] 7\.2 Add Windows integration tests against real ProjFS/);
  assert.match(integration, /new FileBackingStore/);
  assert.match(integration, /new CallbackBackingStore/);
  assert.match(integration, /markDirectoryAsPlaceholder/);
  assert.match(integration, /getOnDiskFileState/);
  assert.match(integration, /updateCachedItem/);
  assert.match(integration, /deleteCachedItem/);
  assert.match(integration, /notifications:/);
  assert.match(integration, /spawnReader/);
  assert.match(integration, /provider\.close\(\)/);
  assert.doesNotMatch(integration, /src\/native|loadNativeBinding|NativeProviderHandle/);
  assert.match(runner, /native:build:debug/);
  assert.match(runner, /node_modules.*\.bin.*napi\.cmd/s);
  assert.match(runner, /run npm install first/);
  assert.match(runner, /PROJFS_WINDOWS_TEST_ENTRY/);
});

test("phase 27 examples use only the public provider contract", async () => {
  const [tasks, fileBackedExample, callbackExample] = await Promise.all([
    readFile(openSpecTasksUrl, "utf8"),
    readFile(fileBackedExampleUrl, "utf8"),
    readFile(callbackExampleUrl, "utf8"),
  ]);

  assert.match(tasks, /- \[x\] 7\.3 Add a file-backed example/);
  assert.match(tasks, /- \[x\] 7\.4 Add a callback-backed example/);

  assert.match(fileBackedExample, /new FileBackingStore/);
  assert.match(fileBackedExample, /sourcePath/);
  assert.match(fileBackedExample, /createProvider/);
  assert.match(fileBackedExample, /markDirectoryAsPlaceholder/);
  assert.doesNotMatch(fileBackedExample, /CallbackBackingStore/);

  assert.match(callbackExample, /new CallbackBackingStore/);
  assert.match(callbackExample, /getPlaceholder\(path\)/);
  assert.match(callbackExample, /enumerateDirectory\(path\)/);
  assert.match(callbackExample, /readFile\(request\)/);
  assert.match(callbackExample, /createProvider/);

  for (const example of [fileBackedExample, callbackExample]) {
    assert.match(example, /from "\.\.\/\.\.\/src\/index\.js"/);
    assert.doesNotMatch(example, /src\/native|loadNativeBinding|NativeProviderHandle|demand-runtime/);
  }
});


test("provider diagnostics remain observational across native and public boundaries", async () => {
  const [tasks, nativeDiagnostics, notificationRuntime, windowsProjfs, publicDiagnostics, publicProvider, integration] = await Promise.all([
    readFile(openSpecTasksUrl, "utf8"),
    readFile(nativeDiagnosticsUrl, "utf8"),
    readFile(providerNotificationRuntimeUrl, "utf8"),
    readFile(windowsProjfsUrl, "utf8"),
    readFile(publicDiagnosticsUrl, "utf8"),
    readFile(publicProviderUrl, "utf8"),
    readFile(windowsIntegrationUrl, "utf8"),
  ]);

  assert.match(tasks, /- \[x\] 5\.6 Add optional best-effort provider diagnostics/);
  assert.match(nativeDiagnostics, /ThreadsafeFunctionCallMode::NonBlocking/);
  assert.match(nativeDiagnostics, /let _ = self\.callback\.call/);
  assert.match(windowsProjfs, /DiagnosticStage::NativeCallbackEntered/);
  assert.match(windowsProjfs, /DiagnosticStage::NativeCallbackReturned/);
  assert.match(notificationRuntime, /DiagnosticStage::NotificationHandlerQueued/);
  assert.match(notificationRuntime, /DiagnosticStage::NotificationCompletionIssued/);
  assert.match(publicDiagnostics, /Diagnostics must never alter provider behavior/);
  assert.match(publicDiagnostics, /Promise\.resolve\(options\.handler/);
  assert.match(publicDiagnostics, /\.catch\(\(\) => \{\}\)/);
  assert.match(publicDiagnostics, /readonly callbackFlags\?: number/);
  assert.match(publicDiagnostics, /readonly searchExpression\?: string/);
  assert.match(publicDiagnostics, /readonly matchedItemCount\?: number/);
  assert.match(publicDiagnostics, /readonly projectedItemCount\?: number/);
  assert.match(publicDiagnostics, /readonly bufferFull\?: boolean/);
  assert.match(publicDiagnostics, /providerStartConfigured/);
  assert.match(publicDiagnostics, /providerStartCompleted/);
  assert.match(publicDiagnostics, /readonly notificationMappingCount\?: number/);
  assert.match(publicDiagnostics, /readonly notificationMask\?: number/);
  assert.match(publicDiagnostics, /readonly notificationCallbackRegistered\?: boolean/);
  assert.match(publicProvider, /readonly diagnostics\?: DiagnosticOptions/);
  assert.match(integration, /diagnosticCollector\(\)/);
  assert.match(integration, /ProjFS diagnostics/);
  assert.doesNotMatch(publicDiagnostics, /PRJ_CALLBACK_DATA|PRJ_DIR_ENTRY_BUFFER_HANDLE|napi_threadsafe_function/);
});
