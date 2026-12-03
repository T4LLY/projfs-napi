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

Each later actual hydration command SHALL capture the generation current at its own snapshot capture. When ProjFS supplies placeholder VersionInfo, the command SHALL resolve the requested ContentID within that captured generation, not substitute a different ContentID at the reported path. Without VersionInfo, the existing path-based selection SHALL apply. New namespace lookups and new placeholder creation SHALL use the current generation. Publishing a generation SHALL NOT automatically refresh or invalidate existing cached placeholders or already hydrated content. Existing explicit cache operations and their safeguards SHALL retain their existing semantics.

#### Scenario: Fresh placeholder after completed replacement

- **WHEN** B has been published and a new placeholder carrying B's ContentID is created before a later hydration captures B
- **THEN** that command SHALL use B's matching entry for metadata, projected size, source mapping, and chunk reads
- **AND** the command SHALL remain subject to existing range and metadata validation

#### Scenario: Existing placeholder after completed replacement

- **WHEN** B has been published and a later hydration reports A's ContentID for a path that now maps to a different ContentID
- **THEN** the package SHALL resolve A's ContentID only within the captured generation B
- **AND** if a matching ordinary file remains there, the command SHALL use its metadata, projected size and source for all chunks
- **AND** the package SHALL NOT substitute the new path's different content or search retired generations

#### Scenario: Fresh hydration after logical deletion or identity removal

- **WHEN** a later actual hydration captures a generation without the requested ordinary-file ContentID, or without the requested path when no VersionInfo is provided
- **THEN** the package SHALL report the file as missing rather than reuse an earlier command's selected generation or substitute unrelated bytes

#### Scenario: Application read is satisfied from cached content

- **WHEN** the caller publishes B while an existing cached placeholder or hydrated content from A remains in the projection
- **THEN** publication SHALL NOT itself update or invalidate that cached state
- **AND** a read served without a new hydration command SHALL NOT be treated as selecting B

#### Scenario: Caller explicitly operates on the cache

- **WHEN** the caller uses an existing explicit cached-item mutation or cache-clearing operation after publication
- **THEN** that operation SHALL retain its existing effect, validation, and protection rules
- **AND** generation pinning SHALL NOT introduce automatic additional cache operations

### Requirement: Versioned hydration resolves immutable content identities

Within the lifetime of one versioned backing store, callers MUST assign ContentIDs that identify immutable ordinary-file content and its projected size across paths and generations. Renaming or aliasing the same content MAY retain its ContentID; changing content or its projected size MUST use a different ContentID. ProviderID remains caller-defined and SHALL NOT participate in the versioned backing's ContentID equality test. Callers MUST ensure that different ProviderID formats do not cause incompatible ContentID meanings. The package SHALL index ordinary files only, resolve the identity within the captured generation, and reject conflicting source paths or projected sizes for the same requested ContentID as invalid data, even if the reported path matches one candidate. Multiple aliases with the same registered source path and projected size are equivalent for hydration; prefer the matching ordinary-file path when present. The package SHALL NOT hash contents, retain historical content mappings, or promise to detect a caller's reuse of a ContentID for different bytes across separate generations.

#### Scenario: Renamed placeholder reports an original path

- **WHEN** ProjFS requests an old ContentID and the reported path has been reused, removed, or replaced by a symlink or directory
- **THEN** the package SHALL resolve the old identity using an ordinary-file mapping in the captured generation if one exists
- **AND** a change of ProviderID alone SHALL NOT prevent resolution

#### Scenario: Conflicting aliases

- **WHEN** the captured generation contains multiple ordinary-file entries for the requested ContentID with different registered source paths or projected sizes
- **THEN** hydration SHALL fail as invalid data, including when the reported path matches one of those entries
- **AND** the package SHALL NOT select an arbitrary conflicting entry

#### Scenario: Equivalent aliases and non-file entries

- **WHEN** multiple ordinary-file entries for the requested ContentID share the same registered source path and projected size, and directories or symlinks may also carry that ContentID
- **THEN** the ordinary-file aliases SHALL be eligible for hydration and the directories and symlinks SHALL NOT be eligible
- **AND** the matching ordinary-file path SHALL be preferred if present

### Requirement: Versioned backing generation identifiers are never reused

A versioned backing store SHALL accept a delta only if its baseGeneration matches the currently published generation and its target generation is a non-empty string never previously published by that store, including its initial generation. The native publisher SHALL check snapshot identity, record the new generation ID, and publish the new snapshot atomically under one lock. Failed validation or publication SHALL NOT consume the proposed generation ID or change the published snapshot. The store SHALL retain used generation IDs, but SHALL NOT retain old snapshot mappings solely for that history. Generation history is store-local and lasts for the lifetime of that store, including provider restarts that reuse the store.

#### Scenario: Previously published generation is requested again

- **WHEN** a store has published g1, g2, and g3 and a delta based on g3 proposes g1 or g2
- **THEN** publication SHALL fail and g3 SHALL remain current with its original mapping
- **AND** a stale delta based on g1 SHALL NOT become applicable again through reuse of that ID

#### Scenario: Failed publication does not reserve a generation

- **WHEN** validation fails or a competing publication makes a prepared delta stale before commit
- **THEN** the proposed generation ID SHALL remain available unless it was successfully published by another delta
- **AND** a later valid delta using that previously unpublished ID MAY succeed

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
