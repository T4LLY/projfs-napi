import { execFile, spawn } from "node:child_process";
import { access, cp, mkdir, mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const testsDirectory = dirname(fileURLToPath(import.meta.url));
const projectRoot = resolve(testsDirectory, "../..");
const execFileAsync = promisify(execFile);
const measureFileBacking = process.argv.includes("--measure-file-backing");
const measureCallbackDuplicates = process.argv.includes("--measure-callback-duplicates");
const measureFileBackingCaps = process.argv.includes("--measure-file-backing-caps");
const measureVersionedDelta = process.argv.includes("--measure-versioned-delta");
const requireSymlinkPrivilege = process.argv.includes("--require-symlink-privilege");

const selectedModes = [
  measureFileBacking,
  measureCallbackDuplicates,
  measureFileBackingCaps,
  measureVersionedDelta,
  requireSymlinkPrivilege,
].filter(Boolean).length;
if (selectedModes > 1) {
  throw new Error("select only one Windows measurement or strict-verification mode");
}

if (process.platform !== "win32") {
  console.log("ProjFS Windows integration tests require Windows; skipping on this platform.");
  process.exitCode = 0;
} else {
  await assertDevDependencies();
  const symlinkPrivilege = await inspectSymlinkPrivilege();
  if (requireSymlinkPrivilege && symlinkPrivilege !== "enabled") {
    throw new Error(
      `strict symlink verification requires enabled SeCreateSymbolicLinkPrivilege; current state is ${symlinkPrivilege}`,
    );
  }
  const workspace = await mkdtemp(join(tmpdir(), "projfs-windows-integration-"));
  try {
    const npm = npmInvocation();
    await run(npm.command, [...npm.args, "run", "native:build:debug"], projectRoot);

    const sourceOutput = join(workspace, "src");
    const nativeOutput = join(workspace, "native");
    await mkdir(sourceOutput, { recursive: true });
    await mkdir(nativeOutput, { recursive: true });

    const tsc = join(projectRoot, "node_modules", "typescript", "bin", "tsc");
    await run(process.execPath, [
      tsc,
      "-p",
      join(testsDirectory, "tsconfig.json"),
      "--outDir",
      sourceOutput,
    ], projectRoot);

    const nativeBinary = platformNativeBinary();
    await cp(
      join(projectRoot, "native", nativeBinary),
      join(nativeOutput, nativeBinary),
    );

    const tests = measureVersionedDelta
      ? [join(testsDirectory, "versioned-delta.measure.mjs")]
      : measureFileBacking
      ? [join(testsDirectory, "file-backing-contention.measure.mjs")]
      : measureFileBackingCaps
        ? [join(testsDirectory, "file-backing-cap-sweep.measure.mjs")]
        : measureCallbackDuplicates
        ? [join(testsDirectory, "callback-duplicate-enumeration.measure.mjs")]
        : (await readdir(testsDirectory))
        .filter((name) => name.endsWith(".integration.test.mjs"))
        .map((name) => join(testsDirectory, name));
    if (tests.length === 0) {
      throw new Error("no Windows integration tests were found");
    }

    const exitCode = await runForExitCode(
      process.execPath,
      ["--test", "--test-concurrency=1", ...tests],
      projectRoot,
      {
        ...process.env,
        PROJFS_WINDOWS_TEST_ENTRY: join(sourceOutput, "index.js"),
        PROJFS_WINDOWS_SYMLINK_PRIVILEGE: symlinkPrivilege,
      },
    );
    if (exitCode !== 0) {
      process.exitCode = exitCode;
    }
  } finally {
    await rm(workspace, { recursive: true, force: true });
  }
}


async function inspectSymlinkPrivilege() {
  const { stdout } = await execFileAsync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      join(testsDirectory, "run-with-symlink-privilege.ps1"),
      "-StatusOnly",
    ],
    {
      cwd: projectRoot,
      encoding: "utf8",
      windowsHide: true,
      maxBuffer: 1024 * 1024,
    },
  );

  const state = stdout.trim();
  if (!new Set(["absent", "disabled", "enabled"]).has(state)) {
    throw new Error(`unexpected SeCreateSymbolicLinkPrivilege state: ${JSON.stringify(state)}`);
  }
  return state;
}


async function assertDevDependencies() {
  const required = [
    [join(projectRoot, "node_modules", ".bin", "napi.cmd"), "@napi-rs/cli"],
    [join(projectRoot, "node_modules", "typescript", "bin", "tsc"), "typescript"],
  ];

  const missing = [];
  for (const [path, packageName] of required) {
    try {
      await access(path);
    } catch {
      missing.push(packageName);
    }
  }

  if (missing.length > 0) {
    throw new Error(
      `Windows integration tests require installed devDependencies (${missing.join(", ")}); run npm install first`,
    );
  }
}

function npmInvocation() {
  const npmExecPath = process.env.npm_execpath;
  if (!npmExecPath) {
    throw new Error(
      "npm_execpath is unavailable; run the suite through `npm run test:windows`",
    );
  }
  return {
    command: process.execPath,
    args: [npmExecPath],
  };
}

function platformNativeBinary() {
  return `projfs_native.win32-${process.arch}-msvc.node`;
}

async function run(command, args, cwd) {
  const exitCode = await runForExitCode(command, args, cwd, process.env);
  if (exitCode !== 0) {
    throw new Error(`${basename(command)} exited with code ${exitCode}`);
  }
}

function runForExitCode(command, args, cwd, env) {
  return new Promise((resolveExit, reject) => {
    const child = spawn(command, args, {
      cwd,
      env,
      stdio: "inherit",
      windowsHide: true,
    });
    child.once("error", reject);
    child.once("exit", (code, signal) => {
      if (signal !== null) {
        reject(new Error(`${basename(command)} terminated by ${signal}`));
        return;
      }
      resolveExit(code ?? 1);
    });
  });
}
