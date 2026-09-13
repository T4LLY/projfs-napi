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

The public TypeScript API SHALL organize its stable symbols by responsibility as follows: provider lifecycle in `provider.ts`; namespace values in `entry.ts`; callback backing contracts in `backing-store.ts`; native file-backed configuration in `file-backing-store.ts`; notification values and mappings in `notifications.ts`; and package errors in `errors.ts`.

#### Scenario: Consumer imports the package

- **WHEN** a consumer imports from the package entry point
- **THEN** it SHALL receive public symbols re-exported by `src/index.ts` and SHALL NOT need to import internal N-API/native bridge modules

### Requirement: Domain-neutral public values

`ProviderOptions`, `Entry`, `EntryMetadata`, backing-store types, notification types, and `ProjFsError` SHALL NOT contain demand-runtime-specific baseline, revision, workspace, lease, publication, materialization, or recovery concepts.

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
