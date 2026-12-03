import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const require = createRequire(import.meta.url);
const tsc = require.resolve("typescript/bin/tsc");
let workspace;
let installed;
let manifest;
let nativeApiVersion;

before(async () => {
  workspace = await mkdtemp(join(tmpdir(), "projfs-public-boundary-"));
  installed = join(workspace, "node_modules", "@t4lly", "projfs-napi");
  await mkdir(installed, { recursive: true });
  manifest = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
  const nativeSource = await readFile(join(root, "native", "src", "lib.rs"), "utf8");
  nativeApiVersion = Number(nativeSource.match(/NATIVE_API_VERSION: u32 = (\d+);/)?.[1]);
  assert.ok(Number.isInteger(nativeApiVersion));
  await writeFile(join(installed, "package.json"), JSON.stringify(manifest));
  execFileSync(process.execPath, [tsc, "-p", join(root, "tsconfig.build.json"), "--outDir", join(installed, "dist")], { cwd: root, stdio: "pipe" });
});

after(async () => {
  if (workspace) await rm(workspace, { recursive: true, force: true });
});

function moduleUrl(name) {
  return pathToFileURL(join(installed, "dist", `${name}.js`)).href;
}

function entry() {
  return {
    metadata: {
      kind: "directory", fileSize: 0n, creationTime: 0n, lastAccessTime: 0n,
      lastWriteTime: 0n, changeTime: 0n, fileAttributes: 0x10,
    },
    version: { providerId: new Uint8Array(128), contentId: new Uint8Array(128) },
  };
}

// Use isolated candidate files and an addon loader stub, never a real ProjFS
// driver. Restore Node's process and module-loader state after each test.
async function withMockAddon(callback) {
  const originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");
  const originalLoader = require.extensions[".node"];
  const native = join(installed, "native");
  const primary = join(native, `projfs_native.win32-${process.arch}-msvc.node`);
  const fallback = join(native, "projfs_native.node");
  await mkdir(native, { recursive: true });
  Object.defineProperty(process, "platform", { ...originalPlatform, value: "win32" });
  try {
    await callback({ primary, fallback, setLoader: (load) => { require.extensions[".node"] = load; } });
  } finally {
    Object.defineProperty(process, "platform", originalPlatform);
    require.extensions[".node"] = originalLoader;
    for (const path of [primary, fallback]) {
      try {
        delete require.cache[require.resolve(path)];
      } catch (error) {
        if (error?.code !== "MODULE_NOT_FOUND") throw error;
      }
      await rm(path, { force: true });
    }
  }
}

test("native load errors retain the incompatible candidate even when fallback is absent", async () => {
  await withMockAddon(async ({ primary, fallback, setLoader }) => {
    await writeFile(primary, "mock addon");
    setLoader((module) => { module.exports = { nativeApiVersion: () => -1 }; });
    const { loadNativeBinding } = await import(moduleUrl("native") + "?loader-failure");
    assert.throws(loadNativeBinding, (error) => {
      assert.ok(error instanceof AggregateError);
      assert.equal(error.errors.length, 2);
      assert.match(error.cause.message, /Unsupported ProjFS native API version/);
      assert.ok(error.errors[1].message.includes(fallback));
      return true;
    });
    // A bad preferred candidate must not prevent a compatible fallback.
    await writeFile(fallback, "mock fallback");
    setLoader((module) => { module.exports = {
      nativeApiVersion: () => nativeApiVersion,
      nativePackageVersion: () => manifest.version,
    }; });
    assert.equal(loadNativeBinding().nativePackageVersion(), manifest.version);
  });
});

test("invalid delta shapes fail before native dispatch and do not publish a generation", async () => {
  await withMockAddon(async ({ primary, setLoader }) => {
    await writeFile(primary, "mock addon");
    let calls = 0;
    class MockVersionedBacking {
      constructor(generation) { this.generation = generation; }
      startProvider() { return {}; }
      applyDelta(delta) { calls += 1; this.generation = delta.generation; }
    }
    setLoader((module) => { module.exports = {
      nativeApiVersion: () => nativeApiVersion,
      nativePackageVersion: () => manifest.version,
      NativeVersionedFileBacking: MockVersionedBacking,
    }; });
    const { VersionedFileBackingStore, FileBackingStore } = await import(moduleUrl("index"));
    const { startBackingStore } = await import(moduleUrl("backing-store"));
    const backing = new VersionedFileBackingStore({ generation: "g1", entries: [] });
    backing[startBackingStore]("C:\\root", {
      useNegativePathCache: false, poolThreadCount: 0, concurrentThreadCount: 0,
    });
    const delta = (changes) => ({ baseGeneration: "g1", generation: "g2", changes });
    const change = (value) => ({ path: "dir", value });
    const malformed = [
      null, undefined, [], delta(null), delta([null]), delta(Array(1)),
      delta([change(null)]), delta([change([])]), delta([change({})]),
      delta([change({ entry: null })]), delta([change({ entry: { ...entry(), version: null } })]),
      delta([change({ entry: { ...entry(), extendedAttributes: Array(1) } })]),
      delta([change({ entry: { ...entry(), alternateDataStreams: [null] } })]),
      delta([change({ entry: entry(), sourcePath: 42 })]),
      delta([{ path: "parent/./child" }]), delta([{ path: "bad\0name" }]),
    ];
    for (const value of malformed) {
      assert.throws(() => backing.applyDelta(value), { code: "invalidArgument" });
      assert.equal(backing.generation, "g1");
      assert.equal(calls, 0);
    }
    for (const path of ["parent/./child", "bad\0name"]) {
      const entries = [{ path, entry: entry() }];
      assert.throws(() => new FileBackingStore(entries), { code: "invalidArgument" });
      assert.throws(() => new VersionedFileBackingStore({ generation: "g1", entries }), { code: "invalidArgument" });
    }
    assert.throws(() => new FileBackingStore(Array(1)), { code: "invalidArgument" });
    assert.throws(() => new VersionedFileBackingStore({ generation: "g1", entries: Array(1) }), { code: "invalidArgument" });
    backing.applyDelta(delta([change({ entry: entry() })]));
    assert.equal(calls, 1);
    assert.equal(backing.generation, "g2");
  });
});

test("published declarations compile with only transitive Node types and skipLibCheck disabled", async () => {
  const lock = JSON.parse(await readFile(join(root, "package-lock.json"), "utf8"));
  assert.ok(manifest.dependencies["@types/node"]);
  assert.equal(manifest.devDependencies["@types/node"], undefined);
  for (const dependency of ["@types/node", "undici-types"]) {
    assert.notEqual(lock.packages[`node_modules/${dependency}`].dev, true);
    const destination = join(installed, "node_modules", dependency);
    await mkdir(dirname(destination), { recursive: true });
    await cp(dirname(require.resolve(`${dependency}/package.json`)), destination, { recursive: true });
  }
  await writeFile(join(workspace, "package.json"), JSON.stringify({ type: "module" }));
  await writeFile(join(workspace, "consumer.ts"), `
import { VersionedFileBackingStore, type Entry, type Provider } from "@t4lly/projfs-napi";
const store = new VersionedFileBackingStore({ generation: "g1", entries: [] });
const use = (entry: Entry, provider: Provider) => provider.updateCachedItem("item", entry);
void store; void use;
`);
  await writeFile(join(workspace, "tsconfig.json"), JSON.stringify({
    compilerOptions: {
      target: "ES2023", module: "NodeNext", strict: true, noEmit: true,
      skipLibCheck: false, types: [],
    },
    files: ["consumer.ts"],
  }));
  execFileSync(process.execPath, [tsc, "-p", join(workspace, "tsconfig.json")], { cwd: workspace, stdio: "pipe" });
});
