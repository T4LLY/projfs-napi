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

## Versioned backing contract

`VersionedFileBackingStore.applyDelta` publishes a new namespace generation, not a cache update. Generation IDs are non-empty strings and cannot be reused within the same backing store, even after restarting a provider with that store. Failed publications do not consume an ID. The native store retains the used labels, not historical snapshots solely for this purpose.

For versioned ordinary files, callers must use ContentIDs that identify immutable bytes and projected size across paths and publications. Keep ContentIDs on rename or equivalent aliases, and change them when the content or size changes. ProviderID is caller-defined and does not scope this identity; callers must avoid incompatible ContentID meanings across ProviderID formats. Hydration resolves the placeholder's ContentID inside the captured current snapshot, with a matching ordinary-file path preferred after checking for conflicting source paths or sizes. Conflicts fail closed, and missing identities are not replaced by newer bytes. Symlinks and directories are not hydration sources. Without VersionInfo, selection uses the requested path. No physical-source leases, historical identity retention or content hashing are provided.

Publication does not refresh existing placeholders or cached bytes. Keep old identities mapped to valid immutable sources for as long as cached placeholders need them, or use the existing explicit cached-item operations to make new content visible. A command already holding a snapshot retains its mapping until completion, but callers still own its physical source lifetime.

## Best-effort diagnostics

Diagnostic delivery is bounded per diagnostic handler: up to 1024 queued native events and up to 1024 unfinished JavaScript handler calls. Additional events are discarded rather than blocking a provider callback. Synchronous handlers release capacity immediately; asynchronous handlers release capacity when their promise settles, including rejection. `Provider.getDiagnosticDroppedEventCount()` reports the cumulative number of events discarded by admission limits or observed native enqueue failures (zero when diagnostics are disabled). Handler exceptions are still ignored; they are not counted as admission drops. The count can be queried after close without retaining the handler. If the native bridge reports an enqueue failure, it stops accepting diagnostic events for that handler.

## Native operation admission and callback safety

`getOnDiskFileState`, `updateCachedItem` and `deleteCachedItem` share a native worker pool. It permits one waiting/preparing operation per worker (worker count follows available CPU parallelism, with a fallback of one). Saturation rejects new calls with `ProjFsError` code `unavailable`; no automatic retry is performed. Accepted mutations retain their context until completion, and close drains them without occupying a worker. Consumers issuing large bursts should limit their concurrent submissions and handle overload explicitly.

While a backing or notification callback is pending, those three operations and `Provider.close()` reject with `unavailable` from that callback's asynchronous scope, including calls targeting another provider. A completed close remains idempotent. The guard ends when the callback settles; diagnostics alone do not create such a scope, and delta publication and statistics are unaffected. This prevents direct public API reentry cycles, not arbitrary filesystem or application-level deadlocks.

## Performance tracing

Native performance tracing is opt-in and is not included in normal builds. Build the addon with `npm run native:build:perf`, then run the workload from the directory where you want the trace written. Profiling builds create `trace-<epoch-micros>.json` in the process working directory; the file can be opened directly in Perfetto. Rebuild with `npm run native:build` to return to the normal addon.
