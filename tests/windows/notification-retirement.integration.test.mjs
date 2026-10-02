import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  FileBackingStore,
  createProvider,
  markDirectoryAsPlaceholder,
  relativeEquals,
  spawnClient,
  stopChild,
  timeout,
  waitFor,
} from "./integration-helpers.mjs";

// Use the private bridge from the same compiled tree as the public API. The
// node:test file process keeps this constructor interception isolated.
const publicEntry = pathToFileURL(process.env.PROJFS_WINDOWS_TEST_ENTRY);
const { loadNativeBinding } = await import(new URL("./native.js", publicEntry).href);
const readFileChild = fileURLToPath(new URL("./read-file-child.mjs", import.meta.url));

test("provider close retires all three abandoned notifications with the native handler retained", async (t) => {
  const binding = loadNativeBinding();
  const Original = binding.NativeNotificationHandler;
  const parent = await mkdtemp(join(tmpdir(), "projfs-notification-retirement-"));
  const root = join(parent, "root");
  const requests = [];
  const observations = [];
  const children = [];
  // Retain the native handle deliberately: garbage collection must not be what
  // makes stale request IDs disappear from the native pending map.
  const handles = [];
  let provider;

  try {
    // Populate the real file before marking/starting the ProjFS root.
    await mkdir(root);
    const path = join(root, "local.txt");
    await writeFile(path, "preexisting full file\n");
    markDirectoryAsPlaceholder({ root, instanceId: randomBytes(16) });

    binding.NativeNotificationHandler = class extends Original {
      constructor(callback) {
        super((request) => {
          requests.push(request);
          callback(request);
        });
        handles.push(this);
      }
    };

    provider = await createProvider({
      root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["fileOpened"] }],
        handler(notification) {
          observations.push(notification);
          return new Promise(() => {});
        },
      },
    });
    assert.equal(handles.length, 1, "one provider must use one intercepted native handler");

    for (let index = 0; index < 3; index += 1) {
      const reader = spawnClient(readFileChild, path);
      children.push(reader.child);
      let spawnError;
      reader.child.on("error", (error) => { spawnError = error; });

      await waitFor(() => {
        if (spawnError) throw spawnError;
        assert.equal(reader.child.exitCode, null, reader.stderr() || "reader exited before abandonment");
        assert.equal(reader.child.signalCode, null, "reader was terminated before abandonment");
        return requests.some(
          (request) => request.kind === "FileOpened"
            && relativeEquals(request.path, "local.txt")
            && request.triggeringProcessId === reader.child.pid,
        ) && observations.some(
          (notification) => notification.kind === "fileOpened"
            && relativeEquals(notification.path, "local.txt")
            && notification.triggeringProcessId === reader.child.pid,
        );
      }, `reader ${index + 1} did not reach the never-settling fileOpened handler`);

      await stopChild(reader.child);
      assert.ok(
        reader.child.exitCode !== null || reader.child.signalCode !== null,
        "abandoned filesystem client must be reaped before provider close",
      );
    }

    assert.equal(requests.length, 3, "all three native requests must belong to the same provider");
    assert.equal(observations.length, 3, "the intercepted callback must forward every notification");
    const requestIds = requests.map((request) => request.requestId);
    assert.equal(new Set(requestIds).size, 3, "abandoned notifications must have distinct IDs");
    for (const requestId of requestIds) {
      assert.equal(typeof requestId, "bigint");
      assert.ok(requestId > 0n);
    }

    await timeout(provider.close(), "provider close waited for never-settling notification handlers");

    // Do not resolve before close or retry a leaked completion: the first late
    // resolution of every captured ID must reject without consuming an entry.
    for (const requestId of requestIds) {
      const message = `unknown or already completed notification request id ${requestId}`;
      assert.throws(
        () => handles[0].resolveNotification(requestId, { hresult: 0, notifications: [] }),
        { message },
        `first late resolution of request ${requestId} was accepted after provider close`,
      );
      t.diagnostic(`first late resolveNotification(${requestId}) rejected: ${message}`);
    }
  } finally {
    binding.NativeNotificationHandler = Original;
    try {
      await timeout(provider?.close(), "provider cleanup did not finish");
    } finally {
      try {
        await Promise.all(children.filter((child) => child.pid !== undefined).map(stopChild));
      } finally {
        await rm(parent, { recursive: true, force: true });
      }
    }
  }
});
