import assert from "node:assert/strict";
import { open, readFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";

import {
  CallbackBackingStore,
  createProvider,
  fileEntry,
  fixture,
  relativeEquals,
  runRead,
} from "./integration-helpers.mjs";

const CALLBACK_TRANSFER_BYTES = 1024 * 1024;

function patternedBuffer(size) {
  const buffer = Buffer.allocUnsafe(size);
  for (let index = 0; index < size; index += 1) {
    buffer[index] = (index * 31 + 17) & 0xff;
  }
  return buffer;
}

function sliceRequest(content, request) {
  const start = Number(request.byteOffset);
  const end = start + request.length;
  assert.ok(Number.isSafeInteger(start));
  assert.ok(end <= content.byteLength);
  return Uint8Array.from(content.subarray(start, end));
}

test("callback hydration aligns writes while allowing the final EOF span to be short", async () => {
  const current = await fixture();
  let provider;
  let content;
  let entry;
  const requests = [];

  try {
    provider = await createProvider({
      root: current.root,
      backing: new CallbackBackingStore({
        getPlaceholder(path) {
          return relativeEquals(path, "tail.bin") ? entry : null;
        },
        enumerateDirectory() {
          return [];
        },
        readFile(request) {
          requests.push({ ...request });
          return sliceRequest(content, request);
        },
      }),
    });

    const alignment = provider.getInstanceInfo().writeAlignment;
    let fileSize = (2 * 1024 * 1024) + 123;
    if (alignment > 1 && fileSize % alignment === 0) fileSize += 1;
    content = patternedBuffer(fileSize);
    entry = fileEntry(content, 0x91);

    let position = Math.max(1, fileSize - 4099);
    if (alignment > 1 && position % alignment === 0) position -= 1;
    const expected = content.subarray(position);
    const actual = Buffer.alloc(expected.byteLength);
    const handle = await open(join(current.root, "tail.bin"), "r");
    try {
      const { bytesRead } = await handle.read(actual, 0, actual.byteLength, position);
      assert.equal(bytesRead, expected.byteLength);
    } finally {
      await handle.close();
    }
    assert.deepEqual(actual, expected);
    assert.ok(requests.length > 0, "tail read did not reach callback-backed hydration");

    let reachedEof = false;
    for (const request of requests) {
      const offset = Number(request.byteOffset);
      const end = offset + request.length;
      assert.equal(offset % alignment, 0, "hydration callback offset was not write-aligned");
      assert.ok(end <= fileSize, "hydration callback exceeded projected EOF");
      if (end === fileSize) {
        reachedEof = true;
      } else {
        assert.equal(
          request.length % alignment,
          0,
          "non-final hydration callback length was not write-aligned",
        );
      }
    }
    assert.equal(reachedEof, true, "tail hydration never reached the exact projected EOF");
    if (alignment > 1) {
      const final = requests.find((request) => Number(request.byteOffset) + request.length === fileSize);
      assert.notEqual(final.length % alignment, 0, "EOF test file unexpectedly ended on alignment");
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("large callback hydration stays bounded and reproduces the complete file", async () => {
  const current = await fixture();
  let provider;
  const content = patternedBuffer((6 * 1024 * 1024) + 257);
  const entry = fileEntry(content, 0x92);
  const requests = [];

  try {
    provider = await createProvider({
      root: current.root,
      backing: new CallbackBackingStore({
        getPlaceholder(path) {
          return relativeEquals(path, "large.bin") ? entry : null;
        },
        enumerateDirectory() {
          return [];
        },
        async readFile(request) {
          requests.push({ ...request });
          await Promise.resolve();
          return sliceRequest(content, request);
        },
      }),
    });

    const actual = await readFile(join(current.root, "large.bin"));
    assert.deepEqual(actual, content);
    assert.ok(requests.length > 0, "large hydration did not reach callback-backed reads");

    const alignment = provider.getInstanceInfo().writeAlignment;
    const maxTransfer = Math.max(CALLBACK_TRANSFER_BYTES, alignment);
    assert.ok(
      requests.every((request) => request.length <= maxTransfer),
      `callback hydration exceeded its private transfer bound of ${maxTransfer} bytes`,
    );
    if (content.byteLength > maxTransfer) {
      assert.ok(requests.length >= 2, "large hydration was not divided into bounded transfers");
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("callback hydration fails closed on short data and host read errors", async () => {
  const current = await fixture();
  let provider;
  const content = patternedBuffer(128 * 1024);
  const entry = fileEntry(content, 0x93);
  let shortReadSeen = false;
  let thrownReadSeen = false;

  try {
    provider = await createProvider({
      root: current.root,
      backing: new CallbackBackingStore({
        getPlaceholder(path) {
          if (relativeEquals(path, "short.bin") || relativeEquals(path, "error.bin")) {
            return entry;
          }
          return null;
        },
        enumerateDirectory() {
          return [];
        },
        readFile(request) {
          if (relativeEquals(request.path, "short.bin")) {
            shortReadSeen = true;
            return new Uint8Array(Math.max(0, request.length - 1));
          }
          if (relativeEquals(request.path, "error.bin")) {
            thrownReadSeen = true;
            throw new Error("intentional backing read failure");
          }
          throw new Error(`unexpected hydration path: ${request.path}`);
        },
      }),
    });

    const shortResult = await runRead(join(current.root, "short.bin"));
    assert.notEqual(shortResult.code, 0, "short callback data unexpectedly hydrated successfully");
    assert.equal(shortReadSeen, true);

    const errorResult = await runRead(join(current.root, "error.bin"));
    assert.notEqual(errorResult.code, 0, "thrown backing error unexpectedly hydrated successfully");
    assert.equal(thrownReadSeen, true);

    assert.ok(provider.getInstanceInfo().writeAlignment > 0, "provider became unusable after read failures");
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
