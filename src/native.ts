/// <reference types="node" preserve="true" />

import type { Buffer } from "node:buffer";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export interface NativeProviderStartOptions {
  useNegativePathCache: boolean;
  poolThreadCount: number;
  concurrentThreadCount: number;
}

export interface NativeVirtualizationInstanceInfo {
  instanceId: Buffer;
  writeAlignment: number;
}

export interface NativeOnDiskState {
  placeholder: boolean;
  hydratedPlaceholder: boolean;
  dirtyPlaceholder: boolean;
  full: boolean;
  tombstone: boolean;
}

export interface NativeUpdatePolicy {
  allowDirtyMetadata: boolean;
  allowDirtyData: boolean;
  allowTombstone: boolean;
  allowReadOnly: boolean;
}

export interface NativeMutationBlockers {
  dirtyMetadata: boolean;
  dirtyData: boolean;
  tombstone: boolean;
  readOnly: boolean;
}

export interface NativeCachedItemMutationResult {
  applied: boolean;
  blockers?: NativeMutationBlockers;
}

export type NativeNotificationKind =
  | "FileOpened"
  | "NewFileCreated"
  | "FileOverwritten"
  | "PreDelete"
  | "PreRename"
  | "PreSetHardlink"
  | "FileRenamed"
  | "HardlinkCreated"
  | "FileHandleClosedNoModification"
  | "FileHandleClosedFileModified"
  | "FileHandleClosedFileDeleted"
  | "FilePreConvertToFull";

export type NativeNotificationSelectionMode = "Events" | "Suppress";
export type NativeNotificationMaskMode = "UseExisting" | "Events" | "Suppress";

export interface NativeNotificationMapping {
  root: string;
  mode: NativeNotificationSelectionMode;
  notifications: NativeNotificationKind[];
}

export interface NativeNotificationRequest {
  requestId: bigint;
  kind: NativeNotificationKind;
  path: string;
  destinationPath?: string;
  isDirectory: boolean;
  deletedWasModified?: boolean;
  triggeringProcessId: number;
  triggeringProcessImageFileName?: string;
}


export type NativeDiagnosticStage =
  | "NativeCallbackEntered"
  | "NativeCallbackReturned"
  | "ProviderRuntimeEntered"
  | "EnumerationSessionFilled"
  | "BackingDispatchPending"
  | "BackingDispatchCompleted"
  | "NotificationRuntimeEntered"
  | "NotificationHandlerQueued"
  | "NotificationCompletionReceived"
  | "NotificationCompletionIssued"
  | "ProviderStartConfigured"
  | "ProviderStartCompleted";

export type NativeDiagnosticOperation =
  | "StartDirectoryEnumeration"
  | "EndDirectoryEnumeration"
  | "GetDirectoryEnumeration"
  | "GetPlaceholderInfo"
  | "GetFileData"
  | "QueryFileName"
  | "Notification"
  | "CancelCommand"
  | "StartProvider";

export interface NativeDiagnosticEvent {
  sequence: bigint;
  stage: NativeDiagnosticStage;
  operation: NativeDiagnosticOperation;
  commandId?: number;
  path?: string;
  hresult?: number;
  itemCount?: number;
  callbackFlags?: number;
  searchExpression?: string;
  matchedItemCount?: number;
  projectedItemCount?: number;
  bufferFull?: boolean;
  notificationKind?: NativeNotificationKind;
  notificationMappingCount?: number;
  notificationMask?: number;
  notificationCallbackRegistered?: boolean;
}

export interface NativeDiagnosticHandlerHandle {
  droppedEventCount(): bigint;
  releaseEventLoop(): void;
}

export interface NativeNotificationHandlerResponse {
  hresult: number;
  maskMode?: NativeNotificationMaskMode;
  notifications: NativeNotificationKind[];
}

export interface NativeNotificationHandlerHandle {
  releaseEventLoop(): void;
  observationFailureCount(): bigint;
  resolveNotification(
    requestId: bigint,
    response: NativeNotificationHandlerResponse,
  ): void;
}

export interface NativeProviderHandle {
  drainOperations(): Promise<void>;
  close(): void;
  clearNegativePathCache(): number;
  getInstanceInfo(): NativeVirtualizationInstanceInfo;
  updateCachedItem(
    path: string,
    placeholder: NativePlaceholderInfo,
    policy: NativeUpdatePolicy,
  ): Promise<NativeCachedItemMutationResult>;
  deleteCachedItem(
    path: string,
    policy: NativeUpdatePolicy,
  ): Promise<NativeCachedItemMutationResult>;
}

export interface NativeEntryMetadata {
  isDirectory: boolean;
  fileSize: bigint;
  creationTime: bigint;
  lastAccessTime: bigint;
  lastWriteTime: bigint;
  changeTime: bigint;
  fileAttributes: number;
}

export interface NativeExtendedAttribute {
  name: string;
  value: Buffer;
  required: boolean;
}

export interface NativeAlternateDataStream {
  name: string;
  size: bigint;
  allocationSize: bigint;
}

export interface NativePlaceholderInfo {
  metadata: NativeEntryMetadata;
  providerId: Buffer;
  contentId: Buffer;
  extendedAttributes?: NativeExtendedAttribute[];
  securityDescriptor?: Buffer;
  alternateDataStreams?: NativeAlternateDataStream[];
  symlinkTarget?: string;
}

export interface NativeNamespaceEntry {
  name: string;
  metadata: NativeEntryMetadata;
  symlinkTarget?: string;
}

export type NativeBackingErrorKind =
  | "NotFound"
  | "AccessDenied"
  | "InvalidData"
  | "Cancelled"
  | "Unavailable"
  | "Other";

export interface NativeBackingError {
  kind: NativeBackingErrorKind;
  message: string;
}

export interface NativePlaceholderRequest {
  requestId: bigint;
  path: string;
}

export interface NativeDirectoryEnumerationRequest {
  requestId: bigint;
  path: string;
}

export interface NativeFileReadRequest {
  requestId: bigint;
  path: string;
  byteOffset: bigint;
  length: number;
}

export interface NativeCallbackBackingHandle {
  releaseEventLoop(): void;
  resolvePlaceholder(requestId: bigint, value: NativePlaceholderInfo | null): void;
  resolveDirectory(requestId: bigint, entries: NativeNamespaceEntry[]): void;
  resolveFileRead(requestId: bigint, data: Buffer): void;
  reject(requestId: bigint, error: NativeBackingError): void;
  startProvider(
    root: string,
    options: NativeProviderStartOptions,
    notificationHandler?: NativeNotificationHandlerHandle,
    notificationMappings?: NativeNotificationMapping[],
    diagnosticHandler?: NativeDiagnosticHandlerHandle,
  ): NativeProviderHandle;
}

export interface NativeFileBackingEntry {
  path: string;
  placeholder: NativePlaceholderInfo;
  sourcePath?: string;
}


export interface NativeVersionedFileBackingEntry {
  path: string;
  placeholder: NativePlaceholderInfo;
  sourcePath?: string;
}

export interface NativeVersionedFileBackingChange {
  path: string;
  entry?: NativeVersionedFileBackingEntry;
}

export interface NativeVersionedFileBackingDelta {
  baseGeneration: string;
  generation: string;
  changes: NativeVersionedFileBackingChange[];
}

export interface NativeVersionedFileBackingHandle {
  readonly generation: string;
  applyDelta(delta: NativeVersionedFileBackingDelta): void;
  startProvider(
    root: string,
    options: NativeProviderStartOptions,
    notificationHandler?: NativeNotificationHandlerHandle,
    notificationMappings?: NativeNotificationMapping[],
    diagnosticHandler?: NativeDiagnosticHandlerHandle,
  ): NativeProviderHandle;
}

export interface NativeFileBackingHandle {
  startProvider(
    root: string,
    options: NativeProviderStartOptions,
    notificationHandler?: NativeNotificationHandlerHandle,
    notificationMappings?: NativeNotificationMapping[],
    diagnosticHandler?: NativeDiagnosticHandlerHandle,
  ): NativeProviderHandle;
}

interface NativeBinding {
  nativeApiVersion(): number;
  nativePackageVersion(): string;
  getOnDiskFileState(path: string): Promise<NativeOnDiskState>;
  NativeCallbackBacking: new (
    getPlaceholder: (request: NativePlaceholderRequest) => void,
    enumerateDirectory: (request: NativeDirectoryEnumerationRequest) => void,
    readFile: (request: NativeFileReadRequest) => void,
  ) => NativeCallbackBackingHandle;
  NativeFileBacking: new (entries: NativeFileBackingEntry[]) => NativeFileBackingHandle;
  NativeVersionedFileBacking: new (
    generation: string,
    entries: NativeVersionedFileBackingEntry[],
  ) => NativeVersionedFileBackingHandle;
  NativeNotificationHandler: new (
    callback: (request: NativeNotificationRequest) => void,
  ) => NativeNotificationHandlerHandle;
  NativeDiagnosticHandler: new (
    callback: (event: NativeDiagnosticEvent) => void,
  ) => NativeDiagnosticHandlerHandle;
  markDirectoryAsPlaceholder(
    root: string,
    targetPath: string | undefined,
    providerId: Buffer | undefined,
    contentId: Buffer | undefined,
    instanceId: Buffer,
  ): void;
}

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const NATIVE_API_VERSION = 17;
const NATIVE_PACKAGE_VERSION = "0.0.10";

function platformBinaryName(): string {
  if (process.platform !== "win32") {
    throw new Error("ProjFS is available only on Windows");
  }

  return `projfs_native.win32-${process.arch}-msvc.node`;
}

let cachedBinding: NativeBinding | undefined;

export function loadNativeBinding(): NativeBinding {
  cachedBinding ??= requireNativeBinding();
  return cachedBinding;
}

function requireNativeBinding(): NativeBinding {
  const candidates = [
    resolve(here, "../native", platformBinaryName()),
    resolve(here, "../native/projfs_native.node"),
  ];

  const errors: Error[] = [];
  let loadFailure: Error | undefined;
  for (const candidate of candidates) {
    let resolved: string;
    try {
      resolved = require.resolve(candidate);
    } catch (error) {
      errors.push(new Error(`Unable to resolve ${candidate}`, { cause: error }));
      continue;
    }
    try {
      const binding = require(resolved) as NativeBinding;
      if (binding.nativeApiVersion() !== NATIVE_API_VERSION) {
        throw new Error("Unsupported ProjFS native API version");
      }
      if (binding.nativePackageVersion() !== NATIVE_PACKAGE_VERSION) {
        throw new Error("Unsupported ProjFS native package version");
      }
      return binding;
    } catch (error) {
      const failure = new Error(`Unable to load ${candidate}: ${error instanceof Error ? error.message : String(error)}`, { cause: error });
      errors.push(failure);
      loadFailure ??= failure;
    }
  }

  const primary = loadFailure ?? errors[0];
  throw new AggregateError(errors, `Unable to load the ProjFS native addon: ${primary.message}`, { cause: primary });
}
