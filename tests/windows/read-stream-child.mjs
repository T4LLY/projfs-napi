import { open } from "node:fs/promises";

const path = process.argv[2];
if (!path) {
  throw new Error("read-stream-child requires one file path");
}

const READ_CHUNK_BYTES = 8 * 1024 * 1024;
const handle = await open(path, "r");
const buffer = Buffer.alloc(READ_CHUNK_BYTES);
try {
  let position = 0;
  for (;;) {
    const { bytesRead } = await handle.read(buffer, 0, buffer.byteLength, position);
    if (bytesRead === 0) break;
    position += bytesRead;
  }
} finally {
  await handle.close();
}
