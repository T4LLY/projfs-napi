## Purpose

Provide a standalone Node.js/TypeScript package for implementing Windows Projected File System providers without application-specific coupling.

## ADDED Requirements

### Requirement: Application-independent provider API

The package SHALL allow a consumer to create, operate, and close a ProjFS provider without importing or supplying demand-runtime-specific types or semantics.

#### Scenario: Independent consumer creates a provider

- **WHEN** a Node.js application configures a provider using only the package's public API
- **THEN** the application SHALL be able to start and manage a ProjFS virtualization root without any demand-runtime dependency

#### Scenario: demand-runtime consumes the package

- **WHEN** demand-runtime is later integrated with this package
- **THEN** demand-runtime-specific baseline, lease, publication, and recovery semantics SHALL remain outside the package and SHALL be translated through the public API

### Requirement: Complete provider-facing ProjFS capability coverage

The package SHALL represent the complete provider-facing ProjectedFSLib capability surface available in the Windows SDK pinned by the package build, including lifecycle, namespace enumeration, placeholder creation and update, file-data hydration, notifications, cancellation, file-state operations, virtualization-instance information, negative-path-cache control, and extended placeholder information such as symbolic links where the SDK exposes those capabilities.

#### Scenario: Conformance against the pinned SDK

- **WHEN** the package's ProjFS conformance suite is run against the pinned Windows SDK
- **THEN** every provider-facing ProjectedFSLib capability in that SDK SHALL have a tested package mapping and SHALL NOT be silently omitted
- **AND** the callable-function and provider-callback inventory SHALL be checked against the declarations derived from the resolved pinned binding source rather than against a second hand-written symbol list

#### Scenario: SDK surface changes

- **WHEN** the pinned Windows SDK is upgraded and its provider-facing ProjectedFSLib surface changes
- **THEN** the package SHALL require its conformance mapping to be updated before the new SDK baseline is considered supported
- **AND** verification SHALL fail when the resolved binding exposes a callable function or provider callback that is absent from the reviewed inventory

### Requirement: Pluggable backing behavior

The package SHALL support both a native file-backed mode for projected content that already exists as local files and a callback-backed mode for providers whose namespace or content is supplied dynamically by the host application.

#### Scenario: Native file-backed hydration

- **WHEN** ProjFS requests a byte range for an entry backed by a local file
- **THEN** the package SHALL be capable of serving the requested range without requiring a host-language content callback for that read

#### Scenario: Native file-backed read performs blocking filesystem I/O

- **WHEN** a non-zero native file-backed range requires local filesystem I/O
- **THEN** the package SHALL defer that filesystem I/O from the originating ProjFS callback thread through a package-owned native-file worker lane
- **AND** the provider command SHALL use the common pending backing-completion contract until that read settles
- **AND** cancellation or shutdown SHALL retire the backing continuation so a late worker result cannot reacquire provider command or virtualization-context ownership
- **AND** when retirement occurs before a queued native-file read starts, the worker SHALL discard that retired read without performing its local filesystem I/O
- **AND** the native-file worker lane SHALL bound newly admitted queued reads in addition to bounding active workers, and new admission SHALL NOT block the originating ProjFS callback thread
- **AND** when that private queue is saturated, a newly arriving read SHALL fail closed rather than accumulating unbounded pending work
- **AND** a next-chunk continuation produced by an already-accepted native-file hydration SHALL NOT fail solely because the new-read queue is saturated
- **AND** whether a native-file read is a new admission or an accepted hydration continuation SHALL be determined explicitly from provider hydration state rather than inferred from worker-thread or thread-local execution context
- **AND** any wait for capacity needed by that accepted continuation SHALL occur only on a package-owned admission lane, never on the originating ProjFS callback thread
- **AND** while an accepted continuation is waiting for capacity, newly arriving reads SHALL fail closed so they cannot indefinitely prevent that continuation from progressing
- **AND** each native-file backing read SHALL be bounded by a private transfer cap so a single local read cannot monopolize the native-file worker for the full requested hydration range
- **AND** that transfer cap SHALL remain an internal tuning parameter rather than a public callback-size or provider API guarantee

#### Scenario: Callback-backed provider

- **WHEN** a consumer supplies dynamic provider callbacks
- **THEN** the package SHALL route the relevant provider operation through the callback contract and return its result to ProjFS using the corresponding provider semantics

#### Scenario: Callback-backed operation settles after the native callback returns

- **WHEN** a host callback resolves or rejects after the corresponding ProjFS callback has already returned pending
- **THEN** the package SHALL retain the operation state needed to deliver that result exactly once without requiring the provider core to retain JavaScript or N-API values

#### Scenario: Callback-backed operation returns invalid data

- **WHEN** a host callback supplies metadata, placeholder version identifiers, namespace entries, or file bytes that violate the package contract
- **THEN** the package SHALL fail that backing operation rather than truncate, normalize, or partially accept the invalid result

#### Scenario: File-backed namespace does not mirror source storage

- **WHEN** a projected file path is mapped to a local source file located elsewhere on disk
- **THEN** the native file-backed implementation SHALL use the explicit mapping and SHALL NOT require the source directory layout to mirror the projected namespace

#### Scenario: File-backed lookup uses ProjFS name semantics

- **WHEN** a projected path is requested with casing that differs from the configured static index
- **THEN** native file-backed lookup SHALL resolve path components using ProjectedFSLib file-name comparison semantics rather than Rust string equality

#### Scenario: Local source does not match projected metadata

- **WHEN** an ordinary projected file has no readable regular-file source, its configured source size differs from the projected size, or its source size changes before a ranged read
- **THEN** the native file-backed implementation SHALL fail closed and SHALL NOT return partial or metadata-inconsistent content

#### Scenario: Local source returns a short positional read

- **WHEN** a local ranged read returns fewer bytes than requested without an I/O error
- **THEN** the native file-backed implementation SHALL continue positional reads until the requested range is complete or SHALL fail if the source reaches EOF before that range is filled

### Requirement: File-data hydration obeys ProjFS range and alignment rules

The native provider core MUST preserve the requested file range while satisfying the virtualization instance write-alignment requirements for `PrjWriteFileData`, MUST use the callback's `DataStreamId`, and MUST keep ProjectedFSLib aligned-buffer ownership outside the public or backing-store contracts.

#### Scenario: Requested range is not write-aligned

- **WHEN** ProjFS requests file data whose offset or required write span is not aligned to the virtualization instance write alignment
- **THEN** the native core SHALL expand the supplied range only as needed to cover the request with valid aligned writes, bounded by the known file size

#### Scenario: Hydration reaches end of file

- **WHEN** the final `PrjWriteFileData` operation reaches the exact end of the projected file
- **THEN** that final write SHALL be permitted to have a non-aligned length while its starting offset remains valid

#### Scenario: Large hydration is chunked

- **WHEN** a hydration span is larger than the maximum transfer length selected by a backing implementation
- **THEN** the native core SHALL split it into ordered writes without skipping requested bytes or creating non-final unaligned writes

#### Scenario: Requested range exceeds the projected file

- **WHEN** the requested offset and length extend past the known projected file size or overflow the supported range
- **THEN** hydration SHALL fail before writing data to ProjectedFSLib

### Requirement: Safe asynchronous command ownership

The package MUST preserve exactly-once completion ownership for asynchronous ProjFS commands, including races between normal completion, cancellation, and provider shutdown.

#### Scenario: Completion wins a race

- **WHEN** an asynchronous provider command has already claimed completion ownership and cancellation races it
- **THEN** the command SHALL be completed at most once

#### Scenario: Cancellation wins a race

- **WHEN** ProjFS cancellation claims a still-pending command before host completion
- **THEN** later host completion SHALL NOT issue a second completion for that command

#### Scenario: Invalid pending transition is rejected

- **WHEN** an asynchronously registered command attempts an invalid or duplicate transition into the pending phase
- **THEN** the provider SHALL reject that transition
- **AND** retirement of that command SHALL remove both its native command ownership and its request-id lookup so no stale completion owner remains
- **AND** any attached backing retirement SHALL run after registry ownership is released

### Requirement: ProjFS details remain encapsulated

The public TypeScript API SHALL expose domain-neutral provider values and errors without requiring consumers to manage raw Win32 pointers, callback-data structures, or native buffer ownership.

#### Scenario: Consumer handles a provider event

- **WHEN** a provider event or operation is delivered to TypeScript
- **THEN** the consumer SHALL receive stable value data rather than native pointers or borrowed ProjectedFSLib structures

### Requirement: Directory enumeration preserves ProjFS session semantics

The native provider core SHALL maintain directory-enumeration state per ProjFS enumeration identifier, SHALL capture one sorted backing-entry snapshot when the first GET backing listing resolves successfully for that session, SHALL order names using ProjFS file-name collation, SHALL apply ProjFS search-expression matching, and SHALL resume enumeration from a session cursor without skipping the entry that did not fit in the previous directory-entry buffer. Continuation requests SHALL reuse the captured snapshot rather than re-dispatching directory enumeration to the backing source.

#### Scenario: First enumeration request omits restart flag

- **WHEN** ProjFS issues the first directory-enumeration request for a session without `PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN`
- **THEN** the provider SHALL nevertheless begin from the first matching entry and capture that request's search expression

#### Scenario: Enumeration continues with a different search argument

- **WHEN** a continuation request supplies a different search expression without the restart flag
- **THEN** the provider SHALL continue using the search expression captured for that session

#### Scenario: Enumeration is explicitly restarted

- **WHEN** a request carries `PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN`
- **THEN** the provider SHALL reset the enumeration cursor and capture the new search expression before returning entries


#### Scenario: Enumeration continuation reuses the session snapshot

- **WHEN** a directory-enumeration session has already captured its first successful backing listing and ProjFS requests another buffer refill without ending the session
- **THEN** the provider SHALL continue from the captured session cursor without issuing another directory-enumeration request to the backing source
- **AND** a restart SHALL reset the cursor and recapture the search expression while retaining that same session snapshot

#### Scenario: Directory-entry buffer fills after entries were emitted

- **WHEN** `PrjFillDirEntryBuffer` reports insufficient space after at least one entry was emitted in the current callback
- **THEN** the provider SHALL return success and retry the un-emitted entry on the next enumeration request

#### Scenario: First entry cannot fit in directory-entry buffer

- **WHEN** `PrjFillDirEntryBuffer` reports insufficient space before any entry was emitted in the current callback
- **THEN** the provider SHALL return `HRESULT_FROM_WIN32(ERROR_INSUFFICIENT_BUFFER)` and SHALL NOT advance past that entry

### Requirement: Directory placeholder marking preserves ProjFS designation semantics

The package SHALL expose `PrjMarkDirectoryAsPlaceholder` as a package operation without coupling it to provider start. The operation SHALL preserve the caller-supplied virtualization instance identifier, optional target-directory path, and optional placeholder version identifiers exactly.

#### Scenario: New virtualization root is designated

- **WHEN** the caller marks an existing directory without a target path
- **THEN** the package SHALL pass that directory as `rootPathName`, SHALL omit `targetPathName`, and SHALL associate the exact 16-byte virtualization instance identifier before `PrjStartVirtualizing` is used for that root

#### Scenario: Existing directory is converted to a directory placeholder

- **WHEN** the caller supplies both the virtualization root and an existing target directory
- **THEN** the package SHALL pass both full paths to `PrjMarkDirectoryAsPlaceholder` and SHALL NOT reinterpret the target as a provider-relative path

#### Scenario: Directory placeholder version is supplied

- **WHEN** the caller supplies placeholder version information
- **THEN** the package SHALL preserve all 128 bytes of both provider and content identifiers and SHALL fail before the native call if either identifier has any other length

#### Scenario: Virtualization instance identifier has an invalid size

- **WHEN** the caller supplies an instance identifier that is not exactly 16 bytes
- **THEN** the package SHALL reject the operation before calling ProjectedFSLib

### Requirement: Placeholder creation preserves ProjFS metadata and symlink semantics

The native provider core SHALL create placeholders from domain-neutral basic metadata, exact provider/content identifiers, and optional placeholder variable data without exposing `PRJ_PLACEHOLDER_INFO`, `FILE_FULL_EA_INFORMATION`, `FILE_STREAM_INFORMATION`, or `PRJ_EXTENDED_INFO` outside the Windows adapter. Symbolic-link information SHALL be represented independently from whether the projected entry is a file or directory. The Windows adapter SHALL own one contiguous `PRJ_PLACEHOLDER_INFO` buffer for the complete native call, with offsets measured from the beginning of that buffer.

#### Scenario: Regular placeholder is created

- **WHEN** a provider supplies file-or-directory metadata and placeholder version identifiers without symbolic-link information
- **THEN** the Windows adapter SHALL create the placeholder with `PrjWritePlaceholderInfo` and SHALL preserve all `PRJ_FILE_BASIC_INFO` fields and all 128 bytes of each version identifier

#### Scenario: Symbolic-link placeholder is created

- **WHEN** a provider supplies symbolic-link target information for a projected entry
- **THEN** the Windows adapter SHALL create the placeholder with `PrjWritePlaceholderInfo2` and `PRJ_EXT_INFO_TYPE_SYMLINK` while retaining the entry's independent file-or-directory metadata

#### Scenario: Windows verification lacks an enabled symbolic-link privilege

- **WHEN** the Windows integration harness determines before the provider call that the calling process token does not have an enabled `SeCreateSymbolicLinkPrivilege`
- **THEN** the ordinary Windows integration lane SHALL report the symbolic-link scenario as skipped because its host precondition is unmet rather than classify the resulting environment as a provider implementation failure
- **AND** strict symbolic-link verification SHALL enable an existing `SeCreateSymbolicLinkPrivilege` before launching npm and Node, SHALL fail if that privilege cannot be enabled, and SHALL require the same symbolic-link scenario to pass without changing provider behavior

#### Scenario: Placeholder carries extended attributes

- **WHEN** a provider supplies one or more extended attributes
- **THEN** the Windows adapter SHALL encode `FILE_FULL_EA_INFORMATION` entries with `FILE_NEED_EA` when requested, a terminating NUL after each ASCII name, and longword-aligned non-final entries

#### Scenario: Placeholder carries a custom security descriptor

- **WHEN** a provider supplies a serialized self-relative security descriptor
- **THEN** the Windows adapter SHALL validate its in-buffer relative references and set `SecurityBufferSize` and `OffsetToSecurityDescriptor` to the owned descriptor bytes
- **AND** the adapter SHALL account for the serialized NUL-terminated UTF-16 destination path when placing those bytes so `(destination-byte-size + OffsetToSecurityDescriptor) mod 4 = 0`
- **AND** this combined-message alignment SHALL apply to both placeholder creation and cached-placeholder update

#### Scenario: Placeholder carries alternate data stream metadata

- **WHEN** a provider supplies one or more named alternate data streams
- **THEN** the Windows adapter SHALL encode each stream as `:name:$DATA`, preserve its signed size/allocation-size fields, and align non-final stream records to an 8-byte boundary
- **AND** the package SHALL preserve that encoded request through the native boundary rather than silently dropping or emulating stream metadata

#### Scenario: Verified Windows runtime rejects projected alternate data stream metadata

- **WHEN** Windows integration verification supplies non-empty `StreamsInformation` through the documented `PRJ_PLACEHOLDER_INFO` field on the currently verified runtime
- **THEN** the observed ProjectedFSLib result SHALL be `ERROR_NOT_SUPPORTED` (`0x80070032`) and SHALL be classified as a Windows runtime limitation rather than an encoder success case
- **AND** the integration check SHALL require that exact result instead of skipping the scenario, so a future successful implementation or different failure forces the runtime capability to be re-evaluated

#### Scenario: Symbolic link is enumerated

- **WHEN** directory enumeration emits an entry with symbolic-link target information
- **THEN** the Windows adapter SHALL use `PrjFillDirEntryBuffer2` for that entry and SHALL keep the target alive for the duration of the native call

#### Scenario: Symbolic-link target cannot cross the native string boundary

- **WHEN** symbolic-link target data contains an interior NUL code unit
- **THEN** the provider core SHALL reject it before calling ProjectedFSLib

### Requirement: On-disk state and cached-item mutation preserve ProjFS safeguards

The native provider core SHALL expose ProjFS on-disk state as domain-neutral values and SHALL preserve the destructive-update safeguards of `PrjUpdateFileIfNeeded` and `PrjDeleteFile`. Dirty metadata, dirty data/full-file state, tombstones, and read-only items MUST NOT be overwritten or removed unless the caller explicitly opts into the corresponding allowance.

#### Scenario: Cached item state is inspected

- **WHEN** the package inspects an existing projected file or directory with `PrjGetOnDiskFileState`
- **THEN** placeholder, hydrated-placeholder, dirty-placeholder, full, and tombstone state SHALL be represented without exposing `PRJ_FILE_STATE` to upper layers

#### Scenario: Public state inspection avoids the JavaScript callback deadlock boundary

- **WHEN** the public package inspects on-disk state while a JavaScript callback-backed provider may receive callbacks from that query
- **THEN** the blocking `PrjGetOnDiskFileState` call SHALL execute outside both the JavaScript event loop and the shared libuv worker pool, and its result SHALL be returned asynchronously

#### Scenario: Pinned SDK cannot represent returned state

- **WHEN** ProjectedFSLib returns file-state bits outside the package's pinned SDK surface or returns `FULL`/`TOMBSTONE` in a combination forbidden by the SDK contract
- **THEN** the native boundary SHALL fail closed instead of silently discarding or reinterpreting those bits

#### Scenario: Mutation is safe by default

- **WHEN** a cached-item update or delete is requested without explicit mutation allowances
- **THEN** the package SHALL pass `PRJ_UPDATE_NONE` semantics and SHALL NOT opt into replacement of dirty metadata, dirty data, tombstones, or read-only items

#### Scenario: ProjFS blocks a destructive mutation

- **WHEN** `PrjUpdateFileIfNeeded` or `PrjDeleteFile` returns `HRESULT_FROM_WIN32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION)` because the requested allowances do not cover the current cached-item state
- **THEN** the package SHALL return structured blockers for dirty metadata, dirty data, tombstone, and read-only causes rather than collapsing the result into an unspecified native error

#### Scenario: Caller explicitly permits a protected state

- **WHEN** a caller explicitly enables one or more mutation allowances
- **THEN** the package SHALL map only those requested allowances to the corresponding `PRJ_UPDATE_TYPES` flags

#### Scenario: Cached placeholder metadata is updated

- **WHEN** a regular cached placeholder is updated with new basic metadata, placeholder version identifiers, or placeholder variable data
- **THEN** the package SHALL call `PrjUpdateFileIfNeeded` with one owned `PRJ_PLACEHOLDER_INFO` buffer containing the exact supported metadata plus the caller-selected allowances

#### Scenario: Extended placeholder information would be lost by update

- **WHEN** an update value contains symbolic-link extended information
- **THEN** the package SHALL reject that update before calling `PrjUpdateFileIfNeeded` because the pinned SDK update function has no extended-information parameter

#### Scenario: Cached item is deleted from the local projection

- **WHEN** a non-virtual cached item is deleted through the provider state API
- **THEN** the package SHALL use `PrjDeleteFile` with the caller-selected allowances and SHALL leave backing-store ownership outside the state module


### Requirement: Notification routing preserves ProjFS mapping and operation semantics

The native provider core SHALL represent every notification kind exposed by the pinned ProjectedFSLib notification callback, SHALL configure notification mappings in the ordering required by ProjFS, and SHALL translate callback data into owned provider events without exposing `PRJ_NOTIFICATION`, `PRJ_NOTIFY_TYPES`, `PRJ_NOTIFICATION_PARAMETERS`, or borrowed native strings outside the Windows adapter.

#### Scenario: Nested notification mappings are registered

- **WHEN** notification mappings contain roots at different directory depths
- **THEN** the Windows adapter SHALL pass ancestors before deeper roots while preserving caller order for roots at the same depth
- **AND** this order SHALL remain documented as an intentional runtime compatibility choice because Microsoft Learn's prose says descending depth while Microsoft's own notification sample uses shallow-to-deep order and the tested Windows runtime rejects deepest-first overlapping mappings with `E_INVALIDARG`

#### Scenario: Notification mapping targets the virtualization root

- **WHEN** a notification mapping uses the empty relative path
- **THEN** the mapping SHALL target the virtualization root and SHALL NOT be rewritten to `.` or an absolute path

#### Scenario: Notification mapping escapes the virtualization root

- **WHEN** a notification mapping root is absolute or contains parent traversal
- **THEN** the notification layer SHALL reject it before `PrjStartVirtualizing` is called

#### Scenario: Notification handler has no explicit mappings

- **WHEN** notification handling is enabled without custom notification mappings
- **THEN** the Windows adapter SHALL omit the mapping array so ProjectedFSLib applies its documented default notification set

#### Scenario: Pre-operation notification is vetoed

- **WHEN** the provider handles `PRE_DELETE`, `PRE_RENAME`, `PRE_SET_HARDLINK`, or `FILE_PRE_CONVERT_TO_FULL` and returns a failing result
- **THEN** the Windows adapter SHALL return that result to ProjectedFSLib without replacing it with a generic success or failure

#### Scenario: Rename crosses the virtualization boundary

- **WHEN** ProjectedFSLib represents the source or destination side of a rename or hardlink with an empty path
- **THEN** notification translation SHALL preserve that empty path exactly rather than treating it as missing

#### Scenario: Provider updates a supported notification mask

- **WHEN** a synchronous `FILE_OPENED`, `NEW_FILE_CREATED`, `FILE_OVERWRITTEN`, or `FILE_RENAMED` handler returns a notification-mask update
- **THEN** the Windows adapter SHALL write that mask only to the matching `PRJ_NOTIFICATION_PARAMETERS` member

#### Scenario: Deleted-on-close reports prior modification

- **WHEN** ProjectedFSLib delivers `FILE_HANDLE_CLOSED_FILE_DELETED`
- **THEN** the translated event SHALL preserve the `IsFileModified` value supplied by ProjectedFSLib

#### Scenario: Notification enters the command lifecycle

- **WHEN** ProjectedFSLib invokes the notification callback
- **THEN** its command identifier SHALL enter the same cancellation and shutdown ownership tracking used by other provider callbacks before provider notification code runs

#### Scenario: Native notification delivery fails before JavaScript handles the event

- **WHEN** the package cannot allocate notification request ownership or enqueue the owned event through the N-API threadsafe function
- **THEN** the generic notification bridge SHALL advance its observation-failure counter before completing the ProjectedFSLib notification with failure
- **AND** consumers SHALL be able to detect that their previously accumulated notification coverage may be incomplete

### Requirement: Deferred directory enumeration uses extended completion

When a callback-backed directory enumeration operation is deferred, the provider SHALL complete it with the original directory-entry buffer handle through the ProjectedFSLib enumeration extended-completion structure.

#### Scenario: Directory backing resolves after the native callback returned pending

- **WHEN** directory enumeration data becomes available after `PRJ_GET_DIRECTORY_ENUMERATION_CB` returned `ERROR_IO_PENDING`
- **THEN** the provider SHALL fill the retained enumeration buffer and call `PrjCompleteCommand` with command type `PRJ_COMPLETE_COMMAND_TYPE_ENUMERATION` and that same buffer handle

### Requirement: Path-existence queries use the common backing contract

The native provider SHALL implement `PRJ_QUERY_FILE_NAME_CB` without creating a second public backing-store namespace contract. It SHALL determine existence through the same placeholder lookup semantics used by the configured backing source and SHALL support immediate and deferred backing results.

#### Scenario: Queried path exists

- **WHEN** ProjectedFSLib invokes `PRJ_QUERY_FILE_NAME_CB` and the backing source resolves the path to an entry
- **THEN** the provider SHALL return success without materializing or writing a placeholder

#### Scenario: Queried path does not exist

- **WHEN** the backing source reports no entry for the queried path
- **THEN** the provider SHALL return `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`

#### Scenario: Queried path resolves asynchronously

- **WHEN** callback-backed placeholder lookup remains pending after `PRJ_QUERY_FILE_NAME_CB` returns
- **THEN** the provider SHALL return `ERROR_IO_PENDING` and later complete that command exactly once through the existing command coordinator

### Requirement: Native diagnostics do not alter provider state machines

The native provider SHALL expose optional domain-neutral diagnostic stage events for callback-boundary, backing-dispatch, and notification-completion observation. Diagnostic delivery SHALL be best-effort and SHALL NOT change HRESULTs, command ownership, cancellation state, enumeration cursors, notification masks, or shutdown ordering.

#### Scenario: Directory enumeration is traced

- **WHEN** an enabled diagnostic sink observes `PRJ_GET_DIRECTORY_ENUMERATION_CB`
- **THEN** it SHALL be able to distinguish native callback entry/return, provider-runtime entry, backing pending/completion when backing data is first acquired, cached enumeration-session fills on continuation, callback flags, the callback search expression, the number of captured entries examined, the number matched, the number written to the enumeration buffer, and whether that buffer reported insufficient capacity

#### Scenario: Asynchronous notification is traced

- **WHEN** an enabled diagnostic sink observes a notification that completes asynchronously
- **THEN** it SHALL be able to distinguish native callback entry, notification-runtime translation, successful handler queueing, completion reception, `PrjCompleteCommand` issuance, and the callback's returned HRESULT

#### Scenario: Diagnostic delivery fails

- **WHEN** the diagnostic bridge cannot enqueue an event
- **THEN** the native provider SHALL discard that diagnostic event and continue the original provider operation without substituting an error result

#### Scenario: Diagnostic observer panics

- **WHEN** a native observer or diagnostic sink panics while observing provider start or a ProjectedFSLib callback
- **THEN** the native provider SHALL contain that panic at the observation boundary and preserve the provider operation's original HRESULT and state-machine behavior
