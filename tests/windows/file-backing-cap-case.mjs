import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { writeFile } from "node:fs/promises";
import { performance } from "node:perf_hooks";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  FILE_ATTRIBUTE_ARCHIVE,
  FileBackingStore,
  createProvider,
  deferred,
  fixture,
  relativeEquals,
  timeout,
  version,
} from "./integration-helpers.mjs";

const readFileChild = fileURLToPath(new URL("./read-file-child.mjs", import.meta.url));
const readStreamChild = fileURLToPath(new URL("./read-stream-child.mjs", import.meta.url));
const TIMEOUT_MS = 120_000;

const sourcePath = process.argv[2];
const sourceSize = Number(process.argv[3]);
const capMiB = Number(process.env.PROJFS_TEST_NATIVE_FILE_READ_MAX_MIB);
if (!sourcePath || !Number.isSafeInteger(sourceSize) || sourceSize <= 0) {
  throw new Error("file-backing-cap-case requires source path and positive source size");
}
if (!Number.isSafeInteger(capMiB) || capMiB <= 0) {
  throw new Error("PROJFS_TEST_NATIVE_FILE_READ_MAX_MIB must be a positive integer");
}

function entry(size, seed) {
  return {
    metadata: {
      kind: "file",
      fileSize: BigInt(size),
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: FILE_ATTRIBUTE_ARCHIVE,
    },
    version: version(seed),
  };
}

function spawnReader(script, path) {
  const child = spawn(process.execPath, [script, path], {
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
  child.stderr.setEncoding("utf8");
  let stderr = "";
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  return { child, stderr: () => stderr };
}

async function waitForReader(reader, message) {
  const [code, signal] = await timeout(once(reader.child, "exit"), message, TIMEOUT_MS);
  assert.equal(signal, null, reader.stderr().trim() || "reader terminated by signal");
  assert.equal(code, 0, reader.stderr().trim() || "reader exited unsuccessfully");
}

async function timedReader(script, path) {
  const started = performance.now();
  const reader = spawnReader(script, path);
  await waitForReader(reader, "probe reader did not exit");
  return performance.now() - started;
}

const current = await fixture();
let provider;
let loadReader;
try {
  const probeSource = join(current.backing, "probe.bin");
  await writeFile(probeSource, Uint8Array.of(0x5a));
  const loadPath = join(current.root, "load.bin");
  const idleProbePath = join(current.root, "idle-probe.bin");
  const contendedProbePath = join(current.root, "contended-probe.bin");
  const firstHydration = deferred();

  provider = await createProvider({
    root: current.root,
    backing: new FileBackingStore([
      { path: "load.bin", entry: entry(sourceSize, 0x51), sourcePath },
      { path: "idle-probe.bin", entry: entry(1, 0x52), sourcePath: probeSource },
      { path: "contended-probe.bin", entry: entry(1, 0x53), sourcePath: probeSource },
    ]),
    poolThreadCount: 1,
    concurrentThreadCount: 1,
    diagnostics: {
      handler(event) {
        if (
          event.operation === "getFileData"
          && event.stage === "providerRuntimeEntered"
          && relativeEquals(event.path, "load.bin")
        ) {
          firstHydration.resolve();
        }
      },
    },
  });

  const idleProbeMs = await timedReader(readFileChild, idleProbePath);
  const baselineRss = process.memoryUsage().rss;
  let peakRss = baselineRss;
  const sampler = setInterval(() => {
    peakRss = Math.max(peakRss, process.memoryUsage().rss);
  }, 5);
  sampler.unref?.();

  const loadStarted = performance.now();
  loadReader = spawnReader(readStreamChild, loadPath);
  await timeout(firstHydration.promise, "large hydration did not start", TIMEOUT_MS);
  const overlapObservedAtProbeStart = loadReader.child.exitCode === null
    && loadReader.child.signalCode === null;
  const contendedProbeMs = await timedReader(readFileChild, contendedProbePath);
  const overlapObservedAtProbeEnd = loadReader.child.exitCode === null
    && loadReader.child.signalCode === null;
  await waitForReader(loadReader, "large reader did not exit");
  const loadReadMs = performance.now() - loadStarted;
  clearInterval(sampler);
  loadReader = undefined;

  const result = {
    capMiB,
    workerCount: Number(process.env.PROJFS_TEST_NATIVE_FILE_WORKER_COUNT),
    sourceSizeMiB: sourceSize / (1024 * 1024),
    idleProbeMs: Number(idleProbeMs.toFixed(3)),
    contendedProbeMs: Number(contendedProbeMs.toFixed(3)),
    contentionRatio: Number((contendedProbeMs / idleProbeMs).toFixed(3)),
    loadReadMs: Number(loadReadMs.toFixed(3)),
    peakRssDeltaMiB: Number(((peakRss - baselineRss) / (1024 * 1024)).toFixed(3)),
    overlapObservedAtProbeStart,
    overlapObservedAtProbeEnd,
  };
  process.stdout.write(`FILE_BACKING_CAP_CASE ${JSON.stringify(result)}\n`);
} finally {
  if (
    loadReader?.child.exitCode === null
    && loadReader.child.signalCode === null
  ) {
    const exited = once(loadReader.child, "exit");
    loadReader.child.kill("SIGKILL");
    await exited;
  }
  await provider?.close();
  await current.cleanup();
}
