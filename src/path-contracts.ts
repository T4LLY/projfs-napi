import { win32 } from "node:path";

import { ProjFsError } from "./errors.js";

export function requireFullWindowsPath(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || value.length === 0) {
    throw new ProjFsError("invalidArgument", `${field} must be a non-empty full path`);
  }
  rejectInteriorNul(value, field);

  const normalized = win32.normalize(value);
  const root = win32.parse(normalized).root;
  if (!win32.isAbsolute(normalized) || root === "\\") {
    throw new ProjFsError("invalidArgument", `${field} must be a full Windows path`);
  }
}

export function requireProviderRelativePath(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || value.length === 0) {
    throw new ProjFsError(
      "invalidArgument",
      `${field} must be a non-empty path relative to the virtualization root`,
    );
  }
  rejectInteriorNul(value, field);

  if (win32.parse(value).root !== "") {
    throw new ProjFsError(
      "invalidArgument",
      `${field} must be relative to the virtualization root`,
    );
  }

  for (const component of value.split(/[\\/]+/u)) {
    if (component === "." || component === "..") {
      throw new ProjFsError(
        "invalidArgument",
        `${field} must not contain current-directory or parent-directory components`,
      );
    }
  }
}

function rejectInteriorNul(value: string, field: string): void {
  if (value.includes("\0")) {
    throw new ProjFsError("invalidArgument", `${field} must not contain NUL characters`);
  }
}

export function requireOptionalSourcePath(value: unknown): void {
  if (value !== undefined && (typeof value !== "string" || value.length === 0 || value.includes("\0"))) {
    throw new ProjFsError("invalidArgument", "sourcePath must be a non-empty string without NUL characters");
  }
}
