# Investigation Report: Two-Step Subvolume Lifecycle

**Date**: 2026-04-05
**Phase**: Investigation
**Author**: investigator
**Status**: Draft
**References**: PRD (doc/00_PRD.md), Architecture (doc/02_architecture_design.md)

---

## Task

Implement a two-step subvolume lifecycle on the dashboard:

- **Show all subvolumes** (mounted + unmounted) using `btrfs subvolume list` when running as root. Non-root shows only mounted subvolumes (current behavior).
- **`d` key** — "unmount" a mounted subvolume: `umount` + comment out fstab entry. Data stays on disk. (This repurposes the existing `d` key which was previously a "delete" that also ran `btrfs subvolume delete`.)
- **`m` key** — "mount" an unmounted subvolume: prompt for mount point (pre-filled from commented fstab entry if available), then mount and restore/add fstab entry.
- **`p` key** — "purge" an unmounted subvolume: type the subvolume name to confirm, then `btrfs subvolume delete`.
- **`e` key** — edit quota: blocked (shows error) when the selected subvolume is unmounted.

Non-goals: multi-user quotas, RAID, any operation that modifies mounted state without root.

---

## Current Architecture

### Relevant Crates and Modules

This is a single-crate app. All affected modules:

| Module | File | Relevance |
|---|---|---|
| `model` | `src/model.rs` | `Subvolume` struct — needs no new fields (all needed fields already exist) |
| `btrfs/mod.rs` | `src/btrfs/mod.rs` | `load_all_data()` — must call `btrfs subvolume list` when root and merge with mountinfo |
| `btrfs/parsers.rs` | `src/btrfs/parsers.rs` | Needs new `parse_subvol_list()` function |
| `app.rs` | `src/app.rs` | `Message`, `Command`, `ConfirmAction` enums; `update()` function |
| `privilege.rs` | `src/privilege.rs` | `InternalOp` enum; `execute_op()` dispatch; new operation implementations |
| `fstab.rs` | `src/fstab.rs` | Needs new `find_commented_by_subvol_name()` to recover last mount point |
| `screens/dashboard.rs` | `src/screens/dashboard.rs` | Table rendering + key handler — needs mount status column, new `m`/`p` keys |
| `screens/remove_subvol.rs` | `src/screens/remove_subvol.rs` | Must be repurposed as "Unmount" confirmation |
| `screens/` | `src/screens/` | Two new screens needed: `mount_subvol.rs` (mount prompt), `purge_subvol.rs` (type-name confirmation) |

### Key Structures and Traits

**`Subvolume` struct** (`src/model.rs:27`):

All fields needed for unmounted subvolumes already exist:
- `is_mounted: bool` — already present, currently always `true` for mountinfo-derived entries
- `mount_point: Option<PathBuf>` — already `Option`, will be `None` for unmounted
- `id: u64` — subvolume ID, needed for `btrfs subvolume delete -i <id>`
- `name: String` — used for purge confirmation typing
- `uuid: String` — currently empty string `""` for mountinfo-derived entries; `btrfs subvolume list -u` fills this

No new fields are needed in `Subvolume`. The struct already models both mounted and unmounted subvolumes.

**`QuotaInfo` struct** (`src/model.rs:48`):

For unmounted subvolumes, quota data is still available via sysfs (`/sys/fs/btrfs/<uuid>/qgroups/0_<id>/`) because sysfs tracks all qgroups regardless of mount state. So `quota.referenced` and `quota.max_referenced` work for unmounted subvolumes too.

**`InternalOp` enum** (`src/privilege.rs:72`):

Currently has `RemoveSubvolume { mount_point, subvol_name }` which does: unmount + fstab comment (and was originally intended to also delete, but `execute_remove_subvolume` at line 795 does NOT call `btrfs subvolume delete` — it only unmounts and comments out fstab). The existing `RemoveSubvolume` operation already matches the desired `d`-key behavior exactly.

New variants needed:
- `MountSubvolume { subvol_name, subvol_id, fs_uuid, mount_point, compress, fstab_options }`
- `PurgeSubvolume { subvol_id, any_mount_point, subvol_name }` — uses `any_mount_point` to reference the filesystem without needing a toplevel mount

**`ConfirmAction` enum** (`src/app.rs:114`):

New variants needed:
- `PurgeSubvolume { fs_uuid, subvol_name, subvol_id, usage_bytes, any_mount_point }` — requires type-name confirmation, not just Y/N
- `MountSubvolume` may not need a `ConfirmAction` — it uses a wizard-style input screen instead

**`Command` enum** (`src/app.rs:212`):

New variants needed:
- `UnmountSubvolume { mount_point, subvol_name }` (rename/alias of current `RemoveSubvolume` semantics)
- `MountSubvolume { ... }`
- `PurgeSubvolume { subvol_id, any_mount_point, subvol_name }`

**`Message` enum** (`src/app.rs:150`):

New variants:
- `SubvolUnmounted(Result<(), String>)` (rename of `SubvolRemoved` semantics)
- `SubvolMounted(Result<(), String>)`
- `SubvolPurged(Result<(), String>)`

### Data Flow

Diagram source: `/tmp/btrfs-subvol-lifecycle-dataflow.d2`
Rendered: `/tmp/btrfs-subvol-lifecycle-dataflow/index.svg`

**Current data load path (no root):**
1. `Message::Refresh` → `update()` returns `Command::LoadData`
2. `BtrfsRunner::spawn_load_data()` spawns async task
3. `load_all_data()` runs: `lsblk -J` → device list; `/proc/self/mountinfo` → mounted subvolumes only; sysfs qgroups → quota data; `statvfs` → pool usage
4. `merge_subvolumes()` creates `Vec<Subvolume>` — all have `is_mounted: true`
5. Result sent as `Message::DataLoaded(Ok(Vec<Filesystem>))` via mpsc channel
6. `update()` stores in `AppState::filesystems`

**Proposed data load path (root only, augmented):**
1-3. Same as above
4. NEW: `btrfs subvolume list -u <any_mount_point>` called per filesystem → parsed to `SubvolListEntry { id, uuid, top_level_id, path }`
5. NEW: `merge_subvolumes_extended()` joins mountinfo data with subvol list: mounted entries get augmented with uuid/generation from `btrfs subvol list`; unmounted entries create `Subvolume` with `is_mounted: false`, `mount_point: None`
6. Same result flow

**Privileged operation paths (new):**

For `p` key (purge): `PurgeSubvolume { subvol_id, any_mount_point }` → `PrivilegeGate::execute_op()` → `run_cmd("btrfs", ["subvolume", "delete", "--subvolid", id_str, any_mount_point])`. No toplevel mount needed — `--subvolid` with any mounted path on the same filesystem works.

For `m` key (mount): `MountSubvolume { subvol_name, subvol_id, fs_uuid, mount_point, compress }` → `FstabEditor::load()` → look for commented entry matching `subvol=<name>` → if found, uncomment; otherwise add new entry → `mount(mount_point)`.

### Existing Patterns to Follow

**Parser pattern** (`src/btrfs/parsers.rs:170`): `parse_qgroup_show()` splits whitespace, skips header lines by pattern match, parses columns. `parse_subvol_list()` should follow the same pattern.

**Multi-step operation with rollback** (`src/privilege.rs:578`): `execute_create_subvolume()` uses a `Vec<RollbackAction>` stack and calls `execute_rollback()` on failure. The `execute_mount_subvol()` operation should follow this pattern (mkdir → mount → fstab → rollback on failure).

**Confirm dialog pattern** (`src/screens/remove_subvol.rs`): The existing remove screen renders a confirmation with subvolume details. The purge screen needs the same layout but with a text-input confirmation field (like GitHub repo deletion). The mount screen needs a text input for the mount point path.

**Screen entry initialization** (`src/app.rs:424`): `Message::ChangeScreen(RemoveSubvolume)` pre-populates `state.confirm_action`. Same pattern applies for purge and mount screens — pre-populate relevant state fields in `update()` when entering those screens.

---

## Findings on Specific Investigation Questions

### 1. `btrfs subvolume list` Output Format

Confirmed format (from official docs + community examples):

```
ID 256 gen 51184 top level 5 uuid 48dab75c-07b7-5343-af71-c0c2ed57486a path @
ID 257 gen 51185 top level 5 uuid a38aca56-6d40-6445-a93b-06d7174c6727 path @home
```

Parse strategy: split on whitespace, treat as key-value pairs where tokens alternate between label and value. Pattern: `ID <n> gen <n> top level <n> uuid <uuid> path <rest-of-line>`.

With `-r` flag added, readonly subvolumes get `flags ro` between `uuid` and `path`. Without `-r`, no flags field appears. To avoid parsing ambiguity, use `btrfs subvolume list -u` without `-r`, and accept that `is_readonly` and `is_snapshot` remain `false` for now (they are already `false` in current code). The `-p` flag adds `parent <n>` before `top level`.

Recommended invocation: `btrfs subvolume list -u <any_mount_point>` — gives id, gen, top_level, uuid, path. Simple parse: find labeled tokens.

Note: `btrfs subvolume list` requires root. When not root, `load_all_data()` skips the call and only mountinfo-derived data is used (unchanged behavior).

### 2. Merging `btrfs subvolume list` with Mountinfo Data

**Strategy**: run both data sources, join on subvolume path string.

- mountinfo gives: `device`, `mount_point`, `subvol_path` (e.g. `/@dev`), `subvol_id`, `compress`
- `btrfs subvol list` gives: `id`, `uuid`, `generation`, `path` (e.g. `@dev` — no leading slash)

Join key: normalize both to strip the leading `/` or `@/` prefix and compare. The mountinfo `subvol_path` is `/@dev`, the subvol list `path` is `@dev`. Strip leading `/` from mountinfo path to match.

For subvolumes in `btrfs subvol list` that have no corresponding mountinfo entry: `is_mounted = false`, `mount_point = None`. Look up quota from sysfs using the subvol ID (already works for unmounted subvolumes — sysfs tracks all qgroups).

For subvolumes in mountinfo that don't appear in `btrfs subvol list` (e.g. running non-root, or the top-level subvolume itself): keep existing behavior, `uuid` stays `""`, `generation` stays `0`.

### 3. Identifying Mounted vs Unmounted

A subvolume is mounted if and only if it appears in `/proc/self/mountinfo`. When root, `btrfs subvolume list` shows all subvolumes; those not in mountinfo are unmounted. The `is_mounted` field is already present in `Subvolume` and correctly represents this.

### 4. `btrfs subvolume delete` — Toplevel Mount Not Required

**Confirmed**: `btrfs subvolume delete --subvolid <id> <path>` where `<path>` is any mounted path on the same btrfs filesystem (does not need to be the toplevel/root=5 mount). This is the key finding that makes purge of unmounted subvolumes feasible without the complexity of a temporary toplevel mount.

Command: `btrfs subvolume delete --subvolid <subvol_id> <any_mount_point>`

The `any_mount_point` is available in `Filesystem::any_mount_point` (already stored).

Note: if ALL subvolumes of a filesystem were unmounted and root=5 is not mounted, there would be no `any_mount_point`. In practice for the target use case (always at least one mounted subvolume per filesystem), this is not a problem. The guard: check `Filesystem::any_mount_point` is accessible before offering purge.

### 5. Recovering Last Mount Point from Commented Fstab

The `FstabEditor::comment_out()` (`src/fstab.rs:139`) stores commented entries as `#REMOVED# UUID=...    /home/user/code    btrfs    subvol=/@code,...    0    0`. The full original line is preserved after `#REMOVED# `.

To recover the mount point for pre-filling the mount prompt: parse the commented line by stripping `#REMOVED# ` prefix, then re-parsing the line as a 6-field fstab entry. The `subvol=` option also tells us the subvolume name.

New method needed: `FstabEditor::find_commented_by_subvol_name(subvol_name: &str) -> Option<FstabEntry>` — scans `FstabLine::Comment` entries that start with `#REMOVED# `, attempts to parse the remainder as a `FstabEntry`, checks if `options` contains `subvol=/<name>` or `subvol=<name>`, returns the entry if found.

This method is read-only and can run in the non-root TUI process (reading fstab does not require root). However, for simplicity it can also run inside the privileged child during `MountSubvolume` execution to find the commented entry and either uncomment it or add a fresh entry.

### 6. Changes to `Subvolume` Model Struct

**No new fields needed.** All required fields already exist in `src/model.rs:27`:

| Field | Status | Notes |
|---|---|---|
| `id: u64` | exists | Used as the `--subvolid` for purge |
| `is_mounted: bool` | exists | Currently always `true`; will be `false` for unmounted |
| `mount_point: Option<PathBuf>` | exists | `None` for unmounted |
| `uuid: String` | exists | Currently `""` for mountinfo entries; filled by `btrfs subvol list -u` when root |
| `name: String` | exists | Shown in purge confirmation, used to find commented fstab entry |
| `path: String` | exists | Relative path on filesystem (e.g. `@dev`) |
| `compress: Option<String>` | exists | Needed for re-mounting |
| `quota: QuotaInfo` | exists | Available via sysfs for unmounted subvolumes |

The `Subvolume` struct was already designed for both mounted and unmounted subvolumes.

### 7. Dashboard Changes

**Table header**: add a `Status` column (or change `Mount` column to show `~` for mounted, `[unmounted]` for not mounted).

**Approach**: Replace the `Mount` column content for unmounted subvolumes with the subvolume `path` (e.g. `@dev`) in a dimmed/gray color, plus an `[off]` indicator. Or add a narrow `St` column.

**Key handler** (`src/screens/dashboard.rs:41`): currently `d` key navigates to `Screen::RemoveSubvolume` unconditionally when a subvolume is selected. Needs to:
- `d` key: only active when `sv.is_mounted == true` → navigate to `Screen::UnmountSubvolume` (renamed from `RemoveSubvolume`)
- `m` key: only active when `sv.is_mounted == false` → navigate to `Screen::MountSubvolume` (new)
- `p` key: only active when `sv.is_mounted == false` → navigate to `Screen::PurgeSubvolume` (new)
- `e` key: block with error message when `sv.is_mounted == false`

**Help bar** (`src/screens/dashboard.rs:339`): update key descriptions to reflect new meanings.

### 8. `execute_remove_subvolume` Function

Located at `src/privilege.rs:795`. Current implementation:
1. `umount <mount_point>`
2. `FstabEditor::load()` → `backup()` → `comment_out(mount_point)` → `save()`
3. Returns `OpResult::ok(...)` — does NOT call `btrfs subvolume delete`

This already exactly matches the desired `d`-key (unmount) behavior. The function and its corresponding `InternalOp::RemoveSubvolume` can be renamed to `UnmountSubvolume` / `execute_unmount_subvolume` for semantic clarity. This is a rename-only change from a behavior standpoint.

The existing `Screen::RemoveSubvolume` and `screens/remove_subvol.rs` should be renamed to `UnmountSubvolume` and `screens/unmount_subvol.rs`. The confirmation dialog text needs to be updated (remove the "DESTRUCTIVE OPERATION" warning and the "3. Delete it permanently" step — unmount is non-destructive).

### 9. Test Impact

Currently: 340 tests pass. All test modules are in the same files as production code. Affected test suites:

| Test location | Impact |
|---|---|
| `src/btrfs/mod.rs` (tests at line 514) | `merge_subvolumes` tests will need new variants for unmounted subvolumes; existing tests remain valid |
| `src/btrfs/parsers.rs` | New `parse_subvol_list()` needs its own test suite (~10-15 tests) |
| `src/screens/dashboard.rs` (tests at line 414) | `handle_key` tests for `d`, new tests for `m`/`p` keys |
| `src/screens/remove_subvol.rs` | Rename to `unmount_subvol.rs`; all existing tests remain valid; update string assertions for new dialog text |
| `src/fstab.rs` (tests at line 388) | New `find_commented_by_subvol_name` tests (~5 tests) |
| `src/app.rs` | New `ConfirmAction` variants need tests; update `Confirm` message handling tests |
| `src/privilege.rs` | New operation functions need unit tests |

Estimate: existing 340 tests all still pass after renames; 50-80 new tests added.

---

## Approaches Considered

### Approach A: Three Separate InternalOp Variants (Recommended)

Add three new `InternalOp` variants: `UnmountSubvolume` (rename of existing `RemoveSubvolume`), `MountSubvolume`, `PurgeSubvolume`. Each maps to one operation screen.

**Pros**:
- Clean separation: each operation is independently auditable and testable
- `PurgeSubvolume` can use `--subvolid` to delete by ID without a toplevel mount
- `MountSubvolume` can search the commented fstab entries to restore the last mount point
- Follows the existing `InternalOp` pattern exactly
- All screen state transitions follow the existing `ConfirmAction` / `WizardState` patterns

**Cons**:
- Three new screens vs one repurposed screen — more files to write
- The `MountSubvolume` screen needs a text-input widget (mount point prompt), similar to the existing `CreateSubvolume` wizard but simpler (one step)

**Fit with existing architecture**: Excellent — extends existing patterns without modification.

**Estimated complexity**: Medium (3 new screens, 3 new InternalOp variants, 1 new parser, 1 fstab method, dashboard changes)

**Simplicity score**: 5/5 — no new crates, no cross-service protocols, no duplication. Reuses `FstabEditor`, `PrivilegeGate`, `run_cmd`, and the existing confirmation screen pattern.

**Anti-over-engineering check**: The `--subvolid` approach for purge avoids a temporary toplevel mount (which is what `execute_create_subvolume` does). This is simpler, not more complex — it eliminates ~30 lines of rollback code that a toplevel mount approach would require.

---

### Approach B: Reuse Existing RemoveSubvolume Screen for Both Unmount and Purge

Extend the existing `RemoveSubvolume` screen to show different content based on whether the subvolume is mounted or unmounted, and reuse the same `ConfirmAction::RemoveSubvolume` for both operations.

**Pros**:
- Fewer new files

**Cons**:
- The screen becomes a conditional rendering mess: mounted shows "unmount", unmounted shows "purge (type name)"
- Purge requires a text-input widget that the existing screen doesn't have
- `ConfirmAction::RemoveSubvolume` would need new fields, becoming confused between two semantics
- Forces the `d` key to mean different things depending on mount state, which complicates the `handle_key` dispatcher

**Fit with existing architecture**: Poor — conflates two semantically distinct operations.

**Estimated complexity**: Medium (same implementation effort, but harder to test and reason about)

**Simplicity score**: 2/5 — conditional logic branches in a single screen introduce hidden coupling.

---

### Approach C: Single "Lifecycle" Screen with Tab Switching

One screen that shows the subvolume in both states with tab-based switching between Unmount / Mount / Purge actions.

**Pros**:
- Single screen file

**Cons**:
- Violates the single-responsibility principle for screens
- Tab navigation conflicts with the existing `Tab` key meaning (switch filesystem on dashboard)
- More complex state machine inside the screen
- Doesn't match the existing pattern (each operation has its own screen)

**Estimated complexity**: High (significant new state machine, likely more code than Approach A)

**Simplicity score**: 2/5

---

## Proposed Solution

**Chosen approach**: Approach A — three separate `InternalOp` variants and three operation screens.

**Rationale**:

The existing codebase architecture already has a clear pattern: one screen per operation, one `InternalOp` variant per privileged action, one `ConfirmAction` variant per confirmation. The unmount/mount/purge lifecycle maps cleanly onto three separate entries in this pattern. The alternative approaches all require either conflating semantics or introducing new control flow patterns that don't exist elsewhere.

The key technical insight is that `execute_remove_subvolume()` already implements the `d`-key behavior (unmount + fstab comment) correctly — the rename is trivial. The purge operation is simpler than the existing `execute_create_subvolume()` because `btrfs subvolume delete --subvolid` eliminates the need for a temporary toplevel mount.

**Why Approach B was rejected**: Purge requires a text-input confirmation widget (type the name), which the existing confirmation screen does not support. Adding it conditionally to the existing screen creates a screen that is simultaneously a Y/N dialog and a text input, with branching rendering logic. The maintenance cost is higher than adding a dedicated screen.

**Why Approach C was rejected**: No existing screen uses tab-switching within a single screen. Adding this pattern requires either new state fields on `AppState` or a new screen-local state type; both increase complexity without benefit.

**Key implementation notes**:

1. **`btrfs subvolume list -u` parse**: The output format is `ID <n> gen <n> top level <n> uuid <uuid> path <rest>`. Parse by scanning token pairs: if token equals `"ID"`, next token is the ID; `"gen"` → generation; `"top"` → skip `"level"`, next is parent_id; `"uuid"` → next is uuid; `"path"` → everything to end of line is the path (handles spaces in paths). Add to `src/btrfs/parsers.rs` as `parse_subvol_list()`, with a `SubvolListEntry` struct.

2. **Root detection in `load_all_data()`**: Already uses `PrivilegeGate::is_root()` concept elsewhere. Add: `if PrivilegeGate::is_root() { run btrfs subvol list and merge }`. When not root, skip and fall through to mountinfo-only path (current behavior unchanged).

3. **`btrfs subvolume delete --subvolid`**: Command is `btrfs subvolume delete --subvolid <id_str> <any_mount_point_str>`. The `any_mount_point` is `Filesystem::any_mount_point`. The `InternalOp::PurgeSubvolume` carries both `subvol_id: u64` and `any_mount_point: PathBuf`. Validation: check the mount point is accessible before calling delete.

4. **Mount screen pre-fill**: `InternalOp::MountSubvolume` execution: call `FstabEditor::load()`, scan comment lines starting with `#REMOVED# ` that contain `subvol=<name>` (or `subvol=/<name>`), parse the mount point from the commented entry. If found, use it. If not found, use the caller-supplied mount point. This logic lives in `execute_mount_subvol()` in `privilege.rs`.

5. **`FstabEditor::find_commented_by_subvol_name()`**: New method at `src/fstab.rs`. Iterates `self.lines`, matches `FstabLine::Comment(s)` where `s.starts_with("#REMOVED# ")`, strips the prefix, calls `parse_line()` on the remainder, checks if `entry.options` contains `subvol=<name>` or `subvol=/<name>`. Returns `Some(FstabEntry)` on first match, `None` if not found.

6. **Purge confirmation screen**: The purge screen shows subvolume details (name, path, usage) and a text input field. User must type the exact subvolume name (e.g. `@dev`) and press Enter. If the typed text does not match, Enter has no effect. Esc cancels. This is a new `screens/purge_subvol.rs` with a `PurgeWizardState` or a `purge_input: String` field on `AppState`.

7. **Mount point prompt screen**: New `screens/mount_subvol.rs` with a text input pre-filled with the last mount point from `FstabEditor::find_commented_by_subvol_name()`. This pre-fill happens when entering the screen — `update()` at `Message::ChangeScreen(MountSubvolume)` reads fstab to find the commented entry. Since fstab reading is sync and non-root-requiring, this can happen in `update()` directly (no async, no privilege gate) at screen entry time.

8. **`e` key guard**: In `dashboard::handle_key()`, when `e` is pressed and the selected subvolume has `is_mounted == false`, return `Some(Message::SetError("Cannot edit quota of an unmounted subvolume"))` or equivalent, rather than navigating to the quota screen.

9. **`d` key guard**: Only navigate to `UnmountSubvolume` screen if `sv.is_mounted == true`. If pressed on an unmounted subvolume, ignore (no error needed — `p` is shown in the help bar for unmounted subvols).

10. **Dashboard status column**: Add a `St` column (2 chars wide) before `Mount`. Values: green `●` for mounted, gray `○` for unmounted. The `Mount` cell for unmounted subvolumes shows the subvolume `path` (e.g. `@dev`) in gray instead of a mount point.

11. **Cargo.toml**: No new dependencies. All needed functionality (`nix`, `tokio`, `serde`, `thiserror`, `ratatui`, `crossterm`) is already present.

---

## Complexity and Phase Estimate

The total scope is significant but well-bounded. Suggested phasing:

**Phase A (data layer) — ~1-2 days**:
- `parse_subvol_list()` in `parsers.rs` + tests
- `load_all_data()` conditional path for root (merge mounted + unmounted)
- `FstabEditor::find_commented_by_subvol_name()` + tests
- Dashboard `St` column + visual update for unmounted subvols
- `e` key guard for unmounted subvols

**Phase B (unmount, rename of existing)** — ~0.5 day**:
- Rename `InternalOp::RemoveSubvolume` → `UnmountSubvolume`, `execute_remove_subvolume` → `execute_unmount_subvolume`
- Rename `Screen::RemoveSubvolume` → `UnmountSubvolume`, `screens/remove_subvol.rs` → `screens/unmount_subvol.rs`
- Update confirmation dialog text (remove "destructive" warning)
- Update `d` key guard in dashboard

**Phase C (purge) — ~1 day**:
- `InternalOp::PurgeSubvolume` + `execute_purge_subvol()`
- `ConfirmAction::PurgeSubvolume` with typed-name confirmation
- `screens/purge_subvol.rs` with text input
- `AppState::purge_input: String` field
- `p` key in dashboard

**Phase D (mount) — ~1.5 days**:
- `InternalOp::MountSubvolume` + `execute_mount_subvol()`
- `screens/mount_subvol.rs` with pre-filled mount point input
- `AppState::mount_input: String` field
- `m` key in dashboard
- Pre-fill logic in `update()` at `ChangeScreen(MountSubvolume)`

Total estimate: ~4-5 development days.

---

## Trade-offs and Open Questions

| # | Question | Options | Recommendation |
|---|----------|---------|----------------|
| 1 | For the `m` screen: should pre-filling the mount point from commented fstab happen in `update()` (sync, TUI process, reads fstab directly) or in the privileged child (async, root)? | A) `update()` reads fstab directly — simpler, no async needed; B) privileged child returns suggested mount point in `OpResult::data` | A — fstab is readable without root; doing it in `update()` avoids a round-trip and gives immediate UI feedback |
| 2 | Should mounting (`m`) re-use the existing fstab entry (uncomment `#REMOVED#` line) or always add a fresh entry? | A) Uncomment existing; B) Add fresh | A — preserves mount options (compress, noatime, etc.) that the user set originally. The `MountSubvolume` operation attempts uncomment first, falls back to add_entry if not found |
| 3 | Does the purge confirmation require exact name match (case-sensitive), or case-insensitive? | A) Case-sensitive (matches GitHub repo deletion UX); B) Case-insensitive | A — case-sensitive, matches the subvolume name as shown in the UI |
| 4 | When root runs the app and `btrfs subvolume list` fails (e.g. btrfs-progs not installed), should the app fall back to mountinfo-only or show an error? | A) Graceful fallback to mountinfo-only; B) Show error | A — consistent with existing robustness model; log error to status bar |
| 5 | Screen renaming: `RemoveSubvolume` → `UnmountSubvolume` — this is a visible enum variant used in `update()` guards for privileged screen check. Does the enum rename need to be propagated to config or persisting state? | No — `Screen` is not serialized; rename is compile-time only | Rename is safe |
| 6 | For unmounted subvolumes, the `quota.referenced` value comes from sysfs. Is sysfs data available for unmounted subvolumes? | sysfs qgroup entries exist for all subvolumes with quotas enabled, regardless of mount state — confirmed by kernel implementation | Safe to use; if sysfs entry absent, `referenced` stays 0 (existing behavior) |

---

## Confidence

**Score**: 8/10

**What raises confidence**:
- The `Subvolume` model already has all required fields (`is_mounted`, `mount_point: Option<PathBuf>`, `id`, `uuid`)
- `execute_remove_subvolume()` already implements the correct `d`-key behavior — it's a rename, not a rewrite
- `btrfs subvolume delete --subvolid` confirmed to work with any mounted path on the filesystem — no toplevel mount complexity
- `FstabEditor` already has `comment_out()` and `find_by_uuid()`; adding `find_commented_by_subvol_name()` is a small additive change
- `parse_subvol_list()` format is fully documented with examples; parse pattern matches existing `parse_qgroup_show()`
- All existing 340 tests remain valid; no destructive changes to existing APIs

**What lowers confidence**:
- `btrfs subvolume list` requires root — the conditional execution path in `load_all_data()` adds branching that could have edge cases (filesystem with no mounted subvolumes when root, sysfs quota data for unmounted subvols that have never been enabled)
- The `m` key pre-fill from commented fstab: the `#REMOVED# ` prefix format is an implementation detail of `comment_out()` — if the format ever changes, the recovery parsing breaks. This is an internal coupling to note for the architect.
- Text input widget pattern (for mount point prompt and purge name confirmation): the existing codebase only has text input in `create_subvol.rs` wizard. The architect should confirm the input widget approach matches what's already in that screen.

**Gate decision**: Auto-proceed to architecture. The unknowns are well-scoped and resolvable during architecture design. The confidence is 8/10 driven by one minor remaining question (text input widget pattern) that the architect can resolve by reading `src/screens/create_subvol.rs`.
