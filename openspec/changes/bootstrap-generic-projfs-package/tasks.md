# Tasks — Bootstrap Generic ProjFS Package

## 1. Repository foundation

- [ ] 1.1 Create the TypeScript package and Rust native crate using the file layout defined in `design.md`.
- [ ] 1.2 Establish the N-API build/load boundary without introducing demand-runtime dependencies.
- [ ] 1.3 Add package-level Windows test and example directories without implementing demand-runtime adapters.

## 2. Native provider core

- [ ] 2.1 Implement provider lifecycle, callback instance ownership, ordered shutdown, and native error translation.
- [ ] 2.2 Implement asynchronous command registration, exactly-once completion, cancellation races, and shutdown races.
- [ ] 2.3 Implement namespace enumeration, placeholder operations, file-data hydration, state inspection, update/delete behavior, and extended placeholder data in their dedicated modules.
- [ ] 2.4 Implement notification mapping and provider event translation independently from N-API.

## 3. Backing implementations and TypeScript API

- [ ] 3.1 Define the core-facing backing abstraction without Node/N-API types.
- [ ] 3.2 Implement native local-file backing with direct ranged reads in Rust.
- [ ] 3.3 Implement the N-API callback-backed adapter without making provider/core modules depend on N-API.
- [ ] 3.4 Implement the public TypeScript provider, entry, backing-store, notification, and error APIs.

## 4. Full ProjFS surface

- [ ] 4.1 Build a conformance inventory from the provider-facing ProjectedFSLib surface in the pinned Windows SDK.
- [ ] 4.2 Map every inventoried capability to a package operation, callback, state transition, or explicitly tested internal behavior.
- [ ] 4.3 Cover lifecycle, enumeration, placeholders, hydration, notifications, cancellation, file state, virtualization instance information, negative-path cache control, and extended placeholder/symlink behavior.
- [ ] 4.4 Fail verification if any provider-facing capability in the pinned SDK is silently unmapped.

## 5. Verification and examples

- [ ] 5.1 Add Rust unit tests for provider state machines, request ownership, namespace behavior, and notification mapping.
- [ ] 5.2 Add Windows integration tests against real ProjFS for lifecycle, enumeration, hydration, mutation/state behavior, notifications, cancellation, and shutdown.
- [ ] 5.3 Add a file-backed example that performs hydration without a JavaScript content callback.
- [ ] 5.4 Add a callback-backed example that implements a dynamic provider entirely through the public TypeScript contract.
- [ ] 5.5 Verify the repository contains no demand-runtime imports, types, or application-specific workspace semantics.
