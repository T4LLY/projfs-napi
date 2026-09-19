import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rm,
  writeFile,
} from "node:fs/promises";
import { randomBytes } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
import { test } from "node:test";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("run Windows integration tests through npm run test:windows");
}

const {
  CallbackBackingStore,
  FileBackingStore,
  createProvider,
  getOnDiskFileState,
  markDirectoryAsPlaceholder,
} = await import(pathToFileURL(publicEntry).href);

const childReader = fileURLToPath(new URL("./read-file-child.mjs", import.meta.url));
const notificationClient = fileURLToPath(new URL("./notification-client.mjs", import.meta.url));
const startFailureChild = fileURLToPath(new URL("./start-failure-child.mjs", import.meta.url));
const E_ACCESSDENIED = -2147024891;
const FILE_ATTRIBUTE_ARCHIVE = 0x20;
const FILE_ATTRIBUTE_DIRECTORY = 0x10;
const TIMEOUT_MS = 10_000;

function version(seed) {
  return {
    providerId: new Uint8Array(128).fill(seed),
    contentId: new Uint8Array(128).fill((seed + 1) & 0xff),
  };
}

function metadata(kind, size = 0) {
  return {
    kind,
    fileSize: BigInt(size),
    creationTime: 0n,
    lastAccessTime: 0n,
    lastWriteTime: 0n,
    changeTime: 0n,
    fileAttributes: kind === "directory" ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_ARCHIVE,
  };
}

function fileEntry(content, seed = 1) {
  return {
    metadata: metadata("file", content.byteLength),
    version: version(seed),
  };
}

function directoryEntry(seed = 1) {
  return {
    metadata: metadata("directory"),
    version: version(seed),
  };
}

async function fixture() {
  const parent = await mkdtemp(join(tmpdir(), "projfs-integration-"));
  const root = join(parent, "root");
  const backing = join(parent, "backing");
  await mkdir(root);
  await mkdir(backing);
  markDirectoryAsPlaceholder({
    root,
    instanceId: randomBytes(16),
  });
  return {
    parent,
    root,
    backing,
    async cleanup() {
      await rm(parent, { recursive: true, force: true });
    },
  };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolveValue, rejectValue) => {
    resolve = resolveValue;
    reject = rejectValue;
  });
  return { promise, resolve, reject };
}

function timeout(promise, message, timeoutMs = TIMEOUT_MS) {
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      const timer = setTimeout(() => reject(new Error(message)), timeoutMs);
      timer.unref?.();
    }),
  ]);
}

async function waitFor(predicate, message, timeoutMs = TIMEOUT_MS) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  throw new Error(typeof message === "function" ? message() : message);
}

function relativeEquals(actual, expected) {
  return typeof actual === "string"
    && actual.replaceAll("/", "\\").toLowerCase() === expected.toLowerCase();
}

function diagnosticCollector() {
  const events = [];
  return {
    events,
    options: {
      handler(event) {
        events.push(event);
      },
    },
    message(message) {
      const trace = events
        .slice()
        .sort((left, right) => left.sequence < right.sequence ? -1 : left.sequence > right.sequence ? 1 : 0)
        .map((event) => JSON.stringify(event, (_, value) =>
          typeof value === "bigint" ? value.toString() : value))
        .join("\n");
      return `${message}\nProjFS diagnostics (${events.length} events):${trace ? `\n${trace}` : " <none>"}`;
    },
  };
}

function sliceRequest(content, request) {
  const start = Number(request.byteOffset);
  const end = start + request.length;
  assert.ok(Number.isSafeInteger(start));
  assert.ok(end <= content.byteLength);
  return Uint8Array.from(content.subarray(start, end));
}

function spawnReader(path) {
  return spawn(process.execPath, [childReader, path], {
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
}

async function runNotificationClient(...args) {
  const child = spawn(process.execPath, [notificationClient, ...args], {
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
  child.stderr.setEncoding("utf8");
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  const [code, signal] = await once(child, "exit");
  if (code === 0) {
    return;
  }
  const reason = signal === null ? `exit code ${code}` : `signal ${signal}`;
  const detail = stderr.trim();
  throw new Error(`notification client failed with ${reason}${detail ? `: ${detail}` : ""}`);
}


async function runStartFailureChild(root) {
  const child = spawn(process.execPath, [startFailureChild, root], {
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
  child.stderr.setEncoding("utf8");
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });

  try {
    const [code, signal] = await timeout(
      once(child, "exit"),
      "callback-backed provider start failure kept the child event loop alive",
      3_000,
    );
    assert.equal(signal, null, stderr.trim() || "start-failure child terminated by signal");
    assert.equal(code, 0, stderr.trim() || "start-failure child exited unsuccessfully");
  } finally {
    await stopChild(child);
  }
}

async function stopChild(child) {
  if (child.exitCode !== null || child.signalCode !== null) {
    return;
  }
  const exited = once(child, "exit");
  child.kill("SIGKILL");
  await timeout(exited, "reader process did not terminate");
}


test("callback-backed provider start failure releases event-loop references", async () => {
  const parent = await mkdtemp(join(tmpdir(), "projfs-start-failure-"));
  try {
    await runStartFailureChild(join(parent, "missing-root"));
  } finally {
    await rm(parent, { recursive: true, force: true });
  }
});

test("real ProjFS lifecycle, enumeration, hydration, state, update, and delete", async () => {
  const current = await fixture();
  let provider;
  const diagnostics = diagnosticCollector();
  try {
    const content = Buffer.from("file-backed hydration through ProjectedFSLib\n");
    const sourcePath = join(current.backing, "hello.bin");
    await writeFile(sourcePath, content);

    const projectedEntry = fileEntry(content, 0x10);
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([
        { path: "folder", entry: directoryEntry(0x20) },
        { path: "folder\\hello.txt", entry: projectedEntry, sourcePath },
      ]),
      diagnostics: diagnostics.options,
    });

    const instance = provider.getInstanceInfo();
    assert.equal(instance.instanceId.byteLength, 16);
    assert.ok(Number.isInteger(instance.writeAlignment));
    assert.ok(instance.writeAlignment > 0);

    assert.deepEqual(
      await readdir(current.root),
      ["folder"],
      diagnostics.message("root enumeration did not project the backing directory"),
    );
    assert.deepEqual(await readdir(join(current.root, "folder")), ["hello.txt"]);

    const projectedPath = join(current.root, "folder", "hello.txt");
    assert.deepEqual(await readFile(projectedPath), content);

    const hydrated = await getOnDiskFileState(projectedPath);
    assert.equal(hydrated.hydratedPlaceholder, true);
    assert.equal(hydrated.full, false);
    assert.equal(hydrated.tombstone, false);

    const updatedEntry = {
      ...projectedEntry,
      version: version(0x30),
    };
    assert.deepEqual(
      await provider.updateCachedItem("folder\\hello.txt", updatedEntry),
      { applied: true },
    );

    const updated = await getOnDiskFileState(projectedPath);
    assert.equal(updated.placeholder, true);
    assert.equal(updated.hydratedPlaceholder, false);

    assert.deepEqual(
      await provider.deleteCachedItem("folder\\hello.txt"),
      { applied: true },
    );

    assert.deepEqual(await readFile(projectedPath), content);
    const rehydrated = await getOnDiskFileState(projectedPath);
    assert.equal(rehydrated.hydratedPlaceholder, true);

    await writeFile(projectedPath, Buffer.alloc(content.byteLength, 0x44));
    const full = await getOnDiskFileState(projectedPath);
    assert.equal(full.full, true);

    const blockedDelete = await provider.deleteCachedItem("folder\\hello.txt");
    assert.equal(blockedDelete.applied, false);
    assert.equal(blockedDelete.blockers.dirtyData, true);
    assert.deepEqual(
      await provider.deleteCachedItem("folder\\hello.txt", { allowDirtyData: true }),
      { applied: true },
    );

    await provider.close();
    await provider.close();
    assert.throws(() => provider.getInstanceInfo(), /already closed/u);
    provider = undefined;
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("real ProjFS nested cached-item mutation accepts either path separator", async () => {
  const content = Buffer.from("nested cached-item mutation\n");
  const updatePaths = ["folder\\hello.txt", "folder/hello.txt"];
  const results = [];

  for (const updatePath of updatePaths) {
    const current = await fixture();
    let provider;
    try {
      const sourcePath = join(current.backing, "hello.bin");
      const projectedPath = join(current.root, "folder", "hello.txt");
      const entry = fileEntry(content, 0x60);
      await writeFile(sourcePath, content);

      provider = await createProvider({
        root: current.root,
        backing: new FileBackingStore([
          { path: "folder", entry: directoryEntry(0x61) },
          { path: "folder\\hello.txt", entry, sourcePath },
        ]),
      });

      assert.deepEqual(await readFile(projectedPath), content);
      assert.equal((await getOnDiskFileState(projectedPath)).hydratedPlaceholder, true);

      const result = await provider.updateCachedItem(updatePath, {
        ...entry,
        version: version(0x70),
      });
      assert.deepEqual(result, { applied: true });
      results.push(result);

      if (updatePath === "folder/hello.txt") {
        assert.deepEqual(
          await provider.deleteCachedItem("folder/hello.txt"),
          { applied: true },
        );
      }
    } finally {
      await provider?.close();
      await current.cleanup();
    }
  }

  assert.deepEqual(
    results[0],
    results[1],
    "equivalent nested updateCachedItem calls returned different results",
  );
});

test("real ProjFS notifications route asynchronous completion and pre-operation veto", async () => {
  const current = await fixture();
  let provider;
  const diagnostics = diagnosticCollector();
  try {
    const notifications = [];
    let vetoDelete = true;

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      diagnostics: diagnostics.options,
      notifications: {
        mappings: [{
          root: "",
          notifications: ["newFileCreated", "preDelete", "preRename", "fileRenamed"],
        }],
        handler: async (notification) => {
          notifications.push(notification);
          await new Promise((resolve) => setTimeout(resolve, 5));
          if (
            vetoDelete
            && notification.kind === "preDelete"
            && relativeEquals(notification.path, "renamed.txt")
          ) {
            return { hresult: E_ACCESSDENIED };
          }
        },
      },
    });

    const created = join(current.root, "created.txt");
    const renamed = join(current.root, "renamed.txt");
    await runNotificationClient("create", created);
    await waitFor(
      () => notifications.some((event) => event.kind === "newFileCreated"),
      () => diagnostics.message("ProjFS did not deliver NEW_FILE_CREATED"),
    );

    await runNotificationClient("rename", created, renamed);
    await waitFor(
      () => notifications.some((event) => event.kind === "fileRenamed"),
      () => diagnostics.message("ProjFS did not deliver FILE_RENAMED"),
    );

    await assert.rejects(runNotificationClient("unlink", renamed));
    await waitFor(
      () => notifications.some(
        (event) => event.kind === "preDelete" && relativeEquals(event.path, "renamed.txt"),
      ),
      () => diagnostics.message("ProjFS did not deliver PRE_DELETE"),
    );

    vetoDelete = false;
    await runNotificationClient("unlink", renamed);
    await waitFor(
      () => notifications.filter(
        (event) => event.kind === "preDelete" && relativeEquals(event.path, "renamed.txt"),
      ).length >= 2,
      () => diagnostics.message("ProjFS did not deliver the allowed PRE_DELETE retry"),
    );
    assert.equal(provider.getNotificationObservationFailureCount(), 0n);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("real ProjFS callback cancellation tolerates late completion and pending shutdown", async () => {
  const current = await fixture();
  let provider;
  let activeRead;
  const content = Buffer.alloc(256 * 1024, 0x5a);
  const cancelEntry = fileEntry(content, 0x40);
  const shutdownEntry = fileEntry(content, 0x50);
  let mode = "defer-cancel";
  const readStarted = deferred();
  const shutdownStarted = deferred();

  try {
    const backing = new CallbackBackingStore({
      getPlaceholder(path) {
        if (relativeEquals(path, "cancel.bin")) return cancelEntry;
        if (relativeEquals(path, "shutdown.bin")) return shutdownEntry;
        return null;
      },
      enumerateDirectory(path) {
        if (path !== "") return [];
        return [
          { name: "cancel.bin", metadata: cancelEntry.metadata },
          { name: "shutdown.bin", metadata: shutdownEntry.metadata },
        ];
      },
      readFile(request) {
        if (mode === "defer-cancel" && relativeEquals(request.path, "cancel.bin")) {
          mode = "immediate";
          activeRead = { request, completion: deferred() };
          readStarted.resolve();
          return activeRead.completion.promise;
        }
        if (mode === "defer-shutdown" && relativeEquals(request.path, "shutdown.bin")) {
          mode = "shutdown-pending";
          activeRead = { request, completion: deferred() };
          shutdownStarted.resolve();
          return activeRead.completion.promise;
        }
        return sliceRequest(content, request);
      },
    });

    provider = await createProvider({
      root: current.root,
      backing,
      poolThreadCount: 2,
      concurrentThreadCount: 2,
    });

    const cancelPath = join(current.root, "cancel.bin");
    const cancelReader = spawnReader(cancelPath);
    try {
      await timeout(readStarted.promise, "callback-backed hydration did not start");
      assert.equal(cancelReader.exitCode, null);
      await stopChild(cancelReader);
      await new Promise((resolve) => setTimeout(resolve, 100));
      activeRead.completion.resolve(sliceRequest(content, activeRead.request));
      await new Promise((resolve) => setTimeout(resolve, 50));
    } finally {
      await stopChild(cancelReader);
    }

    assert.deepEqual(await readFile(cancelPath), content);

    mode = "defer-shutdown";
    activeRead = undefined;
    const shutdownPath = join(current.root, "shutdown.bin");
    const shutdownReader = spawnReader(shutdownPath);
    try {
      await timeout(shutdownStarted.promise, "shutdown hydration did not enter pending state");
      await timeout(provider.close(), "Provider.close() did not retire pending ProjFS work");
      provider = undefined;
      activeRead.completion.resolve(sliceRequest(content, activeRead.request));
      await new Promise((resolve) => setTimeout(resolve, 50));
    } finally {
      await stopChild(shutdownReader);
    }
  } finally {
    await provider?.close();
    activeRead?.completion.resolve(sliceRequest(content, activeRead.request));
    await current.cleanup();
  }
});
