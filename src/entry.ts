import { Buffer } from "node:buffer";

import type {
  NativeEntryMetadata,
  NativeNamespaceEntry,
  NativePlaceholderInfo,
} from "./native.js";
import { ProjFsError } from "./errors.js";
import { mapDense, requireObject } from "./input-validation.js";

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
  requireObject(metadata, "metadata");
  const kind = metadata.kind;
  if (kind !== "file" && kind !== "directory") {
    throw new ProjFsError("invalidArgument", 'metadata.kind must be "file" or "directory"');
  }
  const fileSize = signedI64(metadata.fileSize, "fileSize");
  if (fileSize < 0n) {
    throw new ProjFsError("invalidArgument", "fileSize must fit the ProjFS signed 64-bit field");
  }
  if (kind === "directory" && fileSize !== 0n) {
    throw new ProjFsError("invalidArgument", "directory fileSize must be 0");
  }
  const fileAttributes = metadata.fileAttributes;
  if (!Number.isInteger(fileAttributes) || fileAttributes < 0 || fileAttributes > 0xffff_ffff) {
    throw new ProjFsError("invalidArgument", "fileAttributes must be an unsigned 32-bit integer");
  }
  return {
    isDirectory: kind === "directory",
    fileSize,
    creationTime: signedI64(metadata.creationTime, "creationTime"),
    lastAccessTime: signedI64(metadata.lastAccessTime, "lastAccessTime"),
    lastWriteTime: signedI64(metadata.lastWriteTime, "lastWriteTime"),
    changeTime: signedI64(metadata.changeTime, "changeTime"),
    fileAttributes,
  };
}

/** Deep-copy an entry so later caller mutation cannot change retained backing state. */
export function cloneEntry(entry: Entry): Entry {
  requireObject(entry, "entry");
  requireObject(entry.metadata, "metadata");
  requireObject(entry.version, "version");
  return {
    ...entry,
    metadata: { ...entry.metadata },
    version: {
      providerId: Uint8Array.from(checkedId(entry.version.providerId, "providerId")),
      contentId: Uint8Array.from(checkedId(entry.version.contentId, "contentId")),
    },
    extendedAttributes: entry.extendedAttributes === undefined ? undefined
      : mapDense(entry.extendedAttributes, "extendedAttributes", (attribute, index) => {
        requireObject(attribute, `extendedAttributes[${index}]`);
        return {
          ...attribute,
          value: Uint8Array.from(checkedBytes(attribute.value, `extendedAttributes[${index}].value`)),
        };
      }),
    securityDescriptor: entry.securityDescriptor === undefined
      ? undefined
      : Uint8Array.from(checkedBytes(entry.securityDescriptor, "securityDescriptor")),
    alternateDataStreams: entry.alternateDataStreams === undefined ? undefined
      : mapDense(entry.alternateDataStreams, "alternateDataStreams", (stream, index) => {
        requireObject(stream, `alternateDataStreams[${index}]`);
        return { ...stream };
      }),
  };
}

export function toNativePlaceholderVersion(version: PlaceholderVersion): {
  providerId: Buffer;
  contentId: Buffer;
} {
  requireObject(version, "version");
  return {
    providerId: exactId(version.providerId, "providerId"),
    contentId: exactId(version.contentId, "contentId"),
  };
}

export function toNativePlaceholder(entry: Entry): NativePlaceholderInfo {
  requireObject(entry, "entry");
  if (entry.symlinkTarget !== undefined && typeof entry.symlinkTarget !== "string") {
    throw new ProjFsError("invalidArgument", "symlinkTarget must be a string");
  }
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

const NON_ASCII = /[^\x00-\x7f]/u;
const FORBIDDEN_EA_NAME_CHARACTER = /[\x00-\x1f\\/:*?"<>|,+=\[\];]/u;
const I64_MIN = -(1n << 63n);
const I64_MAX = (1n << 63n) - 1n;

function toNativeExtendedAttributes(
  attributes: readonly ExtendedAttribute[] | undefined,
): NativePlaceholderInfo["extendedAttributes"] {
  return attributes === undefined ? undefined : mapDense(attributes, "extendedAttributes", (attribute, index) => {
    requireObject(attribute, `extendedAttributes[${index}]`);
    if (typeof attribute.name !== "string" || attribute.name.length === 0) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must not be empty`);
    }
    if (attribute.name.length >= 255) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must be shorter than 255 ASCII bytes`);
    }
    if (NON_ASCII.test(attribute.name)) {
      throw new ProjFsError("invalidArgument", `extendedAttributes[${index}].name must contain only ASCII characters`);
    }
    if (FORBIDDEN_EA_NAME_CHARACTER.test(attribute.name)) {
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
  return streams === undefined ? undefined : mapDense(streams, "alternateDataStreams", (stream, index) => {
    requireObject(stream, `alternateDataStreams[${index}]`);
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

function checkedBytes(value: Uint8Array, field: string): Uint8Array {
  if (!(value instanceof Uint8Array)) {
    throw new ProjFsError("invalidArgument", `${field} must be Uint8Array`);
  }
  return value;
}

function bytes(value: Uint8Array, field: string): Buffer {
  return Buffer.from(checkedBytes(value, field));
}

function signedI64(value: bigint, field: string): bigint {
  if (typeof value !== "bigint" || value < I64_MIN || value > I64_MAX) {
    throw new ProjFsError("invalidArgument", `${field} must be a signed 64-bit bigint`);
  }
  return value;
}

function nonNegativeI64(value: bigint, field: string): bigint {
  if (typeof value !== "bigint" || value < 0n || value > I64_MAX) {
    throw new ProjFsError("invalidArgument", `${field} must be a non-negative signed 64-bit integer`);
  }
  return value;
}

function checkedId(value: Uint8Array, field: string): Uint8Array {
  if (!(value instanceof Uint8Array) || value.byteLength !== 128) {
    throw new ProjFsError("invalidArgument", `${field} must contain exactly 128 bytes`);
  }
  return value;
}

function exactId(value: Uint8Array, field: string): Buffer {
  return Buffer.from(checkedId(value, field));
}
