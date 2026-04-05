# Code Review: Privilege Gate and fstab Editor (Phase 2)

**Date**: 2026-04-05
**Phase**: Code Review
**Author**: code-reviewer
**Focus**: comprehensive
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md) | [Implementation Report](./08_phase_2_implementation_report.md) | [Testing Report](./09_phase_2_testing_report.md)

---

## Red Flags

> Presence here means the conclusion cannot be "Approved".

- [ ] f64 for financial values (N/A -- no financial values in this phase)
- [ ] unwrap in production paths
- [ ] unsafe blocks
- [x] **FOUND**: `src/fstab.rs:143` -- dead code: `let _ = raw;` discards computed formatted line; comment is misleading
- [x] **FOUND**: `src/privilege.rs:251-252` -- silenced errors in rollback fstab undo: `let _ = editor.comment_out()` and `let _ = editor.save()` discard Results without logging

---

## Critical (must fix before merge)

### C1. Rollback `DeleteSubvolume` references unmounted path

`src/privilege.rs:568-622` -- In `execute_create_subvolume`, the subvolume is created at `toplevel_mount.join(name)` (line 568), and `RollbackAction::DeleteSubvolume(subvol_path.clone())` is pushed at line 581 with that path. After Step 4 (lines 615-622), the toplevel mount is unmounted and the temp directory removed, but the `DeleteSubvolume` action still references the now-nonexistent path `/tmp/btrfs-mgr-toplevel-<pid>/<name>`. If Steps 5-6 fail and rollback executes, `btrfs subvolume delete /tmp/btrfs-mgr-toplevel-<pid>/<name>` will fail because the mount is gone.

**Fix**: After unmounting the toplevel, the DeleteSubvolume action must be either removed from the rollback stack or replaced with an action that re-mounts the toplevel, deletes the subvolume, and unmounts again. Alternatively, replace it with a noop since the subvolume will still exist (just not accessible at that path) -- but then the subvolume is leaked on rollback.

### C2. Temp file not cleaned up on `rename` failure in `save()`

`src/fstab.rs:183-184` -- If `fs::write` succeeds but `fs::rename` fails, the temp file `<path>.new.<pid>` is left on disk. In the context of `/etc/fstab`, this means a stale file lingers in `/etc/` after a failed save. While PID uniqueness prevents collisions, accumulated failures leave debris in `/etc/`.

**Fix**: Clean up the temp file on rename failure:
```rust
fs::write(&tmp_path, &content).map_err(FstabError::WriteFailed)?;
fs::rename(&tmp_path, &self.path).map_err(|e| {
    let _ = fs::remove_file(&tmp_path);
    FstabError::WriteFailed(e)
})?;
```

---

## Major (should fix before merge)

### M1. Silenced errors in `UndoFstabEntry` rollback

`src/privilege.rs:250-253` -- Both `editor.comment_out(&mount_point)` and `editor.save()` have their Results discarded with `let _ =`. If the fstab undo fails, there is no indication in stderr, unlike all other rollback actions which print to stderr. A user whose fstab was modified by a failed CreateSubvolume will have no indication that the rollback could not clean it up.

**Fix**: Log failures to stderr like the other rollback actions:
```rust
if let Err(e) = editor.comment_out(&mount_point) {
    eprintln!("rollback: fstab comment_out {mount_point}: {e}");
}
if let Err(e) = editor.save() {
    eprintln!("rollback: fstab save: {e}");
}
```

### M2. Dead code and misleading comment in `add_entry`

`src/fstab.rs:131-143` -- `let raw = format_entry(&entry, &fmt);` computes a formatted string, then `let _ = raw;` immediately discards it. The comment says "raw is used in save() via serialization" but that is false -- `save()` calls `serialize()` which recomputes the format for each entry from scratch. The `format_entry` call on line 132 does actual work (allocation, formatting) that is thrown away. The entire `detect_format_for_entry` call on line 131 is also wasted.

**Fix**: Remove lines 131-143's dead computation. The `add_entry` body after the duplicate check should simply push the entry:
```rust
self.lines.push(FstabLine::Entry(entry));
Ok(())
```

### M3. Duplicate `FstabEntry` in `model.rs` vs `fstab.rs`

`src/model.rs:108` defines `FstabEntry` with extra fields (`raw_line`, `is_commented`). `src/fstab.rs:41` defines its own `FstabEntry` without those fields. The `model.rs` version has `#[allow(dead_code)]` with a comment "Used by Phase 2 FstabEditor" which is incorrect -- Phase 2's `FstabEditor` uses `crate::fstab::FstabEntry`, not `crate::model::FstabEntry`. The `model.rs` version is truly dead code.

**Fix**: Remove `FstabEntry` from `model.rs` now. Waiting for Phase 3 risks confusion when screens need to import fstab types and find two competing definitions.

### M4. `eprintln!` in the main TUI process

`src/main.rs:190` -- `eprintln!("Warning: could not parse btrfs version: ...")` is called before TUI init, which is correct. However, the architecture states "No `tracing` crate. This is a TUI application; log output would interfere with the terminal." The `eprintln!` calls in `src/privilege.rs` (lines 226, 231, 243, 608, 697) are only reachable inside the sudo child process (which has no TUI), so they are fine. Just noting this for completeness -- no fix needed for the privilege.rs usages.

---

## Minor (consider)

### m1. `FstabEditor.lines` is `pub` by default within the module but accessed directly in tests

`src/fstab.rs:78` -- The `lines` field is not `pub` (it's private), but tests in the same module access it via `editor.lines.len()` and pattern matching. This is fine for `#[cfg(test)]` in the same module. However, the `FstabEditor` struct derives `Debug` but does not expose any method to query the line count, which would make tests more resilient to internal changes. Consider adding a `pub fn line_count(&self) -> usize` accessor.

### m2. `validate_mount_path` does not reject `..` components

`src/privilege.rs` (via `src/fstab.rs:369`) -- `validate_mount_path` only checks `is_absolute()` and absence of NUL bytes. Paths like `/home/../etc/shadow` pass validation. The test at `privilege.rs:1144` explicitly documents this as intended ("filesystem-level concern"), but for a privilege escalation boundary, path canonicalization before use would be a defense-in-depth measure. Since all paths are passed to `Command::arg()` and the kernel resolves them, this is not exploitable -- but it reduces the validation's value.

### m3. `add_entry` constructs a new `FstabEntry` instead of moving the parameter

`src/fstab.rs:133-140` -- The method takes `entry: FstabEntry` by value, then constructs a new `FstabEntry` by cloning each field individually instead of just pushing `entry` directly. Since all fields are `String` and `u32` (no Drop logic), this is just unnecessary verbosity.

### m4. `detect_format_for_entry` always returns tab

`src/fstab.rs:220-231` -- The method checks if the separator is not tab before returning, but `detect_raw_format` always returns tab. The conditional on line 224 (`if fmt.separator != "\t"`) can never be true. This is documented as a stub, but the dead branch adds confusion.

### m5. `find_by_uuid` matches by substring

`src/fstab.rs:195` -- `e.device.contains(uuid)` is a substring match, meaning a UUID of `"a"` would match any device string containing the letter `a`. This could produce false positives for short UUID fragments. Consider matching `UUID=<exact>` or using a more specific pattern.

---

## Positive Observations

- **Input validation before syscalls**: `InternalOp::validate()` runs before any system call in `execute_op()`, and all field types (paths, UUIDs, subvol names, qgroup IDs) are validated. This is a solid security boundary for the privilege escalation path.

- **Injection prevention**: All subprocess arguments use `Command::arg()` with `OsStr` -- no shell interpolation anywhere. The `run_cmd` helper enforces this pattern consistently.

- **Atomic fstab write**: Temp file is correctly placed in the same directory as the target (preventing EXDEV), and `rename()` is atomic on POSIX. The backup-before-modify pattern protects against data loss.

- **TerminalGuard RAII**: The Drop implementation correctly restores the terminal even on panic between `suspend()` and `resume()`. The `restored` flag prevents double-restore on the happy path.

- **SIGINT isolation**: `process_group(0)` on the sudo child is the correct approach to prevent Ctrl+C during password prompt from killing the parent TUI process.

- **Error types are well-structured**: `FstabError` and `PrivilegeError` use `thiserror` with descriptive variants containing context (path, line number, etc.). The `#[expect(dead_code)]` annotations with reasons are good practice.

- **Test quality**: 42 tests (28 fstab + 14 privilege) cover all public API surfaces, error variants, and edge cases. The use of `tempfile` for filesystem isolation is proper. Tests exercise the validation gate at the `execute_op` level to confirm no syscalls occur on invalid input.

- **Serde round-trip tests**: All 6 `InternalOp` variants and `OpResult` have serde round-trip coverage, including the "unknown variant" forward-compatibility test.

---

## Quality Scorecard

| Dimension | Score | Notes |
|-----------|-------|-------|
| Readability | 4/5 | Clear structure, good doc comments, one misleading comment in `add_entry` |
| Robustness | 3/5 | Rollback path bug (C1), temp file leak (C2), silenced errors in undo (M1) |
| Testability | 4/5 | Good test isolation with tempfile; rollback paths untested (acknowledged) |
| Maintainability | 3/5 | Duplicate FstabEntry, dead code in add_entry, stub functions with dead branches |
| Performance | 5/5 | No hot paths; appropriate use of String/PathBuf; no unnecessary allocations |

---

## Conclusion

**Requires rework**

Two critical issues must be resolved before merge:

1. **C1**: The `DeleteSubvolume` rollback action references a path under the toplevel mount that has already been unmounted. If Steps 5-6 fail, rollback cannot delete the orphaned subvolume. This is a correctness bug in the multi-step CreateSubvolume sequence.

2. **C2**: The temp file in `save()` is not cleaned up if `rename()` fails, leaving debris in `/etc/`.

Additionally, Major items M1 (silenced rollback errors) and M2 (dead code with misleading comment) should be addressed.

Re-review required after fixes.
