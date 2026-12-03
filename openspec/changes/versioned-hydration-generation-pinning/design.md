# Design — Versioned Hydration Generation Pinning

## Context

At Base `0fec435c020fd9612e1c87e5399b6d1b50647413`, `NativeVersionedFileBacking` stores `RwLock<Arc<VersionedFileSnapshot>>`. Publication replaces that Arc under a write lock. `get_placeholder`, `enumerate_directory`, and `read_file` each call `current()` independently. `ProviderRuntime::get_file_data` obtains metadata from `self.backing` and supplies another clone of that live backing to `HydrationRuntime::new`; successive chunks therefore resolve against independently selected snapshots.

The existing bootstrap provider delta supplies the backing, source validation, hydration, cache-operation, and asynchronous ownership contracts. This additive delta refines versioned hydration only. A hydration command means one actual ProjFS file-data command and all its internal chunks, not an arbitrary sequence of application or OS reads.

## Goals / Non-Goals

### Goals

- Select one generation before hydration metadata lookup and retain it for metadata, projected size, source mapping, and every chunk in that command.
- Precisely define selection relative to publication and distinguish a new actual hydration from reading already cached data.
- Use the existing native I/O dispatcher and provider command lifecycle, with default compatibility for other backing implementations.
- Keep source ownership with the caller and fail without selecting a newer generation when the pinned source cannot satisfy a read.

### Non-Goals

- Automatic cached-placeholder refresh, invalidation, rehydration, or source retention after publication.
- New public API, public compare-and-swap operation, native bridge regeneration, or stronger physical-file identity/lease guarantees.
- Snapshot semantics for callback-backed or static backings that do not opt into pinning.
- Changes to `provider/runtime/hydration.rs`, cancellation/shutdown state machines, C10 chunk admission, C12 panic-claim cleanup, or C11 ABI containment.

## Decisions

### 1. Select at snapshot capture before metadata

For an accepted file-data command, `ProviderRuntime::get_file_data` selects a backing once after path validation and command registration, before any metadata dispatch for that hydration. The versioned implementation captures its current snapshot Arc under the existing read lock. That capture is the linearization point; selecting and cloning the Arc happen while publication cannot replace it.

Publication completed before capture selects the new snapshot; publication after capture leaves the selected old snapshot in use. If publication races capture, either complete generation is permissible according to lock ordering. There is no interval in which one command may adopt metadata from one snapshot and source mapping or bytes from another. Later commands repeat selection; they do not inherit a previous command's pin. The selected snapshot defines the available mappings, not the identity of a cached placeholder. With VersionInfo, the provider uses `pin_hydration_for_version` and the pinned view resolves its ContentID in that snapshot once for the command's path. It prefers the matching ordinary-file path after validating the indexed identity bucket. Without VersionInfo the existing path-based selection applies.

### 2. Object-safe optional internal seam

Add this default method to the existing core-facing `BackingSource` trait:

```rust
fn pin_hydration(&self) -> Option<Arc<dyn BackingSource>> {
    None
}
```

The trait's existing `Send + Sync + 'static` bounds remain. `None` means use the existing backing Arc for that command; it is not an error or a promise of snapshot consistency. Existing non-versioned implementations need no new method bodies. `NativeVersionedFileBacking` overrides it to return `Some` containing a private view that owns one `Arc<VersionedFileSnapshot>`.

Provider wiring selects once with the equivalent of:

```rust
let hydration_backing = self.backing.pin_hydration()
    .unwrap_or_else(|| Arc::clone(&self.backing));
```

Use that same selected Arc for `get_placeholder` and, via `Arc::clone`, the per-command `HydrationRuntime::new`. Both inline and deferred metadata paths retain the selected runtime. Continuations cannot re-pin or access the live versioned publisher. No change is needed in the hydration module: it already keeps an owned backing Arc and uses it for each chunk and transfer cap.

The alternative default `fn pinned(self: Arc<Self>) -> Arc<dyn BackingSource> { self }` fails E0277 because default `Self` can be unsized. Adding `Self: Sized` would prevent calling that method through the provider's trait object; requiring every implementation to override it creates avoidable churn. A disposable Rust diagnostic confirmed the failure and that the chosen optional method compiles and dispatches through `Arc<dyn BackingSource>`, with default fallback preserving Arc identity.

### 3. One immutable dispatch implementation, two views

The private pinned view stores the snapshot Arc and implements the existing backing operations. Move the existing thin placeholder, directory, and file-read dispatch bodies into shared immutable snapshot helpers. The live backing calls the helpers with its freshly captured `current()` snapshot; the pinned view calls them with its retained snapshot. Do not copy the dispatch algorithms into a second implementation.

The file-read helper resolves the entry in the supplied snapshot and passes its source path and projected size to the existing `file::io::dispatch_read` free function, with the original request/completion and admission semantics. Both views retain the current native-file transfer-cap behavior. No executor, source-validation, error-mapping, completion, or retirement algorithm is duplicated.

The live backing continues to provide current namespace lookup/enumeration outside hydration. The pinned view is private and cannot publish deltas. It retains immutable namespace/metadata/source-path mappings, not source files, open handles, or a physical-file identity guarantee. Retaining snapshot data until command ownership ends is sufficient for generation selection and does not introduce a separate public release API.

### 4. Publication and projection cache remain independent

`applyDelta` publishes a new namespace generation using existing validation and base-generation rules plus a store-local prohibition on reusing successfully published generation IDs. A single native publication lock guards the current snapshot Arc and a HashSet of published generation labels, including the initial label. Prepare deltas outside the write lock; under the lock first compare the captured Arc to the current Arc, then insert the unused target label and replace the current snapshot. Validation, stale or duplicate failures do not consume a new label. The set holds labels, not snapshots; its memory grows with the number and length of generation IDs. No public signature changes are needed. A logical replacement or deletion affects later selections but cannot alter a captured view.

Publication itself does not refresh cached placeholder metadata or discard hydrated bytes. A later application read satisfied from the OS cache may produce no new hydration command and offers no evidence of a fresh selection. Existing explicit cache mutation/clearing operations retain their existing effects and safeguards; callers use them as appropriate when they need the projection to reflect a publication. When ProjFS reports an existing placeholder's VersionInfo (which can accompany its original path after rename), select matching content from the captured snapshot rather than substituting bytes at the current path. ProviderID is opaque caller metadata; ContentID is a store-local immutable content/size identifier. The existing persistent index excludes directories and symlinks. Check the bucket for conflicting registered source paths or sizes even when the reported path matches. Equivalent aliases can be used; prefer the matching ordinary-file path. Missing identities fail closed and no old snapshot is searched. Callers must retain mappings for old cached identities they still need, or explicitly update/delete the cached placeholders. The caller must not reuse an identity for different bytes or change its meaning across ProviderID formats. No historical content registry, hashing, or detection of arbitrary same-size content violations is added. Existing range/metadata validation still applies.

### 5. Caller-owned sources and failures

Callers must keep source files available and immutable while commands using their generation may still need them. A logical entry deletion is distinct from physical source deletion. Keeping an old snapshot alive does not lease its source path or make a removed physical file readable.

If the selected source is absent, unreadable, has a detected size/regular-file mismatch, or produces an invalid/short read, propagate the existing failure through normal command ownership. Never retry against the publisher's current generation or splice newer bytes into partially written data. This is fail-closed completion, not rollback of chunks already accepted by ProjFS. Existing source checks and the immutability precondition remain; this change adds no content hashing or detection guarantee for arbitrary same-size physical mutations that violate the caller contract.

## Acceptance and Evidence Plan

The parent owns final validation; the implementation lane supplies focused evidence. Use native deterministic tests for snapshot semantics and provider wiring review for single selection before metadata. Claim real command-overlap coverage only if the Windows evidence actually observes it.

| Acceptance claim | Minimum evidence and boundary |
| --- | --- |
| Metadata, size, source mapping, and multiple reads remain pinned across replacement | Capture generation A, publish B with a different source and size before A's metadata lookup, then inspect A metadata and read multiple non-overlapping ranges through the same pinned view, including after a further publication. Keep A's physical file valid. Assert all bytes/size are A. Review provider wiring uses that selected Arc for metadata and its per-command runtime. |
| Logical deletion does not redirect an active selection | Capture A, delete the logical entry in B, then verify A metadata and multiple reads still use A while a fresh selection reports missing. Do not physically delete A's source in this test. |
| A later actual selection uses the latest generation | Capture again after completed B publication and verify B metadata/source/bytes. Treat this as native selection evidence unless a new actual Windows hydration command is observed. Include a controlled publication/capture race accepting either complete snapshot but never mixed results. |
| Other backing modes preserve their behavior | Exercise default `None` through a trait object, fallback to the original Arc, and existing static/callback inline/deferred behavior. No new override is required on these backings. |
| Old-source failure cannot fall forward | Capture A, publish valid B, then remove A's physical source or create a detected size mismatch as an intentional contract-violation test. A read must fail with the existing error; B's valid data must not substitute. Restore/dispose test files. |
| Ownership remains unchanged | Run relevant existing request, hydration, retirement, cancellation, and close checks in default/perf-trace builds; retain C10/C12/C11 regressions. Run selected fresh-DLL Windows lifecycle/cancellation/close integrations. Do not modify their state machines or weaken their assertions. |

### Real-Windows overlap qualification

A Windows test must identify one actual `GetFileData` command (command ID and a multi-chunk requested span), establish that A was selected before metadata, and show B publication while that command is still active before its final chunk. Assert the command's content is entirely A, then separately observe a new actual hydration selecting B using existing cache operations when necessary.

Prefer existing diagnostics/trace observations and externally controlled fixture timing. Lowering the existing debug transfer cap can ensure multiple chunks, but a large file or a sequence of partial OS reads alone does not prove one command or an overlap. If available observation cannot establish selection/publication/chunk ordering, record the native deterministic proof and the Windows race-based smoke result separately, with no deterministic single-command claim. Any additional synchronization affordance belongs to implementation review, not a new public API in this change.

## Risks / Trade-offs

- A selected Arc keeps the old immutable snapshot reachable for the command; structural sharing limits duplication, but old snapshots can live longer than the current slot.
- The snapshot protects generation consistency only under the existing caller-owned immutable-source contract. Keeping the mapping does not preserve physical storage.
- Cache state and OS command boundaries can hide publication in integration tests; observations must distinguish new hydration from cached reads.
- Forgetting to use the selected Arc for metadata is the key wiring failure even if pinned-view unit tests pass; review that boundary explicitly.

## Implementation Gate and Rollout

This phase changes only OpenSpec artifacts and disposable signature diagnostics. After parent specification review, run upstream impact analysis before editing existing symbols. Implement the optional seam, shared snapshot helpers/private view, and single provider selection in the scoped modules; keep hydration and ownership fixes intact. Validate tests against current source with offline locked Cargo and a freshly built DLL/current TypeScript. No public API migration or dependency addition is required.

## Phase 4 contract clarification

The content-identity and generation-ID clauses refine the original command-scoped selection design. The earlier implementation-gate descriptions and acceptance evidence describe the original pinning work, not verification of the Phase 4 changes. Add separate regressions for a matching-path identity conflict, a symlink at the reported path, old identity resolution across publication and removal, rejected generation reuse, and failed-publication ID reuse. Preserve the original read/cancellation/ownership tests. Windows and strict OpenSpec verification must be rerun for the new contract.

Microsoft ProjFS documents the original-path/VersionInfo behavior in [Providing file data](https://learn.microsoft.com/en-us/windows/win32/projfs/providing-file-data) and the provider-defined identifiers in [PRJ_PLACEHOLDER_VERSION_INFO](https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/ns-projectedfslib-prj_placeholder_version_info). The global ContentID lookup and generation-ID history are package contracts, not Windows requirements.

## References

- `openspec/config.yaml`
- `openspec/changes/bootstrap-generic-projfs-package/specs/projfs-provider/spec.md`
- `native/src/backing/mod.rs`
- `native/src/backing/versioned.rs`
- `native/src/backing/file/io.rs`
- `native/src/provider/runtime.rs`
- Disposable signature evidence: `D:\Temp\opencode\c1-spec-gate-0fec435`
