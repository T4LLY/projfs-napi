import { readFile } from "node:fs/promises";

const path = process.argv[2];
if (!path) {
  throw new Error("read-file-child requires one file path");
}

await readFile(path);
