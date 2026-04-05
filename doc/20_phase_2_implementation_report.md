# Implementation Report: Phase 2 — Rename RemoveSubvolume to UnmountSubvolume

**Date**: 2026-04-05
**Phase**: Implementation Phase 2
**Author**: coder
**Status**: Complete
**References**: [Architecture Design](./17_architecture_design.md)

---

## Implemented

| Item | File | Notes |
|------|------|-------|
| `Screen::UnmountSubvolume` | `src/screens/mod.rs` | Renamed from `Screen::RemoveSubvolume`; module reference updated to `unmount_subvol` |
| `screens/unmount_subvol.rs` | `src/screens/unmount_subvol.rs` | Renamed from `remove_subvol.rs`; full content updated (title, border color, header text, steps, help bar) |
| `ConfirmAction::UnmountSubvolume` | `src/app.rs` | Renamed from `RemoveSubvolume`; same fields retained |
| `Message::SubvolUnmounted` | `src/app.rs` | Renamed from `SubvolRemoved` |
| `Command::UnmountSubvolume` | `src/app.rs` | Renamed from `RemoveSubvolume`; doc comment updated |
| Last-mounted guard in `ChangeScreen(UnmountSubvolume)` | `src/app.rs` | Counts mounted subvolumes; sets `error_message` and returns `Command::None` if `mounted_count <= 1` |
| `InternalOp::UnmountSubvolume` | `src/privilege.rs` | Renamed from `RemoveSubvolume`; `#[serde(rename = "RemoveSubvolume")]` added for wire-format backwards compatibility |
| `execute_unmount_subvolume` | `src/privilege.rs` | Renamed from `execute_remove_subvolume` |
| `Command::UnmountSubvolume` dispatch | `src/btrfs/mod.rs` | Updated all three name references in the match arm |
| `'d'` key guard in dashboard | `src/screens/dashboard.rs` | Added `.is_some_and(|sv| sv.is_mounted)` so `'d'` only activates on mounted subvolumes |
| All test names/assertions updated | `src/screens/unmount_subvol.rs`, `src/app.rs`, `src/privilege.rs` | Old test names prefixed `remove_` → `unmount_`; `ConfirmAction::RemoveSubvolume` → `UnmountSubvolume` throughout; added new `test_update_change_screen_unmount_subvol_last_mounted_sets_error` |

---

## Deviations from Design

| Design says | Implemented as | Reason |
|-------------|----------------|--------|
| Guard in `ChangeScreen(UnmountSubvolume)` handler or `Confirm(true)` handler | Guard in `ChangeScreen(UnmountSubvolume)` handler only | Arch review condition 1 specified the `update()` handler; placing it here gives immediate feedback before navigating to the confirm screen, which is better UX |
| `tracing::warn!` in `btrfs/mod.rs` fallback path | `eprintln!` | Pre-existing uncommitted work used `tracing::warn!` but `tracing` is not in `Cargo.toml`. Cannot add deps; `eprintln!` preserves the same diagnostic intent. Noted as architecture issue below |
| `#[expect(dead_code)]` on Phase-3 fstab items | `#[allow(dead_code)]` | `#[expect]` on `pub` items in a binary crate emits "unfulfilled lint expectation" because the lint is not actually triggered on `pub` items in the same compilation unit — `#[allow]` is the correct suppressor here |

---

## Architecture Issues Found

- **`tracing` dependency missing**: Pre-existing uncommitted work in `src/btrfs/mod.rs` added a `tracing::warn!` call but did not add `tracing` to `Cargo.toml`. This blocked `cargo check`. Fixed by replacing with `eprintln!`. The architect should decide whether to add `tracing` (and `tracing-subscriber`) to the project for Phase 3+.

- **`src/screens/remove_subvol.rs` not deleted**: The old file still exists on disk and is no longer referenced by `mod.rs`. It does not affect compilation, but should be removed to keep the tree clean. The file deletion is out of scope for a code implementation step (would need `git rm` or `std::fs::remove_file`).

---

## Skipped / Deferred

- Deletion of `src/screens/remove_subvol.rs` from the filesystem — safe to do with `git rm` in the commit-prep step.

---

## Exit Check Results

- `cargo check`: PASS
- `cargo clippy -- -D warnings`: PASS

---

## Implementation Confidence

**Score**: 9/10

**What raises confidence**:
- All rename sites were found by compiler (no silent renames missed)
- Last-mounted guard is tested with a dedicated test case
- Wire-format compatibility preserved via `#[serde(rename = "RemoveSubvolume")]` with a round-trip test that asserts the JSON contains `"RemoveSubvolume"`
- All pre-existing test names updated to match new terminology
- Both `cargo check` and `cargo clippy -- -D warnings` pass cleanly

**What lowers confidence**:
- The `tracing` dependency issue was inherited from prior work; the fix (eprintln!) is correct but may not match project logging style going forward

**Gate decision**: Auto-proceed to next phase

---

## Proposed Commit Message

```
refactor(screens): rename RemoveSubvolume to UnmountSubvolume

- Rename Screen, ConfirmAction, Message, Command, and InternalOp variants to reflect that 'd' performs an unmount (data stays on disk), not deletion
- Add #[serde(rename = "RemoveSubvolume")] on InternalOp::UnmountSubvolume for wire-format compatibility with older sudo child processes
- Block 'd' key when the selected subvolume is not mounted
- Add guard in ChangeScreen(UnmountSubvolume) that rejects the transition when only one mounted subvolume remains on the filesystem
- Update all test names and assertions to use "unmount" terminology
- Replace tracing::warn! (missing dep) with eprintln! in btrfs subvol-list fallback path

Refs: two-step subvolume lifecycle
```
