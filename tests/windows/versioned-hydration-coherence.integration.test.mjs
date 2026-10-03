import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { chmod } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import { fixture } from "./integration-helpers.mjs";

const SIZE = 64 * 1024 * 1024;
const execFileAsync = promisify(execFile);
const childScript = fileURLToPath(new URL("./versioned-hydration-coherence-child.mjs", import.meta.url));

// This is a timing/race witness, not a deterministic native-command barrier.
// Diagnostics do not acknowledge generation capture or an SDK data write;
// native tests separately establish the command-scoped generation policy.
test("C1 versioned hydration stays coherent across a timed delta and uses the current generation after explicit cache deletion", {
  timeout: 45_000,
}, async (t) => {
  const current = await fixture();
  let child;
  let closed;
  let timer;
  let failure;
  let stdout = "";
  let stderr = "";
  const cleanupErrors = [];

  try {
    // Isolate the provider host so failure to release native event-loop
    // references is an observable deadline failure, not hidden by process.exit.
    child = spawn(process.execPath, [childScript, "scenario", current.root, current.backing], {
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    closed = once(child, "close");
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });

    const [code, signal] = await Promise.race([
      closed,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(
          "C1 provider host exceeded its 30 second deadline (including natural exit after close)",
        )), 30_000);
      }),
    ]);
    const records = stdout.trim().split(/\r?\n/u).filter(Boolean).map((line) => JSON.parse(line));
    t.diagnostic(`C1 evidence ${JSON.stringify({ records, hostExit: { code, signal } })}`);
    assert.equal(signal, null, stderr.trim() || "C1 provider host terminated by signal");
    assert.equal(code, 0, stderr.trim() || "C1 provider host failed");

    const publication = records.find((record) => record.kind === "publication");
    const first = records.find((record) => record.kind === "first-read");
    const later = records.find((record) => record.kind === "later-read");
    assert.ok(first, "C1 first read evidence is missing");
    assert.ok(publication, "the scheduled delta publication was not observed");
    assert.equal(publication.event, "applyDeltaReturned");
    assert.equal(publication.baseGeneration, "g1");
    assert.equal(publication.generation, "g2");
    assert.equal(publication.sdkOverlap, "unobserved");
    assert.equal(first.generation, "g2");
    assert.equal(first.read.readCalls, 1, "the first client must issue one read, without a partial-read loop");
    assert.equal(first.read.byteLength, SIZE, "the single client read returned a partial file");

    const firstCommands = first.events.filter((event) => event.stage === "providerRuntimeEntered");
    assert.equal(firstCommands.length, 1,
      "the first client read must produce exactly one actual getFileData command; separate OS commands cannot prove command-scoped coherence");
    assert.ok(Number.isInteger(firstCommands[0].commandId), "getFileData command ID is missing");
    assert.equal(publication.trigger.commandId, firstCommands[0].commandId);
    assert.equal(publication.trigger.sequence, firstCommands[0].sequence);
    assert.equal(first.read.source11Bytes, SIZE, "a single getFileData command mixed or replaced its starting generation");
    assert.equal(first.read.source22Bytes, 0);
    assert.equal(first.read.otherBytes, 0);

    assert.ok(later, "C1 later hydration evidence is missing");
    assert.deepEqual(later.cacheDeletion, { applied: true });
    assert.equal(later.generation, "g2");
    assert.equal(later.read.readCalls, 1);
    assert.equal(later.read.byteLength, SIZE);
    const laterCommands = later.events.filter((event) => event.stage === "providerRuntimeEntered");
    assert.ok(laterCommands.length > 0, "the later read was served from cache, not fresh getFileData hydration");
    const lastFirstSequence = first.events.reduce(
      (maximum, event) => BigInt(event.sequence) > maximum ? BigInt(event.sequence) : maximum,
      0n,
    );
    assert.ok(laterCommands.every((event) => Number.isInteger(event.commandId)
      && BigInt(event.sequence) > lastFirstSequence), "fresh hydration diagnostics did not follow the first command");
    assert.equal(later.read.source22Bytes, SIZE, "fresh hydration did not use the currently published generation");
    assert.equal(later.read.source11Bytes, 0);
    assert.equal(later.read.otherBytes, 0);
    assert.ok(records.some((record) => record.kind === "provider-closed"));
  } catch (error) {
    failure = error;
  } finally {
    clearTimeout(timer);
    if (child?.pid !== undefined && child.exitCode === null && child.signalCode === null) {
      try {
        // Reap the entire host/reader tree on Windows before removing fixtures.
        await execFileAsync("taskkill.exe", ["/PID", String(child.pid), "/T", "/F"], {
          timeout: 5_000,
          windowsHide: true,
        });
      } catch (error) {
        if (child.exitCode === null && child.signalCode === null) cleanupErrors.push(error);
      }
      let reapTimer;
      try {
        await Promise.race([
          closed,
          new Promise((_, reject) => {
            reapTimer = setTimeout(() => reject(new Error("C1 provider host was not reaped")), 5_000);
          }),
        ]);
      } catch (error) {
        cleanupErrors.push(error);
      } finally {
        clearTimeout(reapTimer);
      }
    }
    for (const name of ["g1.bin", "g2.bin"]) {
      try {
        await chmod(join(current.backing, name), 0o666);
      } catch (error) {
        if (error.code !== "ENOENT") cleanupErrors.push(error);
      }
    }
    try {
      await current.cleanup();
    } catch (error) {
      cleanupErrors.push(error);
    }
    if (cleanupErrors.length > 0) {
      t.diagnostic(`C1 cleanup errors: ${cleanupErrors.map((error) => error.message).join("; ")}`);
      failure ??= new AggregateError(cleanupErrors, "C1 fixture/child cleanup failed");
    }
    if (failure !== undefined && stdout.trim()) t.diagnostic(`C1 child output ${stdout.trim()}`);
    if (failure !== undefined && stderr.trim()) t.diagnostic(`C1 child stderr ${stderr.trim()}`);
  }
  if (failure !== undefined) throw failure;
});
