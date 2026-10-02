import assert from "node:assert/strict";
import { stat } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";

import {
  FileBackingStore,
  createProvider,
  fixture,
  relativeEquals,
  runMkdir,
  runNotificationClient,
  waitFor,
} from "./integration-helpers.mjs";

test("nested mappings override ancestors and async mask updates affect the created item", async () => {
  const current = await fixture();
  let provider;
  const notifications = [];

  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [
          { root: "", notifications: ["newFileCreated"] },
          { root: "nested", notifications: ["preDelete"] },
        ],
        async handler(notification) {
          notifications.push(notification);
          if (
            notification.kind === "newFileCreated"
            && relativeEquals(notification.path, "mask.txt")
          ) {
            await new Promise((resolve) => setTimeout(resolve, 5));
            return { notificationMask: ["preDelete"] };
          }
        },
      },
    });

    const nested = join(current.root, "nested");
    const nestedFile = join(nested, "scoped.txt");
    await runMkdir(nested);
    await runNotificationClient("create", nestedFile);
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(
      notifications.some(
        (event) => event.kind === "newFileCreated"
          && relativeEquals(event.path, "nested\\scoped.txt"),
      ),
      false,
      "ancestor mapping leaked NEW_FILE_CREATED into the nested override",
    );
    await runNotificationClient("unlink", nestedFile);
    await waitFor(
      () => notifications.some(
        (event) => event.kind === "preDelete"
          && relativeEquals(event.path, "nested\\scoped.txt"),
      ),
      "nested PRE_DELETE mapping was not applied",
    );

    const maskPath = join(current.root, "mask.txt");
    await runNotificationClient("create", maskPath);
    await waitFor(
      () => notifications.some(
        (event) => event.kind === "newFileCreated" && relativeEquals(event.path, "mask.txt"),
      ),
      "root NEW_FILE_CREATED notification was not delivered",
    );
    await runNotificationClient("unlink", maskPath);
    await waitFor(
      () => notifications.some(
        (event) => event.kind === "preDelete" && relativeEquals(event.path, "mask.txt"),
      ),
      "async per-item notification-mask update did not enable PRE_DELETE",
    );
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("rejected notification handler vetoes the operation without destabilizing the provider", async () => {
  const current = await fixture();
  let provider;

  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["preDelete"] }],
        async handler(notification) {
          if (notification.kind === "preDelete") {
            throw new Error("intentional notification failure");
          }
        },
      },
    });

    assert.equal(provider.getNotificationObservationFailureCount(), 0n);
    const path = join(current.root, "reject.txt");
    await runNotificationClient("create", path);
    await assert.rejects(runNotificationClient("unlink", path));
    assert.equal((await stat(path)).isFile(), true);
    assert.equal(provider.getNotificationObservationFailureCount(), 1n);
    assert.ok(provider.getInstanceInfo().writeAlignment > 0);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("unsupported pre-delete mask update fails the operation and counts the invalid response", async () => {
  const current = await fixture();
  let provider;
  const path = join(current.root, "unsupported-mask.txt");

  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["preDelete"] }],
        handler() {
          return { notificationMask: ["preDelete"] };
        },
      },
    });

    await runNotificationClient("create", path);
    await assert.rejects(runNotificationClient("unlink", path), /EINVAL/u);
    assert.equal((await stat(path)).isFile(), true, "unsupported mask update unexpectedly deleted the file");
    assert.ok(
      provider.getNotificationObservationFailureCount() >= 1n,
      "unsupported mask update did not advance the observation-failure count",
    );
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("intentional failing HRESULT alone does not count as an observation failure", async () => {
  const current = await fixture();
  let provider;
  const path = join(current.root, "intentional-veto.txt");

  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["preDelete"] }],
        handler() {
          return { hresult: -2147467259 };
        },
      },
    });

    await runNotificationClient("create", path);
    await assert.rejects(runNotificationClient("unlink", path));
    assert.equal((await stat(path)).isFile(), true, "failing HRESULT did not veto deletion");
    assert.equal(provider.getNotificationObservationFailureCount(), 0n);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
