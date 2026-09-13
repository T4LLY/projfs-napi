# Bootstrap Generic ProjFS Package

## Why

The existing ProjFS implementation is coupled to demand-runtime even though the underlying Windows provider machinery is broadly reusable. A standalone package is needed so ProjFS can be consumed by demand-runtime and unrelated applications through the same domain-neutral API.

## What Changes

- Establish a standalone TypeScript package backed by a Rust/napi-rs native core.
- Define a generic provider API that exposes ProjFS behavior without demand-runtime types or lifecycle semantics.
- Support both an optimized native file-backed path and a generic callback-backed provider path.
- Cover the complete provider-facing ProjectedFSLib capability surface of the package's pinned Windows SDK rather than only the subset currently required by demand-runtime.
- Establish strict module boundaries for provider lifecycle, namespace operations, notifications, backing sources, Win32/ProjectedFSLib interop, and N-API adaptation.
- Establish the repository and file layout before production implementation begins.
- Keep demand-runtime integration out of this repository; demand-runtime will later consume this package as an ordinary dependency.

## Capabilities

### New Capabilities

- `projfs-provider`: Standalone Node.js/TypeScript access to a complete, application-independent Windows ProjFS provider implementation.
- `projfs-public-api`: Stable domain-neutral TypeScript boundary for provider lifecycle, namespace values, backing modes, notifications, and package errors.

### Modified Capabilities

None.

## Impact

This creates a new package and native Rust crate. It introduces a public TypeScript API, an N-API boundary, Windows ProjectedFSLib interop, provider conformance tests, and examples. Existing demand-runtime code is not modified by this change; migration of demand-runtime to this package belongs to a separate change in the demand-runtime repository.
