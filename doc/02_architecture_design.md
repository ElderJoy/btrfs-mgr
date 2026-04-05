# Architecture Design: btrfs-mgr TUI Application

**Date**: 2026-04-05
**Phase**: Architecture
**Author**: architect
**Status**: Updated to reflect current implementation (Phases 1-3 complete)
**References**: [Investigation Report](./01_investigation_report.md), [PRD](./00_PRD.md)

---

## Blocking Questions

> None. All open questions from the investigation report have been resolved by the user's trade-off decisions.

| # | Question | Waiting on |
|---|----------|-----------|
|   |          |           |

---

## Resolved Open Questions (from Investigation)

| # | Question | Resolution |
|---|----------|------------|
| 1 | btrfs-progs minimum version | Require 6.1+. Startup version check; warn if unparseable. **Note: `--format json` does NOT exist in btrfs-progs through v6.6 — all btrfs commands use text parsing or sysfs.** |
| 2 | Privilege escalation UX | **Changed from original plan**: sudo re-exec with terminal state management is implemented but disabled. The app now requires running as root (`sudo btrfs-mgr`). Privileged operations return an error message when not root. `TerminalGuard` exists but is unused. |
| 3 | Subvolume discovery | **Two-tier**: `/proc/self/mountinfo` for mounted subvolumes (no root required). When running as root, also runs `btrfs subvolume list -u` to discover unmounted subvolumes and fill in UUID/generation. |
| 4 | Top-level temporary mount | `mkdtemp` for unique path under `/tmp`. |
| 5 | fstab entry format | Detect and match sibling entries on the same filesystem (indentation, option order). |
| 6 | Filesystem labels/UUIDs | Use `lsblk -J` with `LABEL,UUID,FSTYPE` columns instead of `btrfs filesystem show`. |
| 7 | Quota data source | Read from `/sys/fs/btrfs/<uuid>/qgroups/0_<id>/{referenced,max_referenced,...}` (sysfs, no root required). Fallback: `btrfs qgroup show --raw -re` (text, requires root). |
| 8 | Filesystem usage | Use `nix::sys::statvfs::statvfs()` syscall (matches `df` output, no root). Not `btrfs filesystem df` which shows block group allocation, not actual usage. |

---

## Solution Overview

### Scope

**Single crate** (not a workspace): `btrfs-mgr`. Binary target only.

**Modules created:**

| Module path | Purpose |
|---|---|
| `src/main.rs` | Entry point, arg parsing, ratatui init, event loop |
| `src/app.rs` | `AppState`, `Message` enum, `Command` enum, `update()` |
| `src/model.rs` | Domain types: `Filesystem`, `Subvolume`, `QuotaInfo`, `ScrubInfo`, `CompStats`, etc. |
| `src/screens/mod.rs` | `Screen` enum, dispatch to render/handle_key |
| `src/screens/dashboard.rs` | FR-1 dashboard rendering with status column and context-sensitive keys |
| `src/screens/change_quota.rs` | FR-2 quota change form with size parsing utility |
| `src/screens/create_subvol.rs` | FR-3 multi-step creation wizard |
| `src/screens/unmount_subvol.rs` | FR-4 confirmation dialog before unmounting + fstab comment-out |
| `src/screens/purge_subvol.rs` | Permanent deletion with type-name confirmation |
| `src/screens/mount_subvol.rs` | Mount an unmounted subvolume with path input and compression toggle |
| `src/screens/compression.rs` | FR-6 compsize results (placeholder) |
| `src/screens/health.rs` | FR-7 scrub + device errors (placeholder) |
| `src/btrfs/mod.rs` | `BtrfsRunner` struct, command dispatch, data loading and merging |
| `src/btrfs/types.rs` | Serde structs for lsblk JSON; plain structs for MountInfo, SubvolListEntry, FsDfEntry |
| `src/btrfs/parsers.rs` | Text parsers for mountinfo, btrfs version, subvolume list, qgroup show, fs df |
| `src/fstab.rs` | `FstabEditor`: parse, backup, add, comment-out, restore, atomic write; input validation helpers |
| `src/privilege.rs` | `PrivilegeGate`: EUID check, `InternalOp` enum, `execute_op()`, `handle_internal_op()`, `RollbackAction` stack |
| `src/config.rs` | Runtime configuration (env-based defaults) |

**Out of scope:** RAID, balance, defragmentation, send/receive, multi-user quotas, remote management, automated scheduling (per PRD). **Snapshots (FR-5) explicitly deferred** — see Out-of-Scope section.

### Component Interaction Diagram

Rendered at: `/tmp/btrfs-mgr-component.svg`
Source: `/tmp/btrfs-mgr-component.d2`

The TUI event loop drives rendering via screen modules (pure functions over `&AppState`). User actions produce `Message` variants processed by `update()`, which may return `Command` values that spawn async tasks via `BtrfsRunner`. Results flow back through an mpsc channel as result `Message` variants, which `update()` processes to mutate `AppState`. Write operations go through `PrivilegeGate` which executes directly when running as root (the expected mode), or returns an error when not root.

### Data Flow Diagram

Rendered at: `/tmp/btrfs-mgr-dataflow.svg`
Source: `/tmp/btrfs-mgr-dataflow.d2`

Dashboard load sequence: Refresh message -> BtrfsRunner spawns async task -> reads `lsblk -J` (JSON), `/proc/self/mountinfo` (text), sysfs qgroups, and `statvfs` -> when root, also runs `btrfs subvolume list -u` to discover unmounted subvolumes -> merges into `Vec<Filesystem>` -> sends `Message::DataLoaded` via bounded mpsc -> `update()` stores in `AppState` -> next render cycle draws the dashboard.

### Privilege Escalation Model

The original design called for sudo re-exec with terminal state management (suspend raw mode, spawn sudo child, resume). This is **implemented but disabled**. The current approach is simpler:

- The app expects to be launched as `sudo btrfs-mgr`
- `PrivilegeGate::is_root()` checks EUID at runtime
- When root: `execute_op()` runs privileged operations directly in-process
- When not root: `BtrfsRunner::spawn_privileged()` returns an error message `"This operation requires root. Run: sudo btrfs-mgr"`
- `update()` also blocks navigation to privileged screens with a root check (via `#[cfg(not(test))]` guard)
- `TerminalGuard` exists in the codebase for potential future use but is unused
- `--internal-op` argument handling remains wired in `main.rs` for the sudo child process path

### Communication Patterns

| From | To | Pattern | Rationale |
|------|----|---------|-----------|
| Event loop | `update()` | sync fn call (`Message -> Command`) | TEA pattern: synchronous state transitions |
| `update()` | `BtrfsRunner` | `Command` enum dispatched via `tokio::spawn` | Non-blocking: long ops (compsize, scrub) must not freeze UI |
| `BtrfsRunner` tasks | Event loop | `mpsc::Sender<Message>` (bounded, cap 64) | Bounded channel per arch review; back-pressure prevents unbounded growth |
| `BtrfsRunner` | `PrivilegeGate` | Direct `execute_op()` call (when root) or error return (when not root) | No sudo re-exec in current implementation |
| `PrivilegeGate` | `FstabEditor` | Direct function calls inside `execute_op()` | Both run in the same process (already root) |
| `FstabEditor` | `/etc/fstab` | `std::fs` sync read/write + rename | Atomic write; runs inside root process |
| Screen modules | `AppState` | `&AppState` (read-only borrow) | Pure rendering: screens never mutate state |

---

## Trait and Struct Definitions

### Module: `src/model.rs`

#### `Filesystem` (struct)

```rust
/// A btrfs filesystem spanning one device, containing subvolumes.
#[derive(Debug, Clone)]
pub struct Filesystem {
    pub label: String,
    pub uuid: String,
    pub device_path: String,
    pub device_model: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub subvolumes: Vec<Subvolume>,
    /// Any mount point on this filesystem (used for btrfs commands).
    pub any_mount_point: PathBuf,
}
```

#### `Subvolume` (struct)

```rust
/// A btrfs subvolume with its quota and mount information.
#[derive(Debug, Clone)]
pub struct Subvolume {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub mount_point: Option<PathBuf>,
    pub is_mounted: bool,
    pub is_snapshot: bool,
    pub is_readonly: bool,
    pub parent_uuid: Option<String>,
    pub uuid: String,
    pub generation: u64,
    pub quota: QuotaInfo,
    /// Compression algorithm and level (e.g. "zstd:3"), None if not compressed.
    pub compress: Option<String>,
    /// Filesystem UUID this subvolume belongs to.
    pub fs_uuid: String,
}
```

#### `QuotaInfo` (struct)

```rust
/// Quota (qgroup) information for a subvolume.
#[derive(Debug, Clone, Default)]
pub struct QuotaInfo {
    pub qgroup_id: String,
    pub referenced: u64,
    pub exclusive: u64,
    pub max_referenced: Option<u64>,
    pub max_exclusive: Option<u64>,
}
```

#### `ScrubInfo` (struct)

```rust
/// Parsed scrub status for a filesystem.
#[derive(Debug, Clone)]
pub struct ScrubInfo {
    pub status: ScrubStatus,
    pub started: Option<String>,
    pub finished: Option<String>,
    pub duration_secs: Option<u64>,
    pub total_bytes_scrubbed: u64,
    pub errors: u64,
    pub rate_bytes_per_sec: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScrubStatus {
    Idle,
    Running,
    Finished,
    Aborted,
    Unknown(String),
}
```

#### `DeviceStats` (struct)

```rust
/// Device error counters from `btrfs device stats --format json`.
#[derive(Debug, Clone, Default)]
pub struct DeviceStats {
    pub device: String,
    pub write_io_errs: u64,
    pub read_io_errs: u64,
    pub flush_io_errs: u64,
    pub corruption_errs: u64,
    pub generation_errs: u64,
}
```

#### `CompStats` (struct)

```rust
/// Compression statistics from `compsize` for a single mount point.
#[derive(Debug, Clone)]
pub struct CompStats {
    pub disk_usage: u64,
    pub uncompressed: u64,
    pub referenced: u64,
    pub compression_ratio: f64,
    pub compression_type: String,
}
```

#### `FstabEntry` (struct)

```rust
/// A parsed entry from /etc/fstab (the six-field data line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstabEntry {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    pub options: String,
    pub dump: u32,
    pub pass: u32,
}
```

### Module: `src/app.rs`

#### `AppState` (struct)

```rust
/// Central application state, owned by the event loop.
#[derive(Debug)]
pub struct AppState {
    pub active_screen: Screen,
    pub previous_screen: Option<Screen>,
    pub filesystems: Vec<Filesystem>,
    pub selected_fs_idx: usize,
    pub selected_sv_idx: usize,
    pub loading: bool,
    pub error_message: Option<String>,
    pub status_message: Option<String>,

    // Screen-specific transient state
    pub quota_input: String,
    pub create_wizard: CreateWizardState,
    pub snapshot_list: Vec<Subvolume>,
    pub comp_stats: HashMap<PathBuf, CompStats>,
    pub comp_loading: HashSet<PathBuf>,
    pub scrub_info: HashMap<String, ScrubInfo>,
    pub device_stats: HashMap<String, DeviceStats>,
    pub confirm_action: Option<ConfirmAction>,

    // Purge screen — typed name confirmation
    pub purge_input: String,

    // Mount screen — mount point text input and compression toggle
    pub mount_input: String,
    pub mount_compress: bool,

    // Config
    pub config: AppConfig,
}
```

#### `CreateWizardState` (struct)

```rust
/// State for the multi-step subvolume creation wizard (FR-3).
#[derive(Debug, Clone, Default)]
pub struct CreateWizardState {
    pub step: CreateWizardStep,
    pub name: String,
    pub mount_point: String,
    pub quota: String,
    pub target_fs_idx: usize,
    pub compress: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CreateWizardStep {
    #[default]
    Name,
    MountPoint,
    Quota,
    TargetFilesystem,
    Compression,
    Confirm,
}
```

#### `ConfirmAction` (enum)

```rust
/// Actions that require explicit user confirmation before execution.
#[derive(Debug, Clone)]
pub enum ConfirmAction {
    UnmountSubvolume {
        fs_uuid: String,
        subvol_name: String,
        mount_point: PathBuf,
        usage_bytes: u64,
    },
    DeleteSnapshot {
        fs_uuid: String,
        snapshot_name: String,
        exclusive_bytes: u64,
    },
    PurgeSubvolume {
        subvol_id: u64,
        subvol_name: String,
        any_mount_point: PathBuf,
        usage_bytes: u64,
        fs_device: String,
    },
    SetQuotaBelowUsage {
        fs_uuid: String,
        qgroup_id: String,
        current_usage: u64,
        new_limit: u64,
    },
}
```

#### `Message` (enum)

```rust
/// All messages that flow through the TEA update loop.
#[derive(Debug)]
pub enum Message {
    // -- Input events --
    KeyPress(KeyEvent),
    Tick,

    // -- Navigation --
    Navigate(NavDirection),  // Up, Down, NextFs, PrevFs
    ChangeScreen(Screen),
    GoBack,

    // -- Data loading --
    Refresh,
    DataLoaded(Result<Vec<Filesystem>, String>),
    SnapshotsLoaded(Result<Vec<Subvolume>, String>),
    CompStatsLoaded {
        mount_point: PathBuf,
        result: Result<CompStats, String>,
    },
    ScrubStatusLoaded {
        fs_uuid: String,
        result: Result<ScrubInfo, String>,
    },
    DeviceStatsLoaded {
        fs_uuid: String,
        result: Result<DeviceStats, String>,
    },

    // -- Privileged operation results --
    QuotaChanged(Result<(), String>),
    SubvolCreated(Result<(), String>),
    SubvolUnmounted(Result<(), String>),
    SubvolPurged(Result<(), String>),
    SubvolMounted(Result<(), String>),
    SnapshotCreated(Result<String, String>),
    SnapshotDeleted(Result<(), String>),
    ScrubStarted(Result<(), String>),

    // -- UI state --
    Confirm(bool),
    ClearError,
    ClearStatus,

    // -- Quota screen --
    QuotaInputChanged(String),
    QuotaSubmit,

    // -- Purge-subvolume screen --
    PurgeInputChanged(String),
    PurgeSubmit,

    // -- Mount-subvolume screen --
    MountInputChanged(String),
    MountToggleCompress,
    MountSubmit,

    // -- Generic error display --
    SetError(String),

    // -- Create-subvolume wizard --
    WizardNext,
    WizardBack,
    WizardInput(CreateWizardState),
}
```

#### `Command` (enum)

```rust
/// Side effects returned by update() to be executed by the event loop.
#[derive(Debug)]
pub enum Command {
    None,
    Batch(Vec<Command>),
    LoadData,
    LoadSnapshots { mount_point: PathBuf },
    LoadCompStats { mount_point: PathBuf },
    LoadScrubStatus { mount_point: PathBuf, fs_uuid: String },
    LoadDeviceStats { mount_point: PathBuf, fs_uuid: String },
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        limit: Option<u64>,
    },
    CreateSubvolume {
        fs_uuid: String,
        fs_mount: PathBuf,
        name: String,
        mount_point: PathBuf,
        quota: Option<u64>,
        compress: bool,
    },
    UnmountSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
    },
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },
    MountSubvolume {
        device_path: PathBuf,
        subvol_name: String,
        mount_point: PathBuf,
        compress: bool,
    },
    CreateSnapshot {
        source_mount: PathBuf,
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    DeleteSnapshot {
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    StartScrub { mount_point: PathBuf, fs_uuid: String },
    Quit,
}
```

#### `update` (function signature)

```rust
/// TEA update function: processes a message and returns a command to execute.
pub fn update(state: &mut AppState, msg: Message) -> Command
```

### Module: `src/screens/mod.rs`

#### `Screen` (enum)

```rust
/// All screens in the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    Dashboard,
    ChangeQuota,
    CreateSubvolume,
    UnmountSubvolume,
    PurgeSubvolume,
    MountSubvolume,
    Snapshots,
    Compression,
    Health,
}
```

Screen dispatch uses free functions per module (`dashboard::render()`, `dashboard::handle_key()`, etc.) matched on the `Screen` enum. No trait is used — all screens are known at compile time.

### Module: `src/btrfs/mod.rs`

#### `BtrfsRunner` (struct)

```rust
/// Executes btrfs and related commands as async tasks, sending results via channel.
pub struct BtrfsRunner {
    tx: mpsc::Sender<Message>,  // bounded channel, capacity 64
    config: AppConfig,
}

impl BtrfsRunner {
    pub fn new(tx: mpsc::Sender<Message>, config: AppConfig) -> Self;

    /// Execute a Command by spawning appropriate async tasks.
    pub fn execute(&self, cmd: Command);
}
```

The `BtrfsRunner` does not use a trait because there is exactly one implementation and no need for mocking. The bounded channel (capacity 64) prevents unbounded memory growth per arch review condition #2.

Privileged commands are dispatched via `spawn_privileged()`, which checks `PrivilegeGate::is_root()`:
- When root: calls `PrivilegeGate::execute_op()` directly, passing the fstab path from config
- When not root: returns an `OpResult` with `success: false` and an error message

### Module: `src/btrfs/types.rs`

#### lsblk JSON deserialization (only JSON source — all btrfs commands use text/sysfs)

```rust
#[derive(Debug, Deserialize)]
pub struct LsblkOutput {
    pub blockdevices: Vec<LsblkDevice>,
}

#[derive(Debug, Deserialize)]
pub struct LsblkDevice {
    pub name: String,
    pub model: Option<String>,
    pub size: Option<String>,
    #[serde(rename = "type")]
    pub device_type: String,
    pub mountpoints: Option<Vec<Option<String>>>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub fstype: Option<String>,
    pub children: Option<Vec<LsblkDevice>>,
}
```

#### Parsed data types (populated from text parsing / sysfs, NOT JSON)

```rust
/// A parsed line from /proc/self/mountinfo (btrfs entries only).
pub struct MountInfo {
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub device: String,
    pub subvol_path: Option<String>,   // from subvol= in super_options
    pub subvol_id: Option<u64>,        // from subvolid= in super_options
    pub compress: Option<String>,      // from compress= in super_options (e.g. "zstd:3")
    pub super_options: String,
}

/// Parsed entry from `btrfs subvolume list -u <mount_point>` text output.
pub struct SubvolListEntry {
    pub id: u64,
    pub generation: u64,
    pub top_level_id: u64,
    pub uuid: String,
    pub path: String,
}

/// One block group type/profile row parsed from `btrfs filesystem df --raw` text.
pub struct FsDfEntry {
    pub bg_type: String,
    pub bg_profile: String,
    pub bg_used: u64,
    pub bg_total: u64,
}

/// Device stats deserialization (JSON — used by health screen).
#[derive(Debug, Deserialize)]
pub struct DeviceStatsOutput {
    pub device_stats: Vec<DeviceStatsEntry>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceStatsEntry {
    pub device: String,
    pub write_io_errs: u64,
    pub read_io_errs: u64,
    pub flush_io_errs: u64,
    pub corruption_errs: u64,
    pub generation_errs: u64,
}
```

### Module: `src/btrfs/parsers.rs`

```rust
/// Parse /proc/self/mountinfo, returning only btrfs entries.
pub fn parse_mountinfo(content: &str) -> Vec<MountInfo>;

/// Parse `btrfs subvolume list -u` text output into SubvolListEntry items.
pub fn parse_subvolume_list(output: &str) -> Vec<SubvolListEntry>;

/// Parse `btrfs qgroup show --raw -re` text output.
pub fn parse_qgroup_show(output: &str) -> Vec<QgroupInfo>;

/// Parse `btrfs filesystem df --raw` text output.
pub fn parse_fs_df_raw(output: &str) -> Vec<FsDfEntry>;

/// Check btrfs-progs version from `btrfs --version` output.
pub fn parse_btrfs_version(output: &str) -> Result<(u32, u32), ParseError>;
```

### Module: `src/fstab.rs`

#### `FstabEditor` (struct)

```rust
/// Read, modify, and atomically write /etc/fstab with backup.
pub struct FstabEditor {
    path: PathBuf,
    lines: Vec<FstabLine>,
}

/// A line in fstab: either a parsed entry, a comment, or blank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FstabLine {
    Entry(FstabEntry),
    Comment(String),
    Blank,
}

impl FstabEditor {
    /// Read and parse fstab from the given path.
    pub fn load(path: &Path) -> Result<Self, FstabError>;

    /// Create a timestamped backup of the current fstab.
    pub fn backup(&self) -> Result<PathBuf, FstabError>;

    /// Add an entry, formatted to match sibling entries with the same UUID.
    pub fn add_entry(&mut self, entry: FstabEntry) -> Result<(), FstabError>;

    /// Comment out (soft-remove) an entry by mount point, prefixing with `#REMOVED# `.
    pub fn comment_out(&mut self, mount_point: &str) -> Result<(), FstabError>;

    /// Atomically write fstab: write to .new.<pid>, then rename.
    pub fn save(&self) -> Result<(), FstabError>;

    /// Find active entries matching a filesystem UUID.
    pub fn find_by_uuid(&self, uuid: &str) -> Vec<&FstabEntry>;

    /// Find the first soft-removed entry whose subvol= option matches the subvolume name.
    pub fn find_commented_by_subvol_name(&self, name: &str) -> Option<FstabEntry>;

    /// Restore (uncomment) a previously soft-removed entry for the given mount point.
    pub fn restore_entry(&mut self, mount_point: &str) -> Result<(), FstabError>;
}
```

#### Input validation helpers (pub(crate))

```rust
/// Validate that a path is absolute and exists.
pub fn validate_mount_path(path: &Path) -> Result<(), String>;

/// Validate a subvolume name (no slashes, not empty, no control chars).
pub fn validate_subvol_name(name: &str) -> Result<(), String>;

/// Validate a UUID string format.
pub fn validate_uuid(uuid: &str) -> Result<(), String>;
```

### Module: `src/privilege.rs`

#### `PrivilegeGate` (struct)

```rust
/// Manages privilege checking and operation execution.
pub struct PrivilegeGate;

impl PrivilegeGate {
    /// Check if currently running as root (EUID == 0).
    pub fn is_root() -> bool;

    /// Execute an internal op directly (called when already root).
    pub fn execute_op(op: InternalOp, fstab_path: &Path) -> OpResult;

    /// Called from main() when --internal-op is present.
    /// Runs the operation and exits.
    pub fn handle_internal_op(args: &[String]) -> !;
}
```

#### `InternalOp` (enum)

```rust
/// Operations that can be executed as root via --internal-op.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InternalOp {
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        limit: Option<u64>,
    },
    CreateSubvolume {
        fs_uuid: String,
        fs_mount: PathBuf,
        name: String,
        mount_point: PathBuf,
        quota: Option<u64>,
        compress: bool,
    },
    #[serde(rename = "RemoveSubvolume")]
    UnmountSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
    },
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },
    MountSubvolume {
        device_path: PathBuf,
        subvol_name: String,
        mount_point: PathBuf,
        compress: bool,
    },
    CreateSnapshot {
        source_mount: PathBuf,
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    DeleteSnapshot {
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    StartScrub {
        mount_point: PathBuf,
    },
}
```

Each `InternalOp` variant has a `validate()` method that checks all fields (paths exist, names are valid, UUIDs are well-formed) before any system call is made.

#### `OpResult` (struct)

```rust
/// Result from a privileged operation, serialised as JSON on stdout by the child.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpResult {
    pub success: bool,
    pub message: String,
    pub data: Option<String>,
}
```

#### `RollbackAction` (enum)

```rust
/// A single undo step for multi-step CreateSubvolume.
enum RollbackAction {
    Unmount(PathBuf),
    RemoveDir(PathBuf),
    DeleteSubvolume(PathBuf),
    DeleteSubvolRemount { fs_mount: PathBuf, subvol_name: String },
    UndoFstabEntry { fstab_path: PathBuf, mount_point: String },
}
```

#### `TerminalGuard` (struct — exists but unused)

```rust
/// Disables raw mode and leaves the alternate screen when dropped.
/// Created before spawning sudo; restores terminal on drop.
/// Currently unused — kept for potential future sudo re-exec support.
struct TerminalGuard { restored: bool }
```

### Module: `src/config.rs`

```rust
/// Runtime configuration with env-based defaults.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub fstab_path: PathBuf,          // Default: /etc/fstab. Env: BTRFS_MGR_FSTAB_PATH.
    pub tick_rate_ms: u64,            // Default: 250. Env: BTRFS_MGR_TICK_MS.
    pub cmd_timeout_secs: u64,        // Default: 30. Env: BTRFS_MGR_CMD_TIMEOUT.
    pub compsize_timeout_secs: u64,   // Default: 120. Env: BTRFS_MGR_COMPSIZE_TIMEOUT.
    pub scrub_poll_secs: u64,         // Default: 2. Env: BTRFS_MGR_SCRUB_POLL.
    pub username: String,             // Detected from $USER. Env: BTRFS_MGR_USER.
    pub home_dir: PathBuf,            // Detected from $HOME.
    pub min_btrfs_version: (u32, u32),// Compile-time constant: (6, 1).
}

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError>;
}
```

### Error Types

#### `src/btrfs/mod.rs`

```rust
#[derive(Debug, thiserror::Error)]
pub enum BtrfsError {
    #[error("btrfs command failed: {cmd} — {stderr}")]
    CommandFailed { cmd: String, stderr: String },
    #[error("failed to parse btrfs output: {context} — {detail}")]
    ParseError { context: String, detail: String },
    #[error("btrfs-progs version {found_major}.{found_minor} is below minimum {min_major}.{min_minor}")]
    VersionTooOld { found_major: u32, found_minor: u32, min_major: u32, min_minor: u32 },
    #[error("command not found: {0}")]
    NotFound(String),
    #[error("command timed out after {timeout_secs}s: {cmd}")]
    Timeout { cmd: String, timeout_secs: u64 },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
```

#### `src/fstab.rs`

```rust
#[derive(Debug, thiserror::Error)]
pub enum FstabError {
    #[error("failed to read fstab at {path}: {source}")]
    ReadFailed { path: PathBuf, source: std::io::Error },
    #[error("failed to write fstab: {0}")]
    WriteFailed(std::io::Error),
    #[error("failed to create backup: {0}")]
    BackupFailed(std::io::Error),
    #[error("entry not found for mount point: {0}")]
    EntryNotFound(String),
    #[error("duplicate mount point: {0}")]
    DuplicateEntry(String),
    #[error("failed to parse fstab line {line_num}: {detail}")]
    ParseError { line_num: usize, detail: String },
}
```

#### `src/privilege.rs`

```rust
#[derive(Debug, thiserror::Error)]
pub enum PrivilegeError {
    #[error("sudo authentication failed")]
    AuthFailed,
    #[error("sudo command not found")]
    SudoNotFound,
    #[error("privileged operation failed: {0}")]
    OpFailed(String),
    #[error("failed to serialize/deserialize operation: {0}")]
    SerdeError(String),
    #[error("terminal state error: {0}")]
    TerminalError(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
```

---

## Cross-Cutting Concerns

### Error Propagation

Error types are module-local (`BtrfsError`, `FstabError`, `PrivilegeError`). They do NOT propagate across module boundaries. Instead, all errors are converted to `String` at the boundary where they become `Message` variants (`Message::DataLoaded(Result<..., String>)`, etc.). This is intentional: the TUI only needs the human-readable error message for display. The `Display` impl on each error type provides that message.

In `main.rs`, `color_eyre::Result` is used for setup/teardown errors (terminal init, config load, version check). These are fatal and print to stderr before exit.

### Tracing

No `tracing` crate. This is a TUI application; log output would interfere with the terminal. Errors are displayed in the TUI status bar. For debugging during development, use `BTRFS_MGR_LOG=1` env var to write to a log file via `tracing-appender` if needed (future polish, not core).

Instead, key state transitions are reported via the status bar:
- `info` level: "Loading filesystem data...", "Quota updated successfully.", "Subvolume created successfully."
- `warn` level: "Quota limit 200G is below current usage 250G", "Cannot unmount: this is the last mounted subvolume"
- `error` level: "Failed to load data: btrfs command timed out", "This operation requires root. Run: sudo btrfs-mgr"

### Configuration

All config via environment variables (see `AppConfig` struct above). No config file. CLI args are limited to:
- `--internal-op <base64-json>` — used by sudo re-exec (not user-facing)
- `--version` — print version and exit
- `--help` — print help and exit

Argument parsing: `std::env::args()` with manual matching (3 flags, no need for `clap`).

### Serialization

- `serde::Deserialize` on `LsblkOutput`/`LsblkDevice` for `lsblk -J` JSON parsing (the only JSON data source for external commands)
- `serde::Deserialize` on `DeviceStatsOutput`/`DeviceStatsEntry` for `btrfs device stats --format json` (health screen, Phase 4)
- `serde::{Serialize, Deserialize}` on `InternalOp` and `OpResult` for sudo re-exec communication
- All other data (mountinfo, qgroups, subvolume list, fs df) uses text parsing or sysfs reads — no serde

### Initialization / Wiring (main.rs startup sequence)

```
1. color_eyre::install()
2. Check for --internal-op flag → PrivilegeGate::handle_internal_op() (exits)
3. Parse remaining flags: --version, --help (exit on match), reject unknowns
4. AppConfig::from_env()
5. Check btrfs-progs version (spawn `btrfs --version`, parse, compare)
6. ratatui::init() → Terminal
7. Create mpsc::channel(64) — bounded, capacity 64
8. Create BtrfsRunner with tx clone and config
9. Create AppState::new(config)
10. Execute Command::LoadData (initial dashboard load), set loading=true
11. Enter event loop: tokio::select! on EventStream + rx + tick_interval
12. On exit: ratatui::restore()
```

The event loop processes three sources:
- **Tick interval** (configurable, default 250ms): drives spinner animations
- **Keyboard/terminal events** from crossterm `EventStream`
- **Background results** from the mpsc channel receiver

---

## Key Metrics

| Metric | Estimate | Notes |
|--------|----------|-------|
| Computational complexity | O(S) per refresh where S = number of subvolumes | 1 JSON parse (lsblk) + mountinfo text parse + sysfs reads + statvfs calls + optional `btrfs subvolume list` merge. S is typically < 20. |
| Memory per entity | ~500 bytes per Subvolume, ~200 bytes per Filesystem | At 2 filesystems, 10 subvolumes: ~7 KB. Negligible. |
| Concurrency topology | 1 event loop task + N spawned command tasks (N = 1-3 concurrent) | No shared mutable state. All communication via mpsc channel. |
| Critical path latency (dashboard load) | ~50-100ms | 1 subprocess (lsblk) + file reads (mountinfo, sysfs) + statvfs syscalls + optional `btrfs subvolume list`. |
| Privilege escalation latency | N/A (direct execution when root) | No sudo re-exec in current implementation. Operations execute in-process. |
| compsize scan | 2-60s depending on subvolume size | Background task with progress indicator. Not on critical path. |

---

## High-Risk Components

| Component | Risk | Severity | Mitigation |
|-----------|------|----------|------------|
| fstab atomic write | `rename()` across filesystems fails (`EXDEV`). `/etc/fstab.new.<pid>` must be on same filesystem as `/etc/fstab`. | Medium | Write temp file in `/etc/` (same directory), not `/tmp/`. This guarantees same filesystem. |
| Create subvolume rollback | Multi-step operation (mkdir, mount top-level, create subvol, set quota, unmount, fstab, mount, chown) — failure at any step requires unwinding. | High | Implemented as a sequence of steps with a `Vec<RollbackAction>` stack. Each successful step pushes its undo. On failure, pop and execute all rollback actions in reverse order. `RollbackAction` variants: `Unmount`, `RemoveDir`, `DeleteSubvolume`, `DeleteSubvolRemount`, `UndoFstabEntry`. |
| sysfs qgroup path stability | `/sys/fs/btrfs/<uuid>/qgroups/` layout is kernel-internal, not a stable ABI | Low | Confirmed present on kernel 6.x. Fallback: if sysfs unreadable, dashboard shows "-" for quota columns. |
| Konsole ANSI color rendering | ANSI palette color 8 (DarkGray) causes glyph-width bugs in Konsole | Resolved | All colors use true-color RGB values (`Color::Rgb(80, 80, 80)`) instead of named ANSI colors. |
| Scrub status text parsing | No JSON support; format may change between versions | Low | Parse conservatively: match known keys, skip unknown lines. |
| InternalOp field validation | Untrusted input from serialised JSON could contain path traversal or injection | Medium | `InternalOp::validate()` checks all fields (paths exist, names contain no slashes or control chars, UUIDs match hex format) before any system call. All subprocess args passed via `Command::arg()`, never shell-interpolated. |

---

## Implementation Plan

### Phase 1: Skeleton and Dashboard (read-only) — COMPLETE

**Complexity**: 6/10

**Files created**: `Cargo.toml`, `src/main.rs`, `src/app.rs`, `src/model.rs`, `src/config.rs`, `src/screens/mod.rs`, `src/screens/dashboard.rs`, `src/btrfs/mod.rs`, `src/btrfs/types.rs`, `src/btrfs/parsers.rs`

**Implemented**:
- `Cargo.toml` with dependencies: `ratatui 0.30`, `crossterm 0.28`, `tokio` (full), `color-eyre 0.6`, `serde` + `serde_json`, `chrono`, `nix` (features: user, fs), `thiserror`, `futures`
- `AppConfig::from_env()` — env-based configuration
- `model.rs` — all domain structs (`Filesystem`, `Subvolume` with `compress` field, `QuotaInfo`, etc.)
- `btrfs/types.rs` — `LsblkOutput`/`LsblkDevice` (serde JSON), `MountInfo` (plain struct from mountinfo parser)
- `btrfs/parsers.rs` — `parse_btrfs_version()`, `parse_mountinfo()`, `parse_qgroup_show()`, `parse_fs_df_raw()`
- `btrfs/mod.rs` — `BtrfsRunner` with bounded mpsc channel (cap 64), `LoadData` command: `lsblk -J` + `/proc/self/mountinfo` + sysfs qgroups + `statvfs` — all non-root. Device model inherited from parent disk in lsblk tree.
- `app.rs` — `AppState`, `Message` (with `Navigate(NavDirection)` for Up/Down/NextFs/PrevFs), `Command`, `update()` — 'q' quits on dashboard, GoBack on other screens
- `screens/mod.rs` — `Screen` enum, dispatch
- `screens/dashboard.rs` — filesystem sections with usage bar (background-colored spaces, no Gauge widget), subvolume table (Mount, Used, Limit, Use%, Compr), Tab/Shift+Tab filesystem switching, color-coded usage %, path shortening (`~/`), true-color RGB styling (no ANSI DarkGray — Konsole bug)
- `main.rs` — startup sequence, event loop with `tokio::select!`, version check
- 123 unit tests

**Exit criteria**: PASSED. `cargo build`, `cargo clippy -- -D warnings`, `cargo test` (123 pass), `cargo fmt --check` all clean. Dashboard shows real data on 2-SSD btrfs system with quota data from sysfs.

---

### Phase 2: Privilege Gate and fstab Editor — COMPLETE

**Complexity**: 7/10

**Files created**: `src/privilege.rs`, `src/fstab.rs`
**Files modified**: `src/main.rs`, `src/app.rs`, `src/btrfs/mod.rs`

**Implemented**:
- `privilege.rs` — `PrivilegeGate` with `is_root()`, `InternalOp` enum with serde (including `#[serde(rename)]` for backward compat), `OpResult`, `execute_op()`, `handle_internal_op()`, `RollbackAction` enum and rollback execution, `TerminalGuard` (exists but unused), field validation on all `InternalOp` variants
- `fstab.rs` — `FstabEditor` with `load()`, `backup()`, `add_entry()`, `comment_out()`, `restore_entry()`, `save()`, `find_by_uuid()`, `find_commented_by_subvol_name()`, `detect_format_for_entry()`, `FstabLine`, `FstabFormat`, `FstabEntry` (without `raw_line`/`is_commented` — clean struct), input validation helpers (`validate_mount_path`, `validate_subvol_name`, `validate_uuid`)
- `main.rs` — `--internal-op` detection before TUI init, calls `handle_internal_op()` which exits
- `BtrfsRunner` — `spawn_privileged()` dispatches via `PrivilegeGate::execute_op()` when root, returns error when not root
- Unit tests for fstab parsing, entry addition, comment-out, format detection, `InternalOp` serialization

**Implementation note**: Sudo re-exec with terminal suspend/resume was designed but is disabled. The app requires `sudo btrfs-mgr` to run. When not root, privileged operations show "This operation requires root. Run: sudo btrfs-mgr" in the error bar. `update()` also blocks navigation to privileged screens with a compile-time guarded root check.

**Exit criteria**: PASSED. `cargo build` succeeds. Fstab tests pass. `--internal-op` with JSON payload executes operations and returns `OpResult` JSON. Privileged operations work when run as root.

---

### Phase 3: Core Operations (FR-2, FR-3, FR-4, Unmount/Mount/Purge lifecycle) — COMPLETE

**Complexity**: 7/10

**Files created**: `src/screens/change_quota.rs`, `src/screens/create_subvol.rs`, `src/screens/unmount_subvol.rs`, `src/screens/purge_subvol.rs`, `src/screens/mount_subvol.rs`
**Files modified**: `src/app.rs`, `src/btrfs/mod.rs`, `src/btrfs/types.rs`, `src/btrfs/parsers.rs`, `src/screens/mod.rs`, `src/screens/dashboard.rs`

**Implemented**:
- `change_quota.rs` — render current quota info (subvolume name, qgroup ID, used, limit, usage %), text input for new limit with live size parsing feedback, warn if below usage, submit with Enter. `parse_size()` utility accepts human-readable sizes (500G, 1.5T, etc.) and is reused by other screens.
- `create_subvol.rs` — multi-step wizard with `CreateWizardStep` progression (Name -> MountPoint -> Quota -> TargetFilesystem -> Compression -> Confirm), validation at each step, filesystem selection, compression default detection from siblings.
- `unmount_subvol.rs` — confirmation screen showing subvolume name, mount point, and usage. Y/N/Enter/Esc confirmation. Guard: cannot unmount the last mounted subvolume on a filesystem. Executes unmount + fstab comment-out.
- `purge_subvol.rs` — destructive deletion with type-name confirmation. Red-bordered UI. User must type the exact subvolume name; text turns green on match, stays red otherwise. Enter only fires when input matches exactly. Guard: cannot purge a mounted subvolume.
- `mount_subvol.rs` — mount point path input (pre-filled from commented fstab entry if available), Tab-toggle compression (defaults from subvol's previous compress setting), validation (must be absolute path). Guard: cannot mount an already-mounted subvolume.
- `dashboard.rs` — status column (green filled circle for mounted, gray empty circle for unmounted), context-sensitive help bar (mounted: `e=quota d=unmount`, unmounted: `m=mount p=purge`). When root, shows all subvolumes (mounted + unmounted) via `btrfs subvolume list`.
- `app.rs` — `AppState` extended with `purge_input`, `mount_input`, `mount_compress` fields. New Message variants: `SubvolUnmounted`, `SubvolPurged`, `SubvolMounted`, `PurgeInputChanged`, `PurgeSubmit`, `MountInputChanged`, `MountToggleCompress`, `MountSubmit`, `SetError`. New ConfirmAction variants: `UnmountSubvolume`, `PurgeSubvolume`. Screen initialization logic in `ChangeScreen` handler. Per-screen guards (last-mounted, already-mounted, not-mounted). Quota below-usage double-enter confirmation via `SetQuotaBelowUsage`.
- `btrfs/mod.rs` — `UnmountSubvolume`, `PurgeSubvolume`, `MountSubvolume` command execution via `spawn_privileged()`. Two-tier data loading: mountinfo-only for non-root, `btrfs subvolume list -u` merge for root.
- `btrfs/types.rs` — `SubvolListEntry` struct for `btrfs subvolume list -u` output.
- `btrfs/parsers.rs` — `parse_subvolume_list()` parser.

**Exit criteria**: PASSED. All operations work end-to-end on a test btrfs filesystem when run as root. Quota change, subvolume creation with fstab entry, unmount + fstab comment-out, purge (permanent delete), and mount + fstab restore all function correctly.

---

### Phase 4: Health Screen (FR-7)

**Complexity**: 5/10

**Files**:
- `create: src/screens/health.rs`
- `modify: src/app.rs` (add health-specific messages and state management)
- `modify: src/btrfs/mod.rs` (add scrub and device stats command execution)
- `modify: src/btrfs/parsers.rs` (add `parse_scrub_status()`)

**Implement**:
- `health.rs` — display scrub info (status, started, duration, bytes scrubbed, error count, rate), device stats (per-device error counters), start scrub action
- `parsers.rs` — `parse_scrub_status()` for `btrfs scrub status` text output
- `btrfs/mod.rs` — `LoadScrubStatus`, `LoadDeviceStats`, `StartScrub` command execution. Scrub polling: `tokio::time::interval` that sends `LoadScrubStatus` periodically while a scrub is running.
- Wire the `Snapshots` placeholder screen entry in Screen enum (deferred to future if ever needed)

**Exit criteria**: `cargo build` succeeds. Health screen shows scrub status and device stats. Start scrub works.

---

### Phase 5: Compression Stats and Polish (FR-6, NFR-6)

**Complexity**: 4/10

**Files**:
- `create: src/screens/compression.rs`
- `modify: src/btrfs/parsers.rs` (add `parse_compsize()`)
- `modify: src/btrfs/mod.rs` (add `LoadCompStats` execution)
- `modify: src/app.rs` (add comp stats state and messages)
- `modify: src/screens/dashboard.rs` (polish: handle edge cases, empty states)

**Implement**:
- `compression.rs` — table of per-subvolume compression stats, loading indicator, "compsize not found" hint
- `parsers.rs` — `parse_compsize()` text parser
- `btrfs/mod.rs` — spawn `compsize` with configurable timeout, detect `ENOENT`
- Polish: human-readable error messages (NFR-6), empty filesystem handling, single-filesystem shortcut (skip selection), path shortening (`~/` prefix)
- Edge cases: no mounted btrfs filesystems, compsize not installed, scrub already running

**Exit criteria**: `cargo build` succeeds. Compression screen shows stats or appropriate messages. All NFR-6 error messages are human-readable.

---

## Out-of-Scope Improvements

> Valid improvements intentionally deferred. Reference for future tasks.

- **Snapshots (FR-5)**: Explicitly deferred. The `CreateSnapshot`, `DeleteSnapshot` variants exist in `InternalOp`, `Command`, and `Message` enums but are not wired to any screen. `ConfirmAction::DeleteSnapshot` exists but is unreachable. The `Snapshots` screen variant renders a placeholder. May be implemented in a future release.
- **Sudo re-exec with terminal handoff**: Implemented in `TerminalGuard` and `PrivilegeGate` but disabled. The app currently requires `sudo btrfs-mgr`. May be re-enabled if a non-root workflow is desired.
- **Log file for debugging**: `BTRFS_MGR_LOG=<path>` with `tracing-appender`. Deferred: not needed for normal operation.
- **Mouse support**: crossterm supports mouse events. Deferred: keyboard-only per PRD.
- **Config file** (TOML/YAML): Deferred: env vars sufficient for a personal tool.
- **`btrfs filesystem show` parsing**: Replaced by `lsblk -J`. Only needed if lsblk is unavailable (unlikely).
- **Async scrub output streaming**: Currently polling. Could stream `scrub start -B` stdout. Deferred: polling at 2s is adequate.
- **Integration test harness**: Loopback btrfs filesystem for CI testing. Deferred: manual testing on real system for initial release.

---

## Decision Confidence Table

| # | Decision | Options Considered | Chosen | Score | Justification |
|---|----------|--------------------|--------|-------|---------------|
| 1 | TEA (Elm Architecture) pattern | TEA vs tui-realm vs ad-hoc | TEA | 9/10 | Officially documented ratatui pattern. Maps 1:1 to PRD screen structure. |
| 2 | Single crate | Single crate vs workspace | Single crate | 10/10 | User-resolved. No second consumer. Eliminates workspace overhead. |
| 3 | Text parsing + sysfs for btrfs data | JSON vs text parsing vs sysfs | **Text/sysfs (JSON does not exist in btrfs-progs v6.6)** | 9/10 | Discovered during implementation: `--format json` is not available. `/proc/self/mountinfo` + sysfs qgroups + `statvfs` provide all data without root. |
| 4 | `lsblk -J` for labels/UUIDs | lsblk vs `btrfs filesystem show` text parse | lsblk | 9/10 | User-resolved. One JSON command replaces a text-only command. |
| 5 | Run as root instead of sudo re-exec | sudo re-exec vs run as root vs polkit | **Run as root** | 9/10 | Sudo re-exec was implemented but proved unnecessary for a personal tool. Running as root (`sudo btrfs-mgr`) is simpler and avoids terminal state management complexity entirely. Score increased from original 8/10 because the risk of terminal corruption is eliminated. |
| 6 | mkdtemp for top-level mount | Fixed path vs mkdtemp | mkdtemp | 9/10 | User-resolved. Avoids collision. Standard POSIX pattern. |
| 7 | fstab sibling format matching | Match siblings vs canonical format | Match siblings | 7/10 | User-resolved. Friendlier to hand-edited fstab. Score reduced: format detection adds parsing complexity and edge cases (no siblings, mixed formats). |
| 8 | Manual fstab parser | Manual vs `fstab` crate | Manual | 8/10 | Crate is unmaintained (2017). fstab format is trivial. Safety requires atomic write which crate doesn't provide. |
| 9 | `color-eyre` for panic recovery | color-eyre vs manual panic hook | color-eyre | 9/10 | Officially recommended by ratatui. Handles terminal restore on panic automatically. |
| 10 | mpsc channel for command results | mpsc vs shared state vs callback | mpsc | 9/10 | Standard async pattern. No shared mutable state. No lock contention. |
| 11 | No `tracing` crate | tracing vs no logging | No tracing | 8/10 | TUI app; logs interfere with terminal. Status bar for user-facing messages. Dev debugging via optional log file in future. |
| 12 | No `clap` for arg parsing | clap vs manual | Manual | 8/10 | Only 3 flags (`--internal-op`, `--version`, `--help`). clap adds 30KB+ to binary for no benefit. |
| 13 | Errors as String at module boundary | String vs shared error enum vs anyhow | String | 7/10 | TUI only needs display text. Avoids coupling between modules. Score reduced: loses error variant matching at call site, but no call site needs it (all errors become status bar text). |
| 14 | RollbackAction stack for create subvol | Stack-based rollback vs saga pattern vs manual | Stack-based rollback | 8/10 | Simple, predictable, debuggable. Each step pushes its undo. On failure, unwind in reverse order. |
| 15 | `tokio::process::Command` for all subprocesses | tokio vs std::process::Command with spawn_blocking | tokio | 9/10 | Already using tokio for event loop. Native async integration. No spawn_blocking overhead. |
| 16 | `statvfs` for filesystem usage | statvfs vs `btrfs filesystem df` | statvfs | 10/10 | `btrfs filesystem df` shows block group allocation, not actual usage. `statvfs` matches `df` output. No root, no subprocess. |
| 17 | sysfs for quota data | sysfs vs `btrfs qgroup show` | sysfs | 10/10 | `/sys/fs/btrfs/<uuid>/qgroups/` is world-readable — no root needed. Eliminates the biggest non-root limitation. |
| 18 | True-color RGB instead of ANSI palette | `Color::DarkGray` vs `Color::Rgb(80,80,80)` | RGB | 10/10 | Konsole renders ANSI color 8 with incorrect glyph widths, causing text distortion. True-color avoids the bug. |
| 19 | Custom bar instead of Gauge widget | ratatui Gauge vs background-colored spaces | Custom bar | 9/10 | Gauge uses Unicode block characters that have ambiguous width in some terminals. Spaces with bg color are universally safe. |
| 20 | Two-step lifecycle (unmount + purge) instead of single "remove" | Single remove vs unmount/purge split | **Two-step** | 9/10 | Separating unmount (reversible, data preserved) from purge (irreversible deletion) reduces accidental data loss risk. Mount completes the lifecycle for re-mounting. |
| 21 | Type-name confirmation for purge | Y/N confirmation vs type-name confirmation | **Type-name** | 9/10 | Irrecoverable operation. Requiring the user to type the exact subvolume name prevents accidental Enter presses. Visual feedback (red/green text) guides the user. |
| 22 | Two-tier subvolume discovery | mountinfo-only vs always `btrfs subvolume list` | **Two-tier** | 9/10 | Non-root users see mounted subvolumes only (via mountinfo). Root users additionally see unmounted subvolumes via `btrfs subvolume list -u`, enabling the full mount/purge lifecycle. Graceful fallback if `btrfs subvolume list` fails. |
| 23 | Context-sensitive dashboard keys | Fixed key bar vs context-sensitive | **Context-sensitive** | 9/10 | Mounted subvolumes show `e=quota d=unmount`; unmounted show `m=mount p=purge`. Reduces confusion by only showing applicable operations. |

---

## Overall Architecture Confidence

**Score**: 8/10

**Arch review triggered**: No

**Trigger reasons**:
- [x] Overall score < 9
- [ ] Competing solutions not eliminated
- [x] 5 implementation phases (originally; now 3 complete + 2 remaining)

All open questions are user-resolved. The high-risk create-subvolume rollback is fully implemented with a `RollbackAction` stack. Terminal state management risk is eliminated (sudo re-exec disabled). The remaining 2 phases (Health, Compression+Polish) are low-complexity feature additions on a stable architecture.

**Gate decision**: Auto-proceed to remaining phases. The core architecture is proven through 3 complete phases of implementation.
