import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const inventoryUrl = new URL(
  "../../conformance/projectedfslib-windows-sys-0.61.2.json",
  import.meta.url,
);
const cargoUrl = new URL("../../native/Cargo.toml", import.meta.url);
const packageUrl = new URL("../../package.json", import.meta.url);
const tsconfigUrl = new URL("../../tsconfig.json", import.meta.url);
const nativeLibUrl = new URL("../../native/src/lib.rs", import.meta.url);
const nativeLoaderUrl = new URL("../../src/native.ts", import.meta.url);

const execFileAsync = promisify(execFile);

const requiredVerificationScripts = [
  "typecheck",
  "test:conformance",
  "test:native:unit",
  "test:windows",
];

async function loadInventory() {
  return JSON.parse(await readFile(inventoryUrl, "utf8"));
}

function sortedUniqueNames(entries, label) {
  const names = entries.map(({ name }) => name);
  assert.equal(
    new Set(names).size,
    names.length,
    `${label} inventory names must be unique`,
  );
  return [...names].sort();
}

function extractProjectedFileSystemSurface(source) {
  const functions = [
    ...source.matchAll(/\bfn\s+(Prj[A-Za-z0-9_]+)\s*\(/g),
  ].map((match) => match[1]);
  const callbacks = [
    ...source.matchAll(/\bpub\s+type\s+(PRJ_[A-Z0-9_]+_CB)\s*=/g),
  ].map((match) => match[1]);

  return {
    functions: [...new Set(functions)].sort(),
    callbacks: [...new Set(callbacks)].sort(),
  };
}

async function loadResolvedBindingSurface(inventory) {
  const manifestPath = fileURLToPath(cargoUrl);
  let stdout;
  try {
    ({ stdout } = await execFileAsync(
      "cargo",
      [
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--manifest-path",
        manifestPath,
      ],
      {
        encoding: "utf8",
        maxBuffer: 8 * 1024 * 1024,
        env: { ...process.env, CARGO_TERM_COLOR: "never" },
      },
    ));
  } catch (error) {
    throw new Error(
      "failed to resolve the pinned windows-sys source with cargo metadata",
      { cause: error },
    );
  }

  const metadata = JSON.parse(stdout);
  const matches = metadata.packages.filter(
    (pkg) =>
      pkg.name === inventory.binding.crate &&
      pkg.version === inventory.binding.version,
  );
  assert.equal(
    matches.length,
    1,
    `cargo metadata must resolve exactly one ${inventory.binding.crate} ${inventory.binding.version}`,
  );

  const modulePath = inventory.source.modulePath;
  assert.equal(
    typeof modulePath,
    "string",
    "inventory source.modulePath must identify the generated binding module",
  );
  assert.notEqual(modulePath.trim(), "", "inventory source.modulePath must not be empty");

  const sourcePath = resolve(dirname(matches[0].manifest_path), modulePath);
  const source = await readFile(sourcePath, "utf8");
  assert.match(
    source,
    /\bpub\s+struct\s+PRJ_CALLBACKS\b/,
    `${sourcePath} is not the expected ProjectedFileSystem binding module`,
  );
  assert.match(
    source,
    /\bpub\s+struct\s+PRJ_PLACEHOLDER_INFO\b/,
    `${sourcePath} is not the expected ProjectedFileSystem binding module`,
  );

  const surface = extractProjectedFileSystemSurface(source);
  assert.ok(surface.functions.length > 0, "binding source must expose ProjectedFSLib functions");
  assert.ok(surface.callbacks.length > 0, "binding source must expose provider callback types");
  return { ...surface, sourcePath };
}

function assertExplicitCoverage(entries, label) {
  for (const entry of entries) {
    const hasMapping = typeof entry.mapping === "string" && entry.mapping.length > 0;
    const hasGap = typeof entry.gap === "string" && entry.gap.length > 0;
    assert.notEqual(
      hasMapping,
      hasGap,
      `${label} ${entry.name ?? entry.id} must have exactly one of mapping or gap`,
    );
  }
}

test("inventory is pinned to the Cargo windows-sys baseline", async () => {
  const [inventory, cargo] = await Promise.all([
    loadInventory(),
    readFile(cargoUrl, "utf8"),
  ]);
  assert.equal(inventory.binding.crate, "windows-sys");
  assert.equal(inventory.binding.version, "0.61.2");
  assert.match(
    cargo,
    /windows-sys\s*=\s*\{\s*version\s*=\s*"=0\.61\.2"/,
    "changing the pinned binding requires updating the conformance inventory",
  );
});

test("inventory matches the callable surface derived from the pinned binding source", async () => {
  const inventory = await loadInventory();
  const binding = await loadResolvedBindingSurface(inventory);

  assert.deepEqual(
    sortedUniqueNames(inventory.functions, "function"),
    binding.functions,
    `function inventory must exactly match ${binding.sourcePath}`,
  );
  assert.deepEqual(
    sortedUniqueNames(inventory.callbacks, "callback"),
    binding.callbacks,
    `callback inventory must exactly match ${binding.sourcePath}`,
  );
});

test("every inventoried capability is explicitly mapped or recorded as a gap", async () => {
  const inventory = await loadInventory();
  assertExplicitCoverage(inventory.functions, "function");
  assertExplicitCoverage(inventory.callbacks, "callback");
  assertExplicitCoverage(inventory.capabilityFamilies, "capability family");
});

test("full-surface verification fails while any inventoried SDK capability remains a gap", async () => {
  const inventory = await loadInventory();
  for (const [label, entries] of [
    ["function", inventory.functions],
    ["callback", inventory.callbacks],
    ["capability family", inventory.capabilityFamilies],
  ]) {
    for (const entry of entries) {
      assert.equal(
        "gap" in entry,
        false,
        `${label} ${entry.name ?? entry.id} must be mapped before full-surface conformance passes`,
      );
      assert.equal(typeof entry.mapping, "string");
      assert.notEqual(entry.mapping.length, 0);
    }
  }
});

test("behavioral verification is delegated to executable suites", async () => {
  const [packageJson, tsconfig] = await Promise.all([
    readFile(packageUrl, "utf8").then(JSON.parse),
    readFile(tsconfigUrl, "utf8").then(JSON.parse),
  ]);

  for (const script of requiredVerificationScripts) {
    assert.equal(
      typeof packageJson.scripts?.[script],
      "string",
      `package.json must expose ${script}`,
    );
    assert.notEqual(packageJson.scripts[script].trim(), "", `${script} must not be empty`);
  }

  assert.ok(
    tsconfig.include?.includes("src/**/*.ts"),
    "typecheck must cover the public TypeScript implementation",
  );
  assert.ok(
    tsconfig.include?.includes("tests/**/*.ts"),
    "typecheck must cover TypeScript test support code",
  );
  assert.ok(
    tsconfig.include?.includes("examples/**/*.ts"),
    "typecheck must compile the public examples instead of source-text matching them",
  );
});

test("private TypeScript and Rust native API versions stay synchronized", async () => {
  const [nativeLib, nativeLoader] = await Promise.all([
    readFile(nativeLibUrl, "utf8"),
    readFile(nativeLoaderUrl, "utf8"),
  ]);

  const rustMatch = nativeLib.match(/NATIVE_API_VERSION:\s*u32\s*=\s*(\d+)\s*;/);
  const tsMatch = nativeLoader.match(/NATIVE_API_VERSION\s*=\s*(\d+)\s*;/);
  assert.ok(rustMatch, "Rust native API version constant must be present");
  assert.ok(tsMatch, "TypeScript native API version constant must be present");
  assert.equal(
    rustMatch[1],
    tsMatch[1],
    "changing the private native bridge requires bumping both Rust and TypeScript versions",
  );
});
