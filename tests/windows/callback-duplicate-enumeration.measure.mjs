import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { test } from "node:test";

import {
  CallbackBackingStore,
  FILE_ATTRIBUTE_ARCHIVE,
  createProvider,
  fixture,
  relativeEquals,
} from "./integration-helpers.mjs";

function entry(name) {
  return {
    name,
    metadata: {
      kind: "file",
      fileSize: 0n,
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: FILE_ATTRIBUTE_ARCHIVE,
    },
  };
}

test("measure callback enumeration with case-insensitive duplicate names", async (context) => {
  const current = await fixture();
  let provider;
  let enumerateCalls = 0;
  const requestedPaths = [];

  try {
    provider = await createProvider({
      root: current.root,
      backing: new CallbackBackingStore({
        getPlaceholder() {
          return null;
        },
        enumerateDirectory(path) {
          enumerateCalls += 1;
          requestedPaths.push(path);
          if (!relativeEquals(path, "")) return [];
          return [
            entry("duplicate.txt"),
            entry("DUPLICATE.TXT"),
            entry("unique.txt"),
          ];
        },
        readFile() {
          throw new Error("readFile is not expected during directory enumeration measurement");
        },
      }),
    });

    let result;
    try {
      const names = await readdir(current.root);
      result = {
        outcome: "success",
        names,
        duplicateCaseFoldCount: names.filter(
          (name) => name.toLowerCase() === "duplicate.txt",
        ).length,
      };
    } catch (error) {
      result = {
        outcome: "error",
        code: typeof error === "object" && error !== null && "code" in error
          ? String(error.code)
          : null,
        message: error instanceof Error ? error.message : String(error),
      };
    }

    assert.ok(enumerateCalls > 0, "Windows did not invoke callback enumeration");
    context.diagnostic(`CALLBACK_DUPLICATE_ENUMERATION ${JSON.stringify({
      enumerateCalls,
      requestedPaths,
      ...result,
    })}`);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
