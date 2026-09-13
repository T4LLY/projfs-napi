import { asProjFsError, ProjFsError } from "./errors.js";
import { loadNativeBinding, type NativeOnDiskState } from "./native.js";

export interface OnDiskState {
  readonly placeholder: boolean;
  readonly hydratedPlaceholder: boolean;
  readonly dirtyPlaceholder: boolean;
  readonly full: boolean;
  readonly tombstone: boolean;
}

/**
 * Inspect ProjFS cache state for a full filesystem path without blocking the
 * JavaScript event loop while ProjectedFSLib may invoke provider callbacks.
 */
export async function getOnDiskFileState(path: string): Promise<OnDiskState> {
  if (typeof path !== "string" || path.length === 0) {
    throw new ProjFsError("invalidArgument", "path must be a non-empty full path");
  }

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
    throw asProjFsError(error, "failed to inspect ProjFS on-disk state");
  }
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
