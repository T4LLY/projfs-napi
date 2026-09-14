import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("run Windows integration tests through npm run test:windows");
}

const publicApi = await import(pathToFileURL(publicEntry).href);

export const CallbackBackingStore = publicApi.CallbackBackingStore;
export const FileBackingStore = publicApi.FileBackingStore;
export const createProvider = publicApi.createProvider;
export const getOnDiskFileState = publicApi.getOnDiskFileState;
export const markDirectoryAsPlaceholder = publicApi.markDirectoryAsPlaceholder;

export const FILE_ATTRIBUTE_ARCHIVE = 0x20;
export const TIMEOUT_MS = 10_000;

const notificationClient = fileURLToPath(new URL("./notification-client.mjs", import.meta.url));
const readFileChild = fileURLToPath(new URL("./read-file-child.mjs", import.meta.url));
const mkdirChild = fileURLToPath(new URL("./mkdir-child.mjs", import.meta.url));

export function version(seed) {
  return {
    providerId: new Uint8Array(128).fill(seed),
    contentId: new Uint8Array(128).fill((seed + 1) & 0xff),
  };
}

export function fileEntry(content, seed = 1) {
  return {
    metadata: {
      kind: "file",
      fileSize: BigInt(content.byteLength),
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: FILE_ATTRIBUTE_ARCHIVE,
    },
    version: version(seed),
  };
}

export async function fixture(
  instanceId = Uint8Array.from({ length: 16 }, (_, index) => index + 1),
) {
  const parent = await mkdtemp(join(tmpdir(), "projfs-behavior-"));
  const root = join(parent, "root");
  const backing = join(parent, "backing");
  await mkdir(root);
  await mkdir(backing);
  markDirectoryAsPlaceholder({ root, instanceId });
  return {
    parent,
    root,
    backing,
    instanceId,
    async cleanup() {
      await rm(parent, { recursive: true, force: true });
    },
  };
}

export function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolveValue, rejectValue) => {
    resolve = resolveValue;
    reject = rejectValue;
  });
  return { promise, resolve, reject };
}

export function relativeEquals(actual, expected) {
  return typeof actual === "string"
    && actual.replaceAll("/", "\\").toLowerCase() === expected.toLowerCase();
}

export function timeout(promise, message, timeoutMs = TIMEOUT_MS) {
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      const timer = setTimeout(() => reject(new Error(message)), timeoutMs);
      timer.unref?.();
    }),
  ]);
}

export async function waitFor(predicate, message, timeoutMs = TIMEOUT_MS) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  throw new Error(message);
}

export function spawnClient(script, ...args) {
  const child = spawn(process.execPath, [script, ...args], {
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
  child.stderr.setEncoding("utf8");
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  return { child, stderr: () => stderr };
}

export async function clientResult(script, ...args) {
  const current = spawnClient(script, ...args);
  const [code, signal] = await once(current.child, "exit");
  return { code, signal, stderr: current.stderr() };
}

export function spawnNotificationClient(...args) {
  return spawnClient(notificationClient, ...args);
}

export async function runNotificationClient(...args) {
  const result = await clientResult(notificationClient, ...args);
  if (result.code === 0 && result.signal === null) return;
  const reason = result.signal === null ? `exit code ${result.code}` : `signal ${result.signal}`;
  throw new Error(
    `notification client failed with ${reason}${result.stderr.trim() ? `: ${result.stderr.trim()}` : ""}`,
  );
}

export function runRead(path) {
  return clientResult(readFileChild, path);
}

export async function runMkdir(path) {
  const result = await clientResult(mkdirChild, path);
  if (result.code === 0 && result.signal === null) return;
  throw new Error(result.stderr.trim() || `mkdir child exited with code ${result.code}`);
}

export async function stopChild(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, "exit");
  child.kill("SIGKILL");
  await timeout(exited, "client process did not terminate");
}

export function countDiagnostic(events, operation, path) {
  return events.filter(
    (event) => event.stage === "providerRuntimeEntered"
      && event.operation === operation
      && relativeEquals(event.path, path),
  ).length;
}
