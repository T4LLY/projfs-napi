import { mkdir } from "node:fs/promises";

const path = process.argv[2];
if (!path) {
  throw new Error("mkdir-child requires one directory path");
}

await mkdir(path);
