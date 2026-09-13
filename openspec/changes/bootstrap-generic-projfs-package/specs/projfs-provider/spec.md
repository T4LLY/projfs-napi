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

#### Scenario: SDK surface changes

- **WHEN** the pinned Windows SDK is upgraded and its provider-facing ProjectedFSLib surface changes
- **THEN** the package SHALL require its conformance mapping to be updated before the new SDK baseline is considered supported

### Requirement: Pluggable backing behavior

The package SHALL support both a native file-backed mode for projected content that already exists as local files and a callback-backed mode for providers whose namespace or content is supplied dynamically by the host application.

#### Scenario: Native file-backed hydration

- **WHEN** ProjFS requests a byte range for an entry backed by a local file
- **THEN** the package SHALL be capable of serving the requested range without requiring a host-language content callback for that read

#### Scenario: Callback-backed provider

- **WHEN** a consumer supplies dynamic provider callbacks
- **THEN** the package SHALL route the relevant provider operation through the callback contract and return its result to ProjFS using the corresponding provider semantics

### Requirement: Safe asynchronous command ownership

The package MUST preserve exactly-once completion ownership for asynchronous ProjFS commands, including races between normal completion, cancellation, and provider shutdown.

#### Scenario: Completion wins a race

- **WHEN** an asynchronous provider command has already claimed completion ownership and cancellation races it
- **THEN** the command SHALL be completed at most once

#### Scenario: Cancellation wins a race

- **WHEN** ProjFS cancellation claims a still-pending command before host completion
- **THEN** later host completion SHALL NOT issue a second completion for that command

### Requirement: ProjFS details remain encapsulated

The public TypeScript API SHALL expose domain-neutral provider values and errors without requiring consumers to manage raw Win32 pointers, callback-data structures, or native buffer ownership.

#### Scenario: Consumer handles a provider event

- **WHEN** a provider event or operation is delivered to TypeScript
- **THEN** the consumer SHALL receive stable value data rather than native pointers or borrowed ProjectedFSLib structures
