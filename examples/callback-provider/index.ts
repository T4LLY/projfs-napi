import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  CallbackBackingStore,
  ProjFsError,
  createProvider,
  markDirectoryAsPlaceholder,
  type Entry,
  type FileReadRequest,
} from "../../src/index.js";

const FILE_ATTRIBUTE_ARCHIVE = 0x20;
const projectedPath = "generated.txt";
const content = Buffer.from("hello from a dynamic callback-backed provider\n");

const entry: Entry = {
  metadata: {
    kind: "file",
    fileSize: BigInt(content.byteLength),
    creationTime: 0n,
    lastAccessTime: 0n,
    lastWriteTime: 0n,
    changeTime: 0n,
    fileAttributes: FILE_ATTRIBUTE_ARCHIVE,
  },
  version: {
    providerId: new Uint8Array(128).fill(2),
    contentId: new Uint8Array(128).fill(3),
  },
};

function isProjectedFile(path: string): boolean {
  return path.replaceAll("/", "\\").toLowerCase() === projectedPath;
}

function readRange(request: FileReadRequest): Uint8Array {
  if (!isProjectedFile(request.path)) {
    throw new ProjFsError("notFound", `unknown projected path: ${request.path}`);
  }

  const start = Number(request.byteOffset);
  const end = start + request.length;
  if (!Number.isSafeInteger(start) || start < 0 || end > content.byteLength) {
    throw new ProjFsError("invalidData", "ProjFS requested a range outside the projected file");
  }
  return Uint8Array.from(content.subarray(start, end));
}

async function main(): Promise<void> {
  const workspace = await mkdtemp(join(tmpdir(), "projfs-callback-example-"));
  const root = join(workspace, "root");
  await mkdir(root);

  markDirectoryAsPlaceholder({
    root,
    instanceId: randomBytes(16),
  });

  const provider = await createProvider({
    root,
    backing: new CallbackBackingStore({
      getPlaceholder(path) {
        return isProjectedFile(path) ? entry : null;
      },
      enumerateDirectory(path) {
        if (path !== "") {
          return [];
        }
        return [{ name: projectedPath, metadata: entry.metadata }];
      },
      readFile(request) {
        return readRange(request);
      },
    }),
  });

  try {
    // The projected namespace and bytes exist only in the callbacks above.
    const hydrated = await readFile(join(root, projectedPath));
    process.stdout.write(hydrated);
  } finally {
    await provider.close();
    await rm(workspace, { recursive: true, force: true });
  }
}

await main();
