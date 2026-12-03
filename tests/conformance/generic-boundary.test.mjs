import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { extname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const repositoryRoot = fileURLToPath(new URL("../../", import.meta.url));
const packageUrl = new URL("../../package.json", import.meta.url);
const cargoUrl = new URL("../../native/Cargo.toml", import.meta.url);

const dependencySections = [
  "dependencies",
  "devDependencies",
  "optionalDependencies",
  "peerDependencies",
];

const forbiddenDomainPatterns = [
  /\bdemand-runtime\b/i,
  /\bdemand_runtime\b/i,
  /\bLogicalBaseline\b/,
  /\bCanonicalRevision\b/,
  /\bWorkspacePath\b/,
  /\bMaterializationLease\b/,
];

async function sourceFiles(relativeRoot, extensions) {
  const files = [];
  async function walk(relativeDirectory) {
    const directory = join(repositoryRoot, relativeDirectory);
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const relativePath = join(relativeDirectory, entry.name);
      if (entry.isDirectory()) {
        await walk(relativePath);
      } else if (extensions.has(extname(entry.name))) {
        files.push(relativePath);
      }
    }
  }
  await walk(relativeRoot);
  return files.sort();
}

async function assertFilesExcludePatterns(files, patterns, label) {
  for (const relativePath of files) {
    const source = await readFile(join(repositoryRoot, relativePath), "utf8");
    for (const pattern of patterns) {
      assert.doesNotMatch(
        source,
        pattern,
        `${label} must not contain ${pattern}: ${relativePath}`,
      );
    }
  }
}

test("package manifests remain independent from demand-runtime", async () => {
  const [packageJson, cargo] = await Promise.all([
    readFile(packageUrl, "utf8").then(JSON.parse),
    readFile(cargoUrl, "utf8"),
  ]);

  for (const section of dependencySections) {
    for (const dependency of Object.keys(packageJson[section] ?? {})) {
      assert.doesNotMatch(
        dependency,
        /demand[-_]runtime/i,
        `${section} must not depend on demand-runtime`,
      );
    }
  }
  assert.doesNotMatch(
    cargo,
    /\bdemand[-_]runtime\b/i,
    "native Cargo dependencies must not depend on demand-runtime",
  );
});

test("production source excludes known demand-runtime domain types", async () => {
  const files = [
    ...(await sourceFiles("src", new Set([".ts"]))),
    ...(await sourceFiles("native/src", new Set([".rs"]))),
  ];
  await assertFilesExcludePatterns(
    files,
    forbiddenDomainPatterns,
    "generic package source",
  );
});

test("Windows adapter does not depend on the diagnostics domain", async () => {
  const files = await sourceFiles("native/src/windows", new Set([".rs"]));
  await assertFilesExcludePatterns(
    files,
    [
      /(?:crate|super(?:::\s*super)*)::diagnostics\b/,
      /\buse\s+crate::\{[^;]*\bdiagnostics(?:\s|::|,)/s,
    ],
    "Windows adapter source",
  );
});

test("Rust provider core does not depend on the N-API adapter", async () => {
  const coreRoots = ["backing", "namespace", "notification", "provider", "windows"];
  const files = [
    "native/src/executor.rs",
    ...(
      await Promise.all(
        coreRoots.map((root) =>
          sourceFiles(`native/src/${root}`, new Set([".rs"])),
        ),
      )
    ).flat(),
  ];
  const napiDependencyPatterns = [
    /\bcrate::napi\b/,
    /\bnapi::/,
    /\bnapi_derive::/,
    /\b(?:use|extern\s+crate)\s+napi(?:_derive)?\b/m,
  ];
  await assertFilesExcludePatterns(
    files,
    napiDependencyPatterns,
    "Rust provider/core source",
  );
});

test("public examples stay on the public TypeScript boundary", async () => {
  const files = await sourceFiles("examples", new Set([".ts"]));
  const privateBoundaryPatterns = [
    /(?:^|["'])[^"']*src\/native(?:\.js)?["']/m,
    /(?:^|["'])[^"']*native\/index(?:\.js)?["']/m,
    /\bdemand[-_]runtime\b/i,
  ];
  await assertFilesExcludePatterns(
    files,
    privateBoundaryPatterns,
    "public example source",
  );
});

test("published package exposes built TypeScript and native addon artifacts", async () => {
  const packageJson = JSON.parse(await readFile(packageUrl, "utf8"));
  const packageLock = JSON.parse(await readFile(new URL("../../package-lock.json", import.meta.url), "utf8"));
  assert.equal(packageJson.name, "@t4lly/projfs-napi");
  assert.equal(packageLock.name, packageJson.name);
  assert.equal(packageLock.packages[""].name, packageJson.name);
  assert.equal(packageLock.version, packageJson.version);
  assert.equal(packageLock.packages[""].version, packageJson.version);
  const cargo = await readFile(cargoUrl, "utf8");
  const cargoLock = await readFile(new URL("../../native/Cargo.lock", import.meta.url), "utf8");
  const loader = await readFile(new URL("../../src/native.ts", import.meta.url), "utf8");
  assert.equal(cargo.match(/^version = "([^"]+)"/m)?.[1], packageJson.version);
  assert.equal(cargoLock.match(/name = "projfs-native"\s+version = "([^"]+)"/)?.[1], packageJson.version);
  assert.equal(loader.match(/NATIVE_PACKAGE_VERSION = "([^"]+)"/)?.[1], packageJson.version);
  assert.deepEqual(packageJson.os, ["win32"]);
  assert.deepEqual(packageJson.cpu, ["x64"]);
  assert.deepEqual(packageLock.packages[""].os, packageJson.os);
  assert.deepEqual(packageLock.packages[""].cpu, packageJson.cpu);
  assert.notEqual(packageJson.private, true);
  assert.equal(packageJson.types, "./dist/index.d.ts");
  assert.equal(packageJson.exports?.["."]?.import, "./dist/index.js");
  assert.ok(packageJson.files.includes("dist/"));
  assert.ok(packageJson.files.includes("native/*.node"));
});

test("versioned file backing remains generic and distinct from static backing", async () => {
  const indexSource = await readFile(join(repositoryRoot, "src/index.ts"), "utf8");
  const versionedSource = await readFile(join(repositoryRoot, "src/versioned-file-backing-store.ts"), "utf8");
  assert.match(indexSource, /VersionedFileBackingStore/);
  assert.match(versionedSource, /baseGeneration/);
  assert.match(versionedSource, /generation/);
  assert.doesNotMatch(versionedSource, /canonical|publication|baseline|demand/i);
});
