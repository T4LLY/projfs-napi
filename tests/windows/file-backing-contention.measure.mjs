import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { open, stat, writeFile } from "node:fs/promises";
import { performance } from "node:perf_hooks";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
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

const readStreamChild = fileURLToPath(new URL("./read-stream-child.mjs", import.meta.url));
const DEFAULT_SOURCE_SIZE_MIB = 256;
const WRITE_CHUNK_BYTES = 4 * 1024 * 1024;
const MEASUREMENT_TIMEOUT_MS = 120_000;
const PROVIDER_THREAD_COUNT = 1;
const MAX_CONTENTION_RATIO = 3;

function measurementSizeMiB() {
  const raw = process.env.PROJFS_FILE_BACKING_MEASURE_MIB;
  if (raw === undefined || raw === "") return DEFAULT_SOURCE_SIZE_MIB;
  const parsed = Number(raw);
  if (!Number.isSafeInteger(parsed) || parsed <= 0 || parsed > 4096) {
    throw new Error(
      "PROJFS_FILE_BACKING_MEASURE_MIB must be an integer from 1 through 4096",
    );
  }
  return parsed;
}

function fileEntryForSize(size, seed) {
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

async function writeDenseFile(path, size) {
  const handle = await open(path, "w");
  const block = Buffer.alloc(WRITE_CHUNK_BYTES, 0xa5);
  try {
    let offset = 0;
    while (offset < size) {
      const length = Math.min(block.byteLength, size - offset);
      const { bytesWritten } = await handle.write(block, 0, length, offset);
      if (bytesWritten !== length) {
        throw new Error(`short benchmark source write at ${offset}: ${bytesWritten}/${length}`);
      }
      offset += bytesWritten;
    }
    await handle.sync();
  } finally {
    await handle.close();
  }
}

function spawnReader(path) {
  const child = spawn(process.execPath, [readStreamChild, path], {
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

async function waitForReader(reader) {
  const [code, signal] = await timeout(
    once(reader.child, "exit"),
    "file-backing measurement reader did not exit",
    MEASUREMENT_TIMEOUT_MS,
  );
  assert.equal(signal, null, reader.stderr().trim() || "measurement reader terminated by signal");
  assert.equal(code, 0, reader.stderr().trim() || "measurement reader exited unsuccessfully");
}

async function stopReader(reader) {
  if (reader === undefined || reader.child.exitCode !== null || reader.child.signalCode !== null) {
    return;
  }
  const exited = once(reader.child, "exit");
  reader.child.kill("SIGKILL");
  await timeout(exited, "measurement reader did not terminate");
}

async function measureStat(path) {
  const started = performance.now();
  await stat(path);
  return performance.now() - started;
}

test("measure NativeFileBacking callback contention", { timeout: MEASUREMENT_TIMEOUT_MS }, async (t) => {
  const sourceSizeMiB = measurementSizeMiB();
  const sourceSize = sourceSizeMiB * 1024 * 1024;
  const current = await fixture();
  const firstHydration = deferred();
  let provider;
  let reader;
  let hydrationEntries = 0;
  let hydrationReturns = 0;

  try {
    const sourcePath = join(current.backing, "large-source.bin");
    const probeSourcePath = join(current.backing, "probe-source.bin");
    const loadPath = join(current.root, "load.bin");
    const idleProbePath = join(current.root, "idle-probe.bin");
    const contendedProbePath = join(current.root, "contended-probe.bin");

    const preparationStarted = performance.now();
    await writeDenseFile(sourcePath, sourceSize);
    await writeFile(probeSourcePath, Uint8Array.of(0x5a));
    const sourcePreparationMs = performance.now() - preparationStarted;

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([
        {
          path: "load.bin",
          entry: fileEntryForSize(sourceSize, 0x41),
          sourcePath,
        },
        {
          path: "idle-probe.bin",
          entry: fileEntryForSize(1, 0x42),
          sourcePath: probeSourcePath,
        },
        {
          path: "contended-probe.bin",
          entry: fileEntryForSize(1, 0x43),
          sourcePath: probeSourcePath,
        },
      ]),
      poolThreadCount: PROVIDER_THREAD_COUNT,
      concurrentThreadCount: PROVIDER_THREAD_COUNT,
      diagnostics: {
        handler(event) {
          if (event.operation !== "getFileData" || !relativeEquals(event.path, "load.bin")) {
            return;
          }
          if (event.stage === "providerRuntimeEntered") {
            hydrationEntries += 1;
            firstHydration.resolve();
          } else if (event.stage === "nativeCallbackReturned") {
            hydrationReturns += 1;
          }
        },
      },
    });

    const idleProbeMs = await measureStat(idleProbePath);

    const loadStarted = performance.now();
    reader = spawnReader(loadPath);
    await timeout(
      firstHydration.promise,
      "large file did not enter NativeFileBacking hydration",
      MEASUREMENT_TIMEOUT_MS,
    );

    const overlapObservedAtProbeStart = reader.child.exitCode === null
      && reader.child.signalCode === null;
    const contendedProbeMs = await measureStat(contendedProbePath);
    const overlapObservedAtProbeEnd = reader.child.exitCode === null
      && reader.child.signalCode === null;

    await waitForReader(reader);
    const loadReadMs = performance.now() - loadStarted;
    reader = undefined;

    // Diagnostic delivery is intentionally best-effort and non-blocking. Give already queued
    // events a brief chance to reach JS so the callback counts are useful as measurements.
    await new Promise((resolve) => setTimeout(resolve, 50));

    const ratio = idleProbeMs === 0 ? null : contendedProbeMs / idleProbeMs;
    const result = {
      sourceSizeMiB,
      providerThreads: {
        poolThreadCount: PROVIDER_THREAD_COUNT,
        concurrentThreadCount: PROVIDER_THREAD_COUNT,
      },
      sourcePreparationMs: Number(sourcePreparationMs.toFixed(3)),
      idleProbeMs: Number(idleProbeMs.toFixed(3)),
      contendedProbeMs: Number(contendedProbeMs.toFixed(3)),
      contentionRatio: ratio === null ? null : Number(ratio.toFixed(3)),
      loadReadMs: Number(loadReadMs.toFixed(3)),
      loadGetFileDataEntries: hydrationEntries,
      loadGetFileDataReturns: hydrationReturns,
      overlapObservedAtProbeStart,
      overlapObservedAtProbeEnd,
    };

    t.diagnostic(`FILE_BACKING_CONTENTION ${JSON.stringify(result)}`);

    assert.equal(
      overlapObservedAtProbeStart,
      true,
      "256 MiB hydration completed before the contention probe started",
    );
    assert.equal(
      overlapObservedAtProbeEnd,
      true,
      "256 MiB hydration completed before the contention probe finished",
    );
    assert.notEqual(ratio, null, "contention ratio must be measurable");
    assert.ok(
      ratio <= MAX_CONTENTION_RATIO,
      `NativeFileBacking contention ratio ${ratio.toFixed(3)} exceeded ${MAX_CONTENTION_RATIO.toFixed(1)}x`,
    );
  } finally {
    await stopReader(reader);
    await provider?.close();
    await current.cleanup();
  }
});
