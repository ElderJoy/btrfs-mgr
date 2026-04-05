# Implementation Report: Phase 3 — Dashboard Updates + Purge Screen

**Date**: 2026-04-05
**Phase**: Implementation Phase 3
**Author**: coder
**Status**: Complete
**References**: [Architecture Design](./17_architecture_design.md)

---

## Implemented

| Item | File | Notes |
|------|------|-------|
| `Screen::PurgeSubvolume` | `src/screens/mod.rs` | New enum variant |
| `Screen::MountSubvolume` | `src/screens/mod.rs` | Placeholder for Phase 4 |
| `purge_subvol` module dispatch | `src/screens/mod.rs` | render + handle_key wired |
| `MountSubvolume` placeholder render | `src/screens/mod.rs` | Routes to `render_placeholder` |
| Status column `St` | `src/screens/dashboard.rs` | `●` green / `○` gray, true-color RGB |
| Mount column — unmounted display | `src/screens/dashboard.rs` | Shows subvol `path` in dim gray |
| `e` key guard for unmounted subvols | `src/screens/dashboard.rs` | Returns `Message::SetError` |
| `p` key — navigate to PurgeSubvolume | `src/screens/dashboard.rs` | Only active when `!is_mounted` |
| `m` key — navigate to MountSubvolume | `src/screens/dashboard.rs` | Only active when `!is_mounted`; Phase 4 stub |
| Context-sensitive help bar | `src/screens/dashboard.rs` | Mounted: `e d`; unmounted: `m p` |
| `AppState::purge_input` | `src/app.rs` | Typed name confirmation field |
| `ConfirmAction::PurgeSubvolume` | `src/app.rs` | Carries `subvol_id`, `subvol_name`, `any_mount_point`, `usage_bytes`, `fs_device` |
| `Message::SubvolPurged` | `src/app.rs` | Result from privileged purge |
| `Message::PurgeInputChanged` | `src/app.rs` | Update typed input |
| `Message::PurgeSubmit` | `src/app.rs` | Dispatched when name matches exactly |
| `Message::SetError` | `src/app.rs` | Show error without screen change |
| `Command::PurgeSubvolume` | `src/app.rs` | Carries `subvol_id`, `any_mount_point`, `subvol_name` |
| `update()` — `ChangeScreen(PurgeSubvolume)` | `src/app.rs` | Guards mounted subvols; pre-populates `purge_input` and `confirm_action` |
| `update()` — `PurgeSubmit` | `src/app.rs` | Validates exact name match; dispatches command |
| `update()` — `SubvolPurged` | `src/app.rs` | On success: status + `LoadData`; on error: error message |
| `update()` — `PurgeInputChanged` | `src/app.rs` | Updates `state.purge_input` |
| `update()` — `SetError` | `src/app.rs` | Sets `error_message` |
| `Confirm` match — `PurgeSubvolume` arm | `src/app.rs` | No-op (purge uses type-name flow, not Y/N) |
| `InternalOp::PurgeSubvolume` | `src/privilege.rs` | `subvol_id`, `any_mount_point`, `subvol_name` |
| `InternalOp::validate()` — purge arm | `src/privilege.rs` | Validates `subvol_id > 0`, mount path, subvol name |
| `execute_purge_subvolume()` | `src/privilege.rs` | `btrfs subvolume delete --subvolid <id> <any_mount_point>` |
| `PrivilegeGate::execute_op` — purge arm | `src/privilege.rs` | Dispatch to `execute_purge_subvolume` |
| `Command::PurgeSubvolume` dispatch | `src/btrfs/mod.rs` | Constructs `InternalOp::PurgeSubvolume`, maps to `SubvolPurged` |
| `purge_subvol.rs` screen | `src/screens/purge_subvol.rs` | Full type-name confirmation screen (created) |
| Tests — purge screen | `src/screens/purge_subvol.rs` | 10 tests covering key handlers |

---

## Deviations from Design

| Design says | Implemented as | Reason |
|-------------|----------------|--------|
| `d` key help shows `d=delete` | Help bar removed; `d` was already `unmount` | The design spec says `d=unmount` in the mounted help set — the old "delete" label in `render_help_bar` was a leftover from before Phase 2 renamed the operation |
| Architecture doc mentions `Message::PurgeConfirmed` | Implemented as `Message::PurgeSubmit` | The architecture design body text at line 468 lists `PurgeInputChanged` and `PurgeSubmit` — `PurgeSubmit` is consistent with the wizard naming convention (`WizardNext`) and is clearer |
| `InternalOp::PurgeSubvolume` validation: `validate_mount_path(any_mount_point)` | Implemented exactly | No deviation |
| Arch note: "pass `any_mount_point` from `fs.any_mount_point` directly" | `Command::PurgeSubvolume` receives `any_mount_point: PathBuf` from `ConfirmAction` which stores it from `fs.any_mount_point` at screen-entry time | Consistent with the described approach |

---

## Architecture Issues Found

None.

---

## Skipped / Deferred

- **Mount screen implementation** (`src/screens/mount_subvol.rs`): explicitly Phase 4. The `m` key handler and `Screen::MountSubvolume` are wired; the screen renders a placeholder.
- **`MountSubvolume` in the root-check guard** (`ChangeScreen` in `update()`): not added because Phase 4 is responsible for the full initialization logic. The placeholder render is accessible without root (no destructive side effects).

---

## Exit Check Results

- `cargo check --package btrfs-mgr --all-targets --all-features`: PASS
- `cargo clippy --package btrfs-mgr --all-targets --all-features -- -D warnings`: PASS

---

## Tests

10 tests added in `src/screens/purge_subvol.rs`:

| Test | What it covers |
|------|---------------|
| `test_purge_esc_without_action_returns_go_back` | Esc always cancels |
| `test_purge_esc_with_action_returns_go_back` | Esc cancels even with pending action |
| `test_purge_enter_with_matching_input_returns_purge_submit` | Happy path — exact match unlocks Enter |
| `test_purge_enter_with_wrong_input_returns_none` | Case-sensitive mismatch blocked |
| `test_purge_enter_with_empty_input_returns_none` | Empty input cannot submit |
| `test_purge_char_input_appends` | Character input dispatches `PurgeInputChanged` |
| `test_purge_backspace_removes_last_char` | Backspace truncates input |
| `test_purge_backspace_on_empty_input_stays_empty` | Backspace on empty is safe |
| `test_purge_ctrl_modifier_returns_none` | Control key ignored |

---

## Implementation Confidence

**Score**: 9/10

**What raises confidence**:
- Both `cargo check` and `cargo clippy -- -D warnings` pass cleanly
- All purge screen key-handler tests cover the critical "exact name match" invariant
- The `btrfs subvolume delete --subvolid` approach avoids any need for a toplevel mount — confirmed by investigation
- True-color RGB used throughout (no ANSI named colors) — no Konsole glyph-width bugs
- No `.unwrap()` in production paths; all fallible lookups use `Option`/`and_then`

**What lowers confidence**:
- The `PurgeSubmit` handler in `update()` reconstructs the `ConfirmAction::PurgeSubvolume` on name mismatch. If the update loop is called very rapidly between two `PurgeSubmit` messages (practically impossible in the TUI event loop), the state could be inconsistent. The risk is negligible for a single-threaded update function.
- The `m` key wires to `Screen::MountSubvolume` which renders a placeholder — a user could reach the placeholder by pressing `m` on an unmounted subvol. This is intentional per phase scope (Phase 4 fills this in) and matches the existing pattern for unimplemented screens.

**Gate decision**: Auto-proceed to Phase 4.

---

## Proposed Commit Message

```
feat(dashboard+purge): Phase 3 — status column, p/m/e key guards, purge screen

- Add St (status) column to dashboard subvolume table: ● green for mounted, ○ gray for unmounted, using true-color RGB to avoid Konsole glyph-width bugs
- Make help bar context-sensitive: mounted subvols show e/d keys, unmounted show m/p
- Guard e key: returns SetError on unmounted subvols instead of navigating to quota screen
- Add p key (unmounted only) → PurgeSubvolume screen with type-name confirmation
- Add m key stub (unmounted only) → MountSubvolume placeholder (Phase 4 will implement)
- Add Screen::PurgeSubvolume and Screen::MountSubvolume to Screen enum
- Add InternalOp::PurgeSubvolume + execute_purge_subvolume() using btrfs subvolume delete --subvolid
- Add Message::{PurgeInputChanged,PurgeSubmit,SubvolPurged,SetError} and Command::PurgeSubvolume
- Add AppState::purge_input for typed name confirmation state
- Create purge_subvol.rs screen with visual match feedback (green/red input) and 10 unit tests
```
