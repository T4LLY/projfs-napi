import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const require = createRequire(import.meta.url);
const turn = () => new Promise((resolve) => setImmediate(resolve));

function gate() {
  let release;
  const promise = new Promise((resolve) => { release = resolve; });
  return { promise, release };
}

const entry = {
  metadata: {
    kind: "directory", fileSize: 0n, creationTime: 0n, lastAccessTime: 0n,
    lastWriteTime: 0n, changeTime: 0n, fileAttributes: 0x10,
  },
  version: { providerId: new Uint8Array(128), contentId: new Uint8Array(128) },
};

// Exercise the public wrapper and the actual callback bridges, not a separate
// model of the guard. The Rust executor saturation test covers native admission.
test("native operation overload and pending callback reentry preserve lifecycle and release scope", async () => {
  const workspace = await mkdtemp(join(tmpdir(), "projfs-operation-admission-"));
  const originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");
  const originalLoader = require.extensions[".node"];
  const candidate = join(workspace, "native", `projfs_native.win32-${process.arch}-msvc.node`);
  const completions = [];
  const dispatched = [];
  let callbacks;
  let notification;
  let diagnostic;
  let overload = false;
  let unexpectedError = false;
  const admitted = (operation, result) => {
    dispatched.push(operation);
    if (overload || unexpectedError) {
      throw Object.assign(new Error("mock native failure"), {
        code: overload ? "QueueFull" : "GenericFailure",
      });
    }
    return Promise.resolve(result);
  };
  const providerHandle = () => ({
    drainOperations: () => admitted("drain", undefined),
    close: () => dispatched.push("close"),
    updateCachedItem: () => admitted("update", { applied: true }),
    deleteCachedItem: () => admitted("delete", { applied: true }),
  });
  try {
    const manifest = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
    const nativeSource = await readFile(join(root, "native", "src", "lib.rs"), "utf8");
    const nativeApiVersion = Number(nativeSource.match(/NATIVE_API_VERSION: u32 = (\d+);/)?.[1]);
    await writeFile(join(workspace, "package.json"), JSON.stringify({ type: "module" }));
    execFileSync(process.execPath, [require.resolve("typescript/bin/tsc"), "-p", join(root, "tsconfig.build.json"), "--outDir", join(workspace, "dist")], { cwd: root, stdio: "pipe" });
    await mkdir(join(workspace, "native"));
    await writeFile(candidate, "mock addon");
    Object.defineProperty(process, "platform", { ...originalPlatform, value: "win32" });
    require.extensions[".node"] = (module) => {
      module.exports = {
        nativeApiVersion: () => nativeApiVersion,
        nativePackageVersion: () => manifest.version,
        NativeCallbackBacking: class {
          constructor(...handlers) { callbacks = handlers; }
          startProvider() { return providerHandle(); }
          releaseEventLoop() {}
          resolvePlaceholder(id) { completions.push(["placeholder", id]); }
          resolveDirectory(id) { completions.push(["directory", id]); }
          resolveFileRead(id) { completions.push(["read", id]); }
          reject(id, error) { completions.push(["reject", id, error]); }
        },
        NativeVersionedFileBacking: class {
          constructor(generation) { this.generation = generation; }
          startProvider() { return providerHandle(); }
          applyDelta(delta) { this.generation = delta.generation; }
        },
        NativeNotificationHandler: class {
          constructor(handler) { notification = handler; }
          observationFailureCount() { return 0n; }
          releaseEventLoop() {}
          resolveNotification(id, response) { completions.push(["notification", id, response.hresult]); }
        },
        NativeDiagnosticHandler: class {
          constructor(handler) { diagnostic = handler; }
          droppedEventCount() { return 0n; }
          releaseEventLoop() {}
        },
        getOnDiskFileState: () => admitted("state", {
          placeholder: true, hydratedPlaceholder: false, dirtyPlaceholder: false,
          full: false, tombstone: false,
        }),
      };
    };
    const { CallbackBackingStore, VersionedFileBackingStore, createProvider, getOnDiskFileState } =
      await import(pathToFileURL(join(workspace, "dist", "index.js")).href);
    const versioned = new VersionedFileBackingStore({ generation: "g1", entries: [] });
    const other = await createProvider({ root: "C:\\other", backing: versioned });
    const closed = await createProvider({ root: "C:\\closed", backing: new VersionedFileBackingStore({ generation: "g1", entries: [] }) });
    await closed.close();
    let provider;
    let entered = gate();
    let finish = gate();
    let detached;
    let nextGeneration = 1;
    const probe = async (fail = false) => {
      await Promise.resolve();
      const rejection = { code: "unavailable", message: /pending ProjFS callback/ };
      await assert.rejects(getOnDiskFileState("C:\\root\\item"), rejection);
      for (const target of [provider, other]) {
        await assert.rejects(target.updateCachedItem("item", entry), rejection);
        await assert.rejects(target.deleteCachedItem("item"), rejection);
        await assert.rejects(target.close(), rejection);
      }
      await closed.close();
      assert.equal(provider.getDiagnosticDroppedEventCount(), 0n);
      assert.equal(provider.getNotificationObservationFailureCount(), 0n);
      const generation = `g${++nextGeneration}`;
      versioned.applyDelta({ baseGeneration: versioned.generation, generation, changes: [] });
      assert.equal(versioned.generation, generation);
      const detachedGate = gate();
      detached = {
        release: detachedGate.release,
        result: detachedGate.promise.then(() => other.deleteCachedItem("item")),
      };
      entered.release();
      await finish.promise;
      if (fail) throw new Error("intentional handler failure");
    };
    let diagnosticResult;
    provider = await createProvider({
      root: "C:\\root",
      backing: new CallbackBackingStore({
        async getPlaceholder(path) { await probe(path === "reject"); return null; },
        async enumerateDirectory() { await probe(); return []; },
        async readFile() { await probe(); return new Uint8Array(1); },
      }),
      notifications: { async handler() { await probe(); } },
      diagnostics: { handler() { diagnosticResult = getOnDiskFileState("C:\\root\\item"); return diagnosticResult.then(() => {}); } },
    });
    // Overload mapping applies only to native operations, not arbitrary errors.
    overload = true;
    for (const invoke of [
      () => getOnDiskFileState("C:\\root\\item"),
      () => provider.updateCachedItem("item", entry),
      () => provider.deleteCachedItem("item"),
    ]) {
      await assert.rejects(invoke(), (error) => {
        assert.equal(error.code, "unavailable");
        assert.equal(error.cause.code, "QueueFull");
        return true;
      });
    }
    overload = false;
    unexpectedError = true;
    await assert.rejects(getOnDiskFileState("C:\\root\\item"), { code: "native" });
    unexpectedError = false;

    const requests = [
      ["placeholder", () => callbacks[0]({ requestId: 1n, path: "item" })],
      ["directory", () => callbacks[1]({ requestId: 2n, path: "" })],
      ["read", () => callbacks[2]({ requestId: 3n, path: "item", byteOffset: 0n, length: 1 })],
      ["notification", () => notification({ requestId: 4n, kind: "PreDelete", path: "item", isDirectory: false, triggeringProcessId: 1 })],
      ["reject", () => callbacks[0]({ requestId: 5n, path: "reject" })],
    ];
    for (const [kind, invoke] of requests) {
      entered = gate();
      finish = gate();
      dispatched.length = 0;
      invoke();
      await turn();
      // Fail promptly if a callback assertion was caught by the bridge.
      assert.equal(completions.length, 0);
      await entered.promise;
      assert.deepEqual(dispatched, []);
      // Unrelated callers and diagnostic handlers remain usable even while a
      // backing/notification handler is pending.
      await other.updateCachedItem("item", entry);
      diagnostic({ sequence: 1n, stage: "NativeCallbackEntered", operation: "GetFileData" });
      await diagnosticResult;
      assert.deepEqual(dispatched, ["update", "state"]);
      finish.release();
      await turn();
      assert.equal(completions.length, 1);
      const result = completions.shift();
      assert.equal(result[0], kind);
      if (kind === "reject") assert.equal(result[2].message, "intentional handler failure");
      if (kind === "notification") assert.equal(result[2], 0);
      detached.release();
      assert.deepEqual(await detached.result, { applied: true });
      assert.deepEqual(dispatched, ["update", "state", "delete"]);
    }
    await provider.close();
    await other.close();
    assert.deepEqual(dispatched.slice(-4), ["drain", "close", "drain", "close"]);
  } finally {
    Object.defineProperty(process, "platform", originalPlatform);
    require.extensions[".node"] = originalLoader;
    await rm(workspace, { recursive: true, force: true });
  }
});
