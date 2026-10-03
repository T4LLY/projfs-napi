## ADDED Requirements

### Requirement: Versioned hydration selects one generation before metadata

For versioned file-backed content, the package SHALL select one generation once at the start of each accepted hydration command, before resolving that command's metadata. Snapshot capture is the selection linearization point. The selected generation SHALL supply the metadata, projected size, source mapping, and all chunk bytes for that command, assuming the caller maintains the existing immutable-source contract. A hydration command comprises one actual ProjFS file-data request and its internal chunks; separate application or OS reads do not by themselves constitute one command.

#### Scenario: Publication between selection and metadata

- **WHEN** a hydration command captures generation A and a replacement generation B is published before the command resolves metadata
- **THEN** the command SHALL use A's metadata, projected size, and source mapping
- **AND** every content chunk for that command SHALL use A's source rather than B's source

#### Scenario: Replacement between chunks

- **WHEN** a hydration command selects A and `applyDelta` publishes B with a replacement source and a different projected size between the command's chunk reads
- **THEN** the command SHALL retain A's size and source mapping for every remaining chunk
- **AND** the command SHALL NOT combine A metadata or bytes with B metadata or bytes

#### Scenario: Publication races selection

- **WHEN** publication of B overlaps a command's snapshot capture while A was previously current
- **THEN** the command MAY select A or B according to the ordering of capture and publication
- **AND** its metadata, projected size, source mapping, and all successful chunks SHALL belong to the one selected generation
- **AND** a publication completed before capture SHALL be visible to that selection

#### Scenario: Logical entry deletion after selection

- **WHEN** a command selects A and a later generation deletes the projected entry while A's physical source remains valid and available
- **THEN** the command SHALL retain A's metadata and source mapping and MAY complete its reads from A
- **AND** the logical deletion SHALL NOT redirect the command to another generation

### Requirement: Later hydration selection is separate from cached projection state

Each later actual hydration command SHALL select the generation current at its own snapshot capture. Publishing a generation SHALL NOT automatically refresh or invalidate existing cached placeholders or already hydrated content. Existing explicit cache operations and their safeguards SHALL retain their existing semantics.

#### Scenario: Fresh hydration after completed replacement

- **WHEN** B has been published before a later actual hydration command selects its generation
- **THEN** that command SHALL select B for metadata, projected size, source mapping, and chunk reads
- **AND** the command SHALL remain subject to existing range and metadata validation

#### Scenario: Fresh hydration after logical deletion

- **WHEN** a later actual hydration command selects a generation in which its projected entry has been deleted
- **THEN** the package SHALL report the entry as missing rather than reuse an earlier command's selected generation

#### Scenario: Application read is satisfied from cached content

- **WHEN** the caller publishes B while an existing cached placeholder or hydrated content from A remains in the projection
- **THEN** publication SHALL NOT itself update or invalidate that cached state
- **AND** a read served without a new hydration command SHALL NOT be treated as selecting B

#### Scenario: Caller explicitly operates on the cache

- **WHEN** the caller uses an existing explicit cached-item mutation or cache-clearing operation after publication
- **THEN** that operation SHALL retain its existing effect, validation, and protection rules
- **AND** generation pinning SHALL NOT introduce automatic additional cache operations

### Requirement: Pinned source failures never select a newer generation

The caller MUST maintain the existing immutable-source contract for source files needed by selected generations, including availability while those files may still be read. Selecting a generation SHALL retain its source mapping, not lease physical files or guarantee readability after caller deletion. If a required pinned-source read fails or existing validation detects a source-contract violation, the command SHALL fail through the existing error/completion behavior and SHALL NOT fall forward to a newer generation.

#### Scenario: Physical old source is removed

- **WHEN** a command selects A, B is subsequently published with a valid replacement, and the caller removes A's physical source before a required read
- **THEN** the read SHALL fail using the existing source-error behavior
- **AND** the package SHALL NOT substitute B's available source or bytes

#### Scenario: Pinned source fails existing validation

- **WHEN** a required read of the selected source detects a size mismatch, non-regular source, or invalid short read under the existing validation rules
- **THEN** the command SHALL fail rather than complete using another generation
- **AND** successful earlier chunks SHALL NOT authorize later-generation bytes for the remaining chunks

### Requirement: Generation pinning preserves other backing and command behavior

Backings that do not provide versioned generation selection SHALL retain their existing backing behavior. Generation pinning SHALL preserve existing cancellation, exactly-once completion, retirement, and provider shutdown behavior, including rejection of late results after command ownership ends.

#### Scenario: Non-versioned backing hydrates content

- **WHEN** a static or callback-backed source that does not provide generation selection serves a hydration command
- **THEN** the package SHALL use that source's existing metadata and read behavior without requiring versioned snapshots
- **AND** its existing inline or deferred completion behavior SHALL remain supported

#### Scenario: Cancellation or shutdown retires a pinned command

- **WHEN** cancellation or provider shutdown retires a hydration command using a selected generation
- **THEN** the existing retirement and native-access ownership rules SHALL still apply
- **AND** a late backing result SHALL NOT regain completion or virtualization-context ownership
- **AND** the package SHALL NOT select a newer generation to continue the retired command
