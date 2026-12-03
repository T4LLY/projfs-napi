import { access, readFile, readdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const nativeDirectory = join(root, "native");
const distDirectory = join(root, "dist");
const nativeBinary = "projfs_native.win32-x64-msvc.node";

if (process.platform !== "win32" || process.arch !== "x64") {
  throw new Error("ProjFS package artifacts must be built on Windows x64");
}

async function nativeArtifacts() {
  return (await readdir(nativeDirectory)).filter((name) => /\.node$/i.test(name));
}

switch (process.argv[2]) {
  case "clean":
    await rm(distDirectory, { recursive: true, force: true });
    for (const name of await nativeArtifacts()) {
      await rm(join(nativeDirectory, name));
    }
    break;
  case "verify": {
    const artifacts = await nativeArtifacts();
    if (artifacts.length !== 1 || artifacts[0] !== nativeBinary) {
      throw new Error(`unexpected native package artifacts: ${artifacts.join(", ")}`);
    }
    await access(join(distDirectory, "index.js"));
    await access(join(distDirectory, "index.d.ts"));
    // The private loader verifies both the bridge ABI and the package version.
    const { loadNativeBinding } = await import("../dist/native.js");
    const manifest = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
    if (loadNativeBinding().nativePackageVersion() !== manifest.version) {
      throw new Error("native package artifact version does not match package.json");
    }
    break;
  }
  default:
    throw new Error("expected clean or verify");
}
