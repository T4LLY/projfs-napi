import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, open, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";

const SIZE = 64 * 1024 * 1024;
const DELTA_DELAY_MS = 5;
const execFileAsync = promisify(execFile);
const childScript = fileURLToPath(import.meta.url);

async function readSingleRequest(path) {
  const data = Buffer.allocUnsafe(SIZE);
  const handle = await open(path, "r");
  let result;
  let failure;
  try {
    // readFile() can issue many partial OS reads. Use one read request and
    // report a short result rather than looping into separate native commands.
    const { bytesRead } = await handle.read(data, 0, SIZE, 0);
    const bytes = data.subarray(0, bytesRead);
    let source11Bytes = 0;
    let source22Bytes = 0;
    for (const value of bytes) {
      if (value === 0x11) source11Bytes += 1;
      else if (value === 0x22) source22Bytes += 1;
    }
    result = {
      readCalls: 1,
      byteLength: bytesRead,
      source11Bytes,
      source22Bytes,
      otherBytes: bytesRead - source11Bytes - source22Bytes,
      first22Offset: bytes.indexOf(0x22),
      last11Offset: bytes.lastIndexOf(0x11),
      sha256: createHash("sha256").update(bytes).digest("hex"),
    };
  } catch (error) {
    failure = error;
  } finally {
    try {
      await handle.close();
    } catch (error) {
      failure ??= error;
    }
  }
  if (failure !== undefined) throw failure;
  console.log(JSON.stringify(result));
}

async function runCoherenceScenario(root, backingDirectory) {
  const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
  if (!publicEntry || !root || !backingDirectory) throw new Error("C1 scenario requires public entry, root, and backing directory");
  const { VersionedFileBackingStore } = await import(pathToFileURL(publicEntry).href);
  const { createProvider, fileEntry, relativeEquals } = await import("./integration-helpers.mjs");
  const source11 = join(backingDirectory, "g1.bin");
  const source22 = join(backingDirectory, "g2.bin");
  const started = performance.now();
  let provider;
  let failure;
  let publishTimer;
  let publicationError;
  let finishPublication;
  const published = new Promise((resolve) => { finishPublication = resolve; });
  let phase = "first";
  const events = [];

  try {
    const content = Buffer.alloc(SIZE, 0x11);
    await writeFile(source11, content);
    await chmod(source11, 0o444);
    content.fill(0x22);
    await writeFile(source22, content);
    await chmod(source22, 0o444);
    const entry11 = fileEntry(content, 0x11);
    const entry22 = fileEntry(content, 0x22);
    const backing = new VersionedFileBackingStore({
      generation: "g1",
      entries: [{ path: "data.bin", entry: entry11, sourcePath: source11 }],
    });
    provider = await createProvider({
      root,
      backing,
      diagnostics: {
        handler(event) {
          if (event.operation !== "getFileData" || !relativeEquals(event.path, "data.bin")) return;
          const observed = {
            phase,
            stage: event.stage,
            commandId: event.commandId,
            sequence: String(event.sequence),
            hresult: event.hresult,
            observedAtMs: performance.now() - started,
          };
          events.push(observed);
          if (event.stage !== "providerRuntimeEntered" || publishTimer !== undefined) return;
          // This handler is asynchronous observation, never a native pause.
          // Promise/child IPC pending state cannot establish command overlap.
          publishTimer = setTimeout(() => {
            try {
              backing.applyDelta({
                baseGeneration: "g1",
                generation: "g2",
                changes: [{ path: "data.bin", value: { entry: entry22, sourcePath: source22 } }],
              });
              console.log(JSON.stringify({
                kind: "publication",
                event: "applyDeltaReturned",
                baseGeneration: "g1",
                generation: backing.generation,
                delayMs: DELTA_DELAY_MS,
                trigger: { commandId: observed.commandId, sequence: observed.sequence },
                observedAtMs: performance.now() - started,
                sdkOverlap: "unobserved",
              }));
            } catch (error) {
              publicationError = error;
            } finally {
              finishPublication();
            }
          }, DELTA_DELAY_MS);
        },
      },
    });

    const firstResult = await execFileAsync(process.execPath, [childScript, "read", join(root, "data.bin")], {
      timeout: 10_000,
      killSignal: "SIGKILL",
      maxBuffer: 16 * 1024,
      windowsHide: true,
    });
    // Allow best-effort diagnostic deliveries to arrive before separating the
    // reads. This settling interval is not evidence of SDK/native overlap.
    await delay(20);
    if (publishTimer === undefined) throw new Error("C1 first read produced no getFileData runtime diagnostic");
    await published;
    if (publicationError !== undefined) throw publicationError;
    console.log(JSON.stringify({
      kind: "first-read",
      read: JSON.parse(firstResult.stdout),
      generation: backing.generation,
      events: events.filter((event) => event.phase === "first"),
    }));

    // Publication alone promises no cache update/invalidation. Explicitly
    // remove the closed client's cached item before asking for new hydration.
    const cacheDeletion = await provider.deleteCachedItem("data.bin");
    if (!cacheDeletion.applied) throw new Error(`C1 explicit cache deletion was blocked: ${JSON.stringify(cacheDeletion)}`);
    phase = "later";
    const laterResult = await execFileAsync(process.execPath, [childScript, "read", join(root, "data.bin")], {
      timeout: 10_000,
      killSignal: "SIGKILL",
      maxBuffer: 16 * 1024,
      windowsHide: true,
    });
    await delay(20);
    console.log(JSON.stringify({
      kind: "later-read",
      cacheDeletion,
      read: JSON.parse(laterResult.stdout),
      generation: backing.generation,
      events: events.filter((event) => event.phase === "later"),
    }));
  } catch (error) {
    failure = error;
  } finally {
    clearTimeout(publishTimer);
    try {
      await provider?.close();
    } catch (error) {
      if (failure !== undefined) console.error(`C1 provider cleanup error: ${error.stack ?? error}`);
      failure ??= error;
    }
  }
  if (failure !== undefined) throw failure;
  console.log(JSON.stringify({ kind: "provider-closed" }));
}

try {
  if (process.argv[2] === "read") await readSingleRequest(process.argv[3]);
  else if (process.argv[2] === "scenario") await runCoherenceScenario(process.argv[3], process.argv[4]);
  else throw new Error("C1 child requires read or scenario mode");
} catch (error) {
  console.error(error.stack ?? error);
  process.exitCode = 1;
}
