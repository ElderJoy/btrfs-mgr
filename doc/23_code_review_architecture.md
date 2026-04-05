# Code Review: Two-Step Subvolume Lifecycle

**Date**: 2026-04-05
**Phase**: Code Review (Phases 1-4 combined)
**Author**: code-reviewer
**Focus**: architecture
**Status**: Complete
**References**: [Architecture Design](./17_architecture_design.md) | [Phase 1 Report](./19_phase_1_implementation_report.md) | [Phase 2 Report](./20_phase_2_implementation_report.md) | [Phase 3 Report](./21_phase_3_implementation_report.md) | [Phase 4 Report](./22_phase_4_implementation_report.md)

---

## Red Flags

> None found.

- [ ] f64 for financial values (N/A -- not a financial application)
- [ ] unwrap in production paths
- [ ] unsafe blocks
- [ ] Functions exceeding 100 lines
- [ ] Circular dependencies
- [ ] Service code accessing data store directly
- [ ] Hardcoded secrets

---

## Critical (must fix before merge)

None.

---

## Major (should fix before merge)

### 1. `src/screens/mount_subvol.rs:56` -- Tab key for compression toggle differs from architecture design

The architecture design (line 519) specifies that `y`/`n` keys toggle compression. Phase 4 implementation report explicitly flagged this as a UX problem because `y`/`n` cannot appear in mount paths. The implementation changed to Tab for the toggle, which is a better design. However, this deviation creates a discrepancy: the help bar text at line 251 still says `[y/n to toggle]` while the actual key is Tab.

The render dialog at line 251 shows `"  [y/n to toggle]"` but the help bar at line 287 shows `" Tab ", "toggle compression"`. The in-form label is misleading -- it should say `[Tab to toggle]` to match the actual binding.

### 2. `src/app.rs:487` -- `ChangeScreen(UnmountSubvolume)` returns `Command::None` instead of going back

When the last-mounted guard triggers (line 483-488), `state.active_screen` has already been set to `UnmountSubvolume` at line 461 before the guard check runs. The guard sets `error_message` and returns `Command::None`, but the screen has already transitioned. The user lands on the unmount screen showing an error instead of staying on the dashboard.

Looking more carefully: line 460-461 runs `state.previous_screen = Some(state.active_screen); state.active_screen = screen;` BEFORE the per-screen match at line 463. The guard at line 483 returns `Command::None` but does NOT restore `active_screen`. This means the user sees the UnmountSubvolume screen with an error message on the status bar, rather than remaining on the Dashboard.

The same pattern affects `PurgeSubvolume` (line 514) and `MountSubvolume` (line 542) guards. All three guards set error and return early but the screen has already been changed.

### 3. `src/btrfs/mod.rs:266` -- Silent discard of channel send result

At line 266: `let _ = tx.send(msg).await;` in `spawn_privileged`. The comment at line 278-279 explains this pattern for `spawn_load_data`, but the same `let _ =` on the privileged path means if the receiver is dropped mid-operation, the privileged operation result is silently lost. While this is arguably acceptable during shutdown, the architecture design (line 153-155) specifies that all privilege results flow through the mpsc channel pattern. A `tracing::debug!` on the error path would be more observable, but since the project does not use tracing (as noted in Phase 2 report), this is acknowledged as an existing pattern limitation rather than a new architectural deviation.

Downgrading to informational -- the existing `spawn_load_data` at line 279 uses the same pattern, and the only scenario is app shutdown.

---

## Minor (consider)

### 1. `src/app.rs:300-304` -- `Command::MountSubvolume` uses `compress: bool` while `InternalOp::MountSubvolume` also uses `compress: bool`, but architecture design specified `compress: Option<String>`

The architecture design (line 239) specified `compress: Option<String>` on `Command::MountSubvolume` to carry the specific compression algorithm. The implementation simplified to `bool`, hardcoding `zstd:3` in `execute_mount_subvolume` (privilege.rs line 1012). This is a minor deviation since the only supported compression is currently `zstd:3`, but reduces future extensibility. The implementation report acknowledges this.

### 2. `src/app.rs:460-461` -- Screen transition runs before per-screen initialization

The `ChangeScreen` handler unconditionally sets `state.active_screen = screen` at line 461 before entering the per-screen match block. This means all guard checks (UnmountSubvolume last-mounted, PurgeSubvolume mounted-only, MountSubvolume already-mounted) fail *after* the screen has already changed. If a guard fires, the user ends up on the target screen with an error message. This is more than a minor issue -- see Major #2.

### 3. `src/privilege.rs:201` -- `validate_mount_path(device_path)` validates a device path as a mount path

In `InternalOp::MountSubvolume` validation, `device_path` (a block device like `/dev/sda2`) is validated by `validate_mount_path`, which checks `is_absolute()` and no null bytes. This happens to work since device paths are absolute, but the naming is semantically misleading. A `validate_device_path` alias or comment would clarify intent.

### 4. `src/btrfs/mod.rs:624-625` -- `subvol_by_path` HashMap uses `&str` keys from subvol_list but joined on normalized mountinfo paths

The merge join at lines 624-656 normalizes mountinfo paths by `trim_start_matches('/')` but does NOT normalize the subvol_list paths when building the HashMap. The architecture design (line 409) notes this normalization as high-risk. The implementation works correctly because `btrfs subvolume list` paths never have a leading `/` (they are always relative like `@home`), but there is no assertion or comment proving this invariant. A debug-mode assertion that no subvol_list entry path starts with `/` would harden this.

### 5. `src/screens/dashboard.rs:91-103` -- `d` key returns `None` silently for unmounted subvols

When `d` is pressed on an unmounted subvolume, `handle_key` returns `None` (line 101). The architecture design (line 457) says "guard with `sv.is_mounted == true` check", which is implemented. However, there is no feedback to the user -- pressing `d` on an unmounted subvol does nothing. The `e` key at line 75 correctly returns `SetError` for the equivalent case. This inconsistency means `e` gives feedback but `d` stays silent.

### 6. `src/model.rs:101` -- `compression_ratio: f64` on `CompStats`

This is `f64` for a ratio, not a monetary value, so it is not a red flag. However, it is slightly inconsistent with the project's general approach of using `u64` for numeric fields. Since `CompStats` is a Phase 5 placeholder, this is informational.

---

## Architecture-Specific Findings

### TEA Pattern Compliance

All new screens (`unmount_subvol.rs`, `purge_subvol.rs`, `mount_subvol.rs`) follow the TEA pattern correctly:
- Pure `render()` functions that read `AppState` immutably
- `handle_key()` returns `Option<Message>` without mutating state
- Side effects are dispatched as `Command` variants from `update()`
- No screen accesses `BtrfsRunner` or `PrivilegeGate` directly

The purge screen correctly uses the `PurgeSubmit` message path instead of the Y/N `Confirm` flow, as specified in the architecture (decision #9).

### Data Merge Correctness

`merge_subvolumes_with_list()` in `src/btrfs/mod.rs:617-717` implements the join correctly:
- **Path normalization**: mountinfo `/@home` stripped to `@home` via `trim_start_matches('/')` (line 652), matching the subvol list's `@home`
- **Deduplication**: `mounted_ids` HashSet at line 629-630 prevents duplicating mounted subvols in Step 2
- **Missing match fallback**: mounted subvol without a list match gets empty uuid/zero generation (line 658), which is safe degradation
- **Quota for unmounted**: `lookup_quota()` is called for both mounted (line 661) and unmounted (line 695) subvols

One edge case worth noting: if two different mount paths in mountinfo resolve to the same normalized path (e.g. bind mounts), `subvol_by_path` would deduplicate them in the HashMap. This is documented as an acceptable limitation in the Phase 1 implementation report.

### Error Propagation

All new operations follow the established pattern:
- `execute_*` functions in `privilege.rs` return `OpResult` (success/message string)
- `BtrfsRunner` maps `OpResult` to `Message::SubvolUnmounted/Mounted/Purged(Result<(), String>)`
- `update()` stores errors in `state.error_message`

No new error types cross module boundaries. `parse_subvol_list()` follows the graceful-skip pattern (no `Result` return), matching the architecture decision for robustness.

### State Management

New `AppState` fields are correctly initialized:
- `purge_input: String::new()` at line 66
- `mount_input: String::new()` at line 67
- `mount_compress: false` at line 68

Screen entry initialization in `ChangeScreen`:
- `PurgeSubvolume`: clears `purge_input`, sets `confirm_action` (lines 520-533)
- `MountSubvolume`: clears `mount_input`, reads fstab for pre-fill, sets `mount_compress` (lines 548-573)
- `UnmountSubvolume`: sets `confirm_action` from selected subvol (lines 491-506)

Cleanup: `SubvolPurged` and `SubvolMounted` success paths both navigate back to Dashboard (lines 687, 699) and issue `LoadData`, which refreshes all state. `confirm_action` is consumed by `take()` in `PurgeSubmit` (line 839).

### Command/Message Flow

All new operations follow the async pattern:
1. Screen `handle_key` -> `Message` (e.g. `PurgeSubmit`)
2. `update()` validates and returns `Command` (e.g. `PurgeSubvolume`)
3. `BtrfsRunner::execute()` matches the command, constructs `InternalOp`, calls `spawn_privileged()`
4. `PrivilegeGate::execute_op()` validates and executes
5. Result flows back as `Message::SubvolPurged/Mounted` via the mpsc channel

### Last-Mounted Subvol Guard

The guard in `ChangeScreen(UnmountSubvolume)` at lines 481-488 counts `fs.subvolumes.iter().filter(|sv| sv.is_mounted).count()` and blocks when `<= 1`. This correctly prevents unmounting the last mounted subvolume (which would leave the filesystem with no mount point for future operations).

However, as noted in Major #2, the guard fires AFTER the screen has already been transitioned, so the user sees the unmount screen with an error rather than staying on the dashboard.

The `d` key in dashboard (lines 91-103) also guards with `is_some_and(|sv| sv.is_mounted)`, providing a first-line filter. The guard in `update()` provides a second safety net for the race between UI state and filesystem state.

---

## Positive Observations

- The `lookup_quota()` extraction (Phase 1 deviation from design) eliminates code duplication between `merge_subvolumes` and `merge_subvolumes_with_list`. Clean refactor that improves maintainability without changing behavior.

- `#[serde(rename = "RemoveSubvolume")]` on `InternalOp::UnmountSubvolume` preserves wire-format compatibility with potentially running sudo child processes from an older binary. Thoughtful backward compatibility.

- `find_path_label_offset()` in parsers.rs correctly handles the space-in-path edge case by finding the ` path ` label bounded by spaces and consuming everything after it as the path value. Well-tested with 14 parser tests.

- The `REMOVED_PREFIX` constant is shared between `comment_out()`, `find_commented_by_subvol_name()`, and `uncomment_entry()`, ensuring format coupling is explicit rather than implicit. This follows the architecture's risk mitigation for the `#REMOVED#` format coupling.

- `execute_mount_subvolume()` in privilege.rs implements proper rollback: if `mount` fails after fstab was modified, `rollback_fstab_mount_entry()` re-comments the entry. The rollback is best-effort with stderr logging, matching the established pattern from `execute_create_subvolume()`.

- Context-sensitive help bar in dashboard (lines 401-434) cleanly switches between mounted keys (e/d) and unmounted keys (m/p), providing clear affordance for available operations.

- Tab for compression toggle in mount screen (line 56) is a better UX choice than the originally specified y/n, since y and n are valid path characters. The implementation report correctly flagged this as an architecture issue.

- All `run_cmd` calls in privilege.rs pass arguments via `OsStr` -- no shell interpolation, preventing injection as documented in the architecture.

---

## Quality Scorecard

| Dimension | Score | Notes |
|-----------|-------|-------|
| Readability | 4/5 | Clear naming, consistent patterns across all new screens. Minor: misleading `[y/n to toggle]` label. |
| Robustness | 4/5 | Good error handling throughout. The screen-transition-before-guard issue is the main gap. Graceful fallback on `btrfs subvol list` failure. |
| Testability | 4/5 | 33 new parser/merge tests, 10 purge screen tests, 8 mount screen tests. Pure functions and TEA pattern make testing straightforward. |
| Maintainability | 5/5 | Consistent patterns, extracted helpers (lookup_quota, REMOVED_PREFIX), no duplication. Each screen follows the same module structure. |
| Performance | 5/5 | HashMap for merge join, `with_capacity` on result vec, no unnecessary allocations. sysfs reads are sync but fast. |

---

## Conclusion

**Approved with required changes**

Two issues to address before merge:

1. **Major #2**: The `ChangeScreen` handler sets `active_screen` before per-screen guards run (lines 460-461 of `src/app.rs`). Move the `state.previous_screen` / `state.active_screen` assignments to AFTER the per-screen initialization match, or restore them when a guard triggers. This affects UnmountSubvolume, PurgeSubvolume, and MountSubvolume guards.

2. **Major #1**: The mount screen render dialog says `[y/n to toggle]` (line 251 of `src/screens/mount_subvol.rs`) but the actual binding is Tab (line 56). Update the label to `[Tab to toggle]`.

Neither issue is a correctness or safety risk -- they are UX/state-management issues that should be straightforward to fix. No re-review required after these changes.
