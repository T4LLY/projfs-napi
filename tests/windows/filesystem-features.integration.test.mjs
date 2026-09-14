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

async function runPowerShell(script, extraEnv = {}) {
  const { stdout } = await execFileAsync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script],
    {
      encoding: "utf8",
      env: { ...process.env, ...extraEnv },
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

async function alternateStreams(path) {
  const json = await runPowerShell(`
    @(Get-Item -LiteralPath $env:PROJFS_TEST_PATH -Stream * |
      Select-Object Stream, Length) | ConvertTo-Json -Compress
  `, { PROJFS_TEST_PATH: path });
  if (!json) return [];
  const parsed = JSON.parse(json);
  return Array.isArray(parsed) ? parsed : [parsed];
}

test("projected symlink preserves its target through enumeration and placeholder creation", async () => {
  const current = await fixture();
  let provider;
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
    });

    const names = await readdir(current.root);
    assert.ok(names.includes("link.txt"));
    assert.ok(names.includes("target.txt"));

    const linkPath = join(current.root, "link.txt");
    assert.equal((await lstat(linkPath)).isSymbolicLink(), true);
    assert.equal(relativeEquals(await readlink(linkPath), "target.txt"), true);
    assert.deepEqual(await readFile(linkPath), targetContent);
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

test("projected placeholder applies the supplied self-relative security descriptor", async () => {
  const current = await fixture();
  let provider;
  const sourcePath = join(current.backing, "security.bin");

  try {
    await writeFile(sourcePath, Buffer.alloc(0));
    const entry = fileEntry(Buffer.alloc(0), 0x83);
    entry.securityDescriptor = await currentUserFullControlDescriptor();

    provider = await createProvider({
      root: current.root,
      backing: new FileBackingStore([{ path: "security.txt", entry, sourcePath }]),
    });

    const path = join(current.root, "security.txt");
    await stat(path);
    await assertEveryoneHasFullControl(path);
  } finally {
    await provider?.close();
    await current.cleanup();
  }
});

test("projected placeholder exposes alternate data stream metadata", async () => {
  const current = await fixture();
  let provider;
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
    });

    const path = join(current.root, "streams.txt");
    await stat(path);
    const streams = await alternateStreams(path);
    const metadata = streams.find((stream) => stream.Stream === "metadata");
    const preview = streams.find((stream) => stream.Stream === "preview");
    assert.equal(metadata?.Length, 7);
    assert.equal(preview?.Length, 13);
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
