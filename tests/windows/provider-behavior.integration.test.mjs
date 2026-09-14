import assert from "node:assert/strict";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";

import {
  CallbackBackingStore,
  FileBackingStore,
  countDiagnostic,
  createProvider,
  deferred,
  fileEntry,
  fixture,
  relativeEquals,
  runRead,
  spawnNotificationClient,
  stopChild,
  timeout,
  waitFor,
} from "./integration-helpers.mjs";

test("virtualization instance id round-trips the exact designation bytes", async () => {
  const instanceId = Uint8Array.from([
    0x10, 0x21, 0x32, 0x43,
    0x54, 0x65, 0x76, 0x87,
    0x98, 0xa9, 0xba, 0xcb,
    0xdc, 0xed, 0xfe, 0x0f,
  ]);
  const current = await fixture(instanceId);
  let provider;
  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
    });
    assert.deepEqual(provider.getInstanceInfo().instanceId, instanceId);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("negative path cache suppresses repeated placeholder misses until cleared", async () => {
  const current = await fixture();
  let provider;
  const diagnostics = [];
  const content = Buffer.from("appears after negative-cache invalidation\n");
  const entry = fileEntry(content, 0x31);
  let available = false;

  try {
    provider = await createProvider({
      root: current.root,
      negativePathCache: true,
      backing: new CallbackBackingStore({
        getPlaceholder(path) {
          return available && relativeEquals(path, "late.txt") ? entry : null;
        },
        enumerateDirectory() {
          return [];
        },
        readFile(request) {
          const start = Number(request.byteOffset);
          return Uint8Array.from(content.subarray(start, start + request.length));
        },
      }),
      diagnostics: {
        handler(event) {
          diagnostics.push(event);
        },
      },
    });

    const path = join(current.root, "late.txt");
    assert.notEqual((await runRead(path)).code, 0);
    await waitFor(
      () => countDiagnostic(diagnostics, "getPlaceholderInfo", "late.txt") === 1,
      "initial missing open did not reach GET_PLACEHOLDER_INFO",
    );

    assert.notEqual((await runRead(path)).code, 0);
    available = true;
    assert.notEqual((await runRead(path)).code, 0);
    await new Promise((resolve) => setTimeout(resolve, 100));
    assert.equal(countDiagnostic(diagnostics, "getPlaceholderInfo", "late.txt"), 1);

    assert.ok(provider.clearNegativePathCache() >= 1);
    const afterClear = await runRead(path);
    assert.equal(afterClear.signal, null, afterClear.stderr);
    assert.equal(afterClear.code, 0, afterClear.stderr);
    await waitFor(
      () => countDiagnostic(diagnostics, "getPlaceholderInfo", "late.txt") === 2,
      "clearing the negative path cache did not restore placeholder lookup",
    );
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("query-file-name callback completes an asynchronous backing lookup", async () => {
  const current = await fixture();
  let provider;
  let create;
  const diagnostics = [];
  const query = deferred();
  const queryEntered = deferred();
  const content = Buffer.from("virtual collision\n");
  const entry = fileEntry(content, 0x41);
  let firstLookup = true;

  try {
    provider = await createProvider({
      root: current.root,
      backing: new CallbackBackingStore({
        getPlaceholder(path) {
          if (!relativeEquals(path, "reserved.txt")) return null;
          if (firstLookup) {
            firstLookup = false;
            queryEntered.resolve();
            return query.promise;
          }
          return entry;
        },
        enumerateDirectory() {
          return [];
        },
        readFile(request) {
          const start = Number(request.byteOffset);
          return Uint8Array.from(content.subarray(start, start + request.length));
        },
      }),
      diagnostics: {
        handler(event) {
          diagnostics.push(event);
        },
      },
    });

    const target = join(current.root, "reserved.txt");
    create = spawnNotificationClient("create", target);
    await timeout(queryEntered.promise, "backing lookup for create collision did not start");
    await waitFor(
      () => countDiagnostic(diagnostics, "queryFileName", "reserved.txt") >= 1,
      "ProjFS did not invoke QUERY_FILE_NAME for the create collision",
    );
    assert.equal(create.child.exitCode, null);

    query.resolve(entry);
    const [code, signal] = await once(create.child, "exit");
    assert.equal(signal, null, create.stderr());
    assert.notEqual(code, 0, "exclusive create unexpectedly replaced a virtual backing item");
  } finally {
    query.resolve(entry);
    if (create !== undefined) await stopChild(create.child);
    await provider?.close();
    await current.cleanup();
  }
});
