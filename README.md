# ProjFS

A standalone Node.js/TypeScript package backed by Rust for Windows Projected File System providers.

The npm package name is `@t4lly/projfs-napi`. The package exposes its public TypeScript API from `dist/` and ships the Windows native addon required by the provider implementation.

The supported API and behavioral contracts are specified under `openspec/`.

## Supported platforms

- **Operating system:** Windows (`process.platform === "win32"`) with the Projected File System (ProjFS) feature available.
- **Node.js CPU architecture:** x64 (`process.arch === "x64"`). The npm package ships the `projfs_native.win32-x64-msvc.node` native addon.
- Other operating systems and native Node.js architectures (including `arm64` and `ia32`) are not supported by this package release.

The `os` and `cpu` fields in `package.json` restrict npm installation to Windows x64. These values describe the Node.js runtime architecture; they are not a statement about the machine's physical CPU architecture.

## Packaging

`npm run prepack` (also run by `npm pack`) removes old `dist/` and native `.node` outputs, builds the TypeScript and release addon, and checks the resulting Windows x64 addon and its private bridge/package versions. Keep the npm and Cargo package versions and the private TypeScript package-version constant synchronized; conformance tests check them. Rebuild both sides after upgrading the package.

## Performance tracing

Native performance tracing is opt-in and is not included in normal builds. Build the addon with `npm run native:build:perf`, then run the workload from the directory where you want the trace written. Profiling builds create `trace-<epoch-micros>.json` in the process working directory; the file can be opened directly in Perfetto. Rebuild with `npm run native:build` to return to the normal addon.
