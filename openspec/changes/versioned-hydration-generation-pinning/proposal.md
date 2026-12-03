# Versioned Hydration Generation Pinning

## Why

A versioned file-backed hydration currently resolves metadata and each content chunk against independently captured current generations. An `applyDelta` between those operations can combine one generation's size with another generation's source or bytes within one hydration command. The approved policy is to select one generation before that command's metadata lookup and retain it for the command's complete hydration span.

## What Changes

- Select a versioned backing generation once at the start of each accepted hydration command, before metadata lookup. Metadata, projected size, source mapping, and every chunk use that generation.
- Define snapshot capture as the selection linearization point. A publication concurrent with capture may select either generation; a command must never mix them.
- Let later actual hydration commands capture the then-current generation, while resolving the placeholder ContentID supplied by ProjFS rather than substituting content at a reused path. Missing or conflicting identities fail closed. Publishing a delta does not automatically refresh or invalidate existing cached placeholders or hydrated content.
- Require immutable ordinary-file ContentIDs across paths and publications, independent of caller-defined ProviderID, and prohibit reusing published generation IDs within one backing store.
- Preserve explicit cache operations, cancellation, shutdown, and the immutable caller-owned source-file contract. Failure of a selected source fails the command; it never redirects reads to a newer generation.
- Add an internal optional pinning seam with a default for non-versioned backings and a private immutable snapshot view for versioned backing.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `projfs-provider`: Add command-scoped generation consistency for versioned file-backed hydration, explicit selection timing, content identity, unique generation publication, and publication/cache separation. The delta adds requirements alongside the capability introduced by `bootstrap-generic-projfs-package`.

## Impact

Native implementation is limited to the backing abstraction, versioned backing dispatch and publication, and provider file-data entry point, with focused tests. The existing hydration state machine and C10/C12/C11 ownership protections are retained. The TypeScript API, native bridge declarations, delta publication API, and cache-operation APIs require no additions. This change does not add a public compare-and-swap API or acquire physical source-file leases.

This specification gate is prepared against Base `0fec435c020fd9612e1c87e5399b6d1b50647413`; implementation and its independent verification follow the parent review gate.
