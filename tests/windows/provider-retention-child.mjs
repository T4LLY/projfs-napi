import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) throw new Error("PROJFS_WINDOWS_TEST_ENTRY is required");
if (typeof global.gc !== "function") throw new Error("run child with --expose-gc");

const mode = process.argv[2];
const unlinkSource = "try { require('node:fs').unlinkSync(process.argv[1]); } catch (error) { process.stderr.write(error.message); process.exitCode = 1; }";
const api = await import(pathToFileURL(publicEntry).href);
const { loadNativeBinding } = await import(new URL("./native.js", pathToFileURL(publicEntry)).href);
const binding = loadNativeBinding();

class C3CapturedPayload {
  constructor(label) {
    this.label = label;
    this.payload = Buffer.alloc(1024 * 1024, 0x33);
  }
}

const nativeObservers = [];
let nativeCountHandle;
function observeConstructor(Original, name) {
  return function C3ObservedConstructor(...callbacks) {
    const native = new Original(...callbacks);
    nativeObservers.push({ name, weak: new WeakRef(native) });
    if (mode === "native-count" && name === "NativeNotificationHandler") {
      nativeCountHandle = native;
    }
    return native;
  };
}

for (const name of ["NativeNotificationHandler", "NativeDiagnosticHandler", "NativeCallbackBacking", "NativeFileBacking"]) {
  binding[name] = observeConstructor(binding[name], name);
}

function hostHandler(captured) {
  return function c3HostHandler() { void captured.payload; };
}

function hostCallbacks(captured) {
  return {
    getPlaceholder() { void captured.payload; return null; },
    enumerateDirectory() { void captured.payload; return []; },
    readFile() { void captured.payload; return new Uint8Array(); },
  };
}

async function createPublic(root, kind) {
  const captured = new C3CapturedPayload(kind);
  const weak = new WeakRef(captured);
  const provider = await api.createProvider({
    root,
    backing: kind === "callback"
      ? new api.CallbackBackingStore(hostCallbacks(captured))
      : new api.FileBackingStore([]),
    notifications: kind === "notifications" ? { handler: hostHandler(captured) } : undefined,
    diagnostics: kind === "diagnostics" ? { handler: hostHandler(captured) } : undefined,
  });
  const countBeforeClose = provider.getNotificationObservationFailureCount();
  await delay(50);
  await provider.close();
  const countAfterClose = provider.getNotificationObservationFailureCount();
  return {
    provider,
    capturedWeak: weak,
    providerWeak: new WeakRef(provider),
    countBeforeClose,
    countAfterClose,
  };
}

function rawControl(kind) {
  const captured = new C3CapturedPayload(kind);
  const weak = new WeakRef(captured);
  const native = kind === "raw-notifications"
    ? new binding.NativeNotificationHandler(hostHandler(captured))
    : kind === "raw-callback"
      ? new binding.NativeCallbackBacking(
        hostHandler(captured), hostHandler(captured), hostHandler(captured),
      )
      : new binding.NativeDiagnosticHandler(hostHandler(captured));
  native.releaseEventLoop();
  return { capturedWeak: weak, nativeWeak: new WeakRef(native) };
}

async function collectBounded() {
  for (let index = 0; index < 24; index += 1) {
    global.gc();
    await new Promise((resolve) => setImmediate(resolve));
  }
}

function status(phase, capturedWeak, providerWeak) {
  return {
    phase,
    capturedAlive: capturedWeak?.deref() !== undefined,
    providerAlive: providerWeak?.deref() !== undefined,
    natives: nativeObservers.map(({ name, weak }) => ({ name, alive: weak.deref() !== undefined })),
  };
}

if (mode === "late-count") {
  await runLateCount();
} else if (mode.startsWith("raw-")) {
  const control = rawControl(mode);
  await collectBounded();
  console.log(JSON.stringify({ mode, ...status("raw-dropped", control.capturedWeak), rawNativeAlive: control.nativeWeak.deref() !== undefined }));
  assert.equal(control.capturedWeak.deref(), undefined, `${mode}: raw callback capture remained alive`);
  assert.equal(control.nativeWeak.deref(), undefined, `${mode}: raw native wrapper remained alive`);
  assert.deepEqual(nativeObservers.map(({ name }) => name), [rawNativeName(mode)]);
} else if (mode === "native-count") {
  await runNativeCount();
} else {
  const fixture = await mkdtemp(join(process.env.TEMP ?? process.cwd(), "projfs-c3-retention-"));
  const root = join(fixture, "root");
  await mkdir(root);
  api.markDirectoryAsPlaceholder({ root, instanceId: randomBytes(16) });
  try {
    let setup = await createPublic(root, mode);
    let provider = setup.provider;
    const capturedWeak = setup.capturedWeak;
    const providerWeak = setup.providerWeak;
    const countBeforeClose = setup.countBeforeClose;
    const countAfterClose = setup.countAfterClose;
    setup = undefined;
    globalThis.__c3HeldProvider = provider;
    await collectBounded();
    const retained = status("closed-retained", capturedWeak, providerWeak);
    globalThis.__c3HeldProvider = undefined;
    provider = undefined;
    await collectBounded();
    const dropped = status("closed-dropped", capturedWeak, providerWeak);
    console.log(JSON.stringify({ mode, retained, dropped }));
    const expectedNames = expectedNativeNames(mode);
    assert.deepEqual(retained.natives.map(({ name }) => name).sort(), expectedNames.slice().sort());
    assert.deepEqual(dropped.natives.map(({ name }) => name).sort(), expectedNames.slice().sort());
    assert.equal(retained.capturedAlive, false, `${mode}: capture survived while closed provider was retained`);
    assert.ok(retained.natives.every(({ alive }) => !alive), `${mode}: native adapter survived while provider was retained`);
    assert.equal(dropped.capturedAlive, false, `${mode}: capture survived after provider was dropped`);
    assert.equal(dropped.providerAlive, false, `${mode}: dropped provider remained alive`);
    assert.ok(dropped.natives.every(({ alive }) => !alive), `${mode}: native adapter wrapper remained alive`);
    if (mode === "file-only") {
      assert.equal(countBeforeClose, 0n);
      assert.equal(countAfterClose, 0n);
    }
  } finally {
    globalThis.__c3HeldProvider = undefined;
    await rm(fixture, { recursive: true, force: true });
  }
}

async function runLateCount() {
  const fixture = await mkdtemp(join(process.env.TEMP ?? process.cwd(), "projfs-c3-late-count-"));
  const root = join(fixture, "root");
  await mkdir(root);
  api.markDirectoryAsPlaceholder({ root, instanceId: randomBytes(16) });
  let rejectPending;
  let enterPending;
  const entered = new Promise((resolve) => { enterPending = resolve; });
  const pending = new Promise((_, reject) => { rejectPending = reject; });
  let calls = 0;
  pending.catch(() => {});
  let provider;
  let second;
  let secondExit;
  let failure;
  try {
    provider = await api.createProvider({
      root,
      backing: new api.FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["preDelete"] }],
        handler() {
          calls += 1;
          if (calls === 1) throw new Error("count failure before close");
          enterPending();
          return pending;
        },
      },
    });
    const path = join(root, "item.txt");
    await writeFile(path, Buffer.from("C3"));
    const first = await unlinkChild(path);
    assert.equal(first.code, 1, first.stderr);
    assert.equal(provider.getNotificationObservationFailureCount(), 1n);

    second = spawn(process.execPath, ["-e", unlinkSource, path], { stdio: "ignore", windowsHide: true });
    secondExit = once(second, "exit");
    let enteredTimer;
    try {
      await Promise.race([
        entered,
        new Promise((_, reject) => {
          enteredTimer = setTimeout(() => reject(new Error("late-count handler was not entered")), 5_000);
        }),
      ]);
    } finally {
      clearTimeout(enteredTimer);
    }
    await killAndReap(second, secondExit);
    await provider.close();
    const atClose = provider.getNotificationObservationFailureCount();
    rejectPending(new Error("late handler rejection after close"));
    await new Promise((resolve) => setImmediate(resolve));
    const afterLateRejection = provider.getNotificationObservationFailureCount();
    console.log(JSON.stringify({ mode, atClose: String(atClose), afterLateRejection: String(afterLateRejection) }));
    assert.equal(atClose, 1n);
    assert.equal(afterLateRejection, 2n);
  } catch (error) {
    failure = error;
  } finally {
    try {
      await killAndReap(second, secondExit);
    } catch (error) {
      failure ??= error;
    }
    rejectPending?.(new Error("cleanup"));
    try {
      await provider?.close();
    } catch (error) {
      failure ??= error;
    }
    try {
      await rm(fixture, { recursive: true, force: true });
    } catch (error) {
      failure ??= error;
    }
  }
  if (failure !== undefined) throw failure;
}

async function runNativeCount() {
  const fixture = await mkdtemp(join(process.env.TEMP ?? process.cwd(), "projfs-c3-native-count-"));
  const root = join(fixture, "root");
  await mkdir(root);
  api.markDirectoryAsPlaceholder({ root, instanceId: randomBytes(16) });
  let provider;
  let failure;
  try {
    provider = await api.createProvider({
      root,
      backing: new api.FileBackingStore([]),
      notifications: { handler() {} },
    });
    assert.ok(nativeCountHandle, "notification native constructor was not intercepted");
    const observed = nativeObservers.find(({ name }) => name === "NativeNotificationHandler");
    assert.ok(observed, "notification native wrapper was not observed");
    assert.throws(
      () => nativeCountHandle.resolveNotification(1n, {
        hresult: 0,
        notifications: ["FileOpened"],
      }),
      { message: "notification events require a notification mask mode" },
    );
    assert.equal(nativeCountHandle.observationFailureCount(), 1n);

    // Do not read the public getter before close: shutdown must cache the native subtotal.
    await provider.close();
    nativeCountHandle = undefined;
    await collectBounded();
    assert.equal(observed.weak.deref(), undefined, "native notification wrapper survived while provider was retained");
    const first = provider.getNotificationObservationFailureCount();
    const second = provider.getNotificationObservationFailureCount();
    console.log(JSON.stringify({ mode, nativeWrapperCollected: true, first: String(first), second: String(second) }));
    assert.equal(first, 1n);
    assert.equal(second, 1n);
  } catch (error) {
    failure = error;
  } finally {
    nativeCountHandle = undefined;
    try {
      await provider?.close();
    } catch (error) {
      failure ??= error;
    }
    try {
      await rm(fixture, { recursive: true, force: true });
    } catch (error) {
      failure ??= error;
    }
  }
  if (failure !== undefined) throw failure;
}

function rawNativeName(kind) {
  if (kind === "raw-notifications") return "NativeNotificationHandler";
  if (kind === "raw-callback") return "NativeCallbackBacking";
  return "NativeDiagnosticHandler";
}

function expectedNativeNames(kind) {
  switch (kind) {
    case "notifications": return ["NativeNotificationHandler", "NativeFileBacking"];
    case "diagnostics": return ["NativeDiagnosticHandler", "NativeFileBacking"];
    case "callback": return ["NativeCallbackBacking"];
    case "file-only": return ["NativeFileBacking"];
    default: throw new Error(`no public native expectation for ${kind}`);
  }
}

async function killAndReap(child, exitPromise) {
  if (child === undefined || child.exitCode !== null || child.signalCode !== null || child.pid === undefined) {
    return;
  }
  const exited = exitPromise ?? once(child, "exit");
  child.kill("SIGKILL");
  await exited;
}

async function unlinkChild(path) {
  const child = spawn(process.execPath, ["-e", unlinkSource, path], {
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (chunk) => { stdout += chunk; });
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const [code, signal] = await once(child, "exit");
  return { code, signal, stdout, stderr };
}
