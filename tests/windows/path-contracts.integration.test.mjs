import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("run Windows integration tests through npm run test:windows");
}

const {
  FileBackingStore,
  createProvider,
  getOnDiskFileState,
  markDirectoryAsPlaceholder,
} = await import(pathToFileURL(publicEntry).href);

function invalidArgument(error) {
  return error?.code === "invalidArgument";
}

function fileEntry() {
  return {
    metadata: {
      kind: "file",
      fileSize: 0n,
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: 0x20,
    },
    version: {
      providerId: new Uint8Array(128),
      contentId: new Uint8Array(128),
    },
  };
}

test("public APIs enforce full-path and provider-relative path contracts", async () => {
  const backing = new FileBackingStore([]);
  const fullUnusedRoot = join(tmpdir(), "projfs-unused-root");

  assert.throws(
    () => markDirectoryAsPlaceholder({ root: "relative-root", instanceId: randomBytes(16) }),
    invalidArgument,
  );
  assert.throws(
    () => markDirectoryAsPlaceholder({
      root: fullUnusedRoot,
      targetPath: "relative-target",
      instanceId: randomBytes(16),
    }),
    invalidArgument,
  );
  await assert.rejects(
    createProvider({ root: "relative-root", backing }),
    invalidArgument,
  );
  await assert.rejects(getOnDiskFileState("relative-item"), invalidArgument);

  const parent = await mkdtemp(join(tmpdir(), "projfs-path-contracts-"));
  const root = join(parent, "root");
  let provider;
  try {
    await mkdir(root);
    markDirectoryAsPlaceholder({ root, instanceId: randomBytes(16) });
    provider = await createProvider({ root, backing });

    await assert.rejects(
      provider.updateCachedItem(join(root, "absolute.txt"), fileEntry()),
      invalidArgument,
    );
    await assert.rejects(
      provider.updateCachedItem("..\\escape.txt", fileEntry()),
      invalidArgument,
    );
    await assert.rejects(
      provider.deleteCachedItem(".\\child.txt"),
      invalidArgument,
    );
    await assert.rejects(
      provider.deleteCachedItem("C:drive-relative.txt"),
      invalidArgument,
    );
  } finally {
    await provider?.close();
    await rm(parent, { recursive: true, force: true });
  }
});
