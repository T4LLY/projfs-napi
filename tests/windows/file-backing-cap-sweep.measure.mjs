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
const WRITE_CHUNK_BYTES = 4 * 1024 * 1024;
const TIMEOUT_MS = 180_000;
const CAPS_MIB = [1, 4, 8];

function sourceSizeMiB() {
  const raw = process.env.PROJFS_FILE_BACKING_MEASURE_MIB;
  if (raw === undefined || raw === "") return DEFAULT_SOURCE_SIZE_MIB;
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0 || value > 4096) {
    throw new Error("PROJFS_FILE_BACKING_MEASURE_MIB must be an integer from 1 through 4096");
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
  const [code, signal] = await timeout(once(child, "exit"), `cap ${capMiB} MiB case timed out`, TIMEOUT_MS);
  assert.equal(signal, null, stderr.trim() || `cap ${capMiB} MiB case terminated by signal`);
  assert.equal(code, 0, stderr.trim() || `cap ${capMiB} MiB case failed`);
  const line = stdout.split(/\r?\n/u).find((value) => value.startsWith("FILE_BACKING_CAP_CASE "));
  assert.ok(line, `cap ${capMiB} MiB case did not report metrics: ${stdout.trim()}`);
  return JSON.parse(line.slice("FILE_BACKING_CAP_CASE ".length));
}

test("measure NativeFileBacking transfer-cap fairness", { timeout: TIMEOUT_MS * CAPS_MIB.length }, async (t) => {
  const sizeMiB = sourceSizeMiB();
  const sourceSize = sizeMiB * 1024 * 1024;
  const parent = await mkdtemp(join(tmpdir(), "projfs-file-backing-cap-"));
  const sourcePath = join(parent, "source.bin");
  try {
    await writeDenseFile(sourcePath, sourceSize);
    const results = [];
    for (const capMiB of CAPS_MIB) {
      const result = await runCase(sourcePath, sourceSize, capMiB);
      results.push(result);
      t.diagnostic(`FILE_BACKING_CAP ${JSON.stringify(result)}`);
    }
    t.diagnostic(`FILE_BACKING_CAP_SWEEP ${JSON.stringify(results)}`);
  } finally {
    await rm(parent, { recursive: true, force: true });
  }
});
