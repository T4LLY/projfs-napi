import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  FileBackingStore,
  createProvider,
  markDirectoryAsPlaceholder,
  type Entry,
} from "../../src/index.js";

const FILE_ATTRIBUTE_ARCHIVE = 0x20;

function version(seed: number) {
  return {
    providerId: new Uint8Array(128).fill(seed),
    contentId: new Uint8Array(128).fill((seed + 1) & 0xff),
  };
}

function fileEntry(size: number): Entry {
  return {
    metadata: {
      kind: "file",
      fileSize: BigInt(size),
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: FILE_ATTRIBUTE_ARCHIVE,
    },
    version: version(1),
  };
}

async function main(): Promise<void> {
  const workspace = await mkdtemp(join(tmpdir(), "projfs-file-backed-example-"));
  const root = join(workspace, "root");
  const backingDirectory = join(workspace, "backing");
  const sourcePath = join(backingDirectory, "hello.txt");
  const content = Buffer.from("hello from native file-backed ProjFS hydration\n");

  await mkdir(root);
  await mkdir(backingDirectory);
  await writeFile(sourcePath, content);

  markDirectoryAsPlaceholder({
    root,
    instanceId: randomBytes(16),
  });

  const provider = await createProvider({
    root,
    backing: new FileBackingStore([
      {
        path: "hello.txt",
        entry: fileEntry(content.byteLength),
        sourcePath,
      },
    ]),
  });

  try {
    // This ordinary filesystem read causes ProjFS hydration. The package reads
    // sourcePath in native Rust; there is no JavaScript content callback.
    const hydrated = await readFile(join(root, "hello.txt"));
    process.stdout.write(hydrated);
  } finally {
    await provider.close();
    await rm(workspace, { recursive: true, force: true });
  }
}

await main();
