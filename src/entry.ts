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

/** One Windows extended attribute encoded into PRJ_PLACEHOLDER_INFO. */
export interface ExtendedAttribute {
  /** ASCII EA name without a trailing NUL. */
  readonly name: string;
  readonly value: Uint8Array;
  /** Maps FILE_NEED_EA when true. */
  readonly required?: boolean;
}

/** One named alternate data stream. `name` is unqualified (for example `metadata`). */
export interface AlternateDataStream {
  readonly name: string;
  readonly size: bigint;
  readonly allocationSize: bigint;
}

export interface Entry {
  readonly metadata: EntryMetadata;
  readonly version: PlaceholderVersion;
  readonly extendedAttributes?: readonly ExtendedAttribute[];
  /** Serialized self-relative Windows security descriptor. */
  readonly securityDescriptor?: Uint8Array;
  readonly alternateDataStreams?: readonly AlternateDataStream[];
  readonly symlinkTarget?: string;
}

export interface DirectoryEntry {
  readonly name: string;
  readonly metadata: EntryMetadata;
  readonly symlinkTarget?: string;
}

export function toNativeMetadata(metadata: EntryMetadata): NativeEntryMetadata {
  const kind = metadata.kind;
  if (kind !== "file" && kind !== "directory") {
    throw new ProjFsError("invalidArgument", 'metadata.kind must be "file" or "directory"');
  }
  if (kind === "directory" && metadata.fileSize !== 0n) {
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
    isDirectory: kind === "directory",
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
    extendedAttributes: toNativeExtendedAttributes(entry.extendedAttributes),
    securityDescriptor: entry.securityDescriptor === undefined
      ? undefined
      : bytes(entry.securityDescriptor, "securityDescriptor"),
    alternateDataStreams: toNativeAlternateDataStreams(entry.alternateDataStreams),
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

function toNativeExtendedAttributes(
  attributes: readonly ExtendedAttribute[] | undefined,
): NativePlaceholderInfo["extendedAttributes"] {
  return attributes?.map((attribute, index) => {
    if (typeof attribute.name !== "string" || attribute.name.length === 0) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must not be empty`);
    }
    if (attribute.name.length >= 255) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must be shorter than 255 ASCII bytes`);
    }
    const invalid = /[\x00-\x1f\\/:*?"<>|,+=\[\];]/u;
    if ([...attribute.name].some((character) => character.codePointAt(0)! > 0x7f)) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must contain only ASCII characters`);
    }
    if (invalid.test(attribute.name)) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name contains a character forbidden by FILE_FULL_EA_INFORMATION`);
    }
    if (attribute.required !== undefined && typeof attribute.required !== "boolean") {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].required must be boolean`);
    }
    const value = bytes(attribute.value, `extendedAttributes[${index}].value`);
    if (value.byteLength > 0xffff) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].value must fit the 16-bit EA value length`);
    }
    return {
      name: attribute.name,
      value,
      required: attribute.required ?? false,
    };
  });
}

function toNativeAlternateDataStreams(
  streams: readonly AlternateDataStream[] | undefined,
): NativePlaceholderInfo["alternateDataStreams"] {
  return streams?.map((stream, index) => {
    if (typeof stream.name !== "string" || stream.name.length === 0) {
      throw new ProjFsError("invalidArgument", `alternateDataStreams[${index}].name must not be empty`);
    }
    if (/[\0:\\/]/u.test(stream.name)) {
      throw new ProjFsError("invalidArgument", `alternateDataStreams[${index}].name must be an unqualified stream name`);
    }
    return {
      name: stream.name,
      size: nonNegativeI64(stream.size, `alternateDataStreams[${index}].size`),
      allocationSize: nonNegativeI64(
        stream.allocationSize,
        `alternateDataStreams[${index}].allocationSize`,
      ),
    };
  });
}

function bytes(value: Uint8Array, field: string): Buffer {
  if (!(value instanceof Uint8Array)) {
    throw new ProjFsError("invalidArgument", `${field} must be Uint8Array`);
  }
  return Buffer.from(value);
}

function nonNegativeI64(value: bigint, field: string): bigint {
  if (typeof value !== "bigint" || value < 0n || value > (1n << 63n) - 1n) {
    throw new ProjFsError("invalidArgument", `${field} must be a non-negative signed 64-bit integer`);
  }
  return value;
}

function exactId(value: Uint8Array, field: string): Buffer {
  if (!(value instanceof Uint8Array) || value.byteLength !== 128) {
    throw new ProjFsError("invalidArgument", `${field} must contain exactly 128 bytes`);
  }
  return Buffer.from(value);
}
