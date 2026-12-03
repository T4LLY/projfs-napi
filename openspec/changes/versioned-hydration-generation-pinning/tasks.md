# Tasks — Versioned Hydration Generation Pinning

## 1. Specification Gate

- [x] 1.1 Record the approved command-scoped policy, pre-metadata selection point, publication race behavior, and cache/source ownership boundaries.
- [x] 1.2 Inspect existing backing/provider dispatch and bootstrap OpenSpec conventions; compile disposable signature diagnostics for the unsized Arc default and object-safe optional default.
- [x] 1.3 Validate this change using installed OpenSpec 1.9.0 with `--strict --json`.
- [x] 1.4 Parent reviews the specification and evidence plan before implementation starts.

## 2. Internal Implementation After Specification Review

- [x] 2.1 Run upstream impact analysis for existing backing/provider symbols before modification and report the affected scope.
- [x] 2.2 Add object-safe default `BackingSource::pin_hydration(&self) -> Option<Arc<dyn BackingSource>>` returning `None`; preserve existing implementations without required overrides.
- [x] 2.3 Add a private snapshot-owned versioned view returned by `NativeVersionedFileBacking`; share the existing three dispatch bodies through immutable snapshot helpers and reuse `io::dispatch_read`.
- [x] 2.4 Select once in `ProviderRuntime::get_file_data` before hydration metadata lookup; supply the same selected Arc to metadata lookup and the per-command `HydrationRuntime::new`, including deferred metadata completion.
- [x] 2.5 Verify production scope retains `hydration.rs`, C10/C12/C11 state machines, existing publication validation, cache operations, public/native bridge APIs, and dependencies.

## 3. Deterministic Acceptance Evidence

- [x] 3.1 Demonstrate pinned metadata, projected size, source mapping, and multiple range reads across source/size replacement; publish before metadata and between reads, preserving old physical sources.
- [x] 3.2 Demonstrate a logical deletion leaves captured metadata/reads valid while a fresh selection reports missing.
- [x] 3.3 Demonstrate a fresh pin after publication selects current data; a controlled publication/capture race permits either complete generation, never mixing.
- [x] 3.4 Verify trait-object default `None` falls back to the original Arc and existing non-versioned inline/deferred backing behavior remains compatible.
- [x] 3.5 Demonstrate missing/invalid pinned old-source failure with a valid newer generation available, proving no fallback or mixed completion; treat physical source disruption as an intentional contract violation.
- [x] 3.6 Review provider wiring to establish exactly one selection before metadata and the same Arc in its per-command runtime; pinned-view tests alone do not establish this boundary.

## 4. Windows and Ownership Verification

- [x] 4.1 Plan an observed single multi-chunk `GetFileData` command with selection before metadata and publication while it remains active. Establish command ID, requested span, and ordering rather than equating partial OS reads with one hydration.
- [x] 4.2 Where that observation is achievable, verify wholly pinned old-generation content, then a later actual hydration uses the current generation through existing explicit cache operations as needed. Otherwise report native deterministic proof separately from Windows race-based integration and its limitation.
- [x] 4.3 Run relevant native versioned/provider/request/hydration tests in default and `perf-trace` builds using offline locked dependencies; keep existing cancellation, shutdown, retirement, and C10/C12/C11 regression assertions.
- [x] 4.4 Run selected fresh-debug-DLL/current-TypeScript Windows hydration, lifecycle, cancellation, notification-retirement, and close integration checks; preserve artifacts and exact commands/results.
- [x] 4.5 Parent independently validates final source/evidence and completes the reviewer gate; revalidate this OpenSpec change before any separately authorized commit.

Final parent evidence: 160 native tests passed in each default/perf-trace build; fresh Windows suite passed 73 with one symlink-privilege skip. The preserved pre-fix DLL mixed 16 MiB g1/48 MiB g2 within command 2; the fixed command returned wholly g1 and command 4 after explicit cache deletion returned wholly g2. The Windows trigger is timing-based (`sdkOverlap: "unobserved"`); native tests and reviewed same-Arc provider wiring establish deterministic coherence. Typecheck/conformance, strict OpenSpec validation, TypeScript/release-native builds, and the unchanged contention guard (1.135x < 3.0x) passed. No blocking reviewer findings remained.

## 5. Phase 4 — Content identity and unique generation publication

- [x] 5.1 Clarify snapshot selection, cached placeholder identity, caller-owned ContentIDs, and store-local generation history in the contract.
- [x] 5.2 Reject conflicting identity buckets even on path matches; exclude non-file content sources and preserve equivalent aliases and ProviderID-independent lookup.
- [x] 5.3 Record published IDs atomically with snapshot CAS; retain only labels and do not consume IDs on failed validation/publication.
- [x] 5.4 Add native regressions for identity conflicts, symlink path reuse, pinned ranges, missing old identities, reused generation IDs, and failed publication; add public integration coverage for generation reuse.
- [ ] 5.5 Run strict OpenSpec validation, default/all-feature native tests, Windows integration (including rename and cache operations), and packaging verification on the supported Windows environment.
- [x] 5.6 Review synchronous delta timing on representative workloads; retain the existing API unless measurements justify further changes. Windows v0.0.9 release measurements (single run per size/mode): 256 entries 3.54–8.38 ms, 1024 entries 11.44–29.95 ms, 4096 entries 50.36–119.06 ms (apply time; next event-loop turn up to 119.46 ms). Synchronous API retained; large bursts may occupy the event loop.
