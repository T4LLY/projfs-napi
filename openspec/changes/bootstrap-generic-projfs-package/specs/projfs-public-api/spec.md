## Purpose

Define the stable, application-independent TypeScript boundary through which consumers use the ProjFS package.

## ADDED Requirements

### Requirement: Single public provider lifecycle

The package SHALL expose `createProvider(options)` as the creation boundary for a running ProjFS provider, and the returned `Provider` SHALL represent exactly one virtualization root until it is closed.

#### Scenario: Provider creation succeeds

- **WHEN** `createProvider(options)` resolves successfully
- **THEN** the returned `Provider` SHALL own a started ProjFS virtualization instance for the configured root

#### Scenario: Provider creation fails

- **WHEN** the virtualization root cannot be initialized or started
- **THEN** `createProvider(options)` SHALL reject without returning a partially usable `Provider`

### Requirement: Provider close is the public shutdown boundary

`Provider` SHALL expose an asynchronous `close()` operation that completes only after the package has stopped accepting provider work and released the native virtualization instance owned by that handle.

#### Scenario: Consumer closes a provider

- **WHEN** the consumer awaits `Provider.close()`
- **THEN** no native virtualization instance owned by that `Provider` SHALL remain running after the operation resolves

#### Scenario: Consumer closes an already closed provider

- **WHEN** `Provider.close()` is called after that provider has already completed shutdown
- **THEN** the operation SHALL resolve without starting a second shutdown sequence

### Requirement: Stable public symbol ownership

The public TypeScript API SHALL organize its stable symbols by responsibility as follows: provider lifecycle and root operations in `provider.ts`; namespace values in `entry.ts`; on-disk state inspection in `state.ts`; callback backing contracts in `backing-store.ts`; native file-backed configuration in `file-backing-store.ts`; notification values and mappings in `notifications.ts`; observational diagnostic values in `diagnostics.ts`; and package errors in `errors.ts`.

#### Scenario: Consumer imports the package

- **WHEN** a consumer imports from the package entry point
- **THEN** it SHALL receive public symbols re-exported by `src/index.ts` and SHALL NOT need to import internal N-API/native bridge modules

### Requirement: Domain-neutral public values

`ProviderOptions`, `Entry`, `EntryMetadata`, backing-store types, notification types, diagnostic types, and `ProjFsError` SHALL NOT contain demand-runtime-specific baseline, revision, workspace, lease, publication, materialization, or recovery concepts.

#### Scenario: Unrelated application supplies provider values

- **WHEN** an application with no demand-runtime dependency creates entries or configures a backing store
- **THEN** every required public value SHALL be expressible solely in ProjFS/package domain terms

### Requirement: Distinct backing modes share one provider API

The public API SHALL expose `FileBackingStore` for optimized native local-file-backed operation and `CallbackBackingStore` for host-supplied dynamic behavior, both through the common `BackingStore` role consumed by `ProviderOptions`.

#### Scenario: File-backed provider is configured

- **WHEN** `ProviderOptions` is configured with a `FileBackingStore`
- **THEN** the consumer SHALL use the same provider lifecycle API as a callback-backed provider while native file reads remain eligible for the direct native path

#### Scenario: Callback-backed provider is configured

- **WHEN** `ProviderOptions` is configured with a `CallbackBackingStore`
- **THEN** the consumer SHALL use the same provider lifecycle API without receiving raw Win32 callback structures

### Requirement: Native bridge remains private

The native addon loader and raw N-API adaptation surface SHALL remain private implementation details and SHALL NOT be exported as supported package API.

#### Scenario: Native implementation changes

- **WHEN** the package changes its napi-rs binding layout without changing a public contract
- **THEN** consumers using only the package entry point SHALL NOT require source changes solely because of that native binding reorganization

### Requirement: Feature-specific API growth preserves ownership

Later support for placeholder version data, extended metadata, notifications, file state, update/delete controls, negative-path-cache control, or other ProjFS capabilities SHALL extend the Phase 1 ownership boundaries instead of introducing duplicate public lifecycle or backing abstractions.

#### Scenario: Later capability adds a public value

- **WHEN** a later OpenSpec change adds a public type or operation
- **THEN** that addition SHALL be assigned to the existing responsibility owner or SHALL explicitly justify a new responsibility boundary in `design.md`

### Requirement: Public entry and placeholder values preserve ProjFS data

The public API SHALL represent file/directory identity, file size, all four ProjFS timestamp fields, file attributes, exact provider/content placeholder identifiers, optional extended attributes, an optional serialized self-relative security descriptor, optional named alternate-data-stream metadata, and optional symbolic-link targets without exposing raw Win32 structures. Provider and content identifiers SHALL each contain exactly 128 bytes. Extended attributes SHALL be represented as name/value/required tuples and alternate streams SHALL use unqualified stream names plus signed-64-bit-compatible size values.

#### Scenario: Consumer supplies an invalid placeholder identifier

- **WHEN** a public entry contains a provider or content identifier whose length is not exactly 128 bytes
- **THEN** the package SHALL reject the value rather than truncate or pad it

#### Scenario: Consumer supplies extended attributes

- **WHEN** a public entry contains extended attributes
- **THEN** each name SHALL be validated against the `FILE_FULL_EA_INFORMATION` ASCII/name-length rules, each value SHALL fit its 16-bit length field, and `required: true` SHALL map to `FILE_NEED_EA` without exposing the native record layout

#### Scenario: Consumer supplies a custom security descriptor

- **WHEN** a public entry contains `securityDescriptor` bytes
- **THEN** the package SHALL treat them as one serialized self-relative Windows security descriptor, copy the bytes across the public/native boundary, and reject malformed relative offsets before calling ProjectedFSLib

#### Scenario: Consumer supplies alternate data streams

- **WHEN** a public entry contains named alternate data streams
- **THEN** each public stream name SHALL be unqualified and the package SHALL preserve its size and allocation-size values while keeping the native `:name:$DATA` representation private

#### Scenario: Native runtime rejects alternate data stream metadata

- **WHEN** ProjectedFSLib rejects the encoded alternate-stream metadata with `ERROR_NOT_SUPPORTED`
- **THEN** the package SHALL preserve that native failure instead of dropping the streams, fabricating filesystem state, or silently retrying without `StreamsInformation`

### Requirement: Callback backing accepts synchronous and asynchronous host results

`CallbackBackingStore` SHALL accept either immediate values or promises for placeholder lookup, directory enumeration, and ranged file reads, and SHALL normalize both forms through the same native pending-operation contract.

#### Scenario: Host callback returns an immediate value

- **WHEN** a callback returns a valid value synchronously
- **THEN** the package SHALL settle the corresponding native backing request with that value

#### Scenario: Host callback resolves later

- **WHEN** a callback returns a promise that resolves after the ProjFS callback has returned pending
- **THEN** the package SHALL retain only the private adapter state required to settle that native request exactly once

#### Scenario: Host callback rejects

- **WHEN** a callback throws or its returned promise rejects
- **THEN** the package SHALL translate that failure through `ProjFsError`/backing error semantics rather than allowing an unhandled JavaScript rejection to become provider state

### Requirement: Root and directory designation is an explicit public operation

The public API SHALL expose `markDirectoryAsPlaceholder(options)` separately from `createProvider(options)`. The operation SHALL represent the complete `PrjMarkDirectoryAsPlaceholder` input needed to designate a virtualization root or convert an existing full-path directory into a directory placeholder.

#### Scenario: Consumer designates a new virtualization root

- **WHEN** `markDirectoryAsPlaceholder` is called without `targetPath`
- **THEN** the package SHALL designate `root` using the exact 16-byte `instanceId` and SHALL NOT start a provider as a side effect

#### Scenario: Consumer converts an existing directory

- **WHEN** `markDirectoryAsPlaceholder` is called with `targetPath`
- **THEN** the package SHALL forward that full path as the ProjectedFSLib target directory rather than treating it as a provider-relative namespace path

#### Scenario: Consumer supplies optional version identifiers

- **WHEN** `version` is supplied
- **THEN** `providerId` and `contentId` SHALL each be validated as exactly 128 bytes and forwarded together

#### Scenario: Consumer supplies malformed designation identifiers

- **WHEN** `instanceId` is not exactly 16 bytes or either placeholder version identifier is not exactly 128 bytes
- **THEN** the public operation SHALL fail before invoking the native ProjectedFSLib call

### Requirement: Public provider start does not silently redesignate a root

`createProvider(options)` SHALL start the configured root as an existing ProjFS virtualization root and SHALL NOT call root-designation APIs on every provider start.

#### Scenario: Consumer starts a previously designated root

- **WHEN** `createProvider(options)` is given a valid designated virtualization root and backing store
- **THEN** the package SHALL start the provider using the selected backing mode

#### Scenario: Consumer supplies a root that cannot be started

- **WHEN** ProjectedFSLib rejects the configured root
- **THEN** `createProvider(options)` SHALL reject with `ProjFsError` and SHALL NOT return a provider handle

### Requirement: Provider start controls preserve ProjectedFSLib semantics

`ProviderOptions` SHALL expose negative-path-cache enablement and ProjectedFSLib pool/concurrency thread counts without inventing package-specific scheduling defaults. Omitted thread-count options SHALL preserve the SDK zero/default behavior.

#### Scenario: Consumer leaves worker counts unspecified

- **WHEN** `poolThreadCount` or `concurrentThreadCount` is omitted
- **THEN** the package SHALL pass the ProjectedFSLib default value rather than substituting a package-selected worker count

#### Scenario: Consumer selects explicit worker counts

- **WHEN** a consumer supplies unsigned 32-bit `poolThreadCount` or `concurrentThreadCount` values
- **THEN** those values SHALL be forwarded to `PRJ_STARTVIRTUALIZING_OPTIONS` unchanged

#### Scenario: Consumer supplies an invalid worker count

- **WHEN** either worker-count option is negative, fractional, or outside the unsigned 32-bit range
- **THEN** `createProvider(options)` SHALL reject it before invoking the native provider start boundary

### Requirement: Negative-path cache has an explicit invalidation operation

The public `Provider` SHALL expose negative-path-cache invalidation whenever provider startup can enable `PRJ_FLAG_USE_NEGATIVE_PATH_CACHE`.

#### Scenario: Negative-path cache is enabled

- **WHEN** `ProviderOptions.negativePathCache` is `true`
- **THEN** provider startup SHALL request `PRJ_FLAG_USE_NEGATIVE_PATH_CACHE`

#### Scenario: Consumer invalidates cached misses

- **WHEN** a running consumer calls `Provider.clearNegativePathCache()`
- **THEN** the package SHALL call `PrjClearNegativePathCache` for that provider instance and return the number of cleared entries

#### Scenario: Consumer clears after close

- **WHEN** `Provider.clearNegativePathCache()` is called after provider shutdown has begun
- **THEN** the operation SHALL fail rather than using a released virtualization context

### Requirement: Provider notifications are asynchronous through the public lifecycle

`ProviderOptions.notifications` SHALL optionally register one public notification handler and zero or more root-relative notification mappings. Omitted mappings SHALL preserve ProjectedFSLib's documented default notification set rather than replacing it with a package-selected mask. Public handlers MAY return either immediately or through a promise, but the Node/N-API bridge SHALL never block a ProjectedFSLib callback thread waiting for JavaScript.

#### Scenario: Consumer enables notifications without explicit mappings

- **WHEN** `ProviderOptions.notifications.handler` is supplied and `mappings` is omitted
- **THEN** the provider SHALL register `PRJ_NOTIFICATION_CB` with zero native mappings so ProjectedFSLib applies its documented default file-opened, new-file-created, and file-overwritten notifications

#### Scenario: Consumer supplies nested notification mappings

- **WHEN** multiple notification roots overlap
- **THEN** the native registration SHALL order ancestors before deeper roots while preserving suppression and every selected `PRJ_NOTIFY_TYPES` value
- **AND** the shallow-to-deep order SHALL be retained as a documented Windows compatibility rule despite Microsoft Learn's contradictory descending-depth prose, because the official sample uses shallow-to-deep order and the tested Windows runtime rejects deepest-first overlapping mappings with `E_INVALIDARG`

#### Scenario: JavaScript completes a notification asynchronously

- **WHEN** the notification handler returns a promise or otherwise settles after the native callback has returned
- **THEN** the callback SHALL first return `HRESULT_FROM_WIN32(ERROR_IO_PENDING)` and later complete that command exactly once through `PrjCompleteCommand` with `PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION`

#### Scenario: Consumer changes a supported per-item notification mask

- **WHEN** the handler responds to file-opened, new-file-created, file-overwritten, or file-renamed with `notificationMask`
- **THEN** the selected events, suppression value, or existing-mask sentinel SHALL be preserved through the native notification completion path

#### Scenario: Consumer vetoes an operation

- **WHEN** the handler returns a signed 32-bit failing HRESULT for a notification that ProjectedFSLib permits a provider to fail
- **THEN** that HRESULT SHALL be returned as the notification completion result rather than normalized to a package-specific error

#### Scenario: Notification handler throws or rejects

- **WHEN** the public notification handler throws or its promise rejects
- **THEN** the pending ProjectedFSLib notification SHALL be completed with `E_FAIL` rather than remaining indefinitely pending

#### Scenario: Consumer inspects notification observation failures

- **WHEN** native notification delivery cannot enqueue the owned event to JavaScript, request-id allocation fails, or the public notification handler throws/rejects or returns an invalid response
- **THEN** `Provider.getNotificationObservationFailureCount()` SHALL expose a monotonic counter that advances for that failed observation
- **AND** a handler that intentionally returns a failing HRESULT SHALL NOT increment the counter because the observation itself completed successfully

### Requirement: On-disk ProjFS state inspection is asynchronous and context-free

The public API SHALL expose `getOnDiskFileState(path)` as an asynchronous package operation taking the full filesystem path required by `PrjGetOnDiskFileState`. The operation SHALL NOT require a `Provider` handle solely to call an SDK function that has no virtualization-context parameter. The blocking native query SHALL execute outside both the JavaScript event loop and the shared libuv worker pool so provider callbacks can use either without being starved by the state query itself.

#### Scenario: Consumer inspects an item in a running callback-backed provider

- **WHEN** `getOnDiskFileState(path)` is called for an item whose native state query causes ProjectedFSLib to invoke provider callbacks
- **THEN** the native state query SHALL execute outside both the JavaScript event loop and the shared libuv worker pool so callback-backed provider work can continue to run

#### Scenario: State query succeeds

- **WHEN** `PrjGetOnDiskFileState` returns a valid state from the pinned SDK
- **THEN** the promise SHALL resolve with boolean `placeholder`, `hydratedPlaceholder`, `dirtyPlaceholder`, `full`, and `tombstone` fields without exposing the raw `PRJ_FILE_STATE` bitmask

#### Scenario: State query returns an invalid native state

- **WHEN** ProjectedFSLib returns unknown state bits or an invalid `FULL`/`TOMBSTONE` combination
- **THEN** the operation SHALL reject rather than silently discarding or normalizing the invalid state

### Requirement: Cached-item mutation is provider-scoped and asynchronous

The public `Provider` SHALL expose `updateCachedItem(path, entry, policy?)` and `deleteCachedItem(path, policy?)` for cached items addressed by paths relative to that provider's virtualization root. Both operations SHALL execute the blocking ProjectedFSLib mutation outside the JavaScript event loop and SHALL retain the provider's virtualization context until the accepted mutation finishes.

#### Scenario: Consumer updates a cached item with default safeguards

- **WHEN** `Provider.updateCachedItem(path, entry)` is called without a mutation policy
- **THEN** every destructive allowance SHALL default to `false` and the promise SHALL resolve with `applied: true` only if ProjectedFSLib applies the update

#### Scenario: Consumer deletes a cached item with explicit allowances

- **WHEN** `Provider.deleteCachedItem(path, policy)` explicitly enables one or more dirty-data, dirty-metadata, tombstone, or read-only allowances
- **THEN** only those selected allowances SHALL be forwarded to `PrjDeleteFile`

#### Scenario: ProjFS blocks a cached-item mutation

- **WHEN** ProjectedFSLib rejects an update or delete because the selected allowances do not cover the cached item's state
- **THEN** the promise SHALL resolve with `applied: false` and structured `dirtyMetadata`, `dirtyData`, `tombstone`, and `readOnly` blockers rather than converting the state conflict into an unspecified exception

#### Scenario: Provider closes while a mutation is outstanding

- **WHEN** a cached-item mutation has acquired the running provider context and `Provider.close()` is called before that mutation finishes
- **THEN** shutdown SHALL wait for that accepted mutation to release its context lease before calling `PrjStopVirtualizing`, while later mutation calls SHALL fail as unavailable

#### Scenario: Cached update contains unsupported extended information

- **WHEN** `Provider.updateCachedItem` receives an entry carrying symbolic-link extended information
- **THEN** the operation SHALL reject before `PrjUpdateFileIfNeeded` because that SDK operation cannot update extended information in place

### Requirement: Provider diagnostics are observational and best-effort

`ProviderOptions` MAY enable a diagnostic handler through the public diagnostic types. Diagnostic events SHALL describe provider callback/runtime stages using package-domain values only, SHALL NOT expose raw Win32/N-API structures, and SHALL NOT participate in callback result, cancellation, completion, or shutdown decisions.

#### Scenario: Diagnostic handler throws or rejects

- **WHEN** an enabled diagnostic handler throws synchronously or returns a rejected promise
- **THEN** the package SHALL ignore that diagnostic failure and SHALL preserve the provider operation's original behavior and result

#### Scenario: Concurrent callbacks are diagnosed

- **WHEN** ProjectedFSLib invokes provider callbacks concurrently
- **THEN** emitted diagnostic events SHALL carry a native generation sequence that allows the consumer to reconstruct their generation order without exposing native callback pointers or buffer handles

#### Scenario: Diagnostics are disabled

- **WHEN** `ProviderOptions.diagnostics` is omitted
- **THEN** provider lifecycle and callback behavior SHALL remain unchanged and SHALL NOT require a diagnostic callback resource

### Requirement: Native operation overload is non-blocking and explicit

The package SHALL bound the shared native-operation lane used for `getOnDiskFileState`, `updateCachedItem`, and `deleteCachedItem` to one waiting or preparing operation per worker, independently of the native hydration lane. Worker count SHALL follow the host's available parallelism, with a minimum of one.

#### Scenario: Native operation capacity is exhausted

- **WHEN** a new native operation cannot reserve capacity
- **THEN** its promise SHALL reject with `ProjFsError` code `unavailable` without blocking the JavaScript thread, dispatching the rejected work, or prolonging provider shutdown
- **AND** accepted operations SHALL NOT be discarded or implicitly retried

#### Scenario: An operation leaves the waiting lane

- **WHEN** an accepted operation starts executing or preparation fails before submission
- **THEN** its waiting reservation SHALL be released for another operation

### Requirement: Pending callback scopes reject unsafe public reentry

The package SHALL reject `getOnDiskFileState`, `Provider.updateCachedItem`, `Provider.deleteCachedItem`, and `Provider.close` with error code `unavailable` when invoked from a pending backing or notification callback's asynchronous execution scope. The restriction SHALL cover all provider instances sharing the package operation lane. An already completed close SHALL retain its idempotent behavior. This guard SHALL NOT claim to detect arbitrary filesystem or application-level wait cycles.

#### Scenario: A pending handler attempts a protected operation

- **WHEN** a handler or its asynchronous descendant calls a protected operation before the callback has settled
- **THEN** the operation SHALL reject without dispatching native work or starting shutdown

#### Scenario: A handler settles

- **WHEN** callback completion or failure has been delivered or attempted
- **THEN** detached descendants SHALL no longer be restricted by that settled scope, unless another enclosing pending callback scope remains active

#### Scenario: Diagnostic handler or ordinary caller performs an operation

- **WHEN** the call has no pending backing or notification callback scope
- **THEN** normal operation admission and lifecycle rules SHALL apply
- **AND** diagnostic handlers SHALL NOT create a restricted scope

#### Scenario: Handler publishes a delta or reads statistics

- **WHEN** a pending handler calls `applyDelta` or a provider statistics getter
- **THEN** the reentry guard SHALL NOT reject it; normal validation and lifecycle contracts still apply

### Requirement: Diagnostic delivery is bounded and observable

Native diagnostic admission and unfinished JavaScript diagnostic handler calls SHALL each be limited to 1024 per handler. Delivery SHALL remain best-effort; excess events SHALL be discarded without blocking provider work.

#### Scenario: Diagnostic admission fails

- **WHEN** native enqueue fails or a diagnostic admission limit is reached
- **THEN** `Provider.getDiagnosticDroppedEventCount()` SHALL expose a cumulative drop count, including after close and zero when diagnostics are disabled
- **AND** ordinary diagnostic handler exceptions SHALL NOT count as admission drops
