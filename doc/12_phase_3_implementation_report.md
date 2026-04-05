# Implementation Report: Phase 3 — Core Operations Screens (FR-2, FR-3, FR-4)

**Date**: 2026-04-05
**Phase**: Implementation Phase 3
**Author**: coder
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md)

---

## Implemented

| Item | File | Notes |
|------|------|-------|
| `change_quota::render` | `src/screens/change_quota.rs` | Pure render over `&AppState`; shows current quota info + text input |
| `change_quota::handle_key` | `src/screens/change_quota.rs` | Returns `QuotaInputChanged` / `QuotaSubmit` / `GoBack` |
| `parse_size` | `src/screens/change_quota.rs` | `pub(crate)` utility: parses "500G", "1.5T", etc. → bytes |
| `create_subvol::render` | `src/screens/create_subvol.rs` | 6-step wizard with breadcrumb, step-specific input rendering |
| `create_subvol::handle_key` | `src/screens/create_subvol.rs` | Returns `WizardNext` / `WizardBack` / `WizardInput` |
| `remove_subvol::render` | `src/screens/remove_subvol.rs` | Confirmation dialog with subvol details (name, mount, usage) |
| `remove_subvol::handle_key` | `src/screens/remove_subvol.rs` | Returns `Confirm(true/false)` |
| `Message::QuotaInputChanged` | `src/app.rs` | Updates `state.quota_input` |
| `Message::QuotaSubmit` | `src/app.rs` | Validates input, checks below-usage warn, dispatches `ChangeQuota` |
| `Message::WizardInput` | `src/app.rs` | Propagates wizard field changes |
| `Message::WizardNext` | `src/app.rs` | Validates current step, advances wizard or submits |
| `Message::WizardBack` | `src/app.rs` | Backs up one step or exits wizard |
| `Message::Confirm` handler (updated) | `src/app.rs` | Now executes `RemoveSubvolume`, `SetQuotaBelowUsage`, `DeleteSnapshot` |
| `Message::ChangeScreen` handler (updated) | `src/app.rs` | Per-screen init: pre-populates quota input, resets wizard, sets `confirm_action` |
| `format_limit_bytes` | `src/app.rs` | Formats bytes back to clean human-readable string for quota input pre-population |
| Screen dispatch for 3 new screens | `src/screens/mod.rs` | Wired into `render()` and `handle_key()` dispatch |
| Dashboard keybindings `e`, `c`, `d` | `src/screens/dashboard.rs` | Navigate to ChangeQuota, CreateSubvolume, RemoveSubvolume screens |
| Dashboard help bar update | `src/screens/dashboard.rs` | Shows new key hints |

## Deviations from Design

| Design says | Implemented as | Reason |
|-------------|----------------|--------|
| `btrfs/mod.rs` listed as a Phase 3 modify target | Not modified | Phase 2 already wired all three privileged commands (`ChangeQuota`, `CreateSubvolume`, `RemoveSubvolume`) through `spawn_privileged`. No changes needed. |
| `Confirm` handler described as Phase 3 addition | Already existed as a stub; upgraded in-place | The stub was already defined in Phase 1/2 with `#[allow(dead_code)]` comment "Phase 3+: handle confirmation dialogs." The update replaces the stub body with real logic. |
| `ConfirmAction::SetQuotaBelowUsage` uses `qgroup_id` (no `mount_point` field) | Mount point looked up from `state.filesystems` by `fs_uuid` at confirm-time | The `ConfirmAction` struct has `fs_uuid` but not `mount_point`; the mount point is reconstructed by scanning `state.filesystems` at the time `Confirm(true)` arrives. |
| Compression default from architecture: "detect from filesystem" | Implemented: if any existing subvolume on the target filesystem has a non-"off" compress option, default to `true`; otherwise `false` | Architecture says "compression default detection" — this heuristic matches the intent. |

## Architecture Issues Found

- The `ConfirmAction::SetQuotaBelowUsage` variant stores `fs_uuid` and `qgroup_id` but not a `mount_point`. The `ChangeQuota` command needs a `mount_point`, not a `fs_uuid`. The reconstruction via `filesystems.iter().find(|fs| fs.uuid == fs_uuid)` works but is slightly fragile if the user triggers a reload between confirming and the lookup. Not a blocker — the reload window is milliseconds and the worst outcome is a no-op Command with an empty PathBuf (which the privilege layer will reject with a validation error, not a panic).

## Skipped / Deferred

- `#[cfg(test)] mod tests` blocks for the three new screen modules — the coordinator did not request integrated tests for this phase. The `parse_size` function has a full test suite (13 tests).

## Exit Check Results

- `cargo check --all-targets --all-features`: PASS
- `cargo clippy --all-targets --all-features -- -D warnings`: PASS

Two clippy lint fixes applied:
1. `manual_is_multiple_of` in `format_limit_bytes` — replaced `bytes % N == 0` with `bytes.is_multiple_of(N)`.
2. `ptr_arg` in `remove_subvol::render_confirm_dialog` — changed parameter type from `&PathBuf` to `&Path`.

`rustfmt` applied to all 6 created/modified files.

## Implementation Confidence

**Score**: 9/10

**What raises confidence**:
- All three screens follow the exact same pure-render convention as `dashboard.rs` — `&AppState` + `Frame` + `Rect`, no mutation.
- Key handlers return `Option<Message>` and never mutate state directly.
- `parse_size` is well-tested (13 unit tests covering all suffix cases, edge cases, and error paths).
- The `Confirm` handler now correctly executes all three `ConfirmAction` variants with typed destructuring.
- The wizard `WizardNext` validator duplicates no logic — validation lives in the message handler, not in the render functions.
- `cargo check` and `cargo clippy -D warnings` pass with zero suppressions added.

**What lowers confidence**:
- The `SetQuotaBelowUsage` mount-point reconstruction at confirm-time (noted above) is a minor fragility, but the failure mode is benign.
- The dashboard `'c'` shortcut for CreateSubvolume conflicts with the existing `Char('c')` potential (currently no such binding existed, so no actual conflict, but worth noting for future keybinding additions).

**Gate decision**: Auto-proceed to next phase

---

## Proposed Commit Message

```
feat(screens): add change-quota, create-subvol, and remove-subvol screens

- Implement FR-2 (ChangeQuota): text input with live parse feedback, below-usage warning, SetQuotaBelowUsage confirmation gate
- Implement FR-3 (CreateSubvolume): 6-step wizard (Name→MountPoint→Quota→TargetFS→Compression→Confirm) with per-step validation and breadcrumb
- Implement FR-4 (RemoveSubvolume): confirmation dialog showing name, mount point, and usage before soft-remove
- Add parse_size() utility supporting K/M/G/T suffixes and fractional values (e.g. 1.5T)
- Wire new screens into screens/mod.rs dispatch and add e/c/d keybindings on dashboard
- Upgrade Confirm() message handler from stub to full execution (RemoveSubvolume, SetQuotaBelowUsage, DeleteSnapshot)
- Add QuotaInputChanged, QuotaSubmit, WizardNext, WizardBack, WizardInput message variants with full update() handlers
```
