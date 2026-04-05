# Feature: Core Operations Screens (FR-2, FR-3, FR-4)

**Date**: 2026-04-05
**Crates affected**: `btrfs-mgr`
**References**: [Architecture Design](./02_architecture_design.md) | [Implementation Report](./12_phase_3_implementation_report.md)

---

## Overview

Phase 3 adds three operational screens to btrfs-mgr: quota editing (FR-2), guided subvolume
creation (FR-3), and subvolume removal (FR-4). Each screen is reached from the dashboard via a
single keypress and returns to the dashboard after the operation completes or is cancelled. All
three follow the same pure-render pattern established in Phase 1: the screen module reads from
`&AppState` and emits `Message` values; state mutation happens exclusively in `app::update()`.

---

## Background / Why

The dashboard introduced in Phase 1 gave the user visibility into their btrfs filesystems. Phase
3 makes that visibility actionable. The three operations covered — changing a quota limit,
creating a new subvolume with fstab integration, and safely removing an existing one — are the
most common day-to-day management tasks on a multi-SSD btrfs desktop.

The architecture design chose a TEA (Elm Architecture) pattern for the whole application. The
key implication for these screens is that each screen does not hold its own mutable state: all
transient user input lives in `AppState` fields (`quota_input`, `create_wizard`, `confirm_action`)
that were introduced in earlier phases alongside the screens that use them. This keeps rendering
a pure function of state and makes the update logic testable without a terminal.

The below-usage warning for quota changes illustrates the design well: the screen renders the
warning as a pure function of `state.quota_input` vs `sv.quota.referenced`; the two-Enter
confirmation gate is managed entirely in `update()` via `ConfirmAction::SetQuotaBelowUsage`,
without any extra bool flag in the screen module itself.

---

## How It Works

### Screen navigation

The dashboard gains three new key bindings that emit `Message::ChangeScreen`:

| Key | Target screen | Guard |
|-----|--------------|-------|
| `e` | `ChangeQuota` | a filesystem must be selected |
| `c` | `CreateSubvolume` | at least one filesystem must exist |
| `d` | `RemoveSubvolume` | a subvolume must be selected |

The `ChangeScreen` handler in `update()` performs screen-specific initialisation before
switching:
- `ChangeQuota`: pre-populates `state.quota_input` with the current limit (via `format_limit_bytes`) so the user sees their existing setting, not a blank field.
- `CreateSubvolume`: resets `state.create_wizard` to its default so stale data from a previous wizard run cannot leak in.
- `RemoveSubvolume`: pre-loads `state.confirm_action` with a `ConfirmAction::RemoveSubvolume` carrying the selected subvolume's name, mount point, and usage — the screen render reads directly from this without re-querying `state.filesystems`.

### Change Quota screen (FR-2)

The screen shows the current qgroup ID, referenced usage, and existing limit, then provides a
text input that accepts human-readable size strings (`500G`, `1.5T`, `256M`, etc.). Parse
feedback is shown inline: the input box displays either the parsed byte count in green or an
error hint in red on every keypress, without waiting for Enter.

On Enter, `update()` handles `Message::QuotaSubmit`:
1. Empty input → `Command::ChangeQuota` with `limit: None`, which removes the quota.
2. Valid input, limit above usage → `Command::ChangeQuota` dispatched immediately.
3. Valid input, limit below usage → `ConfirmAction::SetQuotaBelowUsage` is stored and `Command::None` returned; the warning is now visible in the render. A second Enter with the same value dispatches the command.

### Create Subvolume wizard (FR-3)

A six-step wizard collects all the inputs needed to create a subvolume and wire it into fstab.
Each step validates its input before advancing; pressing Esc goes back one step (or exits the
wizard from step 1).

Step progression is managed by `CreateWizardStep` variants stored inside `CreateWizardState`
in `AppState`. The `WizardNext` handler in `update()` owns all validation logic — the render
functions are purely presentational and never duplicate that logic.

The compression default at step 5 (TargetFilesystem → Compression transition) is detected
heuristically: if any existing subvolume on the target filesystem has a `compress` value that is
not `"off"`, the default is `true`; otherwise `false`. The user can override either way with Y/N.

At the final Confirm step, pressing Enter emits `Command::CreateSubvolume` and returns to the
dashboard.

**Wizard step flow:**

![Wizard step diagram](/tmp/phase3_wizard.svg)

### Remove Subvolume screen (FR-4)

A single confirmation dialog shows the subvolume name, mount point, and current usage before
executing the three-step soft removal: unmount → comment out fstab entry → delete the btrfs
subvolume. The data is taken from the `ConfirmAction::RemoveSubvolume` set by `ChangeScreen`.

The screen supports both keyboard idioms: Enter/Y to confirm, Esc/N to cancel. If no
`ConfirmAction::RemoveSubvolume` is pending (which would be unusual but can happen if the user
navigates here in a future code path that skips initialisation), Esc issues `GoBack` and all
other keys are consumed silently.

### Message and Command flow

![Screen and message flow diagram](/tmp/phase3_flow.svg)

---

## Key Components

| Component | Location | Purpose |
|-----------|----------|---------|
| `change_quota::render` | `src/screens/change_quota.rs` | Renders quota info block, text input with live parse feedback, and below-usage warning |
| `change_quota::handle_key` | `src/screens/change_quota.rs` | Accepts digit/suffix chars, backspace, Enter (QuotaSubmit), Esc (GoBack) |
| `parse_size` | `src/screens/change_quota.rs` | `pub(crate)` utility: parses `"500G"`, `"1.5T"`, etc. to bytes; 1024-based multipliers; also used by the wizard quota step |
| `create_subvol::render` | `src/screens/create_subvol.rs` | Renders the breadcrumb and per-step input for all 6 wizard steps |
| `create_subvol::handle_key` | `src/screens/create_subvol.rs` | Routes char input to the correct wizard field; Enter → `WizardNext`, Esc → `WizardBack` |
| `remove_subvol::render` | `src/screens/remove_subvol.rs` | Confirms destructive intent with subvolume details and explicit Y/N prompt |
| `remove_subvol::handle_key` | `src/screens/remove_subvol.rs` | Enter/Y → `Confirm(true)`, Esc/N → `Confirm(false)` |
| `CreateWizardState` | `src/app.rs` | Holds all transient wizard fields: `name`, `mount_point`, `quota`, `target_fs_idx`, `compress`, `error` |
| `CreateWizardStep` | `src/app.rs` | Enum for the six wizard steps; drives both breadcrumb rendering and validation routing |
| `ConfirmAction` | `src/app.rs` | Typed enum capturing the pending destructive action: `RemoveSubvolume`, `SetQuotaBelowUsage`, `DeleteSnapshot` (Phase 4) |
| `format_limit_bytes` | `src/app.rs` | Formats a byte count back to a clean string (`500G` not `512000M`) for quota input pre-population |
| `Message::QuotaInputChanged` / `QuotaSubmit` | `src/app.rs` | Drive the change-quota flow through `update()` |
| `Message::WizardInput` / `WizardNext` / `WizardBack` | `src/app.rs` | Drive the creation wizard through `update()` |
| `Message::Confirm` | `src/app.rs` | Resolves the pending `ConfirmAction`; dispatches the appropriate `Command` or no-ops on cancel |
| Screen dispatch | `src/screens/mod.rs` | Routes `render()` and `handle_key()` calls to the correct module for all three new screens |
| Dashboard keybindings `e`/`c`/`d` | `src/screens/dashboard.rs` | Entry points into the three new screens |

---

## Configuration

No new configuration fields were added in Phase 3. The screens rely on `AppConfig` fields
already present (`fstab_path`, `cmd_timeout_secs`) which are used by the `BtrfsRunner` when
executing the resulting `Command` values.

---

## Operational Notes

**Status and error feedback**: every screen shares the `render_status_bar` function from
`screens/mod.rs`. After a privileged command is dispatched, `update()` sets
`state.status_message` (e.g., `"Changing quota…"`). On result (`QuotaChanged`,
`SubvolCreated`, `SubvolRemoved`), `update()` either clears the message on success or writes
to `state.error_message` in red. The user sees feedback without leaving the dashboard.

**Below-usage quota guard**: setting a quota below current usage is a soft error — btrfs allows
it, but the subvolume will immediately be unable to accept new writes. The two-Enter gate makes
the user confirm explicitly. The `ConfirmAction::SetQuotaBelowUsage` variant stores `fs_uuid`
and `qgroup_id` rather than a `PathBuf`. At confirm time, `update()` reconstructs the mount
point by scanning `state.filesystems` for a matching UUID. This lookup is sound in practice
(the window between the two Enter keypresses is milliseconds), but if a filesystem reload
completes in that window and the UUID is no longer found, `update()` shows an error and returns
`Command::None` rather than panicking.

---

## Known Limitations

- **No integrated tests for the three screen modules**: `parse_size` has a full unit test suite
  (26 tests covering all suffixes, edge cases, and overflow). The key-handler functions for
  `change_quota` also have unit tests. The render functions are not tested in isolation — they
  require a ratatui `Frame`, which is not straightforward to construct in unit tests.
- **Wizard has no duplicate-name detection**: the Name step validates only that the input is
  non-empty and contains no `/`. It does not check whether a subvolume with that name already
  exists on the target filesystem. The `btrfs subvolume create` command will fail with a clear
  error if the name is taken, and that error is surfaced in `state.error_message`.
- **`SetQuotaBelowUsage` uses UUID lookup, not a stored mount point**: described in the
  Architecture Issues section of the implementation report. The failure mode is a benign no-op
  with an error message, not a crash.
- **Snapshots and health screens are placeholders**: `Screen::Snapshots`, `Screen::Compression`,
  and `Screen::Health` render a "coming in a later phase" placeholder. Phase 4 will implement
  them.
