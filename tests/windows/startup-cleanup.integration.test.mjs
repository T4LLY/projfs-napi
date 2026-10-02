import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath, pathToFileURL } from "node:url";
import { test } from "node:test";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("run Windows integration tests through npm run test:windows");
}

await import(pathToFileURL(publicEntry).href);
const childScript = fileURLToPath(new URL("./startup-cleanup-child.mjs", import.meta.url));

for (const scenario of [
  "invalid-pool",
  "invalid-notifications-and-pool",
  "invalid-concurrent",
  "invalid-negative-cache",
  "invalid-negative-cache-combined",
  "invalid-diagnostics",
  "invalid-diagnostics-and-negative-cache",
]) {
  test(`createProvider ${scenario} rejects and releases startup handlers`, async () => {
    const child = spawn(process.execPath, [childScript, scenario], {
      env: process.env,
      stdio: ["ignore", "ignore", "pipe"],
      windowsHide: true,
    });
    child.stderr.setEncoding("utf8");
    let stderr = "";
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });

    let timer;
    try {
      const [code, signal] = await Promise.race([
        once(child, "exit"),
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error(
            `${scenario} child kept the event loop alive; startup handlers were not released`,
          )), 3_000);
        }),
      ]);
      assert.equal(signal, null, stderr.trim() || `${scenario} child terminated by signal`);
      assert.equal(code, 0, stderr.trim() || `${scenario} child exited unsuccessfully`);
    } catch (error) {
      child.kill("SIGKILL");
      throw error;
    } finally {
      clearTimeout(timer);
    }
  });
}
