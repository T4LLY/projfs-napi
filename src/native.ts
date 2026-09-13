import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

interface NativeBinding {
  nativeApiVersion(): number;
}

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));

function platformBinaryName(): string {
  if (process.platform !== "win32") {
    throw new Error("ProjFS is available only on Windows");
  }

  return `projfs_native.win32-${process.arch}-msvc.node`;
}

export function loadNativeBinding(): NativeBinding {
  const candidates = [
    resolve(here, "../native", platformBinaryName()),
    resolve(here, "../native/projfs_native.node"),
  ];

  let lastError: unknown;
  for (const candidate of candidates) {
    try {
      const binding = require(candidate) as NativeBinding;
      if (binding.nativeApiVersion() !== 1) {
        throw new Error("Unsupported ProjFS native API version");
      }
      return binding;
    } catch (error) {
      lastError = error;
    }
  }

  throw new Error("Unable to load the ProjFS native addon", { cause: lastError });
}
