# ProjFS

A standalone Node.js/TypeScript package backed by Rust for Windows Projected File System providers.

The npm package name is `@t4lly/projfs`. The package exposes its public TypeScript API from `dist/` and ships the Windows native addon required by the provider implementation.

The supported API and behavioral contracts are specified under `openspec/`.
