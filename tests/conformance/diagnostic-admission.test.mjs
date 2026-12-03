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

test("diagnostic promise admission is bounded, recovers capacity, and counts drops", async () => {
  const workspace = await mkdtemp(join(tmpdir(), "projfs-diagnostic-admission-"));
  const originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");
  const originalLoader = require.extensions[".node"];
  const candidate = join(workspace, "native", `projfs_native.win32-${process.arch}-msvc.node`);
  let callback;
  let nativeDropped = 0n;
  let released = false;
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
        NativeDiagnosticHandler: class {
          constructor(handler) { callback = handler; }
          droppedEventCount() { return nativeDropped; }
          releaseEventLoop() { released = true; }
        },
      };
    };
    const { prepareDiagnostics } = await import(pathToFileURL(join(workspace, "dist", "diagnostics.js")).href);
    assert.equal(prepareDiagnostics(undefined), undefined);
    const deferred = [];
    let calls = 0;
    let synchronous = false;
    const diagnostics = prepareDiagnostics({ handler() {
      calls += 1;
      if (synchronous) return;
      return new Promise((resolve, reject) => deferred.push({ resolve, reject }));
    } });
    const event = { sequence: 1n, stage: "NativeCallbackEntered", operation: "GetFileData" };
    for (let index = 0; index < 1027; index += 1) callback(event);
    assert.equal(calls, 1024);
    assert.equal(diagnostics.droppedEventCount(), 3n);
    deferred[0].resolve();
    deferred[1].reject(new Error("ignored diagnostic failure"));
    await Promise.resolve();
    callback(event);
    callback(event);
    callback(event);
    assert.equal(calls, 1026);
    assert.equal(diagnostics.droppedEventCount(), 4n);
    for (const item of deferred) item.resolve();
    await Promise.resolve();
    synchronous = true;
    for (let index = 0; index < 2048; index += 1) callback(event);
    assert.equal(calls, 3074);
    nativeDropped = 7n;
    assert.equal(diagnostics.droppedEventCount(), 11n);
    diagnostics.releaseEventLoop();
    assert.equal(released, true);
    assert.equal(diagnostics.droppedEventCount(), 11n);
  } finally {
    Object.defineProperty(process, "platform", originalPlatform);
    require.extensions[".node"] = originalLoader;
    delete require.cache[candidate];
    await rm(workspace, { recursive: true, force: true });
  }
});
