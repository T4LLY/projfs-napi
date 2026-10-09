import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import {
  lstat,
  readFile,
  readdir,
  readlink,
  stat,
  writeFile,
} from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";
import { test } from "node:test";

import {
  FileBackingStore,
  createProvider,
  fileEntry,
  fixture,
  relativeEquals,
  runNotificationClient,
  waitFor,
} from "./integration-helpers.mjs";

const execFileAsync = promisify(execFile);
const E_ACCESSDENIED = -2147024891;
const E_NOT_SUPPORTED = -2147024846;

const PLACEHOLDER_DIAGNOSTIC_STAGES = new Set([
  "nativeCallbackEntered",
  "providerRuntimeEntered",
  "nativeCallbackReturned",
]);

function diagnosticOptions(events) {
  return {
    handler(event) {
      events.push(event);
    },
  };
}

async function reportPlaceholderFailure(t, events, relativePath, error) {
  // Diagnostic delivery crosses the native ThreadsafeFunction boundary. Give the
  // final NativeCallbackReturned event one event-loop turn to arrive before
  // printing the trace; this helper must not alter the provider result itself.
  await new Promise((resolve) => setTimeout(resolve, 20));

  const trace = events
    .filter((event) =>
      event.operation === "getPlaceholderInfo"
      && PLACEHOLDER_DIAGNOSTIC_STAGES.has(event.stage)
      && relativeEquals(event.path, relativePath))
    .slice()
    .sort((left, right) => left.sequence < right.sequence ? -1 : left.sequence > right.sequence ? 1 : 0)
    .map((event) => JSON.stringify(event, (_, value) =>
      typeof value === "bigint" ? value.toString() : value))
    .join("\n");

  t.diagnostic(
    `getPlaceholderInfo diagnostics for ${relativePath}:`
      + `${trace ? `\n${trace}` : " <none>"}`
      + `\noriginal error: ${error instanceof Error ? `${error.name}: ${error.message}` : String(error)}`,
  );
}

async function runPowerShell(script, extraEnv = {}) {
  const { stdout } = await execFileAsync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script],
    {
      encoding: "utf8",
      env: Object.fromEntries(
        Object.entries({ ...process.env, ...extraEnv })
          .filter(([key]) => key.toLowerCase() !== "psmodulepath"),
      ),
      windowsHide: true,
      maxBuffer: 1024 * 1024,
    },
  );
  return stdout.trim();
}

async function currentUserFullControlDescriptor() {
  const encoded = await runPowerShell(`
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $sddl = "O:$sid" + "G:$sid" + "D:P(A;;FA;;;WD)"
    $descriptor = [System.Security.AccessControl.RawSecurityDescriptor]::new($sddl)
    $bytes = New-Object byte[] $descriptor.BinaryLength
    $descriptor.GetBinaryForm($bytes, 0)
    [Convert]::ToBase64String($bytes)
  `);
  return Uint8Array.from(Buffer.from(encoded, "base64"));
}

async function assertEveryoneHasFullControl(path) {
  await runPowerShell(`
    Import-Module Microsoft.PowerShell.Security -ErrorAction Stop
    $acl = Get-Acl -LiteralPath $env:PROJFS_TEST_PATH
    $world = 'S-1-1-0'
    $full = [System.Security.AccessControl.FileSystemRights]::FullControl
    $matches = @($acl.Access | Where-Object {
      try {
        $sid = $_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value
        $sid -eq $world -and
          $_.AccessControlType -eq [System.Security.AccessControl.AccessControlType]::Allow -and
          (($_.FileSystemRights -band $full) -eq $full)
      } catch {
        $false
      }
    })
    if ($matches.Count -eq 0) {
      throw "projected file did not retain the supplied Everyone/FullControl DACL"
    }
  `, { PROJFS_TEST_PATH: path });
}

const symlinkPrivilegeState = process.env.PROJFS_WINDOWS_SYMLINK_PRIVILEGE ?? "unknown";

test("projected symlink preserves its target through enumeration and placeholder creation", {
  skip: symlinkPrivilegeState === "enabled"
    ? false
    : `requires enabled SeCreateSymbolicLinkPrivilege (state: ${symlinkPrivilegeState})`,
}, async (t) => {
  const current = await fixture();
  let provider;
  const diagnostics = [];
  const targetContent = Buffer.from("symlink target content\n");
  const targetSource = join(current.backing, "symlink-target.bin");

  try {
    await writeFile(targetSource, targetContent);
    const linkEntry = fileEntry(Buffer.alloc(0), 0x81);
    linkEntry.symlinkTarget = "target.txt";

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([
        {
          path: "target.txt",
          entry: fileEntry(targetContent, 0x80),
          sourcePath: targetSource,
        },
        { path: "link.txt", entry: linkEntry },
      ]),
      diagnostics: diagnosticOptions(diagnostics),
    });

    const names = await readdir(current.root);
    assert.ok(names.includes("link.txt"));
    assert.ok(names.includes("target.txt"));

    const linkPath = join(current.root, "link.txt");
    try {
      assert.equal((await lstat(linkPath)).isSymbolicLink(), true);
      assert.equal(relativeEquals(await readlink(linkPath), "target.txt"), true);
      assert.deepEqual(await readFile(linkPath), targetContent);
    } catch (error) {
      await reportPlaceholderFailure(t, diagnostics, "link.txt", error);
      throw error;
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("projected placeholder exposes extended attributes to Windows", async () => {
  const current = await fixture();
  let provider;
  const sourcePath = join(current.backing, "ea.bin");

  try {
    await writeFile(sourcePath, Buffer.alloc(0));
    const entry = fileEntry(Buffer.alloc(0), 0x82);
    entry.extendedAttributes = [
      { name: "PROJFS_ALPHA", value: Uint8Array.from([0x10, 0x20, 0x30]) },
      { name: "PROJFS_BETA", value: Uint8Array.from([0x41, 0x42, 0x43]) },
    ];

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([{ path: "ea.txt", entry, sourcePath }]),
    });

    const path = join(current.root, "ea.txt");
    await stat(path);
    const { stdout } = await execFileAsync("fsutil.exe", ["file", "queryEA", path], {
      encoding: "utf8",
      windowsHide: true,
      maxBuffer: 1024 * 1024,
    });
    const output = stdout.toUpperCase();
    assert.match(output, /PROJFS_ALPHA/u);
    assert.match(output, /PROJFS_BETA/u);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("projected placeholder applies security descriptors across destination-path alignment", async (t) => {
  const current = await fixture();
  let provider;
  const diagnostics = [];
  const sourcePath = join(current.backing, "security.bin");
  const relativePaths = [
    "security-even-path.txt",
    "security-odd-path.txt",
  ];

  try {
    await writeFile(sourcePath, Buffer.alloc(0));
    const entry = fileEntry(Buffer.alloc(0), 0x83);
    entry.securityDescriptor = await currentUserFullControlDescriptor();

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore(relativePaths.map((path) => ({ path, entry, sourcePath }))),
      diagnostics: diagnosticOptions(diagnostics),
    });

    for (const relativePath of relativePaths) {
      const path = join(current.root, relativePath);
      try {
        await stat(path);
        await assertEveryoneHasFullControl(path);
        assert.deepEqual(await provider.updateCachedItem(relativePath, entry), { applied: true });
        await assertEveryoneHasFullControl(path);
      } catch (error) {
        await reportPlaceholderFailure(t, diagnostics, relativePath, error);
        throw error;
      }
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("verified Windows runtime rejects projected alternate data stream metadata", async () => {
  const current = await fixture();
  let provider;
  const diagnostics = [];
  const sourcePath = join(current.backing, "streams.bin");

  try {
    await writeFile(sourcePath, Buffer.alloc(0));
    const entry = fileEntry(Buffer.alloc(0), 0x84);
    entry.alternateDataStreams = [
      { name: "metadata", size: 7n, allocationSize: 4096n },
      { name: "preview", size: 13n, allocationSize: 4096n },
    ];

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([{ path: "streams.txt", entry, sourcePath }]),
      diagnostics: diagnosticOptions(diagnostics),
    });

    await assert.rejects(
      stat(join(current.root, "streams.txt")),
      (error) => error?.code === "ENOTSUP",
    );

    await waitFor(
      () => diagnostics.some((event) =>
        event.stage === "nativeCallbackReturned"
        && event.operation === "getPlaceholderInfo"
        && relativeEquals(event.path, "streams.txt")
        && event.hresult === E_NOT_SUPPORTED),
      "ProjFS did not report ERROR_NOT_SUPPORTED for projected alternate data streams",
    );

    const returned = diagnostics.filter((event) =>
      event.stage === "nativeCallbackReturned"
      && event.operation === "getPlaceholderInfo"
      && relativeEquals(event.path, "streams.txt"));
    assert.ok(returned.length > 0);
    for (const event of returned) {
      assert.equal(event.hresult, E_NOT_SUPPORTED);
    }
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("hardlink notifications veto pre-set and report the successful creation", async () => {
  const current = await fixture();
  let provider;
  const notifications = [];
  let vetoNext = true;

  try {
    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([]),
      notifications: {
        mappings: [{ root: "", notifications: ["preSetHardlink", "hardlinkCreated"] }],
        handler(notification) {
          notifications.push(notification);
          if (notification.kind === "preSetHardlink" && vetoNext) {
            vetoNext = false;
            return { hresult: E_ACCESSDENIED };
          }
        },
      },
    });

    const source = join(current.root, "source.txt");
    const blocked = join(current.root, "blocked-link.txt");
    const linked = join(current.root, "linked.txt");
    await runNotificationClient("create", source);

    await assert.rejects(runNotificationClient("link", source, blocked));
    await assert.rejects(stat(blocked));
    await waitFor(
      () => notifications.some((event) => event.kind === "preSetHardlink"),
      "ProjFS did not deliver PRE_SET_HARDLINK",
    );

    await runNotificationClient("link", source, linked);
    await waitFor(
      () => notifications.some((event) => event.kind === "hardlinkCreated"),
      "ProjFS did not deliver HARDLINK_CREATED",
    );

    const sourceStat = await stat(source, { bigint: true });
    const linkedStat = await stat(linked, { bigint: true });
    assert.equal(sourceStat.ino, linkedStat.ino);
    assert.ok(sourceStat.nlink >= 2n);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});
