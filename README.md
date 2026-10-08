# ProjFS

A standalone Node.js/TypeScript package backed by Rust for Windows Projected File System providers.

The npm package name is `@t4lly/projfs-napi`. The package exposes its public TypeScript API from `dist/` and ships the Windows native addon required by the provider implementation.

The supported API and behavioral contracts are specified under `openspec/`.

## Performance tracing

Native performance tracing is opt-in and is not included in normal builds. Build the addon with `npm run native:build:perf`, then run the workload from the directory where you want the trace written. Profiling builds create `trace-<epoch-micros>.json` in the process working directory; the file can be opened directly in Perfetto. Rebuild with `npm run native:build` to return to the normal addon.
