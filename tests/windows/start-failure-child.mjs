import { pathToFileURL } from "node:url";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("PROJFS_WINDOWS_TEST_ENTRY is required");
}

const root = process.argv[2];
if (!root) {
  throw new Error("virtualization root argument is required");
}

const { CallbackBackingStore, createProvider } = await import(pathToFileURL(publicEntry).href);
const backing = new CallbackBackingStore({
  getPlaceholder() {
    return null;
  },
  enumerateDirectory() {
    return [];
  },
  readFile() {
    return new Uint8Array();
  },
});

let started = false;
try {
  const provider = await createProvider({ root, backing });
  started = true;
  await provider.close();
} catch {
  // The missing root is intentionally invalid. Reaching this point is the test setup.
}

if (started) {
  throw new Error("ProjFS provider unexpectedly started for a missing virtualization root");
}
