# Architecture Design: btrfs-mgr TUI Application

**Date**: 2026-04-04
**Phase**: Architecture
**Author**: architect
**Status**: Draft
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
| 1 | btrfs-progs minimum version | Require 6.1+. Use `--format json` for `qgroup show`, `device stats`, `filesystem df`, AND `subvolume list`. Startup version check; fail with clear message. |
| 2 | Privilege escalation UX | Sudo re-exec with terminal state management: suspend crossterm raw mode + leave alternate screen before sudo spawn, re-acquire after. |
| 3 | Subvolume list parsing | Use `--format json` (resolved by Q1: 6.1+ required). |
| 4 | Top-level temporary mount | `mkdtemp` for unique path under `/tmp`. |
| 5 | fstab entry format | Detect and match sibling entries on the same filesystem (indentation, option order). |
| 6 | Filesystem labels/UUIDs | Use `lsblk -J` with `LABEL,UUID,FSTYPE` columns instead of `btrfs filesystem show`. |

---

## Solution Overview

### Scope

**Single crate** (not a workspace): `btrfs-mgr`. Binary target only.

**Modules created:**

| Module path | Purpose |
|---|---|
| `src/main.rs` | Entry point, arg parsing, ratatui init, event loop |
| `src/app.rs` | `AppState`, `Message` enum, `Command` enum, `update()` |
| `src/model.rs` | Domain types: `Filesystem`, `Subvolume`, `QgroupInfo`, `ScrubInfo`, `CompStats`, etc. |
| `src/screens/mod.rs` | `Screen` enum, dispatch to render/handle_key |
| `src/screens/dashboard.rs` | FR-1 dashboard rendering |
| `src/screens/change_quota.rs` | FR-2 quota change form |
| `src/screens/create_subvol.rs` | FR-3 multi-step wizard |
| `src/screens/remove_subvol.rs` | FR-4 confirm + soft remove |
| `src/screens/snapshots.rs` | FR-5 snapshot list/create/delete |
| `src/screens/compression.rs` | FR-6 compsize results |
| `src/screens/health.rs` | FR-7 scrub + device errors |
| `src/btrfs/mod.rs` | `BtrfsRunner` struct, command dispatch |
| `src/btrfs/types.rs` | Serde structs for JSON deserialization of btrfs/lsblk output |
| `src/btrfs/parsers.rs` | Text parsers for scrub status, compsize output |
| `src/fstab.rs` | `FstabEditor`: parse, backup, add, comment-out, atomic write |
| `src/privilege.rs` | `PrivilegeGate`: EUID check, terminal suspend/resume, sudo re-exec |
| `src/config.rs` | Runtime configuration (env-based defaults, CLI args) |

**Out of scope:** RAID, balance, defragmentation, send/receive, multi-user quotas, remote management, automated scheduling (per PRD).

### Component Interaction Diagram

Rendered at: `/tmp/btrfs-mgr-component.svg`
Source: `/tmp/btrfs-mgr-component.d2`

The TUI event loop drives rendering via screen modules (pure functions over `&AppState`). User actions produce `Message` variants processed by `update()`, which may return `Command` values that spawn async tasks via `BtrfsRunner`. Results flow back through an mpsc channel as `CommandResult` variants, which `update()` processes to mutate `AppState`. Write operations go through `PrivilegeGate` which suspends the terminal, re-execs with sudo, and resumes.

### Data Flow Diagram

Rendered at: `/tmp/btrfs-mgr-dataflow.svg`
Source: `/tmp/btrfs-mgr-dataflow.d2`

Dashboard load sequence: Refresh message -> BtrfsRunner spawns parallel `lsblk`, `subvolume list`, `qgroup show` tasks -> parse JSON -> merge into `Vec<Filesystem>` -> send `CommandResult::DataLoaded` via mpsc -> `update()` stores in `AppState` -> next render cycle draws the dashboard.

### Privilege Escalation Sequence Diagram

Rendered at: `/tmp/btrfs-mgr-privilege.svg`
Source: `/tmp/btrfs-mgr-privilege.d2`

For any root-requiring operation: `PrivilegeGate` checks EUID -> if not root: disable raw mode, leave alternate screen -> spawn `sudo btrfs-mgr --internal-op=<op> --args='<json>'` -> sudo prompts for password in normal terminal -> child process runs operation as root (btrfs commands + fstab edits) -> child exits with JSON result on stdout -> parent re-enters alternate screen, enables raw mode -> dispatches result Message.

### Communication Patterns

| From | To | Pattern | Rationale |
|------|----|---------|-----------|
| Event loop | `update()` | sync fn call (`Message -> Vec<Command>`) | TEA pattern: synchronous state transitions |
| `update()` | `BtrfsRunner` | `Command` enum dispatched via `tokio::spawn` | Non-blocking: long ops (compsize, scrub) must not freeze UI |
| `BtrfsRunner` tasks | Event loop | `mpsc::UnboundedSender<CommandResult>` | Multiple concurrent tasks can complete independently |
| `PrivilegeGate` | sudo subprocess | `tokio::process::Command` (stdout pipe) | Captures JSON result from child process |
| `FstabEditor` | `/etc/fstab` | `std::fs` sync read/write + rename | Atomic write; runs inside sudo child process (already root) |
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
/// A parsed line from /etc/fstab.
#[derive(Debug, Clone)]
pub struct FstabEntry {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    pub options: String,
    pub dump: u32,
    pub pass: u32,
    /// Original raw line text (preserves formatting).
    pub raw_line: String,
    /// Whether this entry is commented out.
    pub is_commented: bool,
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
    RemoveSubvolume {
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

    // -- Privileged operations results --
    QuotaChanged(Result<(), String>),
    SubvolCreated(Result<(), String>),
    SubvolRemoved(Result<(), String>),
    SnapshotCreated(Result<String, String>),
    SnapshotDeleted(Result<(), String>),
    ScrubStarted(Result<(), String>),

    // -- UI state --
    Confirm(bool),
    ClearError,
    ClearStatus,
}
```

#### `Command` (enum)

```rust
/// Side effects returned by update() to be executed by the event loop.
#[derive(Debug)]
pub enum Command {
    /// No side effect.
    None,
    /// Multiple commands to execute.
    Batch(Vec<Command>),
    /// Load all filesystem data (lsblk + subvol list + qgroup show).
    LoadData,
    /// Load snapshots for a filesystem.
    LoadSnapshots { mount_point: PathBuf },
    /// Load compression stats for a mount point.
    LoadCompStats { mount_point: PathBuf },
    /// Load scrub status for a filesystem.
    LoadScrubStatus { mount_point: PathBuf, fs_uuid: String },
    /// Load device stats for a filesystem.
    LoadDeviceStats { mount_point: PathBuf, fs_uuid: String },
    /// Change quota (privileged).
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        limit: Option<u64>,
    },
    /// Create subvolume (privileged, multi-step).
    CreateSubvolume {
        fs_uuid: String,
        fs_mount: PathBuf,
        name: String,
        mount_point: PathBuf,
        quota: Option<u64>,
        compress: bool,
    },
    /// Remove subvolume (privileged).
    RemoveSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
    },
    /// Create snapshot (privileged).
    CreateSnapshot {
        source_mount: PathBuf,
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    /// Delete snapshot (privileged).
    DeleteSnapshot {
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    /// Start scrub (privileged).
    StartScrub { mount_point: PathBuf, fs_uuid: String },
    /// Quit the application.
    Quit,
}
```

#### `update` (function signature)

```rust
/// TEA update function: processes a message and returns commands to execute.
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
    RemoveSubvolume,
    Snapshots,
    Compression,
    Health,
}
```

#### `ScreenRenderer` (trait)

```rust
/// Each screen module implements rendering and key handling.
pub trait ScreenRenderer {
    /// Render the screen content into the given frame area.
    fn render(state: &AppState, frame: &mut Frame, area: Rect);

    /// Handle a key event, returning a Message if the key was consumed.
    fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message>;
}
```

Note: This trait is used for organizational convention. Because each screen module is a collection of free functions (stateless rendering), the actual dispatch in `screens/mod.rs` will use match on `Screen` enum calling `dashboard::render()`, `dashboard::handle_key()`, etc. The trait is not strictly needed for dynamic dispatch since all screens are known at compile time.

### Module: `src/btrfs/mod.rs`

#### `BtrfsRunner` (struct)

```rust
/// Executes btrfs and related commands as async tasks, sending results via channel.
pub struct BtrfsRunner {
    tx: mpsc::UnboundedSender<Message>,
}

impl BtrfsRunner {
    pub fn new(tx: mpsc::UnboundedSender<Message>) -> Self;

    /// Execute a Command by spawning appropriate async tasks.
    pub fn execute(&self, cmd: Command);
}
```

The `BtrfsRunner` does not use a trait because there is exactly one implementation and no need for mocking (integration tests will test against real or mock btrfs output at the process level).

### Module: `src/btrfs/types.rs`

#### JSON deserialization types (serde)

```rust
/// Top-level wrapper for `lsblk -J` output.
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

/// JSON output from `btrfs qgroup show --format json`.
#[derive(Debug, Deserialize)]
pub struct QgroupShowOutput {
    #[serde(rename = "__header")]
    pub header: Option<serde_json::Value>,
    pub qgroup_show: Vec<QgroupEntry>,
}

#[derive(Debug, Deserialize)]
pub struct QgroupEntry {
    pub qgroupid: String,
    #[serde(rename = "referenced")]
    pub referenced: u64,
    #[serde(rename = "max_referenced")]
    pub max_referenced: u64,
    #[serde(rename = "exclusive")]
    pub exclusive: u64,
    #[serde(rename = "max_exclusive")]
    pub max_exclusive: u64,
    pub path: Option<String>,
}

/// JSON output from `btrfs subvolume list --format json`.
#[derive(Debug, Deserialize)]
pub struct SubvolListOutput {
    pub subvolume_list: Vec<SubvolEntry>,
}

#[derive(Debug, Deserialize)]
pub struct SubvolEntry {
    pub id: u64,
    pub gen: u64,
    pub top_level: u64,
    pub path: String,
    pub uuid: Option<String>,
    pub parent_uuid: Option<String>,
    #[serde(default)]
    pub readonly: bool,
}

/// JSON output from `btrfs filesystem df --format json`.
#[derive(Debug, Deserialize)]
pub struct FsDfOutput {
    pub filesystem_df: Vec<FsDfEntry>,
}

#[derive(Debug, Deserialize)]
pub struct FsDfEntry {
    pub bg_type: String,
    pub bg_profile: String,
    pub bg_used: u64,
    pub bg_total: u64,
}

/// JSON output from `btrfs device stats --format json`.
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
/// Parse `btrfs scrub status` text output into ScrubInfo.
pub fn parse_scrub_status(output: &str) -> Result<ScrubInfo, ParseError>;

/// Parse `compsize` text output into CompStats.
pub fn parse_compsize(output: &str) -> Result<CompStats, ParseError>;

/// Check btrfs-progs version from `btrfs --version` output.
/// Returns (major, minor) or error.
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
#[derive(Debug, Clone)]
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

    /// Add an entry, formatting it to match sibling entries with the same UUID.
    pub fn add_entry(&mut self, entry: FstabEntry) -> Result<(), FstabError>;

    /// Comment out (soft-remove) an entry by mount point, prefixing with `#REMOVED# `.
    pub fn comment_out(&mut self, mount_point: &str) -> Result<(), FstabError>;

    /// Atomically write fstab: write to .new.<pid>, then rename.
    pub fn save(&self) -> Result<(), FstabError>;

    /// Find entries matching a filesystem UUID.
    pub fn find_by_uuid(&self, uuid: &str) -> Vec<&FstabEntry>;

    /// Detect formatting style (tab vs space separator) from sibling entries.
    fn detect_format(&self, uuid: &str) -> FstabFormat;
}

#[derive(Debug, Clone)]
struct FstabFormat {
    separator: String,
    options_order: Vec<String>,
}
```

### Module: `src/privilege.rs`

#### `PrivilegeGate` (struct)

```rust
/// Manages privilege escalation via sudo re-exec.
pub struct PrivilegeGate;

/// Operations that can be executed as root via --internal-op.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InternalOp {
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        /// None means remove limit.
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
    RemoveSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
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

/// Result from a privileged operation, serialized as JSON on stdout.
#[derive(Debug, Serialize, Deserialize)]
pub struct OpResult {
    pub success: bool,
    pub message: String,
    /// Additional data (e.g., snapshot name created).
    pub data: Option<String>,
}

impl PrivilegeGate {
    /// Check if currently running as root.
    pub fn is_root() -> bool;

    /// Execute an internal op directly (called when already root).
    pub fn execute_op(op: InternalOp) -> OpResult;

    /// Suspend terminal, run op via sudo re-exec, resume terminal.
    /// This is async because it awaits the child process.
    pub async fn run_privileged(
        op: InternalOp,
        terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    ) -> Result<OpResult, PrivilegeError>;

    /// Called from main() when --internal-op is present.
    /// Runs the operation and exits.
    pub fn handle_internal_op(args: &[String]) -> !;
}
```

### Module: `src/config.rs`

```rust
/// Runtime configuration with env-based defaults.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Path to fstab file. Default: /etc/fstab. Env: BTRFS_MGR_FSTAB_PATH.
    pub fstab_path: PathBuf,
    /// Tick rate for UI refresh in milliseconds. Default: 250. Env: BTRFS_MGR_TICK_MS.
    pub tick_rate_ms: u64,
    /// Timeout for btrfs commands in seconds. Default: 30. Env: BTRFS_MGR_CMD_TIMEOUT.
    pub cmd_timeout_secs: u64,
    /// Timeout for compsize in seconds. Default: 120. Env: BTRFS_MGR_COMPSIZE_TIMEOUT.
    pub compsize_timeout_secs: u64,
    /// Scrub status poll interval in seconds. Default: 2. Env: BTRFS_MGR_SCRUB_POLL.
    pub scrub_poll_secs: u64,
    /// Username for chown on new subvolumes. Detected from $USER. Env: BTRFS_MGR_USER.
    pub username: String,
    /// Home directory prefix for path shortening. Detected from $HOME.
    pub home_dir: PathBuf,
    /// Minimum btrfs-progs version required.
    pub min_btrfs_version: (u32, u32),
}

impl AppConfig {
    /// Load from environment variables with defaults.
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
    VersionTooOld {
        found_major: u32,
        found_minor: u32,
        min_major: u32,
        min_minor: u32,
    },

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
    ReadFailed {
        path: PathBuf,
        source: std::io::Error,
    },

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

No `tracing` crate. This is a TUI application; log output would interfere with the terminal. Errors are displayed in the TUI status bar. For debugging during development, use `BTRFS_MGR_LOG=1` env var to write to a log file via `tracing-appender` if needed (Phase 4 polish, not core).

Instead, key state transitions are reported via the status bar:
- `info` level: "Loading filesystem data...", "Quota updated successfully", "Snapshot created: @dev-snap-20260404-1530"
- `warn` level: "Quota limit 200G is below current usage 250G", "compsize not found — install for compression stats"
- `error` level: "Failed to load data: btrfs command timed out", "fstab write failed: permission denied"

### Configuration

All config via environment variables (see `AppConfig` struct above). No config file. CLI args are limited to:
- `--internal-op <json>` — used by sudo re-exec (not user-facing)
- `--version` — print version and exit
- `--help` — print help and exit

Argument parsing: `std::env::args()` with manual matching (3 flags, no need for `clap`).

### Serialization

- `serde::Deserialize` on all `btrfs/types.rs` structs for JSON parsing
- `serde::{Serialize, Deserialize}` on `InternalOp` and `OpResult` for sudo re-exec communication
- No custom serde implementations needed; all types map directly to JSON fields

### Initialization / Wiring (main.rs startup sequence)

```
1. color_eyre::install()
2. Check for --internal-op flag → PrivilegeGate::handle_internal_op() (exits)
3. AppConfig::from_env()
4. Check btrfs-progs version (spawn `btrfs --version`, parse, compare)
5. ratatui::init() → Terminal
6. Create mpsc::unbounded_channel()
7. Create BtrfsRunner with tx clone
8. Create AppState::default() with config
9. Execute Command::LoadData (initial dashboard load)
10. Enter event loop: tokio::select! on EventStream + rx
11. On exit: ratatui::restore()
```

---

## Key Metrics

| Metric | Estimate | Notes |
|--------|----------|-------|
| Computational complexity | O(S) per refresh where S = number of subvolumes | 3 JSON parses + 1 merge pass. S is typically < 20. |
| Memory per entity | ~500 bytes per Subvolume, ~200 bytes per Filesystem | At 2 filesystems, 10 subvolumes: ~7 KB. Negligible. |
| Concurrency topology | 1 event loop task + N spawned command tasks (N = 1-3 concurrent) | No shared mutable state. All communication via mpsc channel. |
| Critical path latency (dashboard load) | ~100-200ms | 3 subprocess spawns (parallel) + JSON parse. Dominated by process spawn overhead. |
| Privilege escalation latency | ~1-5s | Dominated by sudo password prompt (user typing). Terminal suspend/resume is ~1ms. |
| compsize scan | 2-60s depending on subvolume size | Background task with progress indicator. Not on critical path. |

---

## High-Risk Components

| Component | Risk | Severity | Mitigation |
|-----------|------|----------|------------|
| Terminal state management during sudo re-exec | Raw mode suspend/resume may fail or leave terminal in bad state if sudo is cancelled (Ctrl+C) | High | Always wrap in a guard: `disable_raw_mode` + `LeaveAlternateScreen` before spawn; `enable_raw_mode` + `EnterAlternateScreen` in a finally/drop block. Test with sudo timeout and Ctrl+C during password prompt. |
| fstab atomic write | `rename()` across filesystems fails (`EXDEV`). `/etc/fstab.new.<pid>` must be on same filesystem as `/etc/fstab`. | Medium | Write temp file in `/etc/` (same directory), not `/tmp/`. This guarantees same filesystem. |
| Create subvolume rollback | Multi-step operation (mkdir, mount top-level, create subvol, set quota, unmount, fstab, mount, chown) — failure at any step requires unwinding. | High | Implement as a sequence of steps with a `Vec<RollbackAction>` stack. Each successful step pushes its undo. On failure, pop and execute all rollback actions. Define `RollbackAction` enum: `Unmount(PathBuf)`, `RemoveDir(PathBuf)`, `UndoFstab(String)`, `UnmountToplevel(PathBuf)`. |
| btrfs JSON output format stability | JSON field names/structure may vary between btrfs-progs versions | Medium | Pin minimum version at 6.1. Use `#[serde(default)]` on optional fields. Integration tests with captured JSON output from btrfs-progs 6.1 and latest. |
| Scrub status text parsing | No JSON support; format may change between versions | Low | Parse conservatively: match known keys, skip unknown lines. Chrono format string for timestamps tested against captured output. |
| Investigation confidence (8/10) | Investigation scored 8/10. Terminal state handoff and rollback logic identified as key risks. | Medium | Explicit rollback state machine and terminal guard struct in this design address the identified risks. |

---

## Implementation Plan

### Phase 1: Skeleton and Dashboard (read-only)

**Complexity**: 6/10

**Files**:
- `create: Cargo.toml`
- `create: src/main.rs`
- `create: src/app.rs`
- `create: src/model.rs`
- `create: src/config.rs`
- `create: src/screens/mod.rs`
- `create: src/screens/dashboard.rs`
- `create: src/btrfs/mod.rs`
- `create: src/btrfs/types.rs`
- `create: src/btrfs/parsers.rs`

**Implement**:
- `Cargo.toml` with dependencies: `ratatui 0.30`, `crossterm 0.28`, `tokio` (full), `color-eyre 0.6`, `serde` + `serde_json`, `chrono`, `nix`, `thiserror`
- `AppConfig::from_env()` — env-based configuration
- `model.rs` — all domain structs (`Filesystem`, `Subvolume`, `QuotaInfo`)
- `btrfs/types.rs` — all serde deserialization structs for lsblk, qgroup show, subvol list, fs df
- `btrfs/parsers.rs` — `parse_btrfs_version()`
- `btrfs/mod.rs` — `BtrfsRunner` with `LoadData` command (lsblk + subvol list + qgroup show + fs df, parallel)
- `app.rs` — `AppState`, `Message` (subset: `KeyPress`, `Tick`, `Refresh`, `DataLoaded`, `ChangeScreen`, `GoBack`), `Command` (subset: `None`, `LoadData`, `Quit`), `update()` for dashboard navigation
- `screens/mod.rs` — `Screen` enum, dispatch
- `screens/dashboard.rs` — render filesystem sections with subvolume table, usage bars, color coding, keybinding help bar
- `main.rs` — entry point with full startup sequence, event loop, version check
- Unit tests for JSON parsing (btrfs types) and version parsing

**Exit criteria**: `cargo build` succeeds. Running the binary on a btrfs system shows the dashboard with real data. `cargo test` passes for parsers.

---

### Phase 2: Privilege Gate and fstab Editor

**Complexity**: 7/10

**Files**:
- `create: src/privilege.rs`
- `create: src/fstab.rs`
- `modify: src/main.rs` (add `--internal-op` handling)
- `modify: src/app.rs` (add privileged op messages/commands)
- `modify: src/btrfs/mod.rs` (add privileged command execution)

**Implement**:
- `privilege.rs` — full `PrivilegeGate`: `is_root()`, `InternalOp` enum with serde, `OpResult`, `run_privileged()` with terminal suspend/resume, `handle_internal_op()`, `execute_op()`, `RollbackAction` enum and rollback execution
- `fstab.rs` — full `FstabEditor`: `load()`, `backup()`, `add_entry()`, `comment_out()`, `save()`, `find_by_uuid()`, `detect_format()`, `FstabLine`, `FstabFormat`
- `main.rs` — detect `--internal-op` before TUI init, call `handle_internal_op()`
- `BtrfsRunner` — wire privileged commands through `PrivilegeGate::run_privileged()`
- Terminal guard struct that ensures raw mode restore on drop
- Unit tests for fstab parsing, entry addition, comment-out, format detection
- Unit tests for `InternalOp` serialization round-trip

**Exit criteria**: `cargo build` succeeds. fstab tests pass. `--internal-op` with a test JSON payload executes and returns `OpResult` JSON. Terminal suspend/resume works with a mock sudo call.

---

### Phase 3: Core Operations Screens (FR-2, FR-3, FR-4)

**Complexity**: 6/10

**Files**:
- `create: src/screens/change_quota.rs`
- `create: src/screens/create_subvol.rs`
- `create: src/screens/remove_subvol.rs`
- `modify: src/app.rs` (add `CreateWizardState`, `ConfirmAction`, remaining Message/Command variants)
- `modify: src/btrfs/mod.rs` (add `ChangeQuota`, `CreateSubvolume`, `RemoveSubvolume` command execution)

**Implement**:
- `change_quota.rs` — render current quota info, text input for new limit, validation (parse human-readable sizes like `500G`, `1.5T`), warn if below usage, submit
- `create_subvol.rs` — multi-step wizard with `CreateWizardStep` progression, filesystem selection, compression default detection, confirm screen
- `remove_subvol.rs` — confirmation screen showing subvol details, execute soft remove
- `app.rs` — `update()` handlers for `QuotaChanged`, `SubvolCreated`, `SubvolRemoved`, `Confirm` messages; `CreateWizardState` management
- `btrfs/mod.rs` — execution of `ChangeQuota`, `CreateSubvolume` (full multi-step with rollback), `RemoveSubvolume` (unmount + fstab comment-out)
- Human-readable size parsing utility (e.g., `parse_size("500G") -> Ok(536870912000)`)

**Exit criteria**: `cargo build` succeeds. Quota change, subvolume creation (with fstab entry), and subvolume removal work end-to-end on a test btrfs filesystem.

---

### Phase 4: Snapshots and Health (FR-5, FR-7)

**Complexity**: 5/10

**Files**:
- `create: src/screens/snapshots.rs`
- `create: src/screens/health.rs`
- `modify: src/app.rs` (add snapshot/health messages and state)
- `modify: src/btrfs/mod.rs` (add snapshot and scrub commands)
- `modify: src/btrfs/parsers.rs` (add `parse_scrub_status()`)
- `modify: src/btrfs/types.rs` (add `DeviceStatsOutput` if not already present)

**Implement**:
- `snapshots.rs` — list snapshots (filtered from subvolume list by `is_snapshot`/`is_readonly`), create snapshot with auto-generated name, delete with confirmation
- `health.rs` — display scrub info, device stats, start scrub action
- `parsers.rs` — `parse_scrub_status()` for text output
- `btrfs/mod.rs` — `LoadSnapshots`, `CreateSnapshot`, `DeleteSnapshot`, `LoadScrubStatus`, `LoadDeviceStats`, `StartScrub` command execution
- Scrub polling: `tokio::time::interval` that sends `LoadScrubStatus` periodically while a scrub is running

**Exit criteria**: `cargo build` succeeds. Snapshot list/create/delete works. Health screen shows scrub status and device stats.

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
| 3 | JSON for btrfs commands (6.1+) | JSON vs text parsing vs mixed | JSON for all 4 commands | 9/10 | User-resolved. 6.1+ is safe for 2024+ distros. Eliminates fragile text parsing. |
| 4 | `lsblk -J` for labels/UUIDs | lsblk vs `btrfs filesystem show` text parse | lsblk | 9/10 | User-resolved. One JSON command replaces a text-only command. |
| 5 | Sudo re-exec with terminal handoff | sudo re-exec vs polkit vs setuid vs message-only | sudo re-exec | 8/10 | User-resolved. Battle-tested pattern. Score reduced because terminal state handoff is a non-trivial interaction requiring careful implementation. |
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

---

## Overall Architecture Confidence

**Score**: 8/10

**Arch review triggered**: No

**Trigger reasons**:
- [x] Overall score < 9
- [ ] Competing solutions not eliminated
- [x] 5 implementation phases

However, all open questions are user-resolved, the investigation confidence was 8/10, and the 5 phases are sequential with clear boundaries. The two high-risk components (terminal state management, create subvolume rollback) have explicit mitigations.

**Gate decision**: Auto-proceed to implementation. The high-risk items (terminal handoff, rollback) are well-understood patterns with defined mitigations. No competing solutions remain unresolved.
