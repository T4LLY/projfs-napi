import assert from "node:assert/strict";
import { chmod, readFile, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { fixture } from "./integration-helpers.mjs";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) throw new Error("run Windows integration tests through npm run test:windows");
const api = await import(pathToFileURL(publicEntry).href);
const { toNativeMetadata, toNativePlaceholder, toNativeDirectoryEntry } = await import(
  new URL("./entry.js", pathToFileURL(publicEntry)).href
);

const invalidKinds = [
  { name: "missing", present: false },
  { name: "null", present: true, value: null },
  { name: "numeric", present: true, value: 0 },
  { name: "unknown", present: true, value: "not-a-kind" },
];

function metadata(kindValue, present = true, fileSize = 1n) {
  const value = {
    fileSize,
    creationTime: 0n,
    lastAccessTime: 0n,
    lastWriteTime: 0n,
    changeTime: 0n,
    fileAttributes: 0x20,
  };
  if (present) value.kind = kindValue;
  return value;
}

function version(seed = 1) {
  return {
    providerId: new Uint8Array(128).fill(seed),
    contentId: new Uint8Array(128).fill(seed + 1),
  };
}

function entry(kindValue, present = true, fileSize = 1n) {
  return { metadata: metadata(kindValue, present, fileSize), version: version() };
}

function callbackEntry(kind) {
  return entry(kind.value, kind.present);
}

test("metadata discriminants reject missing, null, numeric, and unknown kinds through every converter", () => {
  const accepted = [];
  const converters = [
    ["metadata", (value) => toNativeMetadata(value)],
    ["placeholder", (value) => toNativePlaceholder({ metadata: value, version: version() })],
    ["directory entry", (value) => toNativeDirectoryEntry({ name: "candidate", metadata: value })],
  ];

  for (const kind of invalidKinds) {
    for (const [converterName, convert] of converters) {
      try {
        convert(metadata(kind.value, kind.present));
        accepted.push(`${converterName}:${kind.name}`);
      } catch (error) {
        assert.equal(error?.code, "invalidArgument", `${converterName}:${kind.name}`);
      }
    }
  }
  assert.deepEqual(accepted, [], `invalid kinds were accepted: ${accepted.join(", ")}`);

  const file = toNativeMetadata(metadata("file"));
  const directory = toNativeMetadata(metadata("directory", true, 0n));
  assert.equal(file.isDirectory, false);
  assert.equal(directory.isDirectory, true);
  assert.equal(toNativePlaceholder(entry("file")).metadata.isDirectory, false);
  assert.equal(toNativePlaceholder(entry("directory", true, 0n)).metadata.isDirectory, true);
  assert.equal(toNativeDirectoryEntry({ name: "file", metadata: metadata("file") }).metadata.isDirectory, false);
  assert.equal(
    toNativeDirectoryEntry({ name: "folder", metadata: metadata("directory", true, 0n) }).metadata.isDirectory,
    true,
  );
  assert.throws(
    () => toNativeMetadata(metadata("directory", true, 1n)),
    { code: "invalidArgument", message: "directory fileSize must be 0" },
  );
});

test("invalid callback placeholder kinds are rejected before hydration", async () => {
  const current = await fixture();
  let provider;
  let readFileCalls = 0;
  const kindsServed = new Set();
  try {
    provider = await api.createProvider({
      root: current.root,
      backing: new api.CallbackBackingStore({
        getPlaceholder(path) {
          const kind = invalidKinds.find((candidate) => path.endsWith(candidate.name));
          if (kind) kindsServed.add(kind.name);
          return callbackEntry(kind);
        },
        enumerateDirectory() { return []; },
        readFile() {
          readFileCalls += 1;
          return Uint8Array.of(0x51);
        },
      }),
    });

    for (const kind of invalidKinds) {
      const path = join(current.root, `case-${kind.name}`);
      let actual;
      try {
        actual = await readFile(path);
      } catch {
        actual = undefined;
      }
      assert.equal(actual, undefined, `${kind.name}: callback metadata was accepted${actual ? ` as byte 0x${actual[0].toString(16)}` : ""}`);
      assert.ok(kindsServed.has(kind.name), `${kind.name}: host getPlaceholder was not invoked`);
      assert.equal(readFileCalls, 0, `${kind.name}: invalid metadata reached readFile`);
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("invalid callback enumeration kinds fail without exposing children", async (t) => {
  for (const kind of invalidKinds) {
    await t.test(kind.name, async () => {
      const current = await fixture();
      let provider;
      let servedKind = false;
      let getPlaceholderCalls = 0;
      let readFileCalls = 0;
      try {
        provider = await api.createProvider({
          root: current.root,
          backing: new api.CallbackBackingStore({
            getPlaceholder() {
              getPlaceholderCalls += 1;
              return null;
            },
            enumerateDirectory(path) {
              if (path === "") servedKind = true;
              return [{
                name: `case-${kind.name}`,
                metadata: metadata(kind.value, kind.present, 0n),
              }];
            },
            readFile() {
              readFileCalls += 1;
              return Uint8Array.of(0x51);
            },
          }),
        });

        let names;
        try {
          names = await readdir(current.root);
        } catch {
          names = undefined;
        }
        assert.equal(names, undefined, `${kind.name}: invalid enumeration metadata was accepted`);
        assert.ok(servedKind, `${kind.name}: host enumerateDirectory was not invoked for the root`);
        assert.equal(getPlaceholderCalls, 0, `${kind.name}: enumeration failure unexpectedly requested a placeholder`);
        assert.equal(readFileCalls, 0, `${kind.name}: enumeration failure unexpectedly requested file data`);
      } finally {
        await provider?.close();
        await current.cleanup();
      }
    });
  }
});

test("valid callback file and directory metadata still hydrate and enumerate", async () => {
  const current = await fixture();
  let provider;
  try {
    provider = await api.createProvider({
      root: current.root,
      backing: new api.CallbackBackingStore({
        getPlaceholder(path) {
          if (path.endsWith("good.bin")) return entry("file");
          if (path.endsWith("folder")) return entry("directory", true, 0n);
          return null;
        },
        enumerateDirectory(path) {
          return path === ""
            ? [
              { name: "folder", metadata: metadata("directory", true, 0n) },
              { name: "good.bin", metadata: metadata("file") },
            ]
            : [];
        },
        readFile() { return Uint8Array.of(0x51); },
      }),
    });

    assert.deepEqual((await readdir(current.root)).sort(), ["folder", "good.bin"]);
    assert.deepEqual(await readFile(join(current.root, "good.bin")), Buffer.from([0x51]));
    assert.deepEqual(await readdir(join(current.root, "folder")), []);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("file-backed and versioned backing conversions reject invalid entry kinds", async () => {
  const invalid = entry("not-a-kind", true, 0n);
  const fileFixture = await fixture();
  const fileSource = join(fileFixture.backing, "empty.bin");
  let fileProvider;
  try {
    await writeFile(fileSource, Buffer.alloc(0));
    await chmod(fileSource, 0o444);
    let error;
    try {
      fileProvider = await api.createProvider({
        root: fileFixture.root,
        backing: new api.FileBackingStore([{ path: "bad.bin", entry: invalid, sourcePath: fileSource }]),
      });
    } catch (caught) {
      error = caught;
    }
    assert.equal(error?.code, "invalidArgument", "FileBackingStore accepted invalid metadata.kind");
  } finally {
    await fileProvider?.close();
    await fileFixture.cleanup();
  }

  const versionedFixture = await fixture();
  const versionedSource = join(versionedFixture.backing, "empty.bin");
  let versionedProvider;
  try {
    await writeFile(versionedSource, Buffer.alloc(0));
    await chmod(versionedSource, 0o444);
    let error;
    try {
      versionedProvider = await api.createProvider({
        root: versionedFixture.root,
        backing: new api.VersionedFileBackingStore({
          generation: "one",
          entries: [{ path: "bad.bin", entry: invalid, sourcePath: versionedSource }],
        }),
      });
    } catch (caught) {
      error = caught;
    }
    assert.equal(error?.code, "invalidArgument", "VersionedFileBackingStore accepted invalid metadata.kind");
  } finally {
    await versionedProvider?.close();
    await versionedFixture.cleanup();
  }
});

test("versioned delta and cached-item updates share metadata-kind validation", async () => {
  const current = await fixture();
  const deltaSource = join(current.backing, "empty.bin");
  await writeFile(deltaSource, Buffer.alloc(0));
  await chmod(deltaSource, 0o444);
  const backing = new api.VersionedFileBackingStore({
    generation: "one",
    entries: [],
  });
  let provider;
  let deltaError;
  try {
    provider = await api.createProvider({ root: current.root, backing });

    try {
      backing.applyDelta({
        baseGeneration: "one",
        generation: "two",
        changes: [{
          path: "bad.bin",
          value: { entry: entry("not-a-kind", true, 0n), sourcePath: deltaSource },
        }],
      });
    } catch (error) {
      deltaError = error;
    }
    assert.equal(backing.generation, "one", "invalid metadata must not publish a new generation");
  } finally {
    await provider?.close();
    await current.cleanup();
  }

  const updateFixture = await fixture();
  let updateProvider;
  let readFileCalls = 0;
  let updateError;
  try {
    updateProvider = await api.createProvider({
      root: updateFixture.root,
      backing: new api.CallbackBackingStore({
        getPlaceholder(path) {
          return path.endsWith("good.bin") ? entry("file") : null;
        },
        enumerateDirectory() { return []; },
        readFile() {
          readFileCalls += 1;
          return Uint8Array.of(0x51);
        },
      }),
    });
    assert.deepEqual(await readFile(join(updateFixture.root, "good.bin")), Buffer.from([0x51]));
    try {
      await updateProvider.updateCachedItem("good.bin", entry("not-a-kind", true, 0n));
    } catch (error) {
      updateError = error;
    }
    assert.equal(readFileCalls, 1);
  } finally {
    await updateProvider?.close();
    await updateFixture.cleanup();
  }

  const accepted = [];
  // Public argument conversion fails before the native call, so the error is not wrapped.
  if (deltaError?.code !== "invalidArgument") {
    accepted.push(`VersionedFileBackingStore.applyDelta returned ${deltaError?.code ?? "success"}`);
  }
  if (updateError?.code !== "invalidArgument") {
    accepted.push(`Provider.updateCachedItem returned ${updateError?.code ?? "success"}`);
  }
  assert.deepEqual(accepted, []);
});

test("retained backing entries reject byte coercion and preserve independent copies", async () => {
  const { cloneEntry } = await import(new URL("./entry.js", pathToFileURL(publicEntry)).href);
  const constructors = [
    (value) => new api.FileBackingStore([{ path: "file.bin", entry: value }]),
    (value) => new api.VersionedFileBackingStore({
      generation: "g1", entries: [{ path: "file.bin", entry: value }],
    }),
    cloneEntry,
    toNativePlaceholder,
  ];
  for (const bad of [Array(128).fill(256), Array(128).fill(-1), Array(128).fill(0), new Uint16Array(128), null]) {
    for (const convert of constructors) {
      for (const field of ["providerId", "contentId"]) {
        const value = entry("file");
        value.version[field] = bad;
        assert.throws(() => convert(value), { code: "invalidArgument" });
      }
      assert.throws(() => convert({ ...entry("file"), securityDescriptor: bad }), { code: "invalidArgument" });
      assert.throws(() => convert({
        ...entry("file"), extendedAttributes: [{ name: "example", value: bad }],
      }), { code: "invalidArgument" });
    }
  }
  const original = {
    ...entry("file"),
    extendedAttributes: [{ name: "example", value: Uint8Array.of(7) }],
    securityDescriptor: Uint8Array.of(8),
  };
  const copied = cloneEntry(original);
  original.version.providerId.fill(0);
  original.version.contentId.fill(0);
  original.extendedAttributes[0].value.fill(0);
  original.securityDescriptor.fill(0);
  assert.equal(copied.version.providerId[0], 1);
  assert.equal(copied.version.contentId[0], 2);
  assert.equal(copied.extendedAttributes[0].value[0], 7);
  assert.equal(copied.securityDescriptor[0], 8);
});
