import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { fixture } from "./integration-helpers.mjs";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) throw new Error("run Windows integration tests through npm run test:windows");
const { CallbackBackingStore, createProvider } = await import(pathToFileURL(publicEntry).href);

function validEntry() {
  return {
    name: "child",
    metadata: {
      kind: "file",
      fileSize: 0n,
      creationTime: 0n,
      lastAccessTime: 0n,
      lastWriteTime: 0n,
      changeTime: 0n,
      fileAttributes: 0x20,
    },
  };
}

const malformedResults = [
  { name: "plain object without length", value: () => ({}) },
  { name: "numeric scalar", value: () => 0 },
  { name: "boolean scalar", value: () => false },
  { name: "null", value: () => null },
  { name: "undefined", value: () => undefined },
  { name: "array-like without length", value: () => ({ 0: validEntry() }) },
  { name: "zero-length array-like", value: () => ({ 0: validEntry(), length: 0 }) },
  { name: "entry-shaped array-like", value: () => ({ 0: validEntry(), length: 1 }) },
  { name: "sparse array", value: () => new Array(1) },
];

test("enumerateDirectory rejects non-arrays and preserves sync/promise array results", async (t) => {
  async function verifyCase(name, resultFactory, asynchronous, expectedNames) {
    const current = await fixture();
    let provider;
    let callbackCalls = 0;
    let servedRoot = false;
    let receiverPreserved = false;
    let callbacks;
    callbacks = {
      getPlaceholder() { return null; },
      enumerateDirectory(path) {
        callbackCalls += 1;
        servedRoot ||= path === "";
        receiverPreserved ||= this === callbacks;
        const result = resultFactory();
        return asynchronous ? Promise.resolve(result) : result;
      },
      readFile() { return new Uint8Array(); },
    };

    try {
      provider = await createProvider({
        root: current.root,
        backing: new CallbackBackingStore(callbacks),
      });

      let names;
      let failure;
      try {
        names = await readdir(current.root);
      } catch (error) {
        failure = error;
      }
      assert.ok(callbackCalls > 0, `${name}: enumerateDirectory was not invoked`);
      assert.ok(servedRoot, `${name}: callback did not serve the root enumeration`);
      assert.ok(receiverPreserved, `${name}: enumerateDirectory method receiver was not preserved`);
      if (expectedNames === undefined) {
        assert.ok(failure, `${name}: malformed enumeration result was accepted as ${JSON.stringify(names)}`);
      } else {
        assert.equal(failure, undefined, `${name}: valid array enumeration failed: ${failure?.message}`);
        assert.deepEqual(names, expectedNames, `${name}: array result was not preserved`);
      }
    } finally {
      await provider?.close();
      await current.cleanup();
    }
  }

  for (const result of malformedResults) {
    for (const asynchronous of [false, true]) {
      const timing = asynchronous ? "promise" : "synchronous";
      await t.test(`${result.name} (${timing})`, () =>
        verifyCase(result.name, result.value, asynchronous, undefined));
    }
  }

  for (const [name, resultFactory, expectedNames] of [
    ["empty array", () => [], []],
    ["one-entry array", () => [validEntry()], ["child"]],
  ]) {
    for (const asynchronous of [false, true]) {
      const timing = asynchronous ? "promise" : "synchronous";
      await t.test(`${name} (${timing})`, () =>
        verifyCase(name, resultFactory, asynchronous, expectedNames));
    }
  }
});
