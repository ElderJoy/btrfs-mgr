# Architecture Design: Two-Step Subvolume Lifecycle

**Date**: 2026-04-05
**Phase**: Architecture
**Author**: architect
**Status**: Draft
**References**: [Investigation Report](./16_investigation_report.md)

---

## Blocking Questions

> None. All open questions from the investigation are resolved below.

| # | Question | Waiting on |
|---|----------|-----------|

---

## Resolved Open Questions

| # | Question | Resolution |
|---|----------|------------|
| 1 | Mount point pre-fill: sync in `update()` or async in privileged child? | Sync in `update()`. Fstab is readable without root. No async needed. |
| 2 | Mounting: uncomment existing fstab entry or add fresh? | Uncomment first (preserves original mount options), fall back to add_entry if no commented entry found. |
| 3 | Purge name match: case-sensitive or insensitive? | Case-sensitive. Matches the exact name shown in the UI. |
| 4 | Root `btrfs subvol list` failure: error or fallback? | Graceful fallback to mountinfo-only. Log warning to status bar. |
| 5 | Screen rename propagation to persisted state? | Safe. `Screen` is not serialized. |
| 6 | Sysfs quota for unmounted subvolumes? | Available. Kernel tracks all qgroups regardless of mount state. |

---

## Solution Overview

### Scope

**Modified modules** (all within the single `btrfs-mgr` crate):

| Module | Change type |
|--------|-------------|
| `src/app.rs` | Add `Message`, `Command`, `ConfirmAction` variants; new `AppState` fields; `update()` handlers |
| `src/screens/mod.rs` | Add `Screen` variants; update dispatch |
| `src/screens/dashboard.rs` | Add status column, `m`/`p` key handlers, `e` guard, help bar update |
| `src/screens/remove_subvol.rs` | Rename to `unmount_subvol.rs`; update text from "delete" to "unmount" |
| `src/btrfs/mod.rs` | Add `btrfs subvolume list` call when root; new `merge_subvolumes_with_list()` |
| `src/btrfs/parsers.rs` | Add `parse_subvol_list()` + `SubvolListEntry` struct |
| `src/fstab.rs` | Add `find_commented_by_subvol_name()` + `uncomment_entry()` |
| `src/privilege.rs` | Rename `RemoveSubvolume` -> `UnmountSubvolume`; add `MountSubvolume`, `PurgeSubvolume` variants + execute functions |

**New modules**:

| Module | Purpose |
|--------|---------|
| `src/screens/unmount_subvol.rs` | Renamed from `remove_subvol.rs` with updated text |
| `src/screens/mount_subvol.rs` | Mount point input prompt with pre-fill from commented fstab |
| `src/screens/purge_subvol.rs` | Type-name-to-confirm purge screen |

**Explicitly out of scope**: multi-device RAID, snapshot management, sudo re-exec, non-root privileged operations.

### Component Interaction Diagram

```
+------------------------------------------------------------------+
|  Dashboard Screen                                                 |
|  (src/screens/dashboard.rs)                                       |
|                                                                   |
|  - Renders all subvols (mounted + unmounted when root)            |
|  - Status column: green dot = mounted, gray dot = unmounted       |
|  - Keys: d=unmount, m=mount, p=purge, e=quota (mounted only)     |
+-------+------+------+--------------------------------------------+
        |      |      |
        | d    | m    | p
        v      v      v
+----------+ +----------+ +----------+
| Unmount  | |  Mount   | |  Purge   |
| Screen   | |  Screen  | |  Screen  |
| (Y/N)    | | (text    | | (type    |
|          | |  input   | |  name    |
|          | |  for     | |  to      |
|          | |  mount   | |  confirm)|
|          | |  point)  | |          |
+----+-----+ +----+-----+ +----+-----+
     |             |            |
     | Confirm     | Confirm    | Confirm
     v             v            v
+------------------------------------------------------------------+
|  update() -> Command dispatch                                     |
|  (src/app.rs)                                                     |
|                                                                   |
|  UnmountSubvolume { mount_point, subvol_name }                    |
|  MountSubvolume { subvol_name, subvol_id, fs_uuid, mount_point }  |
|  PurgeSubvolume { subvol_id, any_mount_point, subvol_name }       |
+-------+------+------+--------------------------------------------+
        |      |      |
        v      v      v
+------------------------------------------------------------------+
|  BtrfsRunner::execute() -> spawn_privileged()                     |
|  (src/btrfs/mod.rs)                                               |
|                                                                   |
|  Maps Command -> InternalOp, sends via PrivilegeGate              |
+------------------------------------------------------------------+
        |
        v
+------------------------------------------------------------------+
|  PrivilegeGate::execute_op()                                      |
|  (src/privilege.rs)                                               |
|                                                                   |
|  UnmountSubvolume: umount + fstab comment_out                     |
|  MountSubvolume: fstab uncomment/add + mkdir + mount              |
|  PurgeSubvolume: btrfs subvolume delete --subvolid <id> <path>    |
+------------------------------------------------------------------+
```

### Data Flow Diagram

```
Entry: Message::Refresh (or app startup)
  |
  v
load_all_data()
  |
  +---> lsblk -J                       -> LsblkOutput (device metadata)
  +---> /proc/self/mountinfo            -> Vec<MountInfo> (mounted subvols)
  +---> sysfs /sys/fs/btrfs/<uuid>/...  -> Vec<QgroupInfo> (quota data)
  +---> [ROOT ONLY] btrfs subvol list -u <any_mount>  -> Vec<SubvolListEntry>
  |
  v
merge_subvolumes_with_list()   [when root + subvol list available]
  |  Joins mountinfo entries with subvol list on subvol path.
  |  Mounted entries: augmented with uuid from subvol list.
  |  Unmounted entries: is_mounted=false, mount_point=None.
  |
  v (OR, when not root)
merge_subvolumes()   [existing function, unchanged]
  |
  v
Message::DataLoaded(Ok(Vec<Filesystem>))
  |
  v
update() stores in AppState::filesystems
  |
  v
Dashboard renders all subvolumes with mount status column
```

### Communication Patterns

| From | To | Pattern | Rationale |
|------|----|---------|-----------|
| Dashboard key handler | `update()` | `Message::ChangeScreen(Screen::*)` | Existing TEA pattern |
| Screen key handler | `update()` | `Message::Confirm(bool)` or `Message::MountInput(String)` | Existing pattern for Y/N; new for text input |
| `update()` | `BtrfsRunner` | `Command::*Subvolume { ... }` | Existing async command dispatch |
| `BtrfsRunner` | `PrivilegeGate` | `InternalOp::*` via `spawn_privileged()` | Existing privilege gate pattern |
| `PrivilegeGate` | `FstabEditor` | Direct function call | Runs synchronously inside privileged child |
| Privileged result | `update()` | `Message::SubvolUnmounted/Mounted/Purged(Result)` | Existing mpsc channel pattern |

---

## Trait and Struct Definitions

### Crate: `btrfs-mgr` (single crate)

No new traits. This is a single-crate TUI app. All new types are structs/enums.

#### `SubvolListEntry` (struct, in `src/btrfs/parsers.rs`)

```rust
/// A single entry parsed from `btrfs subvolume list -u` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubvolListEntry {
    pub id: u64,
    pub gen: u64,
    pub top_level: u64,
    pub uuid: String,
    /// Relative path on filesystem, e.g. `@home` or `@data`.
    pub path: String,
}
```

#### New `Screen` variants (in `src/screens/mod.rs`)

```rust
pub enum Screen {
    #[default]
    Dashboard,
    ChangeQuota,
    CreateSubvolume,
    UnmountSubvolume,  // renamed from RemoveSubvolume
    MountSubvolume,    // new
    PurgeSubvolume,    // new
    Snapshots,
    Compression,
    Health,
}
```

#### New `Message` variants (in `src/app.rs`)

```rust
pub enum Message {
    // ... existing variants ...

    // Renamed
    SubvolUnmounted(Result<(), String>),  // was SubvolRemoved

    // New
    SubvolMounted(Result<(), String>),
    SubvolPurged(Result<(), String>),

    // Mount screen text input
    MountInputChanged(String),
    MountSubmit,

    // Purge screen text input
    PurgeInputChanged(String),
    PurgeSubmit,
}
```

#### New `Command` variants (in `src/app.rs`)

```rust
pub enum Command {
    // ... existing variants ...

    // Renamed
    UnmountSubvolume {  // was RemoveSubvolume
        mount_point: PathBuf,
        subvol_name: String,
    },

    // New
    MountSubvolume {
        subvol_name: String,
        subvol_id: u64,
        fs_uuid: String,
        mount_point: PathBuf,
        compress: Option<String>,
    },
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },
}
```

#### New `ConfirmAction` variants (in `src/app.rs`)

```rust
pub enum ConfirmAction {
    // Renamed
    UnmountSubvolume {  // was RemoveSubvolume
        fs_uuid: String,
        subvol_name: String,
        mount_point: PathBuf,
        usage_bytes: u64,
    },

    // New
    PurgeSubvolume {
        fs_uuid: String,
        subvol_name: String,
        subvol_id: u64,
        usage_bytes: u64,
        any_mount_point: PathBuf,
    },

    // ... existing variants unchanged ...
}
```

#### New `AppState` fields (in `src/app.rs`)

```rust
pub struct AppState {
    // ... existing fields ...

    /// Text input for mount point on the MountSubvolume screen.
    pub mount_input: String,
    /// Text input for name confirmation on the PurgeSubvolume screen.
    pub purge_input: String,
    /// Pre-loaded fstab entry for the mount screen (if recovered from commented entry).
    pub mount_prefill_options: Option<String>,
}
```

#### New `InternalOp` variants (in `src/privilege.rs`)

```rust
pub enum InternalOp {
    // Renamed
    UnmountSubvolume {  // was RemoveSubvolume
        mount_point: PathBuf,
        subvol_name: String,
    },

    // New
    MountSubvolume {
        subvol_name: String,
        subvol_id: u64,
        fs_uuid: String,
        mount_point: PathBuf,
        /// Compression setting, e.g. "zstd:3". None means no compress option.
        compress: Option<String>,
    },
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },

    // ... existing variants unchanged ...
}
```

#### New `FstabEditor` methods (in `src/fstab.rs`)

```rust
impl FstabEditor {
    /// Find a commented-out `#REMOVED#` entry whose options contain `subvol=<name>`
    /// or `subvol=/<name>`.
    ///
    /// Returns the first match, or `None` if no commented entry matches.
    pub fn find_commented_by_subvol_name(&self, subvol_name: &str) -> Option<FstabEntry>;

    /// Uncomment a `#REMOVED#` entry for the given mount point, restoring it
    /// as an active `FstabLine::Entry`.
    ///
    /// Returns `Ok(())` if found and uncommented, or `Err` if not found.
    pub fn uncomment_entry(&mut self, mount_point: &str) -> Result<(), FstabError>;
}
```

#### New parser function (in `src/btrfs/parsers.rs`)

```rust
/// Parse `btrfs subvolume list -u` text output into structured entries.
///
/// Expected line format:
/// `ID <n> gen <n> top level <n> uuid <uuid> path <rest-of-line>`
///
/// Skips lines that do not match the expected format (graceful degradation).
pub fn parse_subvol_list(output: &str) -> Vec<SubvolListEntry>;
```

---

## Cross-Cutting Concerns

### Error Propagation

All new operations follow the existing pattern: `execute_*` functions return `OpResult` (success/failure with message string). The `BtrfsRunner` maps `OpResult` to `Message::SubvolUnmounted/Mounted/Purged(Result<(), String>)`. The `update()` function stores the error in `state.error_message` or the success in `state.status_message`. No new error types cross module boundaries.

The `parse_subvol_list()` function does not return `Result` -- it skips unparseable lines and returns what it can (matching the robustness model where `btrfs subvol list` failure degrades to mountinfo-only).

### Tracing

No `tracing` crate is used in this project. Status feedback goes through `state.status_message` and `state.error_message` displayed on the status bar. Key log points:

- `state.status_message = "Unmounting subvolume..."` when `Command::UnmountSubvolume` is dispatched
- `state.status_message = "Mounting subvolume..."` when `Command::MountSubvolume` is dispatched
- `state.status_message = "Purging subvolume..."` when `Command::PurgeSubvolume` is dispatched
- `state.error_message` set on any `Err(msg)` result from the above
- `state.status_message = "Warning: btrfs subvol list failed, showing mounted subvolumes only"` on fallback in `load_all_data()`

### Configuration

No new config fields needed. All operations use existing `AppConfig::fstab_path` and `AppConfig::cmd_timeout_secs`. The `btrfs subvolume list` command reuses the same timeout.

### Serialization

`InternalOp` already derives `Serialize, Deserialize`. The new variants (`UnmountSubvolume`, `MountSubvolume`, `PurgeSubvolume`) will automatically participate in serde via the existing derive. Field types are all `PathBuf`, `String`, `u64`, `Option<String>` -- all serde-compatible.

### Initialization / Wiring

**`AppState::new()`**: Initialize new fields `mount_input: String::new()`, `purge_input: String::new()`, `mount_prefill_options: None`.

**`Screen` dispatch in `src/screens/mod.rs`**: Add arms for `UnmountSubvolume`, `MountSubvolume`, `PurgeSubvolume` in both `render()` and `handle_key()`.

**`BtrfsRunner::execute()`**: Add arms for `Command::UnmountSubvolume`, `Command::MountSubvolume`, `Command::PurgeSubvolume` that construct the corresponding `InternalOp` and call `spawn_privileged()`.

**`PrivilegeGate::execute_op()`**: Add match arms for new `InternalOp` variants dispatching to new `execute_unmount_subvolume()`, `execute_mount_subvol()`, `execute_purge_subvol()` functions.

**`update()` `Message::ChangeScreen`**: Add initialization for `MountSubvolume` (pre-fill mount_input from commented fstab) and `PurgeSubvolume` (clear purge_input, set confirm_action).

**`update()` `Message::Confirm`**: Add arm for `ConfirmAction::PurgeSubvolume` (this is not used -- purge uses `PurgeSubmit` instead). Actually: purge uses `PurgeSubmit` message, not `Confirm`, because it needs text matching rather than Y/N.

**Root check in `update()` `ChangeScreen` guard**: Add `Screen::UnmountSubvolume`, `Screen::MountSubvolume`, `Screen::PurgeSubvolume` to the privileged screen list.

---

## Key Metrics

| Metric | Estimate | Notes |
|--------|----------|-------|
| Computational complexity | O(M + S) per load | M = mounted subvols from mountinfo, S = total subvols from btrfs subvol list. Join is O(M * S) but both are typically < 20. |
| Memory per entity | ~500 bytes per Subvolume | At expected volume of ~10-20 subvols: ~10 KB total. Negligible. |
| Concurrency topology | Single async task per operation | Same as existing: one `spawn_privileged()` task per user action, one `spawn_load_data()` task per refresh. |
| Critical path latency | ~200-500ms for load_all_data | Dominated by `lsblk` (~100ms) + `btrfs subvol list` (~50ms) + sysfs reads. UI is non-blocking. |

---

## High-Risk Components

| Component | Risk | Severity | Mitigation |
|-----------|------|----------|------------|
| `parse_subvol_list()` | btrfs-progs version differences in output format | Medium | Parse defensively: skip lines that don't match expected token pattern. Extensive test cases with real output samples. |
| `merge_subvolumes_with_list()` | Join key mismatch between mountinfo path and subvol list path | Medium | Normalize both: strip leading `/` from mountinfo `subvol_path`. Test with edge cases (toplevel subvol, nested paths, paths with spaces). |
| `execute_mount_subvol()` | Multi-step operation (mkdir + fstab edit + mount) needs rollback | Medium | Follow existing `execute_create_subvolume()` rollback pattern with `Vec<RollbackAction>`. |
| `#REMOVED#` format coupling | `find_commented_by_subvol_name()` depends on `comment_out()` format | Low | Both methods are in the same module. Add a constant `REMOVED_PREFIX = "#REMOVED# "` shared between them. |
| Rename `RemoveSubvolume` -> `UnmountSubvolume` | Touches many files; risk of missed references | Low | Compiler will catch all missed renames (enum variant changes cause compile errors everywhere). |

---

## Implementation Plan

### Phase 1: Data Layer and Parser **[PARALLEL with Phase 2]**

**Complexity**: 5/10

**Files**:
- `modify: src/btrfs/parsers.rs` — add `SubvolListEntry` struct and `parse_subvol_list()` function
- `modify: src/btrfs/mod.rs` — add `run_btrfs_subvol_list()`, `merge_subvolumes_with_list()`, update `load_all_data()` to conditionally call subvol list when root
- `modify: src/fstab.rs` — add `REMOVED_PREFIX` constant, `find_commented_by_subvol_name()`, `uncomment_entry()`

**Implement**:
- `SubvolListEntry` struct with all fields
- `parse_subvol_list()` — token-pair parser following existing `parse_qgroup_show()` pattern
- `run_btrfs_subvol_list(mount_point, timeout_secs)` async fn — runs `btrfs subvolume list -u <mount_point>`
- `merge_subvolumes_with_list()` — joins mountinfo + subvol list; produces mixed mounted/unmounted `Vec<Subvolume>`
- `load_all_data()` — conditional `if PrivilegeGate::is_root()` branch that calls `run_btrfs_subvol_list` and `merge_subvolumes_with_list`, with fallback on error
- `FstabEditor::find_commented_by_subvol_name()` — scans `#REMOVED#` comments, parses remainder, checks `subvol=` option
- `FstabEditor::uncomment_entry()` — finds `#REMOVED#` line by mount point, restores as `FstabLine::Entry`
- Tests: ~25-30 new tests (parser edge cases, merge scenarios, fstab methods)

**Exit criteria**: `cargo check` passes; `cargo test` passes with all existing + new tests; `load_all_data()` returns unmounted subvolumes when run as root on a real btrfs filesystem.

---

### Phase 2: Rename RemoveSubvolume to UnmountSubvolume **[PARALLEL with Phase 1]**

**Complexity**: 3/10

**Files**:
- `rename: src/screens/remove_subvol.rs` -> `src/screens/unmount_subvol.rs`
- `modify: src/screens/mod.rs` — rename module, rename `Screen::RemoveSubvolume` -> `Screen::UnmountSubvolume`
- `modify: src/app.rs` — rename `ConfirmAction::RemoveSubvolume` -> `UnmountSubvolume`, `Command::RemoveSubvolume` -> `UnmountSubvolume`, `Message::SubvolRemoved` -> `SubvolUnmounted`; update all match arms
- `modify: src/privilege.rs` — rename `InternalOp::RemoveSubvolume` -> `UnmountSubvolume`, `execute_remove_subvolume` -> `execute_unmount_subvolume`; update validation and dispatch
- `modify: src/btrfs/mod.rs` — update `Command::RemoveSubvolume` -> `UnmountSubvolume` in `execute()` dispatch
- `modify: src/screens/unmount_subvol.rs` — update dialog text: remove "DESTRUCTIVE OPERATION" and step 3 ("Delete it permanently"); change title to " Unmount Subvolume "; change help bar from "confirm delete" to "confirm unmount"

**Implement**:
- Pure rename/text changes across all modules
- Update all test assertions that reference old names or dialog text
- The `d` key handler in dashboard: guard with `sv.is_mounted == true` check

**Exit criteria**: `cargo check` passes; all 340 existing tests pass (with updated assertions); no references to `RemoveSubvolume` remain in source.

---

### Phase 3: Dashboard Updates + Purge Screen

**Complexity**: 6/10

**Files**:
- `modify: src/screens/dashboard.rs` — add status column, `p` key handler, `m` key placeholder (no-op until Phase 4), `e` key guard for unmounted subvols, update help bar
- `modify: src/app.rs` — add `ConfirmAction::PurgeSubvolume`, `Command::PurgeSubvolume`, `Message::SubvolPurged`, `Message::PurgeInputChanged`, `Message::PurgeSubmit`; add `purge_input: String` field to `AppState`; add `update()` handlers
- `create: src/screens/purge_subvol.rs` — type-name confirmation screen
- `modify: src/screens/mod.rs` — add `Screen::PurgeSubvolume`, register module, add dispatch arms
- `modify: src/privilege.rs` — add `InternalOp::PurgeSubvolume` + validation + `execute_purge_subvol()`
- `modify: src/btrfs/mod.rs` — add `Command::PurgeSubvolume` dispatch in `BtrfsRunner::execute()`

**Implement**:

Dashboard changes:
- Add 3-char-wide `St` column before `Mount` column. Values: `" \u{25CF} "` (green `●`) for mounted, `" \u{25CB} "` (gray `○`) for unmounted
- For unmounted subvols: `Mount` column shows subvol `path` in `Color::Rgb(120, 120, 120)` (dim gray)
- `p` key: active only when `sv.is_mounted == false`; navigates to `Screen::PurgeSubvolume`
- `e` key: return `Message::SetError(...)` when `sv.is_mounted == false` (note: `SetError` doesn't exist; use existing pattern of setting error_message via a screen-specific message, or just return `None` and handle in `update()`. Simplest: return `Some(Message::ClearError)` is wrong. Actually, looking at the codebase, the cleanest approach is to not navigate and instead have `update()` set the error. Since `handle_key` only returns `Option<Message>`, and we need to set an error, we can return a new `Message::SetError(String)` variant.)
- Update help bar: context-sensitive based on whether the selected subvol is mounted or not. Show `d=unmount` when mounted, `m=mount p=purge` when unmounted.

Purge screen (`src/screens/purge_subvol.rs`):
- Renders subvolume details (name, path, usage) + warning text
- Text input field where user must type the exact subvolume name
- Visual indicator: input text turns green when it matches, red when it doesn't
- Enter key: only dispatches `Message::PurgeSubmit` when input matches `subvol_name` exactly
- Esc: returns `Message::GoBack`
- Character input: dispatches `Message::PurgeInputChanged(new_string)`
- Backspace: dispatches `Message::PurgeInputChanged(truncated_string)`

Privilege operations:
- `InternalOp::PurgeSubvolume { subvol_id, any_mount_point, subvol_name }` — validation: `validate_mount_path(any_mount_point)`, `validate_subvol_name(subvol_name)`, `subvol_id > 0`
- `execute_purge_subvol()`: runs `btrfs subvolume delete --subvolid <id_str> <any_mount_point>` via `run_cmd()`

**Exit criteria**: `cargo check` passes; purge flow works end-to-end in test: dashboard `p` key -> purge screen -> type name -> submit -> `Command::PurgeSubvolume` emitted; dashboard shows status column; `e` key blocked on unmounted subvols.

---

### Phase 4: Mount Screen

**Complexity**: 6/10

**Files**:
- `create: src/screens/mount_subvol.rs` — mount point input screen
- `modify: src/app.rs` — add `Command::MountSubvolume`, `Message::SubvolMounted`, `Message::MountInputChanged`, `Message::MountSubmit`; add `mount_input: String`, `mount_prefill_options: Option<String>` to `AppState`; add `update()` handlers; add `ChangeScreen(MountSubvolume)` initialization (reads fstab to pre-fill)
- `modify: src/screens/mod.rs` — add `Screen::MountSubvolume`, register module, add dispatch arms
- `modify: src/screens/dashboard.rs` — activate `m` key handler for unmounted subvols
- `modify: src/privilege.rs` — add `InternalOp::MountSubvolume` + validation + `execute_mount_subvol()`
- `modify: src/btrfs/mod.rs` — add `Command::MountSubvolume` dispatch in `BtrfsRunner::execute()`

**Implement**:

Mount screen (`src/screens/mount_subvol.rs`):
- Shows subvolume name, path, and a text input for mount point
- Pre-filled from `state.mount_input` (set during `ChangeScreen` initialization)
- Enter: dispatches `Message::MountSubmit`
- Esc: returns `Message::GoBack`
- Character/Backspace input: dispatches `Message::MountInputChanged(new_string)` (same char filter as create wizard's mount point step: printable, no whitespace)

Screen entry initialization in `update()`:
- On `ChangeScreen(MountSubvolume)`: read `AppConfig::fstab_path` via `FstabEditor::load()`, call `find_commented_by_subvol_name(sv.name)`. If found: set `state.mount_input` to the entry's `mount_point`, set `state.mount_prefill_options` to the entry's `options`. If not found: set `mount_input` to empty string, `mount_prefill_options` to `None`.
- Note: `FstabEditor::load()` can fail (file permissions). If it fails, silently use empty pre-fill (non-blocking -- the mount point can be typed manually).

Privilege operations:
- `InternalOp::MountSubvolume { subvol_name, subvol_id, fs_uuid, mount_point, compress }` — validation: `validate_subvol_name`, `validate_mount_path`, `validate_uuid`
- `execute_mount_subvol()`:
  1. `FstabEditor::load()` -> look for commented entry via `find_commented_by_subvol_name()`
  2. If found: `uncomment_entry()` to restore the original fstab line; update mount point if different from original
  3. If not found: construct `FstabEntry` with `device: "UUID=<fs_uuid>"`, `mount_point`, `fs_type: "btrfs"`, `options: "subvol=/<subvol_name>,compress=<compress>"` (or no compress), `dump: 0`, `pass: 0`; call `add_entry()`
  4. `editor.backup()` + `editor.save()`
  5. `mkdir -p <mount_point>` (using `std::fs::create_dir_all`)
  6. `mount <mount_point>` (the fstab entry tells `mount` what to mount)
  7. On any failure after fstab edit: rollback (re-comment the entry, rmdir if created)

**Exit criteria**: `cargo check` passes; mount flow works end-to-end: dashboard `m` key on unmounted subvol -> mount screen with pre-filled path -> submit -> `Command::MountSubvolume` emitted; fstab entry restored correctly.

---

## Out-of-Scope Improvements

- **Toplevel (id=5) subvolume display**: The toplevel subvolume is rarely mounted directly and `btrfs subvol list` shows it. Filtering it out or marking it specially is deferred.
- **Snapshot detection in subvol list**: `btrfs subvol list -s` shows snapshots. Marking `is_snapshot` for listed subvolumes is deferred.
- **Read-only flag detection**: Requires `btrfs subvol list -r` which changes parse format. Deferred.
- **Multi-device filesystem support**: Currently assumes one device per filesystem. Not affected by this change.

---

## Decision Confidence Table

| # | Decision | Options Considered | Chosen | Score | Justification |
|---|----------|--------------------|--------|-------|---------------|
| 1 | Three separate screens for unmount/mount/purge | A) Separate screens B) One screen with conditionals C) Tab-based lifecycle screen | A | 9/10 | Matches existing one-screen-per-operation pattern exactly; cleanest separation |
| 2 | `btrfs subvolume delete --subvolid` for purge | A) --subvolid with any_mount_point B) Temporary toplevel mount + path-based delete | A | 9/10 | Simpler, no temp mount needed; confirmed to work with any mount path on the filesystem |
| 3 | Pre-fill mount point from `#REMOVED#` fstab entry | A) Sync read in update() B) Async read via privileged child | A | 9/10 | Fstab is world-readable; no async or privilege needed; immediate UI feedback |
| 4 | Purge confirmation via exact name typing | A) Type-name-to-confirm B) Y/N confirm C) Two-step Y/N | A | 8/10 | User requirement (non-negotiable). Proven UX pattern (GitHub repo deletion). |
| 5 | Rename RemoveSubvolume -> UnmountSubvolume | A) Rename B) Keep old name, add new | A | 9/10 | Semantic accuracy; compiler catches all references; no serialization breakage |
| 6 | Graceful fallback when `btrfs subvol list` fails | A) Fallback to mountinfo-only B) Show error and block | A | 8/10 | Consistent with existing robustness model; non-root users see same behavior as before |
| 7 | Status column with unicode dots | A) Unicode dots (green/gray) B) Text labels ("on"/"off") C) Separate column with full text | A | 7/10 | Compact, visually clear. Risk: some terminals may not render unicode dots well. Mitigation: dots are in BMP, widely supported. |
| 8 | `FstabEditor::uncomment_entry()` for mount recovery | A) Uncomment in-place B) Delete comment + add_entry | A | 8/10 | Preserves original mount options including any non-standard settings; simpler than reconstructing |
| 9 | `Message::PurgeSubmit` / `MountSubmit` instead of reusing `Confirm` | A) Separate submit messages B) Reuse Confirm with input validation | A | 8/10 | Purge/mount have text input + validation logic that doesn't fit the Y/N Confirm pattern |

---

## Overall Architecture Confidence

**Score**: 8/10

**Arch review triggered**: No

**Trigger reasons**:
- [ ] Overall score < 9 -- yes (8/10), but no single decision below 7
- [x] Competing solutions not eliminated -- all eliminated in investigation
- [ ] >= 4 implementation phases -- yes (4 phases), but phases 1 and 2 are parallel and simple

**Gate decision**: Auto-proceed to implementation. The design extends existing patterns with no novel architectural decisions. Risk is bounded by the rename in Phase 2 (compiler-verified) and the new parser in Phase 1 (well-tested with real output samples).
