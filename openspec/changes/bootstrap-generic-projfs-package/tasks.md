# Tasks — Bootstrap Generic ProjFS Package

## 1. Public API contract

- [x] 1.1 Fix the public provider lifecycle boundary as `createProvider(options)` -> one `Provider` per virtualization root -> `Provider.close()`.
- [x] 1.2 Fix ownership of provider, entry/metadata, backing-store, notification, error, and native bridge responsibilities.
- [x] 1.3 Require file-backed and callback-backed modes to share the same provider lifecycle without exposing raw Win32/N-API structures.
- [x] 1.4 Keep feature-specific value fields extensible only through later OpenSpec capabilities rather than guessing them in Phase 1.

## 2. Repository foundation

- [x] 2.1 Create the TypeScript package and Rust native crate using the file layout defined in `design.md`.
- [x] 2.2 Establish the N-API build/load boundary without introducing demand-runtime dependencies.
- [x] 2.3 Add package-level Windows test and example directories without implementing demand-runtime adapters.

## 3. Windows / ProjectedFSLib boundary

- [x] 3.1 Pin the Windows binding surface used by the native crate so SDK/binding upgrades cannot silently change the supported ProjFS surface.
- [x] 3.2 Isolate HRESULT translation, UTF-16 input handling, and provider-defined 128-byte placeholder version identifiers under `native/src/windows/`.
- [x] 3.3 Add domain-neutral wrappers for virtualization-root marking, file-name comparison/matching, on-disk file state, negative-path-cache clearing, and virtualization-instance information.
- [x] 3.4 Keep raw `PRJ_CALLBACKS`, native instance-context pointers, and `PrjStartVirtualizing` ownership private to the Windows adapter until provider lifecycle is implemented.

## 4. Native provider core

- [x] 4.1 Implement provider lifecycle, callback instance ownership, ordered shutdown, and native error translation.
- [x] 4.2 Implement asynchronous command registration, exactly-once completion, cancellation races, and shutdown races.
- [x] 4.3a Implement the domain-neutral namespace entry model and directory-enumeration session semantics, including ProjFS ordering, filtering, restart, and buffer-resume behavior.
- [x] 4.3b Implement placeholder creation and extended placeholder information in `namespace/placeholder.rs`; keep on-disk update/delete behavior owned by 4.3d.
- [x] 4.3c Implement file-data hydration in `namespace/hydration.rs`.
- [x] 4.3d Implement state inspection and update/delete behavior in `namespace/state.rs`.
- [x] 4.4 Implement notification mapping and provider event translation independently from N-API.

## 5. Backing implementations and TypeScript API

- [x] 5.1 Define the core-facing backing abstraction without Node/N-API types.
- [x] 5.2 Implement native local-file backing with direct ranged reads in Rust.
- [x] 5.3 Implement the N-API callback-backed adapter without making provider/core modules depend on N-API.
- [x] 5.4 Implement the public TypeScript provider, entry, backing-store, notification, and error APIs.
- [x] 5.5 Keep the private Rust/TypeScript native bridge version synchronized and verify that invariant in conformance tests.
- [x] 5.6 Add optional best-effort provider diagnostics without allowing instrumentation to affect provider state or callback results.

## 6. Full ProjFS surface

- [x] 6.1 Build a conformance inventory from the provider-facing ProjectedFSLib surface in the pinned Windows SDK.
- [x] 6.2 Map every inventoried capability to a package operation, callback, state transition, or explicitly tested internal behavior.
- [x] 6.3 Cover lifecycle, enumeration, placeholders, hydration, notifications, cancellation, file state, virtualization instance information, negative-path cache control, and extended placeholder/symlink behavior.
- [x] 6.4 Fail verification if any provider-facing capability in the pinned SDK is silently unmapped.
- [x] 6.5 Derive callable and callback inventory completeness from the resolved pinned `windows-sys` binding source so an SDK addition cannot be omitted from both the inventory and its verification.

## 7. Verification and examples

- [x] 7.1 Add Rust unit tests for provider state machines, request ownership, namespace behavior, and notification mapping.
- [x] 7.2 Add Windows integration tests against real ProjFS for lifecycle, enumeration, hydration, mutation/state behavior, notifications, cancellation, and shutdown.
- [x] 7.3 Add a file-backed example that performs hydration without a JavaScript content callback.
- [x] 7.4 Add a callback-backed example that implements a dynamic provider entirely through the public TypeScript contract.
- [x] 7.5 Verify the repository contains no demand-runtime imports, types, or application-specific workspace semantics.

## 8. Native file I/O performance hardening

- [x] 8.1 Extract the reusable blocking worker-pool primitive below the N-API boundary without changing existing native-operation behavior.
- [x] 8.2 Move non-zero `NativeFileBacking` reads onto a dedicated worker lane using the common pending completion/retirement contract.
- [x] 8.3 Add repeatable Windows measurements for candidate private native-file transfer caps instead of selecting a cap by assumption.
- [x] 8.4 Bound newly admitted native-file reads, apply non-blocking fail-closed backpressure on saturation, and preserve off-callback-thread continuation admission for already-accepted hydrations.
- [x] 8.5 Select the production native-file transfer cap from Windows measurement results and verify the resulting throughput/latency trade-off.
- [ ] 8.6 Re-run the 256 MiB contention scenario and add the final regression threshold only after the production cap is fixed.
## 9. Architecture hardening

- [x] 9.1 Remove the reverse Windows-to-diagnostics dependency through a provider-owned native observation adapter and contain observer/diagnostic panics at the best-effort boundary.
- [x] 9.2 Centralize paired command/request-index retirement and add regression coverage for invalid pending transitions and provider-owned hydration admission progression.
- [x] 9.5 Batch versioned-delta sibling-list reconstruction by effective parent while preserving depth ordering, ProjectedFSLib comparison semantics, and generation atomicity.
- [x] 9.6 Reuse captured directory-enumeration session snapshots and index cursors across buffer refills without repeating backing dispatch or bookmark rescans.
- [x] 9.9 Use metadata-only Windows handles for construction-time source validation while keeping hydration data reads unchanged.
- [x] 9.10 Consolidate versioned immutable-source symlink, regular-file, size, and read-only checks into the native metadata-handle observation used by snapshot construction and delta validation.

## 10. Performance observability

- [x] 10.1 Add an opt-in `perf-trace` native feature backed by `tracing`, with hierarchical spans for provider start and the versioned backing-construction regions previously covered by temporary profiling. Keep the feature disabled by default and separate from public diagnostics.
- [x] 10.2 Enable napi-rs generated callback tracing through `napi/tracing` and `napi-derive/tracing` only for profiling builds.
- [x] 10.3 Add `tracing-chrome` trace export for Perfetto inspection without making trace output part of normal builds.
- [ ] 10.4 Verify the new TypeScript/Rust tracing path observes every major interval previously exposed by temporary profiling before selecting any new optimization target.
