# ProjFS — privileged symbolic-link verification addendum

- **Verification date:** 2026-10-08
- **Package:** `@t4lly/projfs@0.0.1`
- **Scope:** Windows integration verification (strict symbolic-link mode), plus review of existing native C5 regressions
- **Evidence:** User-supplied Windows PowerShell console log dated 2026-10-08; existing test and OpenSpec source in the supplied `projfs-napi(9).zip`
- **Parent review:** [review-20261002-ac3b279.md](review-20261002-ac3b279.md) (especially C1 and C5)

## Execution and observed result

The user ran this from the ProjFS repository in Windows PowerShell 5.1, using a privilege-enabled host:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tests\windows\run-with-symlink-privilege.ps1
```

| Observation | Console evidence | Assessment |
| --- | --- | --- |
| Privilege before launch | `present=True enabled=False attributes=0x00000000` | Available but initially disabled |
| Privilege after enable | `present=True enabled=True attributes=0x00000002` | Enabled in the launching token |
| Strict test mode | `node tests/windows/run.mjs --require-symlink-privilege` | Skip is disallowed when privilege cannot be enabled |
| Projected file symbolic link | `projected symlink preserves its target through enumeration and placeholder creation` passed | **PASS** (actual Windows integration) |
| ACL integration test | `projected placeholder applies security descriptors across destination-path alignment` passed | **PASS** in the same run |
| Full Windows integration suite | `tests 74`, `pass 74`, `fail 0`, `skipped 0` | **PASS**, no remaining skips in this run |

The strict file-symlink integration case in `tests/windows/filesystem-features.integration.test.mjs` checks that `link.txt` and `target.txt` are enumerated, `lstat` identifies the link, `readlink` preserves `target.txt`, and reading through the link returns the target content. The test is skipped in the normal lane when the required privilege is absent, but is required in the strict lane. The result meets the host-precondition and strict-verification scenario in `openspec/changes/bootstrap-generic-projfs-package/specs/projfs-provider/spec.md`.

## C5 coverage and remaining boundary

- **Verified in the native unit suite (prior review and source):** rejecting a non-empty directory-to-directory-symlink delta without publishing the invalid generation, allowing a valid same-batch descendant deletion and subsequent replacement, and allowing replacement of an empty directory. See `native/src/backing/versioned/tests.rs`.
- **Newly verified in Windows (this run):** file-symlink placeholder creation, enumeration, link-target preservation, and reading the target on a privilege-enabled host. The previous `SeCreateSymbolicLinkPrivilege` skip is resolved for this run.
- **Not established by this run:** a Windows end-to-end test of a *versioned directory symlink*, or an OS exercise of C5's rejected delta. The file-link test does not exercise `VersionedFileBackingStore.applyDelta`.

**C5 assessment:** The native namespace-invariant fix remains verified; its previously missing Windows *file-symlink* materialization prerequisite is now verified. Do not equate that with complete end-to-end coverage of directory-symlink deltas.

## C1 separation

The same run passed `C1 versioned hydration stays coherent across a timed delta ...`. The logged first read comprised only generation `g1` bytes and the later read only `g2` bytes after explicit cache deletion. However, the evidence explicitly reports `sdkOverlap: "unobserved"`. This is a successful functional regression, **not** proof of a deterministically forced Windows SDK overlap between hydration and generation publication. Native deterministic coherence tests and the Windows timing test remain distinct evidence.

## Reproduction / recheck

Run in **Windows PowerShell 5.1**, in an environment whose token already contains `SeCreateSymbolicLinkPrivilege` (the launcher can enable an existing privilege, not grant an absent one):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tests\windows\run-with-symlink-privilege.ps1
```

Expected completion criteria: the `after` state reports `enabled=True`, the projected symlink test passes, and `fail 0`, `skipped 0` are reported. This addendum records the user-provided run; it does not claim a separate independent re-execution.

**Repository changes required by this verification:** documentation only; no implementation, test, OpenSpec, or package-version changes.
