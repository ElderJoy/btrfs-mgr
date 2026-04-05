# Code Review: Two-Step Subvolume Lifecycle (Security Focus)

**Date**: 2026-04-05
**Phase**: Code Review (all phases 1-4 combined)
**Author**: code-reviewer
**Focus**: security
**Status**: Complete
**References**: [Architecture Design](./17_architecture_design.md) | [Phase 1 Report](./19_phase_1_implementation_report.md) | [Phase 2 Report](./20_phase_2_implementation_report.md) | [Phase 3 Report](./21_phase_3_implementation_report.md) | [Phase 4 Report](./22_phase_4_implementation_report.md)

---

## Red Flags

> None of the critical red flags are present.

- [ ] f64 for financial values -- N/A (not a financial application)
- [ ] unwrap in production paths
- [ ] unsafe blocks
- [x] `.expect()` in production path -- **NOTED but acceptable**: `src/fstab.rs:263` -- `.expect()` in `uncomment_entry()` has a documented invariant that is upheld by the preceding position search on the same in-memory `Vec`. No concurrent mutation possible (`&mut self`). Classified as Minor, not Critical.
- [ ] Hardcoded secrets or credentials

---

## Critical (must fix before merge)

None found.

---

## Major (should fix before merge)

### 1. `validate_mount_path` does not reject `..` path components -- `src/fstab.rs:452`

**Risk**: Path traversal via mount point.

`validate_mount_path` only checks for absolute path and null bytes. A mount point like `/home/user/../../../etc` passes validation. While this is passed to `mount` via `Command::arg()` (no shell injection), it could cause the filesystem to be mounted at an unexpected location (e.g. over `/etc`), and `mkdir -p` at line `src/privilege.rs:1041` would create the intermediate directories.

The attacker surface is limited -- the user must be running the TUI as root and manually type the path -- but the validation gap is inconsistent with the project's defense-in-depth approach. Other validators (subvol name, UUID) are strict; mount path should be too.

**Recommendation**: Canonicalize the path or reject components containing `..`:
```rust
if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
    return Err("mount path must not contain '..' components".to_owned());
}
```

### 2. `validate_mount_path` reused for `device_path` without device-specific checks -- `src/privilege.rs:201`

**Risk**: Weak validation of block device path.

`InternalOp::MountSubvolume` validates `device_path` using `validate_mount_path()`, which only checks absolute + no nulls. A crafted `device_path` like `/proc/kcore` or `/dev/null` would pass validation and be handed to `blkid`. While `blkid` would fail on non-block devices, a dedicated `validate_device_path` that checks for `/dev/` prefix would add meaningful defense.

**Recommendation**: Add a `validate_device_path` function that requires the path to start with `/dev/` in addition to the existing checks.

---

## Minor (consider)

### 1. `SUDO_USER` environment variable used without sanitisation -- `src/privilege.rs:836,1066`

The `SUDO_USER` environment variable is used to construct the `chown` target as `{sudo_user}:{sudo_user}`. While `run_cmd` passes this via `Command::arg()` (preventing shell injection), a `SUDO_USER` value containing whitespace or special characters would simply cause `chown` to fail. The failure is already handled (non-fatal, logged to stderr). No actual exploit, but logging the raw `SUDO_USER` value in the warning could be improved by noting it was unexpected.

### 2. `.expect()` in `uncomment_entry` production path -- `src/fstab.rs:263`

The `.expect("invariant: REMOVED_PREFIX was matched in position search above")` is on a code path reachable from `execute_mount_subvolume`. The invariant is sound (the position search at lines 243-254 already confirmed the prefix match, `&mut self` prevents concurrent modification, and the data is in-memory). However, replacing with `.ok_or_else(|| FstabError::EntryNotFound(...))` and propagating with `?` would be more robust against future refactoring that might break the invariant.

### 3. No length limit on mount path input -- `src/screens/mount_subvol.rs:64-67`

The mount path text input accepts unlimited character input. While paths are bounded by the OS (`PATH_MAX` = 4096), there is no explicit guard. The visual rendering would wrap or truncate, but `validate_mount_path` does not check length. Low risk since the user is typing interactively.

### 4. Purge input not length-bounded -- `src/screens/purge_subvol.rs:69-71`

Similar to the mount path: the purge name input accepts unlimited characters. Since the match check prevents submission of non-matching input, the risk is purely a cosmetic overflow in the TUI.

---

## Security Analysis by Attack Surface

### 1. Purge operation: type-name confirmation bypass

**Finding: Secure.** The purge flow has defense in depth:
- Dashboard `p` key only activates when `!sv.is_mounted` (`src/screens/dashboard.rs:108`)
- `ChangeScreen(PurgeSubvolume)` guard blocks mounted subvolumes (`src/app.rs:509-518`)
- Root check gate blocks non-root (`src/app.rs:446-458`)
- Screen `handle_key` only emits `PurgeSubmit` on exact case-sensitive match (`src/screens/purge_subvol.rs:52-58`)
- `update()` PurgeSubmit handler re-validates the name match (`src/app.rs:844`)
- `InternalOp::PurgeSubvolume.validate()` checks `subvol_id > 0`, mount path, and subvol name (`src/privilege.rs:184-193`)
- The actual btrfs command uses `--subvolid` (numeric), not the name, preventing any name-based injection

### 2. InternalOp input validation

**Finding: Adequate.** Every `InternalOp` variant has a `validate()` arm that runs before any system call (`src/privilege.rs:136-207`). The validation is dispatched by `execute_op` at line 530. All fields that become subprocess arguments are validated:
- Mount paths: absolute + no nulls
- Subvol names: no `/`, no NUL, max 255 bytes, non-empty
- UUIDs: hex + hyphen only (for `CreateSubvolume`; `MountSubvolume` does not carry UUID -- it resolves via `blkid`)
- `subvol_id > 0` for purge

### 3. Command injection

**Finding: Secure.** All subprocess invocations use `std::process::Command::arg()` or `tokio::process::Command::arg()` throughout. The `run_cmd` helper (`src/privilege.rs:1151-1163`) takes `&[&OsStr]` args -- no shell interpolation. The module-level doc in `src/btrfs/mod.rs:7` explicitly documents this design decision. No `sh -c` or string concatenation patterns found anywhere.

### 4. Path traversal

**Finding: Mostly secure, with one gap.** The `validate_subvol_name` rejects `/` which prevents path traversal through subvolume names. The `validate_mount_path` requires absolute paths. However, `..` components are not rejected (see Major finding #1). The `validate_mount_path` is also reused for `device_path` validation without device-specific checks (see Major finding #2).

### 5. Privilege escalation via InternalOp

**Finding: Secure.** The `--internal-op` entry point (`src/privilege.rs:490-522`) deserialises from the command-line argument, validates all fields via `op.validate()`, and only then dispatches to operation functions. The serialisation uses `serde_json` with typed enum variants -- arbitrary code execution through deserialisation is not possible since `InternalOp` contains only primitive types (`PathBuf`, `String`, `u64`, `bool`). The `#[serde(rename = "RemoveSubvolume")]` on `UnmountSubvolume` preserves wire compatibility without introducing new attack surface.

### 6. Fstab manipulation

**Finding: Secure.** The `find_commented_by_subvol_name` (`src/fstab.rs:206-232`) performs exact option-level matching (splitting on `,` then comparing `opt == plain_needle || opt == slash_needle`). No substring matching that could be tricked by a carefully crafted subvolume name. The `uncomment_entry` (`src/fstab.rs:242-273`) matches by mount point (exact string equality on the re-parsed entry). The `FstabEditor::save()` uses atomic write (temp file + rename) preventing partial writes. The `backup()` creates timestamped copies before modification.

### 7. Secrets and sensitive data

**Finding: Clean.** No hardcoded secrets, API keys, or credentials found in any modified file. The `eprintln!` calls in rollback paths log filesystem paths and error messages -- no sensitive data. The `--internal-op` argument on the command line is visible in `ps` output, but it contains only operation parameters (paths, names, IDs), not credentials.

---

## Positive Observations

- Defense in depth on the purge path: UI guard + state guard + name match + re-validation in update() + InternalOp validation -- five layers before any destructive command executes.
- All subprocess invocations consistently use `Command::arg()` with no exceptions. The pattern is well-established and documented at the module level.
- The `InternalOp::validate()` method centralises all input validation before any system call, making it easy to audit.
- Fstab writes use atomic temp-file-then-rename pattern (`src/fstab.rs:163-176`), preventing corruption from crashes mid-write.
- The `serde(rename)` on `UnmountSubvolume` preserves backward compatibility for in-flight sudo child processes.
- The `#[cfg(not(test))]` on the root gate allows test coverage of screen initialization without requiring root.
- Rollback logic in `execute_mount_subvolume` follows the established pattern from `execute_create_subvolume`, maintaining consistency.

---

## Quality Scorecard

| Dimension | Score | Notes |
|-----------|-------|-------|
| Readability | 4/5 | Clear structure, good comments on security-relevant sections |
| Robustness | 4/5 | One `.expect()` in prod path (documented invariant); `..` not rejected in paths |
| Testability | 4/5 | Purge name-match tested thoroughly; validation functions well-tested |
| Maintainability | 4/5 | Consistent patterns across all three new operations |
| Performance | 5/5 | No security-relevant performance concerns |

---

## Conclusion

**Approved with minor recommendations**

No Critical security issues found. The two Major findings (`..` in mount paths and `device_path` validation) represent defense-in-depth improvements rather than exploitable vulnerabilities -- the attacker would need root access to the TUI and would be attacking their own system. The purge confirmation flow is well-designed with multiple validation layers. Command injection is comprehensively prevented by consistent use of `Command::arg()`.

Recommended fixes before merge (non-blocking):
1. Reject `..` components in `validate_mount_path` (Major #1)
2. Add device-path-specific validation for `MountSubvolume` (Major #2)
