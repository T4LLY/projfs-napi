import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, open, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { timeout } from "./integration-helpers.mjs";

const capCase = fileURLToPath(new URL("./file-backing-cap-case.mjs", import.meta.url));
const DEFAULT_SOURCE_SIZE_MIB = 256;
const DEFAULT_MEASURED_ROUNDS = 3;
const WRITE_CHUNK_BYTES = 4 * 1024 * 1024;
const CASE_TIMEOUT_MS = 180_000;
const CAPS_MIB = [1, 4, 8];
const ROUND_ORDERS = [
  [1, 4, 8],
  [4, 8, 1],
  [8, 1, 4],
];

function sourceSizeMiB() {
  const raw = process.env.PROJFS_FILE_BACKING_MEASURE_MIB;
  if (raw === undefined || raw === "") return DEFAULT_SOURCE_SIZE_MIB;
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0 || value > 4096) {
    throw new Error("PROJFS_FILE_BACKING_MEASURE_MIB must be an integer from 1 through 4096");
  }
  return value;
}

function measuredRounds() {
  const raw = process.env.PROJFS_FILE_BACKING_MEASURE_ROUNDS;
  if (raw === undefined || raw === "") return DEFAULT_MEASURED_ROUNDS;
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0 || value > 9) {
    throw new Error("PROJFS_FILE_BACKING_MEASURE_ROUNDS must be an integer from 1 through 9");
  }
  return value;
}

async function writeDenseFile(path, size) {
  const handle = await open(path, "w");
  const block = Buffer.alloc(WRITE_CHUNK_BYTES, 0xa5);
  try {
    for (let offset = 0; offset < size;) {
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

async function runCase(sourcePath, sourceSize, capMiB) {
  const child = spawn(process.execPath, [capCase, sourcePath, String(sourceSize)], {
    env: {
      ...process.env,
      PROJFS_TEST_NATIVE_FILE_READ_MAX_MIB: String(capMiB),
      PROJFS_TEST_NATIVE_FILE_WORKER_COUNT: "1",
    },
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (chunk) => { stdout += chunk; });
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const [code, signal] = await timeout(
    once(child, "exit"),
    `cap ${capMiB} MiB case timed out`,
    CASE_TIMEOUT_MS,
  );
  assert.equal(signal, null, stderr.trim() || `cap ${capMiB} MiB case terminated by signal`);
  assert.equal(code, 0, stderr.trim() || `cap ${capMiB} MiB case failed`);
  const line = stdout.split(/\r?\n/u).find((value) => value.startsWith("FILE_BACKING_CAP_CASE "));
  assert.ok(line, `cap ${capMiB} MiB case did not report metrics: ${stdout.trim()}`);
  const result = JSON.parse(line.slice("FILE_BACKING_CAP_CASE ".length));
  assert.equal(result.capMiB, capMiB, "measurement case used an unexpected transfer cap");
  assert.equal(result.workerCount, 1, "measurement case must use the single-worker fairness lane");
  assert.equal(result.sourceSizeMiB, sourceSize / (1024 * 1024));
  return result;
}

function median(values) {
  assert.ok(values.length > 0, "median requires at least one sample");
  const sorted = [...values].sort((left, right) => left - right);
  const middle = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 1) return sorted[middle];
  return (sorted[middle - 1] + sorted[middle]) / 2;
}

function fixed(value) {
  return Number(value.toFixed(3));
}

function summarize(capMiB, samples) {
  const sourceSizeMiB = samples[0].sourceSizeMiB;
  const throughputMiBps = samples.map((sample) => sourceSizeMiB / (sample.loadReadMs / 1000));
  return {
    capMiB,
    samples: samples.length,
    medianIdleProbeMs: fixed(median(samples.map((sample) => sample.idleProbeMs))),
    medianContendedProbeMs: fixed(median(samples.map((sample) => sample.contendedProbeMs))),
    maxContendedProbeMs: fixed(Math.max(...samples.map((sample) => sample.contendedProbeMs))),
    medianContentionRatio: fixed(median(samples.map((sample) => sample.contentionRatio))),
    maxContentionRatio: fixed(Math.max(...samples.map((sample) => sample.contentionRatio))),
    medianLoadReadMs: fixed(median(samples.map((sample) => sample.loadReadMs))),
    medianThroughputMiBps: fixed(median(throughputMiBps)),
    medianPeakRssDeltaMiB: fixed(median(samples.map((sample) => sample.peakRssDeltaMiB))),
    maxPeakRssDeltaMiB: fixed(Math.max(...samples.map((sample) => sample.peakRssDeltaMiB))),
    allProbesOverlappedLoad: samples.every(
      (sample) => sample.overlapObservedAtProbeStart && sample.overlapObservedAtProbeEnd,
    ),
  };
}

test("measure NativeFileBacking transfer-cap fairness", async (t) => {
  const sizeMiB = sourceSizeMiB();
  const rounds = measuredRounds();
  const sourceSize = sizeMiB * 1024 * 1024;
  const parent = await mkdtemp(join(tmpdir(), "projfs-file-backing-cap-"));
  const sourcePath = join(parent, "source.bin");

  try {
    await writeDenseFile(sourcePath, sourceSize);

    // Warm the source once per candidate before recording samples. The source
    // file is shared by every case, so this avoids making whichever cap runs
    // first pay a unique cold-cache penalty.
    for (const capMiB of CAPS_MIB) {
      await runCase(sourcePath, sourceSize, capMiB);
    }

    const samples = new Map(CAPS_MIB.map((capMiB) => [capMiB, []]));
    for (let round = 0; round < rounds; round += 1) {
      const order = ROUND_ORDERS[round % ROUND_ORDERS.length];
      for (const capMiB of order) {
        const result = await runCase(sourcePath, sourceSize, capMiB);
        samples.get(capMiB).push(result);
        t.diagnostic(`FILE_BACKING_CAP_SAMPLE round=${round + 1} ${JSON.stringify(result)}`);
      }
    }

    const summaries = CAPS_MIB.map((capMiB) => summarize(capMiB, samples.get(capMiB)));
    for (const summary of summaries) {
      t.diagnostic(`FILE_BACKING_CAP_SUMMARY ${JSON.stringify(summary)}`);
    }
    t.diagnostic(`FILE_BACKING_CAP_SWEEP ${JSON.stringify({ sourceSizeMiB: sizeMiB, rounds, summaries })}`);
  } finally {
    await rm(parent, { recursive: true, force: true });
  }
});
