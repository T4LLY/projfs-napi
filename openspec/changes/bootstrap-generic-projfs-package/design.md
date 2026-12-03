# Design — Generic ProjFS Package Foundation

## Context

See `proposal.md` for motivation. The existing demand-runtime implementation proves the basic Rust/napi-rs ProjFS approach, but its public model is coupled to demand-runtime concepts. This repository starts from a generic provider boundary instead of preserving that coupling.

The provider behavioral contract is defined in `specs/projfs-provider/spec.md`; the stable TypeScript boundary is defined in `specs/projfs-public-api/spec.md`. This design defines the architecture and file ownership behind those contracts; demand-runtime migration is intentionally external.

## Goals / Non-Goals

### Goals

- Keep the package usable by arbitrary Node.js/TypeScript applications.
- Support the full provider-facing ProjectedFSLib surface of the pinned Windows SDK.
- Keep Windows ABI ownership and callback lifetime in Rust.
- Preserve an optimized native path for local-file-backed hydration.
- Allow dynamic providers through a host callback backing implementation.
- Keep provider lifecycle, namespace operations, notifications, backing behavior, N-API adaptation, and Win32 interop as separate responsibilities.
- Make demand-runtime an ordinary downstream consumer.

### Non-Goals

- Reimplement demand-runtime baseline, canonical revision, workspace, lease, publication, synchronization, or recovery semantics.
- Make immutable demand-runtime projection snapshots the universal provider model.
- Expose raw Win32 pointers or ProjectedFSLib-owned memory through the TypeScript API.
- Put demand-runtime adapters inside this package.

## Decisions

### 1. Dependency direction

The dependency direction is one-way:

```text
Application / demand-runtime
        |
        v
TypeScript public API
        |
        v
N-API adapter
        |
        v
Rust provider core
   |             |
   v             v
Backing source   Win32 adapter
                     |
                     v
              ProjectedFSLib.dll
```

The Rust provider core does not depend on N-API. N-API adapts JavaScript values and callbacks into core interfaces. This prevents Node-specific mechanics from becoming part of provider correctness.

### 2. Provider core is independent from backing implementation

The provider core owns virtualization lifetime, callback dispatch, command ownership, enumeration state, placeholder operations, notification routing, cancellation, and shutdown.

Backing behavior is supplied behind a core-facing abstraction:

```text
BackingSource
├── NativeFileBacking
└── NapiCallbackBacking
```

`NativeFileBacking` lives below the N-API boundary and performs local range reads directly in Rust. Non-zero local-file reads are dispatched to a package-owned native-file I/O executor that is separate from the N-API native-operation executor, so blocking filesystem calls do not occupy the originating ProjFS callback thread. The native-file lane uses a bounded non-blocking admission queue sized to the worker count, allowing at most one waiting newly admitted read per active worker. Newly arriving reads fail closed when that queue is saturated. The provider hydration state machine marks the first file-read request as a new admission and later chunks as continuations explicitly in the owned core request value; admission semantics do not depend on the worker thread or thread-local callback context. A chunk continuation produced by an already-accepted native-file hydration is therefore not treated as a fresh callback admission: it is handed to a package-owned continuation-admission lane that may wait for I/O queue capacity away from ProjFS callback threads. While such a continuation is waiting, new reads fail closed so newly arriving work cannot repeatedly steal the capacity required for accepted hydration progress. This capacity rule is private resource management, not a public concurrency guarantee. `NapiCallbackBacking` is implemented by the N-API layer against the same core-facing contract. Core modules therefore do not import N-API types.

The core-facing contract is `BackingSource`. It receives owned request values for placeholder lookup, directory enumeration, and ranged file reads. Each operation returns either an inline `BackingDispatch::Complete` result or `BackingDispatch::Pending`. Pending operations receive a one-shot `BackingCompletion` continuation whose owned result can be delivered after the originating native callback has returned. Native-file reads use the same pending contract: the worker owns only local-file inputs and the continuation, while `BackingRetirement` drops that continuation when cancellation or shutdown retires the provider command. A worker checks that continuation before beginning a queued local-file read, so retirement that wins before execution avoids the filesystem I/O entirely; retirement that races an already-running blocking read still discards its late result. A late worker result therefore cannot regain provider command or virtualization-context ownership. This seam does not prescribe a Rust async runtime and does not expose N-API promises, JavaScript values, Win32 callback data, or ProjectedFSLib buffer ownership.

`CommandCoordinator` maintains both the native command-id registry and the owned request-id lookup used by deferred completions. Individual registered-command removal is centralized in `RegistryState::remove_command`, which retires the command record and its request index together; final shutdown clears both maps as one bulk terminal operation. Invalid or duplicate pending-phase transitions therefore cannot leave an orphan request lookup after the command record has been rejected.

Backing reads return owned file bytes. Alignment, ProjectedFSLib aligned-buffer allocation, chunk planning, and `PrjWriteFileData` remain namespace/provider responsibilities rather than backing-store responsibilities. The native file implementation may therefore perform direct ranged file I/O on its dedicated blocking-I/O lane without moving hydration buffer ownership into the backing contract.

The package must not require a snapshot model for all providers. A static/file-backed provider may use indexed immutable data internally, while a callback-backed provider may resolve namespace and content dynamically.

### 3. Win32 interop is isolated

All ProjectedFSLib and Win32 FFI is contained under `native/src/windows/`. The rest of the Rust code operates on owned or explicitly lifetime-safe Rust values.

Raw `PRJ_*` structures, callback-data pointers, aligned ProjFS buffers, HRESULT conversion, and direct `Prj*` calls do not cross into TypeScript.

### 4. N-API is an adapter, not the provider runtime

The N-API layer is responsible only for:

- converting public JavaScript/TypeScript values to native values;
- exposing provider handles and operations;
- implementing the callback-backed host bridge;
- converting native events/errors back to stable JavaScript values.

Provider state machines and correctness rules remain in Rust core modules so they can be unit-tested without Node.js.

### 5. Repository layout

The initial production layout is:

```text
projfs/
├── package.json
├── tsconfig.json
├── README.md
│
├── openspec/
│   ├── config.yaml
│   └── changes/
│
├── src/
│   ├── index.ts
│   ├── provider.ts
│   ├── entry.ts
│   ├── backing-store.ts
│   ├── file-backing-store.ts
│   ├── notifications.ts
│   ├── errors.ts
│   └── native.ts
│
├── native/
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       │
│       ├── provider/
│       │   ├── mod.rs
│       │   ├── lifecycle.rs
│       │   ├── requests.rs
│       │   ├── cancellation.rs
│       │   ├── notification_runtime.rs
│       │   ├── runtime.rs
│       │   └── runtime/
│       │       ├── enumeration.rs
│       │       └── hydration.rs
│       │
│       ├── namespace/
│       │   ├── mod.rs
│       │   ├── entry.rs
│       │   ├── enumeration.rs
│       │   ├── placeholder.rs
│       │   ├── hydration.rs
│       │   └── state.rs
│       │
│       ├── notification/
│       │   ├── mod.rs
│       │   ├── event.rs
│       │   └── mapping.rs
│       │
│       ├── backing/
│       │   ├── mod.rs
│       │   └── file.rs
│       │
│       ├── windows/
│       │   ├── mod.rs
│       │   ├── placeholder/
│       │   │   ├── mod.rs
│       │   │   ├── buffer.rs
│       │   │   ├── security.rs
│       │   │   ├── extended_attributes.rs
│       │   │   └── streams.rs
│       │   ├── projfs.rs
│       │   ├── projfs/
│       │   │   ├── callback_data.rs
│       │   │   ├── callbacks.rs
│       │   │   ├── context.rs
│       │   │   ├── lifecycle.rs
│       │   │   ├── notification.rs
│       │   │   ├── types.rs
│       │   │   └── wide.rs
│       │   └── error.rs
│       │
│       └── napi/
│           ├── mod.rs
│           ├── types.rs
│           └── callback_backing.rs
│
├── tests/
│   ├── unit/
│   └── windows/
│
└── examples/
    ├── file-backed/
    └── callback-provider/
```

### 6. File ownership rules

- `src/provider.ts` owns the public provider lifecycle object, not namespace algorithms or backing-store implementations.
- `src/entry.ts` owns domain-neutral public namespace/metadata value types.
- `src/backing-store.ts` owns the host callback contract; `src/file-backing-store.ts` owns the optimized local-file configuration API.
- `src/native.ts` is only the native addon loader/typed bridge.
- `native/src/provider/` owns provider lifetime and asynchronous command ownership.
- `native/src/namespace/` owns enumeration, placeholder, hydration, and on-disk state behavior.
- `native/src/notification/` owns notification masks, mapping, and event translation.
- `native/src/backing/` owns N-API-independent native backing contracts and implementations.
- `native/src/windows/` is the sole raw ProjectedFSLib/Win32 boundary.
- `native/src/napi/` may depend on the provider core, but provider/core modules MUST NOT depend on `napi/`.

If a module begins accumulating responsibilities from another listed area, split the responsibility at the boundary rather than adding helper layers that preserve the coupling.

### 7. Full-support conformance boundary

"Full support" is defined against the provider-facing ProjectedFSLib API surface present in the Windows SDK pinned by the package build. A Windows integration/conformance suite must track that surface explicitly. SDK upgrades are not complete until the conformance mapping is reviewed and updated.

This avoids an ambiguous claim of perpetual support for future Windows APIs while preventing silent omission of APIs in the SDK the package actually targets.

Conformance and behavioral verification have separate responsibilities. The conformance suite verifies the pinned SDK inventory, explicit mapping-or-gap status, private bridge-version synchronization, and that the executable verification suites remain wired. It MUST NOT treat literal implementation-source matches as proof that runtime behavior exists. Native invariants belong in Rust unit tests, real ProjectedFSLib behavior belongs in the Windows integration suite, and public TypeScript/examples belong under strict typecheck. Static source inspection is reserved for declarative values that cannot be exercised portably at conformance time, such as the exact dependency pin, the generated binding declarations that define the pinned SDK inventory, and the private bridge-version declarations.

### 8. Phase 1 public API boundary

The package exposes one public provider handle per virtualization root. The public boundary is intentionally small; feature-specific operations are added by the later capability specifications without leaking Win32 callback structures into the API.

The Phase 1 public symbol ownership is fixed as follows:

| Symbol | Owner | Responsibility |
| --- | --- | --- |
| `createProvider` | `src/provider.ts` | Create and start a provider for one virtualization root and return its lifecycle handle. |
| `markDirectoryAsPlaceholder` | `src/provider.ts` | Designate a virtualization root or convert an existing directory to a directory placeholder without coupling that one-time operation to provider start. |
| `Provider` | `src/provider.ts` | Own the running provider lifetime and package-level provider operations. |
| `ProviderOptions` | `src/provider.ts` | Supply the virtualization root, backing implementation, and provider configuration. |
| `Entry`, `EntryMetadata` | `src/entry.ts` | Represent domain-neutral projected namespace and metadata values. |
| `BackingStore`, `CallbackBackingStore` | `src/backing-store.ts` | Describe the host-backed namespace/content contract without Win32 or N-API values. |
| `FileBackingStore` | `src/file-backing-store.ts` | Configure the optimized native local-file-backed path. |
| `Notification`, `NotificationMapping` | `src/notifications.ts` | Represent stable notification values and mapping configuration. |
| `ProjFsError` | `src/errors.ts` | Represent stable package errors with native details translated behind the boundary. |

`src/index.ts` is the only package entry point and re-exports the supported public symbols. `src/native.ts` is private package infrastructure and MUST NOT be exported from `src/index.ts`.

Phase 1 does not freeze every field of every feature-specific value. Placeholder version identifiers, extended metadata, notification payload variants, file-state values, and update/delete options are defined by the later capability specifications that implement those ProjFS surfaces. Those additions MUST fit the ownership above rather than creating a second public abstraction for the same responsibility.

There is no public `Projection` abstraction in the initial API. A running `Provider` already represents the ProjFS virtualization instance for one root; introducing a second lifecycle object would duplicate ownership without adding a distinct responsibility. If a later requirement demonstrates a separate lifecycle, that must be introduced by an explicit OpenSpec change.

### 9. Phase 2 repository foundation

The root npm package uses the scoped public identity `@t4lly/projfs-napi`. Release timing and publication policy remain separate from this architecture contract; the repository package metadata MUST keep this scoped identity when producing npm artifacts.

The Rust crate is likewise an internal `cdylib` named `projfs-native` with `publish = false`. Its Phase 2 N-API surface contains only a private ABI/version handshake used by `src/native.ts` to prove the build/load boundary. Provider operations are not exposed through that handshake and remain owned by later phases.

The TypeScript loader is private and accepts the napi-rs platform-tagged Windows binary name plus the untagged local-build binary name. No raw native binding is re-exported from `src/index.ts`.

Production module paths from the repository layout are created in Phase 2, but modules owned by later phases contain no placeholder behavior. They reserve file ownership only, preventing the repository scaffold from silently implementing future provider semantics.

### 10. Phase 3 Windows boundary

The Windows binding version is pinned exactly because the package defines "full support" against a known provider-facing ProjectedFSLib surface. Updating the binding baseline is therefore an explicit conformance event rather than an incidental dependency refresh.

`native/src/windows/error.rs` owns HRESULT interpretation and common Win32 error identities. It returns native Rust errors and never constructs `napi::Error`; conversion to public JavaScript errors belongs to the N-API adapter.

`native/src/windows/projfs.rs` is the Windows-adapter façade. Its `projfs/` submodules separate UTF-16 conversion, safe value wrappers, context operations, lifecycle ownership, notification ABI values, callback data, and raw callback trampolines while keeping every raw ProjectedFSLib structure under `native/src/windows/`. Provider-defined placeholder identifiers are represented as exact 128-byte values. They are never silently truncated from strings.

Phase 3 intentionally keeps `PRJ_CALLBACKS`, raw instance-context pointers, and the actual `PrjStartVirtualizing` call private inside the Windows adapter. The provider-lifecycle phase will add the callback bridge and lifetime ownership before any core module can start a virtualization instance. This prevents a temporary raw-FFI API from becoming an architectural dependency.

The following operations are exposed to the native core only through domain-neutral wrappers in this phase:

- mark a virtualization root or directory placeholder;
- query on-disk ProjFS file state;
- compare and match file names using ProjFS collation semantics;
- detect ProjFS wildcard expressions;
- clear the negative-path cache;
- query virtualization instance ID and write alignment.

Enumeration buffers, placeholder writes, file-data writes, update/delete controls, extended placeholder information, and command completion are introduced only by their owning native-core capability phases rather than exposed as raw Phase 3 FFI.

### 11. Phase 4 virtualization lifecycle

The provider lifecycle starts only a virtualization root that has already been designated as a ProjFS virtualization root. It does not call `PrjMarkDirectoryAsPlaceholder` on every start. Root designation is a one-time operation for a newly established virtualization instance, so root creation/reuse policy remains separate from start/stop ownership.

The Windows adapter owns the `PRJ_CALLBACKS` table and the raw `InstanceContext` pointer. The provider core supplies an `Arc<dyn RequiredCallbacks>` containing only the five callbacks ProjFS requires for a synchronous provider. The adapter boxes that `Arc` at a stable address, passes only the opaque address to `PrjStartVirtualizing`, and reconstructs no ownership from callback threads. Raw callback structures therefore remain inside `native/src/windows/`.

Callback trampolines convert raw callback arguments into lifetime-safe wrapper values before dispatch. A panic is contained at the FFI boundary and becomes `E_FAIL` rather than unwinding through ProjectedFSLib. Optional query, notification, and cancellation callbacks remain unset until their owning phases implement the corresponding semantics.

Mutex poison handling follows the ownership invariants of the guarded state rather than a repository-wide "always recover" rule. `CommandCoordinator` deliberately fails closed after poison because its command map, request index, phases, cancellation state, retirement handles, and native-access claims must agree for exactly-once completion and virtualization-context safety; blindly accepting a poisoned registry could violate those invariants. Disposable directory-enumeration sessions instead recover by discarding the entire poisoned session map and clearing the poison marker, so stale enumeration ids fail while later `START_DIRECTORY_ENUMERATION` callbacks can establish clean sessions. Single-index callback/notification pending maps, the scalar provider-operation tracker, and the native executor receiver may recover their guards because they do not encode a second cross-structure ownership graph and execute no external provider code while those mutexes are held.

Shutdown ordering is fixed as:

1. mark the callback instance as stopping so newly entering required callbacks fail with `ERROR_OPERATION_ABORTED`;
2. call `PrjStopVirtualizing`;
3. only after the native instance has stopped, release the boxed callback instance context;
4. make repeated provider-core close operations no-ops.

`VirtualizationContext` is RAII-owned and performs the same ordered stop from `Drop`, so a native context cannot be leaked merely because an upper layer exits early. Async command draining is intentionally not part of this phase; exactly-once async completion and cancellation races remain task 4.2.

### 12. Phase 5 asynchronous command ownership

Every required provider callback is tracked from callback entry, before provider code can decide to pend the operation. This is necessary because ProjFS may invoke `PRJ_CANCEL_COMMAND_CB` concurrently with the original callback. Cancellation therefore cannot be modeled only after `ERROR_IO_PENDING` has been returned. A cancellation that reaches the adapter before the original callback has registered its command is retained as an early-cancellation marker and consumed by that callback on entry rather than being lost.

`native/src/provider/requests.rs` owns the command registry, request-to-command index, shutdown coordination, and condition-variable arbitration. The per-command transition model is isolated in `native/src/provider/requests/command.rs`: a callback begins in `Invoked`, may register one async request and move through `Registered` to `Pending`, and may have exactly one completion claim move it to `Completing`. `Registered`, `Pending`, `NativeAccess`, and `Completing` carry their request id and virtualization context as part of the state itself rather than as independently optional fields, so invalid phase/data combinations are not representable inside a command record. A pending command may also enter the short-lived `NativeAccess` phase while provider core performs a native operation such as a streamed `PrjWriteFileData` before final completion; it returns to `Pending` afterward unless cancellation or shutdown retired it during that access. A cancellation token is shared with the eventual worker so cancellation is cooperative as well as preventing a later native completion.

The Windows adapter invokes command-entry and command-exit hooks around every required callback and installs `PRJ_CANCEL_COMMAND_CB`. A callback that returns `ERROR_IO_PENDING` without first registering an async request is rejected as an invalid provider state instead of creating an untracked native command. `PrjCompleteCommand` remains isolated in `native/src/windows/`; the provider command coordinator receives only the lifetime-safe virtualization-context wrapper.

Shutdown ordering is extended as follows:

1. stop accepting new command registrations and mark non-completing work cancelled;
2. wait for any command that already owns completion to finish its single `PrjCompleteCommand` call;
3. stop the virtualization instance;
4. discard callback-local command records that could only have belonged to callbacks being drained by `PrjStopVirtualizing`.

No timeout is used to guess that an in-flight native access or completion is safe to abandon. The context remains valid until short-lived native access and final completion ownership have both been resolved, so shutdown cannot race `PrjWriteFileData` or `PrjCompleteCommand` against `PrjStopVirtualizing`. Extended completion parameters for asynchronous enumeration are added when callback-backed enumeration is wired in Phase 14; asynchronous notification-mask completion remains in its later owning phase.

### 13. Phase 6 directory enumeration

`native/src/namespace/entry.rs` owns the native domain-neutral directory-entry value used by the provider core. Entry names remain Windows `OsString` values so the native layer does not narrow NTFS/ProjFS names through UTF-8. Enumeration entries are child names rather than paths, so empty names, `.`/`..`, embedded NULs, and path separators are rejected before they reach ProjectedFSLib. Basic metadata retains every `PRJ_FILE_BASIC_INFO` field without exposing that raw Win32 structure outside `native/src/windows/`.

`native/src/namespace/enumeration.rs` owns one state record per ProjFS enumeration GUID. The first GET whose backing listing resolves successfully captures one sorted backing-entry snapshot for that enumeration session together with the search-expression classification and a next-entry cursor. Continuation GETs fill directly from that captured snapshot and do not re-dispatch directory enumeration to the backing source; an explicit restart resets the cursor and recaptures only the search expression, not the directory snapshot. This follows the ProjectedFSLib enumeration-session model and avoids repeatedly cloning, sorting, and discarding a backing listing that the session would not adopt. The cursor is an index into the immutable captured ordering, so continuation work resumes at the next unconsumed entry instead of rescanning names from index zero against a bookmark. Native-file and callback-backed sources therefore share one stable per-session view while provider command ownership remains outside namespace state.

Enumeration follows the ProjectedFSLib contract exactly:

1. the first `GET_DIRECTORY_ENUMERATION` call is treated as a restart even if the restart flag is absent;
2. the search expression is captured on that first call and ignored on continuation calls;
3. an explicit restart clears the bookmark and captures the new search expression;
4. search-expression wildcard classification is captured once per first/restart request, matching uses `PrjFileNameMatch`, and ordering uses `PrjFileNameCompare`;
5. continuation requests reuse the captured directory snapshot and advance an index cursor without another backing enumeration;
6. an entry that does not fit remains the next entry to retry;
7. insufficient buffer before any entry is emitted returns `ERROR_INSUFFICIENT_BUFFER`, while insufficient buffer after one or more emitted entries returns `S_OK`;
8. the single-entry flag is honored by returning after one successfully emitted entry.

`DirectoryEntryBufferHandle` remains a safe opaque wrapper in the Windows adapter. Only that adapter constructs `PRJ_FILE_BASIC_INFO` and calls `PrjFillDirEntryBuffer`; namespace code receives an `Added`/`InsufficientBuffer` result and never owns the native buffer. Extended directory information and symlink enumeration are intentionally left to the placeholder/extended-info phase rather than being partially implemented here.

### 14. Phase 7 placeholder creation and extended information

Placeholder creation is kept separate from on-disk placeholder replacement. `namespace/placeholder.rs` owns the provider-core value that combines basic metadata, the exact 128-byte provider/content identifiers, and optional extended information. `namespace/state.rs` remains the sole owner of `PrjUpdateFileIfNeeded` and `PrjDeleteFile`, so update policy and dirty/full/tombstone handling are not mixed into placeholder creation.

A symbolic link is not modeled as a third `EntryKind`. ProjectedFSLib represents a symlink as ordinary file-or-directory basic metadata plus `PRJ_EXTENDED_INFO` with `PRJ_EXT_INFO_TYPE_SYMLINK`. The native model therefore keeps file/directory identity in `EntryMetadata` and adds symlink target information orthogonally. This preserves directory symlinks and avoids inventing semantics that do not exist in ProjFS.

The Windows adapter owns construction of `PRJ_PLACEHOLDER_INFO` and `PRJ_EXTENDED_INFO`. Regular placeholders use `PrjWritePlaceholderInfo`; symlink placeholders use `PrjWritePlaceholderInfo2`. Directory enumeration follows the same rule: ordinary entries continue through `PrjFillDirEntryBuffer`, while symlink entries use `PrjFillDirEntryBuffer2`. Raw extended-info unions and UTF-16 pointers never leave `native/src/windows/`.

Windows runtime verification found an additional host precondition that is not encoded in the provider model. On the tested Windows system, `PrjWritePlaceholderInfo2` returned `ERROR_PRIVILEGE_NOT_HELD` (`0x80070522`) when `SeCreateSymbolicLinkPrivilege` was present but disabled in the calling process token. Enabling that same privilege with `AdjustTokenPrivileges` before launching the npm/Node test process made the unchanged symlink placeholder test pass. An ordinary `mklink` operation succeeded while the privilege was disabled, so ordinary symbolic-link creation is not a valid capability probe for the ProjFS placeholder path. This is recorded as observed Windows runtime behavior rather than generalized into a portable ProjectedFSLib API guarantee. The integration harness probes the token precondition before the provider call, while the strict verification launcher enables the privilege outside npm and requires the unchanged scenario to pass.

The optional EA, custom security descriptor, and alternate-stream variable-data regions of `PRJ_PLACEHOLDER_INFO` remain zero in this phase. They are not silently claimed as supported; the full-surface conformance inventory in task 6 must map those variable-data capabilities explicitly before the package can claim complete SDK coverage.

### 15. Phase 8 file-data hydration

`native/src/namespace/hydration.rs` owns the ProjFS-specific range calculation for one `PRJ_GET_FILE_DATA_CB` request. The backing implementation does not receive a raw callback buffer or decide Windows write alignment. Instead it receives hydration chunks whose offsets and lengths are already valid candidates for `PrjWriteFileData`.

A hydration plan expands an unaligned requested range outward so that each non-final write begins at and has a length that is a multiple of the virtualization instance `WriteAlignment`. Expansion is bounded by the file size. The write that reaches end-of-file may have a non-aligned length, matching the ProjectedFSLib contract. Requests whose `byteOffset + length` exceeds the known file size are rejected before any native write. Zero-length requests require no write.

The Windows adapter exclusively owns `PrjAllocateAlignedBuffer`, `PrjFreeAlignedBuffer`, and `PrjWriteFileData`. `AlignedBuffer` is RAII-managed and exposes only a mutable byte slice plus its exact length to native core code. The `DataStreamId` supplied by the originating callback is preserved as an opaque `GuidValue` and is passed unchanged to `PrjWriteFileData`. Raw aligned-buffer pointers never leave `native/src/windows/`.

Hydration does not impose a package-wide chunk-size policy in this phase. A caller asks `HydrationPlan` to split the aligned write span using an explicit maximum write length. Intermediate chunks remain alignment-sized, while the final EOF chunk may be shorter. This avoids both an arbitrary core tuning constant and a single potentially multi-gigabyte allocation; the native file-backed and callback-backed implementations can choose their own bounded transfer sizes in task 5 without changing ProjFS correctness.

The hydration core does not define a backing-store trait and does not perform local-file or JavaScript reads. Those remain tasks 5.1-5.3. Its responsibility ends at producing valid write chunks, allocating the ProjectedFSLib-required aligned buffer for a chunk, and submitting that filled buffer to the correct data stream.

### 16. Phase 9 on-disk state and cached-item mutation

`native/src/namespace/state.rs` owns interpretation of cached-item state and the package's mutation policy. The `native/src/windows/projfs/` adapter remains the only layer that knows `PRJ_FILE_STATE`, `PRJ_UPDATE_TYPES`, `PRJ_UPDATE_FAILURE_CAUSES`, `PrjUpdateFileIfNeeded`, or `PrjDeleteFile`. Upper layers receive booleans and structured results rather than raw ProjectedFSLib flags.

State inspection uses `PrjGetOnDiskFileState` and validates its result against the pinned SDK surface. Unknown bits fail closed. The SDK contract states that `FULL` and `TOMBSTONE` are exclusive states, so either one appearing with another state bit is treated as invalid native state rather than normalized. The state module does not issue state queries implicitly while holding provider/backing locks: Microsoft documents that `PrjGetOnDiskFileState` may itself cause provider callbacks and can therefore deadlock a provider that queries it from the wrong lock context.

Cached-item mutation is non-destructive by default. `UpdatePolicy::new()` maps to `PRJ_UPDATE_NONE`; dirty metadata, dirty data/full files, tombstones, and DOS read-only items are allowed only when the caller opts into the matching allowance. If ProjectedFSLib returns `ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION`, the Windows adapter validates and preserves the `PRJ_UPDATE_FAILURE_CAUSES` bitset and the namespace layer returns those blockers as a normal structured mutation result. Other failing HRESULTs remain native errors. A successful mutation accompanied by a non-zero failure cause, or a state-blocked result with no recognized cause, is treated as invalid native state.

`PrjUpdateFileIfNeeded` accepts `PRJ_PLACEHOLDER_INFO` but no `PRJ_EXTENDED_INFO`. Consequently a cached update containing symlink extended information is rejected before the native call rather than silently discarding the target. Changing such extended information requires the item to become virtual again and to be recreated through the placeholder path; the state module does not invent an SDK operation that does not exist. `PrjDeleteFile` affects only the cached local item. Whether the same path continues to exist in a backing store remains the responsibility of the later backing implementation.

### 17. Phase 10 notification mapping and event translation

`native/src/notification/mapping.rs` owns domain-neutral notification kinds, event sets, mapping roots, and per-event mask updates. Mapping roots are relative to the virtualization root; the empty path is retained as the root mapping. Absolute roots and parent traversal are rejected rather than normalized. Before crossing the Windows boundary, mappings are stably ordered from shallower roots to deeper descendants, preserving caller order for equal-depth roots. This intentionally follows observed Windows behavior and Microsoft's own File System Operation Notifications sample. Microsoft Learn is internally inconsistent here: the `PRJ_NOTIFICATION_MAPPING` prose says overlapping mappings must be supplied in descending depth, while the official sample orders them as root, child, then grandchild; on the tested Windows runtime, the deepest-first form is rejected by `PrjStartVirtualizing` with `E_INVALIDARG`. This discrepancy is documented here so the implementation is not changed back to deepest-first solely from the prose without re-validating actual Windows behavior.

The `native/src/windows/projfs/` adapter remains the only owner of `PRJ_NOTIFICATION`, `PRJ_NOTIFY_TYPES`, `PRJ_NOTIFICATION_MAPPING`, `PRJ_NOTIFICATION_PARAMETERS`, and the raw notification callback signature. `PrjStartVirtualizing` receives notification mappings only through its start-options structure, and `PRJ_NOTIFICATION_CB` is installed only when a notification registration exists. UTF-16 mapping roots remain alive for the complete native start call and are never stored as borrowed pointers in provider-core values.

`native/src/notification/event.rs` translates the callback into owned values: notification kind, command identifier, source path, optional destination path, file/directory identity, triggering-process metadata, and the deleted-on-close modification bit where ProjectedFSLib defines it. Empty strings are meaningful for rename operations that cross the virtualization-root boundary and therefore remain empty strings; only a null native pointer becomes `None`.

Pre-delete, pre-rename, pre-hardlink, and pre-convert notifications retain their veto semantics by returning the provider-selected HRESULT unchanged. Synchronous mask updates are accepted only for the notification kinds whose `PRJ_NOTIFICATION_PARAMETERS` union member carries a mask (`FILE_OPENED`, `NEW_FILE_CREATED`, `FILE_OVERWRITTEN`, and `FILE_RENAMED`). Other events fail closed if a handler attempts to attach such an update rather than writing through the wrong union member.

Notification callbacks enter the same command-entry/exit hooks as required provider callbacks. Consequently cancellation and shutdown cannot bypass Phase 5 ownership merely because an operation arrived through `PRJ_NOTIFICATION_CB`. This phase does not claim asynchronous notification-mask completion: a later callback-backed adapter may pend notifications using the existing command coordinator, but a mask returned after `ERROR_IO_PENDING` requires `PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS` and remains part of the phase that wires asynchronous host callbacks to completion.

### 18. Phase 11 core-facing backing abstraction

`native/src/backing/mod.rs` defines the N-API-independent `BackingSource` seam used by provider core. Placeholder lookup, directory enumeration, and ranged file reads receive owned request values. A backing implementation either returns an inline `BackingDispatch::Complete` result or retains the supplied one-shot `BackingCompletion` and returns `Pending`. Provider command ownership, cancellation, ProjectedFSLib buffers, and N-API promises remain outside this contract.

### 19. Phase 12 native local-file backing

`native/src/backing/file.rs` implements the static native backing path as an explicit projected-path index. The index maps a projected relative path to its placeholder metadata and, for an ordinary file, an independent local source path. It deliberately does not require the source directory tree to mirror the projected namespace; content-addressed stores and other blob layouts can therefore use the optimized native path without introducing application-specific concepts.

The index is validated before it can be used. Projected parents must exist before descendants after depth ordering, parents must be ordinary directories rather than files or directory symlinks, and duplicate sibling names are detected with `PrjFileNameCompare` semantics rather than Rust string equality. Ordinary files require an existing regular local source whose size matches the projected file size. Directories and symbolic links are namespace-only entries and cannot carry a local content source.

The versioned native-file backing applies stricter fail-closed validation for immutable sources when constructing an initial snapshot. Because content-addressed workloads may project many paths from the same immutable source, one initial build observes each exact local source path once and reuses that observation for every projected entry while still checking each entry's projected size independently. Distinct source observations are bounded to at most eight concurrent workers (and never more than the host parallelism or number of sources), avoiding serialized metadata I/O without creating unbounded filesystem pressure. Source observation opens a Windows metadata-only handle (`dwDesiredAccess = 0`); for versioned immutable sources the final path component is opened with `FILE_FLAG_OPEN_REPARSE_POINT` so file symlinks are rejected instead of followed, and the same handle-derived metadata must identify a regular file with the declared size and the Windows read-only attribute. Hydration continues to open the source with data-read access when bytes are actually requested. This consolidates immutable-source checks into the native observation already required for provider startup without adding another filesystem probe. Incremental versioned deltas apply the same immutable-source validation synchronously. Each delta observes each distinct source path at most once, using the same bounded batch observation as initial construction; per-entry size checks and input-order error precedence are preserved, and observations are never reused across delta calls. Delta namespace mutation preserves deepest-first deletion and shallowest-first upsert ordering, but changes at the same path depth that resolve to the same effective parent rebuild that parent's child vector once as a batch. The batch path MUST preserve ProjectedFSLib name ordering and duplicate detection, non-empty directory replacement/deletion checks, effective existing-path casing, and the existing generation compare-and-swap contract.

Namespace lookup also uses ProjectedFSLib name comparison component-by-component so a Windows case-insensitive lookup does not depend on the spelling used when the static index was created. To avoid linear sibling scans and quadratic comparison growth while building large flat namespaces, `NativeFileBacking` appends all entries at one path depth, sorts each affected sibling index once with `PrjFileNameCompare`, rejects adjacent comparator-equal duplicates, and then uses binary search for subsequent parent and runtime lookups. The implementation deliberately keeps ProjectedFSLib as the ordering authority rather than substituting Unicode case folding or Rust string ordering. Directory enumeration is produced from that projected index; it does not enumerate the directory containing a local source file. Placeholder version data and extended symlink information are preserved from the configured projected entry.

Ranged content reads remain entirely in Rust. `NativeFileBacking` opens the configured source and uses the Windows `FileExt::seek_read` positional read API until the complete requested range has been filled. A short read is not treated as success because Rust/Windows permits positional reads to return fewer bytes than requested. The backing source size is checked again for each non-empty read; deletion, replacement with a non-file, or size drift fails closed rather than serving bytes inconsistent with the projected metadata. The dedicated native-file executor bounds active workers and newly admitted queued reads. New queue admission is non-blocking and saturation is surfaced as an unavailable backing result. When an accepted hydration finishes one capped chunk and immediately requests its next chunk from the native-file completion path, that continuation is transferred through a separate package-owned admission waiter; only that waiter may block for bounded I/O queue capacity, never the originating ProjFS callback. New admissions are rejected while a continuation waiter exists, preventing transient queue saturation from failing an already-accepted hydration between chunks.

The production `NativeFileBacking` transfer cap is **4 MiB**. This is a private implementation tuning value, not a public provider or callback-size guarantee. It was selected from the repeatable 256 MiB / single-worker Windows sweep added by Task 8.3 and stabilized before selection: the 4 MiB candidate produced the highest median throughput (265.123 MiB/s) while keeping the median contended probe at 79.169 ms, the worst observed contention ratio at 1.382x, and median additional RSS at 8.148 MiB. The 1 MiB candidate reduced contention and memory further but lowered median throughput to 227.325 MiB/s; the 8 MiB candidate increased memory to 16.188 MiB median and regressed median throughput to 121.427 MiB/s. The debug-only measurement override remains available solely to repeat this tuning experiment; production behavior uses the 4 MiB cap.

The final 256 MiB / single-worker contention regression uses the production cap without a debug override. It requires the one-byte probe to remain overlapped with the large hydration for the complete probe and limits the contended-to-idle probe ratio to **3.0x**. The threshold is intentionally relative rather than an absolute millisecond budget so it remains meaningful across different storage devices and hosts. It is more than twice the worst ratio observed during the production-cap sweep (1.382x), while still remaining orders of magnitude below the pre-hardening measurement (1474.211x). The dedicated performance measurement fails rather than reporting an inconclusive success if the 256 MiB hydration does not overlap the probe.

The backing implementation returns owned bytes through `BackingSource`; ProjFS alignment and aligned-buffer ownership continue to belong to the hydration layer.

### 20. Phase 13 N-API callback-backed adapter

`native/src/napi/callback_backing.rs` is the only adapter that turns host-language callback work into the N-API-independent `BackingSource` contract. Each backing request is assigned a monotonic private request identifier and is inserted into an operation-specific pending registry before JavaScript is notified. The identifier is an adapter implementation detail and is not a public provider or ProjFS command identifier. It exists only so the private TypeScript/native bridge can settle the correct one-shot `BackingCompletion` after the originating ProjFS callback has returned pending.

The adapter uses napi-rs `ThreadsafeFunction` values to enqueue owned placeholder, directory-enumeration, and ranged-read requests from ProjFS worker threads onto the JavaScript thread. It does not introduce a Rust async runtime and does not move N-API types into `native/src/backing/`, `provider/`, or `namespace/`. A dispatch that cannot be queued fails immediately and removes its pending completion before returning. A successful dispatch remains pending until exactly one resolve or reject operation removes the matching completion. Unknown, mismatched, or already-settled request identifiers are rejected rather than silently ignored.

`native/src/napi/types.rs` owns conversion between private N-API values and core values. File sizes, timestamps, offsets, and private callback request identifiers use JavaScript `bigint` at this boundary so values are not narrowed through IEEE-754 numbers. Provider/content identifiers must contain exactly 128 bytes; callback-supplied namespace names and symlink targets are revalidated through the existing core constructors. Ranged-read completion must return exactly the number of bytes requested. Invalid host values therefore become `BackingErrorKind::InvalidData` rather than being truncated or partially accepted.

Callback-backed hydration uses a private 1 MiB maximum ranged-read transfer, raised only when the virtualization instance write alignment requires a larger write. The value is an adapter tuning choice rather than a public callback-size guarantee; it follows the 1 MiB split-transfer pattern used in Microsoft's Projected File System file-data sample. Each completed callback-backed chunk is copied into a ProjectedFSLib aligned buffer and submitted with `PrjWriteFileData` before the next chunk is requested, so the native runtime does not retain an entire large hydration range waiting for final command completion. The command coordinator owns a short-lived native-access state around each streamed write so cancellation or provider shutdown cannot invalidate the virtualization context while `PrjWriteFileData` is in flight.

The raw callback bridge intentionally uses explicit resolve/reject entry points rather than awaiting JavaScript promises inside Rust. Task 5.4 owns the private TypeScript wrapper that will accept the public callback contract, normalize either synchronous values or promises in JavaScript, and settle these native request identifiers. This keeps JavaScript promise scheduling out of the Rust provider core while still supporting asynchronous public callbacks.

The napi-rs threadsafe functions use `CalleeHandled = false` because this bridge sends request values, not Node-style error-first results. The JavaScript callback therefore receives exactly one request argument. Dispatch failure is observed from the native `ThreadsafeFunction::call` status and is converted to a backing error before the request is exposed as pending.

### 21. Phase 14 public TypeScript provider API

`native/src/provider/runtime.rs` is the N-API-independent callback router that finally connects the Phase 4-10 provider core to `BackingSource`. Required ProjFS callbacks are translated into owned backing requests, and a backing result either completes inline or uses the Phase 5 command coordinator after `ERROR_IO_PENDING`. Directory-enumeration orchestration is isolated in `native/src/provider/runtime/enumeration.rs`, which owns enumeration-session state, backing dispatch, synchronous and deferred fill/completion flow, and enumeration diagnostics. File-data orchestration remains isolated in `native/src/provider/runtime/hydration.rs`. Placeholder writes, directory-enumeration state, aligned hydration, cancellation, and HRESULT mapping stay in Rust rather than being reimplemented in TypeScript.

Asynchronous directory enumeration requires a distinct native completion path. ProjectedFSLib requires `PrjCompleteCommand` to receive `PRJ_COMPLETE_COMMAND_TYPE_ENUMERATION` together with the original `PRJ_DIR_ENTRY_BUFFER_HANDLE`. The command coordinator therefore retains only the package's opaque, sendable buffer wrapper and constructs the non-`Send` SDK extended-parameter structure locally at the Windows call boundary. Ordinary asynchronous placeholder and file-data operations continue to use completion without extended parameters. Asynchronous notification mask completion remains outside this phase.

The public TypeScript surface now owns the domain-neutral values previously reserved by Phase 1. `EntryMetadata` carries the `PRJ_FILE_BASIC_INFO` value set without exposing the Win32 struct; placeholder provider/content identifiers are byte arrays that must contain exactly 128 bytes; symbolic-link target information remains orthogonal to file/directory identity. `CallbackBackingStore` accepts synchronous values or promises for placeholder lookup, directory enumeration, and ranged reads. Its private wrapper normalizes both forms through promises and settles the Phase 13 request identifiers exactly once. `FileBackingStore` supplies an explicit projected-path to local-source mapping to the native direct-read implementation.

`createProvider(options)` is the only public start boundary. It starts an already-designated ProjFS virtualization root through either backing implementation and returns the same `Provider` lifecycle object. Root designation remains a separate ProjFS capability and is not silently performed on each start. `Provider.close()` is asynchronous and idempotent at the public boundary and releases private adapter retention only after native shutdown has run.

The callback adapter deliberately avoids a JavaScript/native strong-reference cycle. The returned `Provider` retains the private native backing handle for the running lifetime, while the JavaScript callback closures hold only `WeakRef`s to that handle. Closing the provider releases the strong retention, allowing the native threadsafe functions and any retired backing completions to be collected without making the backing store itself part of provider-core lifetime ownership.

`src/native.ts` remains private and version-checks the native bridge. Phase 14 increments that private bridge version because provider start handles and native file-backed construction are now required by the TypeScript layer; this does not create a public versioned API. Notification value and mapping types are public in their Phase 1 ownership location, while operational notification registration/veto/mask APIs remain part of the full-surface capability work in task 6.

### 22. Phase 16 pinned ProjectedFSLib conformance inventory

The conformance baseline is machine-readable in `conformance/projectedfslib-windows-sys-0.61.2.json`. It inventories the callable provider surface exported by the pinned `windows-sys 0.61.2` `Win32_Storage_ProjectedFileSystem` binding: 19 ProjectedFSLib functions and 8 provider callback types.

Every inventoried item is required to carry exactly one of two states: an implementation mapping or an explicit support gap. A gap is not treated as supported; it exists to prevent an omitted API from disappearing from the implementation plan. Capability-bearing option families that are not standalone functions or callbacks, including start flags/thread counts and extended command completion, are tracked beside the callable inventory.

The conformance test also binds the inventory to the exact `windows-sys = =0.61.2` Cargo dependency. It resolves that dependency with `cargo metadata`, reads the generated `Win32/Storage/ProjectedFileSystem` module from the resolved crate source, derives every `Prj*` callable and every `PRJ_*_CB` provider callback type, and requires the machine-readable inventory to match that derived surface exactly. The test therefore does not carry a second hand-written expected-symbol list that could omit the same SDK addition as the inventory. Changing the dependency, changing the generated binding surface, or omitting a newly exposed symbol from the mapping fails verification until the baseline is reviewed. This does not claim that Phase 16 closes the listed gaps; Phases under tasks 6.2-6.4 must convert each gap to a tested package mapping before full-support conformance is complete.

### 23. Phase 17 query callback and provider start controls

`PRJ_QUERY_FILE_NAME_CB` is always registered by the native provider. It maps existence checks onto the existing `BackingSource::get_placeholder` operation instead of adding a second, potentially divergent existence API. Immediate backing results return inline; deferred callback-backed results use the existing command coordinator and `PrjCompleteCommand`, so cancellation and shutdown ownership remain identical to placeholder lookup. The query path does not write placeholder metadata.

`ProviderOptions` exposes the ProjectedFSLib start controls that change provider execution semantics: `negativePathCache`, `poolThreadCount`, and `concurrentThreadCount`. Omitted thread counts map to zero, preserving ProjectedFSLib defaults; Windows uses the logical-processor count for zero `ConcurrentThreadCount` and twice that concurrency for zero `PoolThreadCount`. The native options pointer remains null when all start controls and notification mappings are absent, preserving the SDK default path.

Negative-path caching is paired with a public `Provider.clearNegativePathCache()` operation. Enabling `PRJ_FLAG_USE_NEGATIVE_PATH_CACHE` without exposing `PrjClearNegativePathCache` would leave dynamic backing stores unable to invalidate prior not-found results, so the two capabilities are intentionally delivered together. The cache-clear call remains provider-instance scoped and fails after close rather than retaining a dead virtualization context.

### 24. Phase 18 private native bridge version synchronization

The TypeScript loader and Rust addon share one private `NATIVE_API_VERSION` handshake. Any native bridge shape change must advance both constants together. A mismatch is a hard load failure by design, so conformance verification reads both source declarations and fails when they diverge. This keeps the private bridge strict without making it a public package versioning contract.

### 25. Phase 19 virtualization instance information

`Provider.getInstanceInfo()` exposes the running virtualization instance identifier and write alignment without leaking `PRJ_VIRTUALIZATION_INSTANCE_INFO` or a raw Windows GUID structure. The instance identifier is returned as an opaque 16-byte value; callers that need a textual GUID can format it outside the provider lifecycle API without making GUID string formatting part of the native bridge contract.

The operation is valid only while the provider is running. The native provider handle obtains the existing lifetime-safe virtualization context from `ProviderLifecycle` and calls `PrjGetVirtualizationInstanceInfo` through the Windows adapter. No second native context or independently owned instance handle is introduced.

The write alignment is returned exactly as reported by ProjectedFSLib and is the same value used internally by hydration planning for aligned `PrjWriteFileData` calls. The TypeScript boundary validates that the native instance identifier contains exactly 16 bytes and that write alignment is a positive integer before returning the public value.

On-disk state inspection is intentionally not added in this phase. Microsoft documents that `PrjGetOnDiskFileState` may cause callbacks into a running provider and may deadlock depending on provider design. A callback-backed JavaScript provider therefore requires an asynchronous public boundary before that operation is exposed safely.

### 26. Phase 20 directory-placeholder marking and root designation

`PrjMarkDirectoryAsPlaceholder` remains separate from `createProvider()`. ProjectedFSLib requires a new virtualization root to be designated before `PrjStartVirtualizing`, but that designation is a one-time instance operation rather than provider-start behavior. Automatically re-marking a root on every start would therefore combine two different lifecycles and can change an established instance unexpectedly.

The public `markDirectoryAsPlaceholder(options)` operation maps the complete function rather than exposing only a root-initialization convenience. Omitting `targetPath` designates `root` as the virtualization root; supplying `targetPath` converts that existing full-path directory into a directory placeholder. The package deliberately does not reinterpret the SDK's full target path as a root-relative namespace path.

The caller owns virtualization-instance identity policy. `instanceId` is an opaque 16-byte value and is passed through without GUID-string parsing or automatic generation. This keeps persistence/reuse policy outside the library while still allowing callers to use any GUID generation mechanism they choose. Optional `PlaceholderVersion` data reuses the existing exact 128-byte public identifiers; the private native bridge rejects partial version pairs and length mismatches before entering ProjectedFSLib.

Because this adds a new private N-API operation, the Rust/TypeScript native bridge version advances together. The raw `PrjMarkDirectoryAsPlaceholder` call and Windows GUID representation remain isolated under `native/src/windows/`.

### 27. Phase 21 asynchronous on-disk state inspection

`src/state.ts` exposes `getOnDiskFileState(path)` / `OnDiskState` as a top-level package operation rather than placing context-free state inspection in `provider.ts` or on a `Provider` instance. The SDK function accepts a full filesystem path and does not require a virtualization context, so tying it to one provider handle would add lifecycle ownership that ProjectedFSLib itself does not have.

The operation is asynchronous at the JavaScript boundary by design. Microsoft documents that querying an item inside a running virtualization instance may invoke callbacks in that provider and, depending on provider design, may deadlock. Running the blocking ProjectedFSLib call directly on the JavaScript thread would be especially unsafe for `CallbackBackingStore`, because a callback induced by the query may need that same JavaScript thread. The N-API adapter therefore submits `inspect_on_disk` to a package-owned native operation executor and settles a napi-rs `JsDeferred` back on the JavaScript thread. The executor has a bounded worker set sized from the host's reported `available_parallelism()` rather than creating one OS thread per call. This worker-count rule is a private resource bound, not a public concurrency guarantee. The executor deliberately does not consume the shared libuv worker pool, because a callback induced by the query may itself depend on libuv-backed JavaScript I/O.

The public `OnDiskState` value preserves the five states exposed by the pinned SDK: placeholder, hydrated placeholder, dirty placeholder, full, and tombstone. The existing Windows boundary continues to reject unknown bits and invalid combinations such as `FULL` or `TOMBSTONE` combined with another state. No raw `PRJ_FILE_STATE` value crosses the native or public boundary.

This phase intentionally does not expose cached-item update/delete. Those operations require the running provider's virtualization context, so an asynchronous public operation must also prevent `Provider.close()` from releasing that context while mutation work is outstanding. That lifecycle lease is handled separately rather than weakening the Phase 4 shutdown ownership.

### 28. Phase 22 asynchronous cached-item mutation

`Provider.updateCachedItem(path, entry, policy?)` and `Provider.deleteCachedItem(path, policy?)` are provider-scoped because both SDK operations require the running virtualization context. Their paths are root-relative ProjectedFSLib destination paths; update values reuse the public `Entry` representation so metadata and the exact 128-byte placeholder version identifiers cross the same validation boundary used elsewhere. Mutation policy and structured blocker values live in `src/state.ts`, preserving the existing ownership of cached-item state semantics without turning `provider.ts` into a second state model.

Both operations cross the N-API boundary asynchronously and submit the blocking ProjectedFSLib call to the same package-owned bounded native operation executor used by state inspection. Before a mutation is submitted, `ProviderLifecycle` issues a context lease. The lease retains only the opaque `VirtualizationContextRef` plus an operation tracker; it does not transfer ownership of `VirtualizationContext` itself. A queued mutation keeps that lease until its worker finishes, so `Provider.close()` stops accepting new leases, waits for both running and already-queued accepted mutations, and only then begins callback shutdown and calls `PrjStopVirtualizing`. This prevents an accepted JavaScript call from racing shutdown and dereferencing an invalid native context while leaving the JavaScript event loop available during the wait. The executor bounds native worker creation to the host's reported `available_parallelism()` and does not use the shared libuv worker pool.

Mutation remains non-destructive by default. Omitted public policy fields map to `PRJ_UPDATE_NONE`, and an SDK state conflict remains a normal structured `{ applied: false, blockers }` result. Other native failures reject the promise. Updates carrying symlink extended information continue to fail in the namespace state layer before `PrjUpdateFileIfNeeded`, because the pinned SDK has no extended-information update parameter.

The private bridge exposes an asynchronous operation-drain step used only by `Provider.close()`. If the lease tracker is already idle after it stops accepting operations, the drain resolves immediately and does not initialize native workers solely for an idle close. Otherwise the drain registers a one-shot idle callback on the lease tracker, without using a native operation worker. The owning `VirtualizationContext` remains inside `ProviderLifecycle` and is stopped through the existing lifecycle boundary after the drain promise resolves. Accepted mutation leases remain active while queued or running, so the drain cannot declare the provider idle before those jobs release their leases. This avoids inventing cross-thread ownership for the raw ProjectedFSLib context while keeping the JavaScript event loop free during mutation draining. The private bridge shape changes, so its synchronized API version advances.

### 29. Phase 23 asynchronous provider notifications

The public notification surface is attached to `ProviderOptions.notifications` rather than to either backing implementation. `src/notifications.ts` owns public event, mapping, response, and mask-update values; `provider.ts` only prepares and retains that adapter for the same lifetime as the backing adapter. Both file-backed and callback-backed providers therefore enter the same native notification registration path. Omitting explicit mappings passes a zero-length mapping array to ProjectedFSLib, preserving the SDK default notification set instead of inventing a package default. Core notification mapping uses shallow-to-deep ordering because that is the order accepted by the tested Windows runtime and shown by Microsoft's official notification sample. The contradictory Microsoft Learn prose that says descending depth is treated as a documentation defect until Microsoft reconciles the prose, sample, and runtime behavior.

The N-API notification adapter never synchronously waits for JavaScript. It stores a one-shot core `NotificationCompletion`, dispatches an owned notification request through a non-blocking napi-rs `ThreadsafeFunction`, and returns `NotificationDispatch::Pending`. The provider notification runtime has already registered the callback invocation with the shared command coordinator, so the Windows callback returns `ERROR_IO_PENDING`. A synchronous JavaScript return is intentionally handled by the same promise-settlement path as an asynchronous return; once settled, the adapter resolves the one-shot completion and the command coordinator arbitrates cancellation, shutdown, and exactly-once completion.

`ProviderNotificationRuntime` is a separate provider-core component rather than another responsibility added to the main provider runtime. It translates immediate core handlers directly, while pending handlers complete through `VirtualizationContextRef::complete_notification_command`. That Windows-only helper constructs `PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS` with `PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION` and the requested notification mask. Explicit mask updates remain limited to file-opened, new-file-created, file-overwritten, and file-renamed notifications, matching the notification callback fields that the pinned SDK documents as mask-bearing. If no update is requested for an asynchronous notification, completion uses `PRJ_NOTIFY_USE_EXISTING_MASK`.

The public handler receives domain-neutral paths, operation kind, directory/deletion state, and triggering-process metadata. It may return a signed 32-bit HRESULT so pre-operation notifications can preserve ProjectedFSLib veto semantics, plus an optional per-item mask update. Throws, rejected promises, or malformed responses fail the pending notification rather than leaking a command. The native handler object is retained until `Provider.close()` finishes; late JavaScript settlement after cancellation or shutdown is ignored because the native command coordinator already owns that race. The private N-API bridge shape changes and therefore advances to version 8.

Closing the notification gaps does not complete task 6. The pinned `PRJ_PLACEHOLDER_INFO` structure also contains EA, custom security-descriptor, and alternate-stream variable-data regions. Those regions are still zeroed, so Phase 23 adds them to the conformance inventory as an explicit remaining gap instead of allowing a notification-only change to produce a false full-surface claim.

### 30. Phase 24 placeholder variable data and full-surface conformance

`Entry` models the remaining `PRJ_PLACEHOLDER_INFO` variable data as package-domain values rather than exposing native record bytes. Extended attributes are `{ name, value, required }`, custom security is a serialized self-relative descriptor, and alternate data streams are `{ name, size, allocationSize }` with an unqualified public stream name. The TypeScript boundary performs cheap deterministic validation and copies byte-backed values; the N-API boundary repeats native-critical validation before those values enter provider core.

`native/src/windows/placeholder/` owns all variable-layout encoding. `buffer.rs` owns the contiguous `PRJ_PLACEHOLDER_INFO` allocation and region placement, while `extended_attributes.rs`, `security.rs`, and `streams.rs` own their corresponding validation and codec rules. `mod.rs` retains only the package-domain auxiliary-data aggregate and shared validation error. This keeps the `native/src/windows/projfs/` adapter focused on ProjectedFSLib calls without concentrating unrelated variable-data codecs in one Windows file. The buffer begins variable regions at `PRJ_PLACEHOLDER_INFO::VariableData`, uses structure-relative offsets, longword alignment for non-final EA records, and 8-byte alignment for non-final stream records. The fixed structure, variable bytes, and every pointer passed to ProjectedFSLib share one native owner whose lifetime encloses the call.

The same owned placeholder buffer is used by `PrjWritePlaceholderInfo`, `PrjWritePlaceholderInfo2`, and `PrjUpdateFileIfNeeded`. Symlink `PRJ_EXTENDED_INFO` remains independent because the pinned update API has no extended-information argument; variable placeholder data is not silently discarded during cached updates. The private native bridge version is 9.

Windows runtime verification exposed an additional alignment condition for custom security descriptors that is not stated by the public `PRJ_PLACEHOLDER_INFO` documentation. On the tested Windows 11 25H2 environment, an unchanged valid self-relative descriptor succeeded or failed solely with the combined position produced by the serialized destination path and `OffsetToSecurityDescriptor`: positions divisible by four succeeded, while positions two bytes off that boundary returned `ERROR_NOACCESS` (`0x800703E6`). Sweeping the structure-relative descriptor offset independently did not make a fixed even-length path succeed until the combined message position was corrected, and adding two bytes reversed success/failure for otherwise identical even- and odd-length paths. The Windows adapter therefore treats the NUL-terminated UTF-16 destination byte length as the alignment origin for the security-descriptor region. This is recorded as tested runtime behavior rather than generalized as an undocumented requirement of every ProjectedFSLib version.

Windows runtime verification also found that the documented `StreamsInformation` region is not usable on the investigated Windows 11 25H2 runtime. The same named-stream metadata was valid on ordinary NTFS files, the package's `FILE_STREAM_INFORMATION` layout matched the Windows ABI, adding the default `::$DATA` entry did not change the result, and both placeholder creation and `PrjUpdateFileIfNeeded` returned `ERROR_NOT_SUPPORTED` (`0x80070032`) when `StreamsInformation` was non-empty. Focused inspection of the corresponding ProjectedFSLib write path found no user-mode stream validation before the request reaches the driver, which is consistent with the observed driver-side rejection. The public model and encoder remain present because the pinned SDK still exposes the field, but the package does not emulate ADS or silently discard the request. The Windows integration suite asserts the exact runtime limitation so a future Windows build that begins accepting the field will force this capability classification to be revisited.

With the placeholder-variable-data family mapped, the pinned `windows-sys` ProjectedFileSystem inventory contains no explicit SDK-surface gaps; the observed ADS rejection is tracked separately as a runtime capability limitation because the documented field remains modeled and encoded. Conformance therefore changes from merely requiring every item to be either mapped or declared as a gap to additionally failing while any SDK-surface gap remains. This completes tasks 6.2 through 6.4 without claiming the real-Windows verification and example work in task 7.

### 31. Phase 25 native unit verification

Task 7.1 is completed as native Rust unit coverage rather than by introducing a second test-only provider architecture. Existing namespace tests already exercise entry validation, enumeration restart/resume semantics, hydration alignment/chunking, placeholder construction, and mutation safeguards; existing command-coordinator tests already cover cancellation, exactly-once completion, and shutdown races; notification mapping already has direct mapping tests. Phase 25 fills the remaining provider-lifecycle and ownership gaps and makes the native unit suite directly runnable from the package scripts.

Provider lifecycle tests operate on the internal operation tracker and lifecycle state without calling ProjectedFSLib. A test-only opaque virtualization-context value is used only to verify lease ownership; no fake native provider or production constructor is added. The tests require drain to reject new work, wait for existing leases, transition `Running -> Stopping -> Stopped`, and keep `close()` idempotent. Request tests additionally verify that one ProjFS command cannot acquire two asynchronous owners and that returning `ERROR_IO_PENDING` without registering an owner is rejected.

Namespace verification adds explicit directory-enumeration session ownership on top of the existing enumeration, placeholder, hydration, and state tests. Notification verification fixes the stable-order, virtualization-root mapping, and mask-update eligibility rules in tests. These are unit contracts only; they do not substitute for the real-Windows ProjectedFSLib integration matrix required by task 7.2.

### 32. Phase 26 real-Windows integration verification

Task 7.2 is implemented as a Windows-only end-to-end suite that drives the public TypeScript API through actual filesystem operations beneath marked ProjFS virtualization roots. The suite builds the debug N-API addon, emits the TypeScript public layer into an isolated temporary directory, copies the matching addon beside that emitted layer, and then removes the temporary build after the test process exits. Non-Windows hosts skip this suite; Windows hosts do not replace ProjectedFSLib with mocks or a fake provider.

The file-backed scenario covers root designation and provider start, real directory enumeration, data hydration from an independent local source path, `PrjGetOnDiskFileState`, cached placeholder update, cached-item deletion back to virtual state, rehydration, and idempotent shutdown. This intentionally exercises the same `FileBackingStore` and `Provider` public API that an application uses rather than calling the private native bridge directly.

Notification verification registers a root mapping and performs real create, rename, and delete operations. The JavaScript handler deliberately resolves asynchronously so the test traverses `ERROR_IO_PENDING` and `PrjCompleteCommand` notification completion. A `PRE_DELETE` result returns `E_ACCESSDENIED` once and verifies that the filesystem operation is vetoed before a subsequent allowed retry.

Cancellation verification uses a callback-backed file read whose JavaScript completion is deliberately held. The I/O is issued from a child process and that process is terminated while the provider callback is pending, matching the ProjectedFSLib cancellation condition for abandoned client I/O. The held host result is then settled late and a new read must still hydrate correctly, exercising the no-second-completion path. A second pending read is present while `Provider.close()` runs, and shutdown must retire the native command without waiting for the unresolved JavaScript content promise. This suite is the real-Windows counterpart to the deterministic command-state unit tests from Phase 25, not a replacement for them.

### 33. Phase 27 public examples

Tasks 7.3 and 7.4 are completed with TypeScript examples that compile under the repository's normal strict typecheck and consume only the public `src/index.ts` surface. The examples deliberately use fresh temporary virtualization roots so they can designate the root themselves without assuming application-specific directory ownership or persistent workspace policy. Both examples stop the provider and remove their temporary workspace in `finally` blocks.

`examples/file-backed/index.ts` maps one projected file to an independent local `sourcePath` through `FileBackingStore`. Reading the projected path through ordinary Node filesystem I/O triggers hydration, while the content path remains entirely in the native file-backed implementation; the example defines no JavaScript hydration callback.

`examples/callback-provider/index.ts` supplies the same lifecycle through `CallbackBackingStore`. Placeholder lookup, root enumeration, and ranged file bytes are generated by the public callback contract, and backing failures use the public `ProjFsError` type. The example does not import `src/native.ts`, N-API handles, ProjectedFSLib values, or any demand-runtime adapter.

### 34. Provider diagnostic trace boundary

Provider diagnostics are an optional observational surface owned by `src/diagnostics.ts`. They exist to trace real ProjectedFSLib callback flow without exposing raw callback structures or changing provider results. `ProviderOptions.diagnostics` accepts a best-effort handler; exceptions or rejected promises from that handler are ignored deliberately so instrumentation cannot veto, complete, cancel, or otherwise alter provider work.

The native core uses a domain-neutral diagnostic sink shared by provider and notification runtime code. The Windows ProjectedFSLib layer does not depend on that diagnostic domain: it emits only minimal `NativeProviderEvent` observations through a `NativeProviderObserver`, and a provider-owned adapter translates those observations into `DiagnosticEvent` values. This keeps dependency direction `provider -> {windows, diagnostics}` and `diagnostics -> notification -> windows` without a reverse `windows -> diagnostics` edge. Events identify the callback operation, command id, root-relative path when available, return HRESULT, enumeration entry count where relevant, and notification kind. Enumeration completion diagnostics additionally retain callback flags, the callback search expression, the number of backing entries that matched it, the number successfully written to the enumeration buffer, and whether that buffer reported insufficient capacity. A monotonically assigned native sequence number lets consumers reconstruct generation order when ProjectedFSLib invokes callbacks concurrently. Raw pointers, native buffer handles, N-API values, and borrowed Windows strings never cross this boundary.

Both native observer dispatch and diagnostic-sink dispatch are panic-contained and best-effort. A failing observer or diagnostic sink is discarded at the observation boundary and cannot unwind through a ProjectedFSLib callback, replace its HRESULT, or mutate provider command ownership.

The trace intentionally records stage transitions rather than arbitrary log messages. For directory enumeration it distinguishes native callback entry, provider-runtime entry, backing pending/completion, and native callback return. For notifications it additionally distinguishes runtime translation, successful handler queueing, asynchronous completion reception, and `PrjCompleteCommand` issuance. The N-API diagnostic callback is non-blocking and best-effort; failure to enqueue a diagnostic event is discarded and does not feed back into the provider state machine.

The Windows integration suite enables diagnostics only to enrich assertion failures. A failed real-Windows test therefore reports the observed callback stages while retaining the original functional assertion; diagnostics never make a failing test pass or replace the underlying ProjectedFSLib verification.

### 35. Final repository-boundary verification

Task 7.5 is verified by an executable conformance audit over package manifests, production TypeScript/Rust source, the Rust core dependency direction, and the public examples. The audit rejects direct demand-runtime dependencies and the known demand-runtime domain types named by this change, rejects N-API dependencies from provider/core modules, and rejects examples that bypass the public TypeScript entry point for the private native bridge.

This is a narrow architecture-policy source audit rather than a substitute for behavioral tests. It checks dependency and domain-boundary declarations that cannot be demonstrated by runtime behavior, including rejection of any reverse `windows -> diagnostics` dependency; lifecycle, filesystem semantics, native invariants, and public API correctness remain owned by typecheck, Rust unit tests, and the real-Windows integration suite. Generic implementation vocabulary such as mutex poison recovery or temporary example workspaces is not treated as demand-runtime coupling.

### 36. Command ownership invariant verification

The command registry treats `commands` and `request_to_command` as one ownership structure rather than independently cleaned maps. Every individual registered-command retirement path uses the same removal primitive, while final shutdown clears both maps together. Unit coverage forces an invalid duplicate pending transition to prove that both indexes are retired together and attached backing work is retired after the registry lock is released. This prevents a rejected command phase from leaving stale request ownership or adapter-side pending work that could confuse a later completion or retirement lookup.

Hydration unit coverage also verifies the provider-owned admission transition directly: the first chunk prepared by one hydration operation is `New`, while the next chunk from that same accepted operation is `Continuation`. This complements executor-level admission tests by fixing the source of the classification at the provider hydration state machine where the distinction is known.

### 31. Performance observability foundation

Native performance observation is compile-time opt-in through the `perf-trace` Cargo feature. The feature enables `tracing` spans but is disabled in normal builds, so production execution does not evaluate profiling-only span fields or require a tracing subscriber. Performance tracing is private instrumentation: it does not extend the public diagnostic event contract, the N-API bridge shape, provider results, cancellation behavior, or fail-closed error semantics.

Phase 3 restores observability rather than the removed hand-written duration accumulators. The versioned backing constructor emits a `backing-construction` parent with nested `core-entry-conversion` and core snapshot spans for `parse`, `source-validation`, `depth-sort`, repeated depth-scoped `parent-resolution`, and repeated `children-sort`. Source validation emits per-source `source-open` and `source-metadata` spans, including work executed on bounded validation workers. Provider creation emits `provider-start`, with `projectedfs-start` around the native `PrjStartVirtualizing` path. These names provide structural correspondence with the former profiling regions without adding mutable timing totals or returning profiling data through the package API.

Phase 4 extends the same `perf-trace` feature to `napi/tracing` and `napi-derive/tracing`. This enables napi-rs generated callback-wrapper events only in profiling builds, using the upstream `napi` tracing target rather than hand-written boundary timers or wrapper code. Normal builds keep both dependency features disabled, and the generated events do not change the exported N-API surface, callback behavior, diagnostics contract, or error handling.

Phase 5 installs a `tracing-chrome` layer only in `perf-trace` builds. Module initialization registers the layer before JavaScript can call the exported provider API, includes span/event arguments, and writes `trace-<epoch-micros>.json` in the process working directory so the result can be loaded directly into Perfetto. File creation and subscriber-installation failures are profiling failures only and must not fail addon initialization or alter provider behavior. The trace guard is retained while Node-API environments using the addon are alive and is dropped from an environment cleanup hook when the last registered environment exits, which closes the Chrome Trace JSON rather than leaving an unterminated file. Normal builds do not include the exporter dependencies or install a tracing subscriber.

Phase 6 verifies coverage against the removed profiling regions. No performance optimization is selected from these spans until that verification is complete.

## Risks / Trade-offs

- **Callback-backed providers cross the N-API boundary and are slower than native file-backed reads.** → Keep the native file-backed implementation separate and direct.
- **ProjFS callbacks have strict lifetime and cancellation behavior.** → Keep command ownership and shutdown state machines in Rust core with race-focused tests.
- **A "full support" claim can drift as Windows SDKs change.** → Pin the build SDK and make conformance coverage part of an SDK upgrade.
- **A generic package can absorb application-specific policy over time.** → Reject demand-runtime workspace semantics from public/core package layers and implement them only in downstream adapters.

## Migration Plan

This is a new repository, so there is no in-repository migration. After the standalone package reaches its conformance target, demand-runtime should receive a separate change that removes its embedded ProjFS provider implementation and replaces it with a thin adapter over this package's public API.

## References

- Microsoft Projected File System overview: https://learn.microsoft.com/en-us/windows/win32/projfs/projected-file-system
- ProjectedFSLib API reference: https://learn.microsoft.com/en-us/windows/win32/api/_projfs/
- `PRJ_GET_FILE_DATA_CB`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nc-projectedfslib-prj_get_file_data_cb
- `PrjWriteFileData`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjwritefiledata
- `PrjGetVirtualizationInstanceInfo`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjgetvirtualizationinstanceinfo
- `PrjGetOnDiskFileState`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjgetondiskfilestate
- `PrjUpdateFileIfNeeded`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjupdatefileifneeded
- `PrjDeleteFile`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjdeletefile
- `PRJ_UPDATE_TYPES`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/ne-projectedfslib-prj_update_types
- ProjFS file-system operation notifications: https://learn.microsoft.com/en-us/windows/win32/projfs/file-system-operation-notifications
- `PRJ_NOTIFICATION_CB`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nc-projectedfslib-prj_notification_cb
- File-system operation notifications: https://learn.microsoft.com/en-us/windows/win32/projfs/file-system-operation-notifications
- Asynchronous callback handling: https://learn.microsoft.com/en-us/windows/win32/projfs/asynchronous-callback-handling
- `PRJ_CANCEL_COMMAND_CB`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nc-projectedfslib-prj_cancel_command_cb
- `PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS`: https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/ns-projectedfslib-prj_complete_command_extended_parameters

### Native operation overload and callback reentrancy

The shared N-API native-operation lane uses the same admission sizing rule as the existing native-file lane: `W = available_parallelism()` (fallback one), `W` workers and at most `W` waiting/preparing operations. This is a resource bound, not a measured optimal throughput or a public minimum concurrency guarantee. A reservation precedes deferred creation and context-lease acquisition. It is released on preparation failure or worker entry; non-blocking admission rejects saturation as public `unavailable` without retrying or dropping accepted work. This bounds the number of outstanding queued inputs, not their byte sizes. Draining does not consume a slot.

The TypeScript bridge tracks pending backing and notification handler scopes with `AsyncLocalStorage`, through native completion delivery, including asynchronous descendants. A state query, cached-item mutation, or close that would wait on a live provider is rejected from such a scope, even if aimed at a different provider: the operation lane is shared and cross-provider wait cycles are possible. An already completed close is idempotent. Scope tokens are deactivated on settlement so detached work does not remain restricted forever. Best-effort diagnostics do not create these scopes, and statistics and delta publication are unaffected. This is a conservative public-API guard, not detection of arbitrary cycles involving filesystem I/O, another Node isolate, raw native calls, or other application synchronization. Unknown cancellation IDs are still retained to preserve valid early cancellation; distinguishing late notifications safely is unresolved. No TTL or arbitrary eviction is introduced.
