import type {
  NativeEntryMetadata,
  NativeNamespaceEntry,
  NativePlaceholderInfo,
} from "./native.js";
import { ProjFsError } from "./errors.js";

export type EntryKind = "file" | "directory";

/** Raw PRJ_FILE_BASIC_INFO values. Times are signed Windows FILETIME ticks. */
export interface EntryMetadata {
  readonly kind: EntryKind;
  readonly fileSize: bigint;
  readonly creationTime: bigint;
  readonly lastAccessTime: bigint;
  readonly lastWriteTime: bigint;
  readonly changeTime: bigint;
  readonly fileAttributes: number;
}

/** Provider-defined ProjFS placeholder identifiers. Each value is exactly 128 bytes. */
export interface PlaceholderVersion {
  readonly providerId: Uint8Array;
  readonly contentId: Uint8Array;
}

export interface Entry {
  readonly metadata: EntryMetadata;
  readonly version: PlaceholderVersion;
  readonly symlinkTarget?: string;
}

export interface DirectoryEntry {
  readonly name: string;
  readonly metadata: EntryMetadata;
  readonly symlinkTarget?: string;
}

export function toNativeMetadata(metadata: EntryMetadata): NativeEntryMetadata {
  if (metadata.kind === "directory" && metadata.fileSize !== 0n) {
    throw new ProjFsError("invalidArgument", "directory fileSize must be 0");
  }
  if (metadata.fileSize < 0n || metadata.fileSize > BigInt("9223372036854775807")) {
    throw new ProjFsError("invalidArgument", "fileSize must fit the ProjFS signed 64-bit field");
  }
  for (const [name, value] of [
    ["creationTime", metadata.creationTime],
    ["lastAccessTime", metadata.lastAccessTime],
    ["lastWriteTime", metadata.lastWriteTime],
    ["changeTime", metadata.changeTime],
  ] as const) {
    if (value < -(1n << 63n) || value > (1n << 63n) - 1n) {
      throw new ProjFsError("invalidArgument", `${name} must be a signed 64-bit integer`);
    }
  }
  if (!Number.isInteger(metadata.fileAttributes) || metadata.fileAttributes < 0 || metadata.fileAttributes > 0xffff_ffff) {
    throw new ProjFsError("invalidArgument", "fileAttributes must be an unsigned 32-bit integer");
  }
  return {
    isDirectory: metadata.kind === "directory",
    fileSize: metadata.fileSize,
    creationTime: metadata.creationTime,
    lastAccessTime: metadata.lastAccessTime,
    lastWriteTime: metadata.lastWriteTime,
    changeTime: metadata.changeTime,
    fileAttributes: metadata.fileAttributes,
  };
}

export function toNativePlaceholderVersion(version: PlaceholderVersion): {
  providerId: Buffer;
  contentId: Buffer;
} {
  return {
    providerId: exactId(version.providerId, "providerId"),
    contentId: exactId(version.contentId, "contentId"),
  };
}

export function toNativePlaceholder(entry: Entry): NativePlaceholderInfo {
  return {
    metadata: toNativeMetadata(entry.metadata),
    ...toNativePlaceholderVersion(entry.version),
    symlinkTarget: entry.symlinkTarget,
  };
}

export function toNativeDirectoryEntry(entry: DirectoryEntry): NativeNamespaceEntry {
  if (!entry.name || entry.name === "." || entry.name === ".." || /[\\/\0]/u.test(entry.name)) {
    throw new ProjFsError("invalidArgument", "directory entry name must be one child name");
  }
  return {
    name: entry.name,
    metadata: toNativeMetadata(entry.metadata),
    symlinkTarget: entry.symlinkTarget,
  };
}

function exactId(value: Uint8Array, field: string): Buffer {
  if (!(value instanceof Uint8Array) || value.byteLength !== 128) {
    throw new ProjFsError("invalidArgument", `${field} must contain exactly 128 bytes`);
  }
  return Buffer.from(value);
}
