import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) throw new Error("PROJFS_WINDOWS_TEST_ENTRY is required");
const childScript = fileURLToPath(new URL("./provider-retention-child.mjs", import.meta.url));

for (const mode of ["notifications", "diagnostics", "callback", "file-only", "raw-notifications", "raw-diagnostics", "raw-callback", "late-count", "native-count"]) {
  test(`C3 ${mode} retention and accounting`, async () => {
    const child = spawn(process.execPath, ["--expose-gc", childScript, mode], {
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });

    let timer;
    let failure;
    try {
      const [code, signal] = await Promise.race([
        once(child, "exit"),
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error(`C3 ${mode} child exceeded its 20 second deadline`)), 20_000);
        }),
      ]);
      assert.equal(signal, null, stderr.trim() || `C3 ${mode} child terminated by signal`);
      assert.equal(code, 0, `${stderr.trim()}${stdout.trim() ? `\n${stdout.trim()}` : ""}` || `C3 ${mode} child failed`);
    } catch (error) {
      failure = error;
    } finally {
      clearTimeout(timer);
      try {
        await killAndReap(child);
      } catch (cleanupError) {
        failure ??= cleanupError;
      }
    }
    if (failure !== undefined) throw failure;
  });
}

async function killAndReap(child) {
  if (child.exitCode !== null || child.signalCode !== null || child.pid === undefined) return;
  const exited = once(child, "exit");
  child.kill("SIGKILL");
  await exited;
}
