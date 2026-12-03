import { requireOutsideAwaitedCallback } from "./callback-context.js";
import { asNativeOperationError, ProjFsError } from "./errors.js";
import { requireFullWindowsPath } from "./path-contracts.js";
import {
  loadNativeBinding,
  type NativeCachedItemMutationResult,
  type NativeOnDiskState,
  type NativeUpdatePolicy,
} from "./native.js";

export interface OnDiskState {
  readonly placeholder: boolean;
  readonly hydratedPlaceholder: boolean;
  readonly dirtyPlaceholder: boolean;
  readonly full: boolean;
  readonly tombstone: boolean;
}

export interface CachedItemMutationPolicy {
  readonly allowDirtyMetadata?: boolean;
  readonly allowDirtyData?: boolean;
  readonly allowTombstone?: boolean;
  readonly allowReadOnly?: boolean;
}

export interface CachedItemMutationBlockers {
  readonly dirtyMetadata: boolean;
  readonly dirtyData: boolean;
  readonly tombstone: boolean;
  readonly readOnly: boolean;
}

export type CachedItemMutationResult =
  | { readonly applied: true }
  | { readonly applied: false; readonly blockers: CachedItemMutationBlockers };

/**
 * Inspect ProjFS cache state for a full filesystem path without blocking the
 * JavaScript event loop while ProjectedFSLib may invoke provider callbacks.
 */
export async function getOnDiskFileState(path: string): Promise<OnDiskState> {
  requireOutsideAwaitedCallback("getOnDiskFileState()");
  requireFullWindowsPath(path, "path");

  try {
    const state = await loadNativeBinding().getOnDiskFileState(path);
    validateOnDiskState(state);
    return {
      placeholder: state.placeholder,
      hydratedPlaceholder: state.hydratedPlaceholder,
      dirtyPlaceholder: state.dirtyPlaceholder,
      full: state.full,
      tombstone: state.tombstone,
    };
  } catch (error) {
    throw asNativeOperationError(error, "failed to inspect ProjFS on-disk state");
  }
}

export function toNativeUpdatePolicy(
  policy: CachedItemMutationPolicy | undefined,
): NativeUpdatePolicy {
  if (policy !== undefined && (policy === null || typeof policy !== "object")) {
    throw new ProjFsError("invalidArgument", "cached-item mutation policy must be an object");
  }
  return {
    allowDirtyMetadata: optionalPolicyBoolean(policy?.allowDirtyMetadata, "allowDirtyMetadata"),
    allowDirtyData: optionalPolicyBoolean(policy?.allowDirtyData, "allowDirtyData"),
    allowTombstone: optionalPolicyBoolean(policy?.allowTombstone, "allowTombstone"),
    allowReadOnly: optionalPolicyBoolean(policy?.allowReadOnly, "allowReadOnly"),
  };
}

export function fromNativeMutationResult(
  result: NativeCachedItemMutationResult,
): CachedItemMutationResult {
  if (result === null || typeof result !== "object" || typeof result.applied !== "boolean") {
    throw new ProjFsError("invalidData", "native cached-item mutation result must be an object");
  }
  if (result.applied) {
    if (result.blockers !== undefined) {
      throw new ProjFsError("invalidData", "applied cached-item mutation must not contain blockers");
    }
    return { applied: true };
  }

  const blockers = result.blockers;
  if (blockers === undefined || blockers === null || typeof blockers !== "object") {
    throw new ProjFsError("invalidData", "blocked cached-item mutation must contain blockers");
  }
  for (const field of ["dirtyMetadata", "dirtyData", "tombstone", "readOnly"] as const) {
    if (typeof blockers[field] !== "boolean") {
      throw new ProjFsError(
        "invalidData",
        `native cached-item mutation blocker ${field} must be a boolean`,
      );
    }
  }
  return {
    applied: false,
    blockers: {
      dirtyMetadata: blockers.dirtyMetadata,
      dirtyData: blockers.dirtyData,
      tombstone: blockers.tombstone,
      readOnly: blockers.readOnly,
    },
  };
}

function validateOnDiskState(state: NativeOnDiskState): void {
  if (state === null || typeof state !== "object") {
    throw new ProjFsError("invalidData", "native ProjFS on-disk state must be an object");
  }
  for (const field of [
    "placeholder",
    "hydratedPlaceholder",
    "dirtyPlaceholder",
    "full",
    "tombstone",
  ] as const) {
    if (typeof state[field] !== "boolean") {
      throw new ProjFsError("invalidData", `native ProjFS on-disk state ${field} must be a boolean`);
    }
  }
}

function optionalPolicyBoolean(value: boolean | undefined, field: string): boolean {
  if (value === undefined) {
    return false;
  }
  if (typeof value !== "boolean") {
    throw new ProjFsError("invalidArgument", `${field} must be a boolean when provided`);
  }
  return value;
}
