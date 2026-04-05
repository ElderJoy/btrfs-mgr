//! Privilege escalation via sudo re-exec.
//!
//! `PrivilegeGate` manages the full lifecycle of a privileged operation:
//! 1. Check EUID — if already root, call `execute_op()` directly.
//! 2. If not root: suspend crossterm raw mode + leave alternate screen.
//! 3. Spawn `sudo btrfs-mgr --internal-op=<base64-encoded-json>` in a new
//!    process group so SIGINT from Ctrl+C kills the sudo child but not the
//!    parent TUI process.
//! 4. Wait for the child to exit.
//! 5. Re-enter alternate screen + enable raw mode.
//! 6. Parse the JSON `OpResult` from the child's stdout.
//!
//! `handle_internal_op()` is called from `main()` when `--internal-op` is
//! detected. It deserialises the `InternalOp`, calls `execute_op()`, prints
//! the JSON `OpResult` to stdout, and exits.
//!
//! All validation of `InternalOp` fields (subvol names, paths, UUIDs) is done
//! inside `execute_op()` before any system calls are made.

use std::path::{Path, PathBuf};
use std::process;

use crossterm::terminal;
use serde::{Deserialize, Serialize};

use crate::fstab::{validate_mount_path, validate_subvol_name, validate_uuid, FstabEditor};

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// Errors that can occur in privilege escalation or privileged operations.
#[derive(Debug, thiserror::Error)]
#[allow(dead_code)] // Kept for future sudo re-exec support
pub enum PrivilegeError {
    #[error("sudo authentication failed")]
    AuthFailed,

    #[expect(
        dead_code,
        reason = "returned when sudo binary is missing; detection added in Phase 3"
    )]
    #[error("sudo command not found")]
    SudoNotFound,

    #[expect(
        dead_code,
        reason = "returned from execute_op callers; used in Phase 3+"
    )]
    #[error("privileged operation failed: {0}")]
    OpFailed(String),

    #[error("failed to serialize/deserialize operation: {0}")]
    SerdeError(String),

    #[error("terminal state error: {0}")]
    TerminalError(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

// ---------------------------------------------------------------------------
// InternalOp — operations executed as root
// ---------------------------------------------------------------------------

/// Operations that can be executed as root via `--internal-op`.
///
/// Serialised as JSON and passed as a single command-line argument to the
/// sudo child process. The child deserialises and calls `execute_op()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InternalOp {
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        /// `None` means remove the limit.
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
    /// Permanently delete a btrfs subvolume by ID.
    ///
    /// `any_mount_point` must be a path already mounted on the same filesystem
    /// as the target subvolume. The `--subvolid` flag makes a toplevel mount
    /// unnecessary.
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },
    /// Mount an unmounted btrfs subvolume at `mount_point`.
    ///
    /// If a soft-removed fstab entry exists for `subvol_name` it is restored
    /// (uncommented); otherwise a fresh entry is added. The fstab entry is
    /// written before `mount` is called so that `mount <mount_point>` can read
    /// device/options from it.
    MountSubvolume {
        /// Block device path for the btrfs filesystem (e.g. `/dev/sda2`).
        device_path: PathBuf,
        /// Subvolume name as it appears in `btrfs subvolume list` (e.g. `@home`).
        subvol_name: String,
        /// Absolute path where the subvolume should be mounted.
        mount_point: PathBuf,
        /// When `true`, mount options include `compress=zstd:3`.
        compress: bool,
    },
}

impl InternalOp {
    /// Validate all fields before executing any system call.
    ///
    /// Returns a human-readable error string on the first validation failure.
    fn validate(&self) -> Result<(), String> {
        match self {
            InternalOp::ChangeQuota {
                mount_point,
                qgroup_id,
                ..
            } => {
                validate_mount_path(mount_point)?;
                validate_qgroup_id(qgroup_id)?;
            }
            InternalOp::CreateSubvolume {
                fs_uuid,
                fs_mount,
                name,
                mount_point,
                ..
            } => {
                validate_uuid(fs_uuid)?;
                validate_mount_path(fs_mount)?;
                validate_subvol_name(name)?;
                validate_mount_path(mount_point)?;
            }
            InternalOp::UnmountSubvolume {
                mount_point,
                subvol_name,
            } => {
                validate_mount_path(mount_point)?;
                validate_subvol_name(subvol_name)?;
            }
            InternalOp::CreateSnapshot {
                source_mount,
                fs_mount,
                snapshot_name,
            } => {
                validate_mount_path(source_mount)?;
                validate_mount_path(fs_mount)?;
                validate_subvol_name(snapshot_name)?;
            }
            InternalOp::DeleteSnapshot {
                fs_mount,
                snapshot_name,
            } => {
                validate_mount_path(fs_mount)?;
                validate_subvol_name(snapshot_name)?;
            }
            InternalOp::StartScrub { mount_point } => {
                validate_mount_path(mount_point)?;
            }
            InternalOp::PurgeSubvolume {
                subvol_id,
                any_mount_point,
                subvol_name,
            } => {
                if *subvol_id == 0 {
                    return Err("subvol_id must be non-zero".to_owned());
                }
                validate_mount_path(any_mount_point)?;
                validate_subvol_name(subvol_name)?;
            }
            InternalOp::MountSubvolume {
                device_path,
                subvol_name,
                mount_point,
                ..
            } => {
                validate_mount_path(device_path)?;
                validate_subvol_name(subvol_name)?;
                validate_mount_path(mount_point)?;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// OpResult — JSON output from child process
// ---------------------------------------------------------------------------

/// Result from a privileged operation, serialised as JSON on stdout by the child.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpResult {
    pub success: bool,
    pub message: String,
    /// Additional data (e.g. snapshot name created).
    pub data: Option<String>,
}

impl OpResult {
    fn ok(message: impl Into<String>) -> Self {
        Self {
            success: true,
            message: message.into(),
            data: None,
        }
    }

    fn ok_with_data(message: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            success: true,
            message: message.into(),
            data: Some(data.into()),
        }
    }

    fn err(message: impl Into<String>) -> Self {
        Self {
            success: false,
            message: message.into(),
            data: None,
        }
    }
}

// ---------------------------------------------------------------------------
// RollbackAction — undo stack for multi-step CreateSubvolume
// ---------------------------------------------------------------------------

/// A single undo step that can be executed on failure.
#[derive(Debug)]
enum RollbackAction {
    /// Unmount a path mounted during the operation.
    Unmount(PathBuf),
    /// Remove a directory created during the operation.
    RemoveDir(PathBuf),
    /// Remove a btrfs subvolume created during the operation (path is under a live mount).
    DeleteSubvolume(PathBuf),
    /// Remove a btrfs subvolume by re-mounting the toplevel first (used after toplevel was unmounted).
    DeleteSubvolRemount {
        fs_mount: PathBuf,
        subvol_name: String,
    },
    /// Comment-out a fstab entry added during the operation.
    UndoFstabEntry {
        fstab_path: PathBuf,
        mount_point: String,
    },
}

/// Execute all rollback actions in reverse order (LIFO).
fn execute_rollback(actions: Vec<RollbackAction>) {
    for action in actions.into_iter().rev() {
        match action {
            RollbackAction::Unmount(path) => {
                if let Err(e) = run_cmd("umount", &[path.as_os_str()]) {
                    eprintln!("rollback: umount {}: {e}", path.display());
                }
            }
            RollbackAction::RemoveDir(path) => {
                if let Err(e) = std::fs::remove_dir(&path) {
                    eprintln!("rollback: rmdir {}: {e}", path.display());
                }
            }
            RollbackAction::DeleteSubvolume(path) => {
                if let Err(e) = run_cmd(
                    "btrfs",
                    &[
                        std::ffi::OsStr::new("subvolume"),
                        std::ffi::OsStr::new("delete"),
                        path.as_os_str(),
                    ],
                ) {
                    eprintln!("rollback: btrfs subvolume delete {}: {e}", path.display());
                }
            }
            RollbackAction::DeleteSubvolRemount {
                fs_mount,
                subvol_name,
            } => {
                // Re-mount toplevel to access the subvolume, delete it, then unmount.
                let tmp = PathBuf::from(format!("/tmp/btrfs-mgr-rollback-{}", std::process::id()));
                let _ = std::fs::create_dir(&tmp);
                if run_cmd(
                    "mount",
                    &[
                        std::ffi::OsStr::new("-o"),
                        std::ffi::OsStr::new("subvolid=5"),
                        fs_mount.as_os_str(),
                        tmp.as_os_str(),
                    ],
                )
                .is_ok()
                {
                    let subvol_path = tmp.join(&subvol_name);
                    if let Err(e) = run_cmd(
                        "btrfs",
                        &[
                            std::ffi::OsStr::new("subvolume"),
                            std::ffi::OsStr::new("delete"),
                            subvol_path.as_os_str(),
                        ],
                    ) {
                        eprintln!("rollback: btrfs subvolume delete {subvol_name}: {e}");
                    }
                    let _ = run_cmd("umount", &[tmp.as_os_str()]);
                } else {
                    eprintln!(
                        "rollback: could not re-mount toplevel to delete subvol {subvol_name}"
                    );
                }
                let _ = std::fs::remove_dir(&tmp);
            }
            RollbackAction::UndoFstabEntry {
                fstab_path,
                mount_point,
            } => match FstabEditor::load(&fstab_path) {
                Ok(mut editor) => {
                    if let Err(e) = editor.comment_out(&mount_point) {
                        eprintln!("rollback: fstab comment_out {mount_point}: {e}");
                    }
                    if let Err(e) = editor.save() {
                        eprintln!("rollback: fstab save: {e}");
                    }
                }
                Err(e) => {
                    eprintln!("rollback: fstab load {}: {e}", fstab_path.display());
                }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// TerminalGuard — RAII restore of raw mode on drop
// ---------------------------------------------------------------------------

/// Disables raw mode and leaves the alternate screen when dropped.
///
/// Created before spawning sudo so that any panic or early return still
/// restores the terminal to a usable state.
#[allow(dead_code)] // Kept for future sudo re-exec support
struct TerminalGuard {
    restored: bool,
}

impl TerminalGuard {
    /// Leave the TUI alternate screen and disable raw mode.
    ///
    /// Returns a guard that will re-enter raw mode when dropped, unless
    /// `mark_restored()` is called first.
    fn suspend() -> Result<Self, PrivilegeError> {
        use crossterm::execute;
        use crossterm::terminal::LeaveAlternateScreen;
        use std::io::stdout;

        terminal::disable_raw_mode().map_err(|e| PrivilegeError::TerminalError(e.to_string()))?;
        execute!(stdout(), LeaveAlternateScreen)
            .map_err(|e| PrivilegeError::TerminalError(e.to_string()))?;

        Ok(Self { restored: false })
    }

    /// Re-enter the TUI state: alternate screen + raw mode.
    fn resume(&mut self) -> Result<(), PrivilegeError> {
        use crossterm::execute;
        use crossterm::terminal::EnterAlternateScreen;
        use std::io::stdout;

        execute!(stdout(), EnterAlternateScreen)
            .map_err(|e| PrivilegeError::TerminalError(e.to_string()))?;
        terminal::enable_raw_mode().map_err(|e| PrivilegeError::TerminalError(e.to_string()))?;

        self.restored = true;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if !self.restored {
            // Best-effort restore; ignore errors during drop.
            use crossterm::execute;
            use crossterm::terminal::EnterAlternateScreen;
            use std::io::stdout;
            let _ = execute!(stdout(), EnterAlternateScreen);
            let _ = terminal::enable_raw_mode();
        }
    }
}

// ---------------------------------------------------------------------------
// PrivilegeGate
// ---------------------------------------------------------------------------

/// Manages privilege escalation via sudo re-exec.
pub struct PrivilegeGate;

impl PrivilegeGate {
    /// Returns `true` if the current process is running as root (EUID == 0).
    pub fn is_root() -> bool {
        nix::unistd::geteuid().is_root()
    }

    /// Suspend the terminal, run the operation via `sudo btrfs-mgr --internal-op=<json>`,
    /// resume the terminal, and return the parsed `OpResult`.
    ///
    /// The sudo child process is placed in a new process group so that
    /// SIGINT (Ctrl+C during password prompt) reaches the child but not
    /// the parent TUI process.
    #[allow(dead_code)] // Kept for future sudo re-exec support
    pub async fn run_privileged(
        op: InternalOp,
        fstab_path: &Path,
    ) -> Result<OpResult, PrivilegeError> {
        // Serialise the op plus fstab_path as JSON.
        let op_json =
            serde_json::to_string(&op).map_err(|e| PrivilegeError::SerdeError(e.to_string()))?;
        let fstab_json = serde_json::to_string(fstab_path)
            .map_err(|e| PrivilegeError::SerdeError(e.to_string()))?;

        // Get the path to the current binary.
        let exe = std::env::current_exe()?;

        // Suspend TUI before sudo prompts for a password.
        let mut guard = TerminalGuard::suspend()?;

        let child_result = tokio::process::Command::new("sudo")
            .arg(exe)
            .arg(format!("--internal-op={op_json}"))
            .arg(format!("--internal-fstab={fstab_json}"))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit()) // sudo password prompt goes to terminal
            // Place child in a new process group: SIGINT from Ctrl+C during
            // password prompt delivers to the child (which is the foreground
            // process group), not to the parent TUI process.
            .process_group(0)
            .output()
            .await;

        // Resume TUI regardless of child outcome.
        guard.resume()?;

        let output = child_result?;

        // Exit code 1 from sudo itself means authentication failed.
        if !output.status.success() && output.status.code() == Some(1) && output.stdout.is_empty() {
            return Err(PrivilegeError::AuthFailed);
        }

        // Parse the JSON OpResult from child stdout.
        let stdout_str = String::from_utf8_lossy(&output.stdout);
        let result: OpResult = serde_json::from_str(stdout_str.trim())
            .map_err(|e| PrivilegeError::SerdeError(format!("bad OpResult JSON: {e}")))?;

        Ok(result)
    }

    /// Entry point when `--internal-op` is present in argv.
    ///
    /// Deserialises the operation from the `--internal-op=<json>` argument,
    /// executes it (already root at this point), prints the JSON `OpResult`
    /// to stdout, and calls `std::process::exit()`.
    ///
    /// The `--internal-fstab=<json>` argument carries the fstab path from the
    /// parent process so the child honours `BTRFS_MGR_FSTAB_PATH`.
    pub fn handle_internal_op(args: &[String]) -> ! {
        let op_json = args
            .iter()
            .find_map(|a| a.strip_prefix("--internal-op="))
            .unwrap_or_else(|| {
                eprintln!("--internal-op argument missing value");
                process::exit(2);
            });

        let fstab_path: PathBuf = args
            .iter()
            .find_map(|a| {
                a.strip_prefix("--internal-fstab=")
                    .and_then(|v| serde_json::from_str::<PathBuf>(v).ok())
            })
            .unwrap_or_else(|| PathBuf::from("/etc/fstab"));

        let op: InternalOp = match serde_json::from_str(op_json) {
            Ok(o) => o,
            Err(e) => {
                let result = OpResult::err(format!("failed to parse --internal-op JSON: {e}"));
                println!("{}", serde_json::to_string(&result).unwrap_or_default());
                process::exit(1);
            }
        };

        let result = Self::execute_op(op, &fstab_path);
        let json = serde_json::to_string(&result).unwrap_or_else(|_| {
            r#"{"success":false,"message":"failed to serialise OpResult","data":null}"#.to_owned()
        });
        println!("{json}");
        process::exit(if result.success { 0 } else { 1 });
    }

    /// Execute an `InternalOp` directly (called when already root).
    ///
    /// This runs synchronously — it is only ever called inside the sudo child
    /// process which has no TUI event loop.
    pub fn execute_op(op: InternalOp, fstab_path: &Path) -> OpResult {
        // Validate all inputs before touching the system.
        if let Err(e) = op.validate() {
            return OpResult::err(format!("validation error: {e}"));
        }

        match op {
            InternalOp::ChangeQuota {
                mount_point,
                qgroup_id,
                limit,
            } => execute_change_quota(&mount_point, &qgroup_id, limit),

            InternalOp::CreateSubvolume {
                fs_uuid,
                fs_mount,
                name,
                mount_point,
                quota,
                compress,
            } => execute_create_subvolume(
                &fs_uuid,
                &fs_mount,
                &name,
                &mount_point,
                quota,
                compress,
                fstab_path,
            ),

            InternalOp::UnmountSubvolume {
                mount_point,
                subvol_name,
            } => execute_unmount_subvolume(&mount_point, &subvol_name, fstab_path),

            InternalOp::CreateSnapshot {
                source_mount,
                fs_mount,
                snapshot_name,
            } => execute_create_snapshot(&source_mount, &fs_mount, &snapshot_name),

            InternalOp::DeleteSnapshot {
                fs_mount,
                snapshot_name,
            } => execute_delete_snapshot(&fs_mount, &snapshot_name),

            InternalOp::StartScrub { mount_point } => execute_start_scrub(&mount_point),

            InternalOp::PurgeSubvolume {
                subvol_id,
                any_mount_point,
                subvol_name,
            } => execute_purge_subvolume(subvol_id, &any_mount_point, &subvol_name),

            InternalOp::MountSubvolume {
                device_path,
                subvol_name,
                mount_point,
                compress,
            } => execute_mount_subvolume(
                &device_path,
                &subvol_name,
                &mount_point,
                compress,
                fstab_path,
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Operation implementations
// ---------------------------------------------------------------------------

fn execute_change_quota(mount_point: &Path, qgroup_id: &str, limit: Option<u64>) -> OpResult {
    match limit {
        Some(bytes) => {
            // btrfs qgroup limit <size> <qgroupid> <mount>
            let size_str = bytes.to_string();
            match run_cmd(
                "btrfs",
                &[
                    std::ffi::OsStr::new("qgroup"),
                    std::ffi::OsStr::new("limit"),
                    std::ffi::OsStr::new(&size_str),
                    std::ffi::OsStr::new(qgroup_id),
                    mount_point.as_os_str(),
                ],
            ) {
                Ok(_) => OpResult::ok(format!("quota set to {bytes} bytes")),
                Err(e) => OpResult::err(format!("btrfs qgroup limit failed: {e}")),
            }
        }
        None => {
            // btrfs qgroup limit none <qgroupid> <mount>
            match run_cmd(
                "btrfs",
                &[
                    std::ffi::OsStr::new("qgroup"),
                    std::ffi::OsStr::new("limit"),
                    std::ffi::OsStr::new("none"),
                    std::ffi::OsStr::new(qgroup_id),
                    mount_point.as_os_str(),
                ],
            ) {
                Ok(_) => OpResult::ok("quota limit removed"),
                Err(e) => OpResult::err(format!("btrfs qgroup limit none failed: {e}")),
            }
        }
    }
}

fn execute_create_subvolume(
    _fs_uuid: &str,
    fs_mount: &Path,
    name: &str,
    mount_point: &Path,
    quota: Option<u64>,
    compress: bool,
    fstab_path: &Path,
) -> OpResult {
    // Multi-step operation with rollback stack.
    // Steps:
    // 1. Mount top-level (ID 5) subvolume at a temporary path.
    // 2. btrfs subvolume create <toplevel>/<name>
    // 3. Set quota if requested.
    // 4. Unmount the top-level mount.
    // 5. Add fstab entry.
    // 6. Mount via fstab (mount <mount_point>).
    // 7. chown mount_point to the invoking user.

    let mut rollback: Vec<RollbackAction> = Vec::new();

    // Step 1: Mount top-level subvolume at a unique temp path.
    let toplevel_mount = PathBuf::from(format!("/tmp/btrfs-mgr-toplevel-{}", process::id()));
    if let Err(e) = std::fs::create_dir(&toplevel_mount) {
        return OpResult::err(format!(
            "failed to create temp dir {}: {e}",
            toplevel_mount.display()
        ));
    }
    rollback.push(RollbackAction::RemoveDir(toplevel_mount.clone()));

    let mount_result = run_cmd(
        "mount",
        &[
            std::ffi::OsStr::new("-o"),
            std::ffi::OsStr::new("subvolid=5"),
            fs_mount.as_os_str(),
            toplevel_mount.as_os_str(),
        ],
    );
    if let Err(e) = mount_result {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to mount top-level subvolume: {e}"));
    }
    rollback.push(RollbackAction::Unmount(toplevel_mount.clone()));

    // Step 2: Create the subvolume.
    let subvol_path = toplevel_mount.join(name);
    let create_result = run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("subvolume"),
            std::ffi::OsStr::new("create"),
            subvol_path.as_os_str(),
        ],
    );
    if let Err(e) = create_result {
        execute_rollback(rollback);
        return OpResult::err(format!("btrfs subvolume create failed: {e}"));
    }
    rollback.push(RollbackAction::DeleteSubvolume(subvol_path.clone()));

    // Step 3: Set quota if requested.
    if let Some(quota_bytes) = quota {
        // We need the qgroup id. After creation the subvolume gets assigned a
        // qgroup automatically if quotas are enabled. We discover it by listing.
        let qgroup_result = find_qgroup_for_subvol(&subvol_path);
        match qgroup_result {
            Ok(qgroup_id) => {
                let size_str = quota_bytes.to_string();
                let limit_result = run_cmd(
                    "btrfs",
                    &[
                        std::ffi::OsStr::new("qgroup"),
                        std::ffi::OsStr::new("limit"),
                        std::ffi::OsStr::new(&size_str),
                        std::ffi::OsStr::new(&qgroup_id),
                        toplevel_mount.as_os_str(),
                    ],
                );
                if let Err(e) = limit_result {
                    execute_rollback(rollback);
                    return OpResult::err(format!("btrfs qgroup limit failed: {e}"));
                }
            }
            Err(e) => {
                // Non-fatal: quotas may not be enabled on this filesystem.
                eprintln!("note: could not set quota ({e}) — quotas may not be enabled");
            }
        }
    }

    // Step 4: Unmount the top-level mount (pop from rollback — success case).
    // We do this manually before the rollback actions are cleared.
    if let Err(e) = run_cmd("umount", &[toplevel_mount.as_os_str()]) {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to unmount top-level: {e}"));
    }
    // Remove the Unmount, RemoveDir, and DeleteSubvolume actions since the toplevel
    // is now unmounted. Replace DeleteSubvolume with DeleteSubvolRemount so rollback
    // can re-mount the toplevel to access the subvolume if a later step fails.
    let had_delete_subvol = rollback
        .iter()
        .any(|a| matches!(a, RollbackAction::DeleteSubvolume(_)));
    rollback.retain(|a| {
        !matches!(
            a,
            RollbackAction::Unmount(_)
                | RollbackAction::RemoveDir(_)
                | RollbackAction::DeleteSubvolume(_)
        )
    });
    if had_delete_subvol {
        rollback.push(RollbackAction::DeleteSubvolRemount {
            fs_mount: fs_mount.to_owned(),
            subvol_name: name.to_owned(),
        });
    }
    // Clean up the temp dir.
    let _ = std::fs::remove_dir(&toplevel_mount);

    // Step 5: Add fstab entry.
    let uuid_device = {
        // Build UUID= device string by reading the filesystem UUID.
        // The caller passed fs_uuid — use it directly.
        // We use LABEL= form only if UUID is empty; here we expect UUID.
        // Use the device path from /proc/self/mountinfo instead.
        // Since we have fs_mount and are root, read the UUID from blkid.
        match get_fs_uuid_for_mount(fs_mount) {
            Ok(uuid) => format!("UUID={uuid}"),
            Err(_) => {
                // Fallback: use the mount source directly.
                fs_mount.to_string_lossy().into_owned()
            }
        }
    };

    // Build mount options.
    let mut opts = format!("subvol=/{name}");
    if compress {
        opts.push_str(",compress=zstd:3");
    }

    // Load fstab, add entry, backup, save.
    let fstab_entry = crate::fstab::FstabEntry {
        device: uuid_device,
        mount_point: mount_point.to_string_lossy().into_owned(),
        fs_type: "btrfs".to_owned(),
        options: opts,
        dump: 0,
        pass: 0,
    };

    let mut editor = match FstabEditor::load(fstab_path) {
        Ok(e) => e,
        Err(e) => {
            execute_rollback(rollback);
            return OpResult::err(format!("failed to load fstab: {e}"));
        }
    };
    if let Err(e) = editor.backup() {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to backup fstab: {e}"));
    }
    if let Err(e) = editor.add_entry(fstab_entry) {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to add fstab entry: {e}"));
    }
    if let Err(e) = editor.save() {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to save fstab: {e}"));
    }
    rollback.push(RollbackAction::UndoFstabEntry {
        fstab_path: fstab_path.to_owned(),
        mount_point: mount_point.to_string_lossy().into_owned(),
    });

    // Step 6: Create mount point directory and mount via fstab.
    if !mount_point.exists() {
        if let Err(e) = std::fs::create_dir_all(mount_point) {
            execute_rollback(rollback);
            return OpResult::err(format!(
                "failed to create mount point {}: {e}",
                mount_point.display()
            ));
        }
        rollback.push(RollbackAction::RemoveDir(mount_point.to_owned()));
    }
    let mount_result = run_cmd("mount", &[mount_point.as_os_str()]);
    if let Err(e) = mount_result {
        execute_rollback(rollback);
        return OpResult::err(format!("failed to mount {}: {e}", mount_point.display()));
    }

    // Step 7: chown mount_point to the invoking user.
    // $SUDO_USER is set by sudo to the real user who ran the command.
    if let Ok(sudo_user) = std::env::var("SUDO_USER") {
        if !sudo_user.is_empty() {
            let chown_target = format!("{sudo_user}:{sudo_user}");
            if let Err(e) = run_cmd(
                "chown",
                &[std::ffi::OsStr::new(&chown_target), mount_point.as_os_str()],
            ) {
                // Non-fatal: the subvolume is created and mounted; chown failure is survivable.
                eprintln!(
                    "warning: chown {chown_target} {} failed: {e}",
                    mount_point.display()
                );
            }
        }
    }

    OpResult::ok(format!(
        "subvolume '{}' created and mounted at {}",
        name,
        mount_point.display()
    ))
}

fn execute_unmount_subvolume(
    mount_point: &Path,
    _subvol_name: &str,
    fstab_path: &Path,
) -> OpResult {
    // Step 1: Unmount the subvolume.
    if let Err(e) = run_cmd("umount", &[mount_point.as_os_str()]) {
        return OpResult::err(format!("failed to unmount {}: {e}", mount_point.display()));
    }

    // Step 2: Comment out the fstab entry.
    match FstabEditor::load(fstab_path) {
        Ok(mut editor) => {
            if let Err(e) = editor.backup() {
                return OpResult::err(format!("failed to backup fstab: {e}"));
            }
            let mp_str = mount_point.to_string_lossy();
            if let Err(e) = editor.comment_out(&mp_str) {
                return OpResult::err(format!("failed to comment out fstab entry: {e}"));
            }
            if let Err(e) = editor.save() {
                return OpResult::err(format!("failed to save fstab: {e}"));
            }
        }
        Err(e) => {
            return OpResult::err(format!("failed to load fstab: {e}"));
        }
    }

    OpResult::ok(format!(
        "subvolume at {} unmounted and removed from fstab",
        mount_point.display()
    ))
}

fn execute_create_snapshot(source_mount: &Path, _fs_mount: &Path, snapshot_name: &str) -> OpResult {
    // Determine the parent directory for the snapshot.
    // Convention: place it in the same directory as the source subvolume.
    let parent_dir = source_mount.parent().unwrap_or_else(|| Path::new("/"));
    let snapshot_path = parent_dir.join(snapshot_name);

    match run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("subvolume"),
            std::ffi::OsStr::new("snapshot"),
            std::ffi::OsStr::new("-r"),
            source_mount.as_os_str(),
            snapshot_path.as_os_str(),
        ],
    ) {
        Ok(_) => OpResult::ok_with_data(
            format!("snapshot created at {}", snapshot_path.display()),
            snapshot_name,
        ),
        Err(e) => OpResult::err(format!("btrfs subvolume snapshot failed: {e}")),
    }
}

fn execute_delete_snapshot(fs_mount: &Path, snapshot_name: &str) -> OpResult {
    let snapshot_path = fs_mount.join(snapshot_name);
    match run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("subvolume"),
            std::ffi::OsStr::new("delete"),
            snapshot_path.as_os_str(),
        ],
    ) {
        Ok(_) => OpResult::ok(format!("snapshot '{snapshot_name}' deleted")),
        Err(e) => OpResult::err(format!("btrfs subvolume delete failed: {e}")),
    }
}

/// Permanently delete a btrfs subvolume by subvolume ID.
///
/// Uses `btrfs subvolume delete --subvolid <id> <any_mount_point>` so that a
/// toplevel (subvolid=5) mount is not required — any mounted path on the same
/// filesystem is sufficient.
fn execute_purge_subvolume(subvol_id: u64, any_mount_point: &Path, subvol_name: &str) -> OpResult {
    let id_str = subvol_id.to_string();
    match run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("subvolume"),
            std::ffi::OsStr::new("delete"),
            std::ffi::OsStr::new("--subvolid"),
            std::ffi::OsStr::new(&id_str),
            any_mount_point.as_os_str(),
        ],
    ) {
        Ok(_) => OpResult::ok(format!(
            "subvolume '{subvol_name}' (id={subvol_id}) permanently deleted"
        )),
        Err(e) => OpResult::err(format!("btrfs subvolume delete failed: {e}")),
    }
}

/// Mount an unmounted btrfs subvolume at `mount_point`.
///
/// Steps:
/// 1. Load fstab and look for a soft-removed entry via `find_commented_by_subvol_name`.
/// 2. If found and mount point matches: call `uncomment_entry` to restore it.
///    If found but mount point differs: treat as "not found" and add a fresh entry.
/// 3. If not found: add a fresh `FstabEntry` with `UUID=<uuid>` device, `subvol=/<name>`
///    plus optional `compress=zstd:3` options.
/// 4. Backup + save fstab.
/// 5. `mkdir -p <mount_point>` if it doesn't exist (track for rollback).
/// 6. `mount <mount_point>` (fstab supplies device and options).
/// 7. `chown $SUDO_USER:$SUDO_USER <mount_point>` if `SUDO_USER` is set (non-fatal).
/// 8. On any failure after fstab was modified: rollback (re-comment or remove entry, rmdir).
fn execute_mount_subvolume(
    device_path: &Path,
    subvol_name: &str,
    mount_point: &Path,
    compress: bool,
    fstab_path: &Path,
) -> OpResult {
    // Resolve device UUID from the device path using blkid.
    // We need UUID=<uuid> in the fstab entry so the entry is portable across device renames.
    let fs_uuid = match get_fs_uuid_for_device(device_path) {
        Ok(u) => u,
        Err(e) => return OpResult::err(format!("failed to determine filesystem UUID: {e}")),
    };

    // Track whether we created the mount point directory (for rollback).
    let mut created_mount_dir = false;

    // -----------------------------------------------------------------------
    // Step 1-4: fstab entry — restore existing commented entry or add fresh.
    // -----------------------------------------------------------------------
    let mut editor = match FstabEditor::load(fstab_path) {
        Ok(e) => e,
        Err(e) => return OpResult::err(format!("failed to load fstab: {e}")),
    };

    let mount_point_str = mount_point.to_string_lossy();

    // Check for a soft-removed entry matching this subvolume name.
    let existing_commented = editor.find_commented_by_subvol_name(subvol_name);
    let restore_existing = existing_commented
        .as_ref()
        .is_some_and(|e| e.mount_point == mount_point_str.as_ref());

    if restore_existing {
        // Uncomment the existing entry (mount point matches).
        if let Err(e) = editor.uncomment_entry(&mount_point_str) {
            return OpResult::err(format!("failed to restore fstab entry: {e}"));
        }
    } else {
        // Build a fresh fstab entry.
        // Options: subvol=/<name> and optionally compress=zstd:3.
        let options = if compress {
            format!("subvol=/{subvol_name},compress=zstd:3")
        } else {
            format!("subvol=/{subvol_name}")
        };
        let entry = crate::fstab::FstabEntry {
            device: format!("UUID={fs_uuid}"),
            mount_point: mount_point_str.into_owned(),
            fs_type: "btrfs".to_owned(),
            options,
            dump: 0,
            pass: 0,
        };
        if let Err(e) = editor.add_entry(entry) {
            return OpResult::err(format!("failed to add fstab entry: {e}"));
        }
    }

    if let Err(e) = editor.backup() {
        return OpResult::err(format!("failed to backup fstab: {e}"));
    }
    if let Err(e) = editor.save() {
        return OpResult::err(format!("failed to save fstab: {e}"));
    }
    // From here on, fstab has been modified. All failure paths must rollback.

    // -----------------------------------------------------------------------
    // Step 5: Create mount point directory if it doesn't exist.
    // -----------------------------------------------------------------------
    if !mount_point.exists() {
        if let Err(e) = std::fs::create_dir_all(mount_point) {
            rollback_fstab_mount_entry(fstab_path, &mount_point.to_string_lossy());
            return OpResult::err(format!(
                "failed to create mount point {}: {e}",
                mount_point.display()
            ));
        }
        created_mount_dir = true;
    }

    // -----------------------------------------------------------------------
    // Step 6: Mount via fstab entry.
    // -----------------------------------------------------------------------
    if let Err(e) = run_cmd("mount", &[mount_point.as_os_str()]) {
        // Rollback: re-comment fstab entry, remove dir if we created it.
        rollback_fstab_mount_entry(fstab_path, &mount_point.to_string_lossy());
        if created_mount_dir {
            let _ = std::fs::remove_dir(mount_point);
        }
        return OpResult::err(format!("failed to mount {}: {e}", mount_point.display()));
    }

    // -----------------------------------------------------------------------
    // Step 7: chown mount point to the invoking user (non-fatal).
    // -----------------------------------------------------------------------
    if let Ok(sudo_user) = std::env::var("SUDO_USER") {
        if !sudo_user.is_empty() {
            let chown_target = format!("{sudo_user}:{sudo_user}");
            if let Err(e) = run_cmd(
                "chown",
                &[std::ffi::OsStr::new(&chown_target), mount_point.as_os_str()],
            ) {
                // Non-fatal: mount succeeded; ownership change failed.
                eprintln!(
                    "warning: chown {chown_target} {} failed: {e}",
                    mount_point.display()
                );
            }
        }
    }

    OpResult::ok(format!(
        "subvolume '{}' mounted at {}",
        subvol_name,
        mount_point.display()
    ))
}

/// Roll back a fstab modification by re-commenting the entry for `mount_point`.
///
/// Best-effort — logs to stderr on failure but does not propagate.
fn rollback_fstab_mount_entry(fstab_path: &Path, mount_point: &str) {
    match FstabEditor::load(fstab_path) {
        Ok(mut editor) => {
            if let Err(e) = editor.comment_out(mount_point) {
                eprintln!("rollback: fstab comment_out {mount_point}: {e}");
            }
            if let Err(e) = editor.save() {
                eprintln!("rollback: fstab save: {e}");
            }
        }
        Err(e) => {
            eprintln!("rollback: fstab load {}: {e}", fstab_path.display());
        }
    }
}

/// Determine the filesystem UUID for a block device using `blkid`.
fn get_fs_uuid_for_device(device_path: &Path) -> Result<String, String> {
    let out = run_cmd(
        "blkid",
        &[
            std::ffi::OsStr::new("-s"),
            std::ffi::OsStr::new("UUID"),
            std::ffi::OsStr::new("-o"),
            std::ffi::OsStr::new("value"),
            device_path.as_os_str(),
        ],
    )?;
    let uuid = out.trim().to_owned();
    if uuid.is_empty() {
        return Err(format!(
            "blkid returned empty UUID for {}",
            device_path.display()
        ));
    }
    Ok(uuid)
}

fn execute_start_scrub(mount_point: &Path) -> OpResult {
    match run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("scrub"),
            std::ffi::OsStr::new("start"),
            mount_point.as_os_str(),
        ],
    ) {
        Ok(_) => OpResult::ok(format!("scrub started on {}", mount_point.display())),
        Err(e) => OpResult::err(format!("btrfs scrub start failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Low-level subprocess helper
// ---------------------------------------------------------------------------

/// Run a command synchronously, returning stdout on success or an error message.
///
/// All arguments are passed via `OsStr` — no shell interpolation.
fn run_cmd(prog: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let output = process::Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("{prog} exited with {}: {stderr}", output.status,))
    }
}

/// Look up the filesystem UUID for a given mount point using `findmnt`.
fn get_fs_uuid_for_mount(mount: &Path) -> Result<String, String> {
    let out = run_cmd(
        "findmnt",
        &[
            std::ffi::OsStr::new("-n"),
            std::ffi::OsStr::new("-o"),
            std::ffi::OsStr::new("UUID"),
            mount.as_os_str(),
        ],
    )?;
    let uuid = out.trim().to_owned();
    if uuid.is_empty() {
        return Err("findmnt returned empty UUID".to_owned());
    }
    Ok(uuid)
}

/// Discover the qgroup id for a newly created subvolume by running
/// `btrfs subvolume show` and parsing the `Subvolume ID:` field.
fn find_qgroup_for_subvol(subvol_path: &Path) -> Result<String, String> {
    let out = run_cmd(
        "btrfs",
        &[
            std::ffi::OsStr::new("subvolume"),
            std::ffi::OsStr::new("show"),
            subvol_path.as_os_str(),
        ],
    )?;

    for line in out.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Subvolume ID:") {
            let id_str = rest.trim();
            if id_str.parse::<u64>().is_ok() {
                return Ok(format!("0/{id_str}"));
            }
        }
    }
    Err(format!(
        "could not parse subvolume ID from `btrfs subvolume show {}`",
        subvol_path.display()
    ))
}

// ---------------------------------------------------------------------------
// Input validation helper (not in fstab.rs)
// ---------------------------------------------------------------------------

/// Validate a qgroup id string: must match `<level>/<id>` with numeric parts.
fn validate_qgroup_id(id: &str) -> Result<(), String> {
    let parts: Vec<&str> = id.splitn(2, '/').collect();
    if parts.len() != 2 {
        return Err(format!("qgroup id {id:?} must be in `level/id` form"));
    }
    if parts[0].parse::<u64>().is_err() {
        return Err(format!("qgroup level {:?} is not a number", parts[0]));
    }
    if parts[1].parse::<u64>().is_err() {
        return Err(format!("qgroup subvol id {:?} is not a number", parts[1]));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // InternalOp serialisation round-trip
    // -----------------------------------------------------------------------

    #[test]
    fn internal_op_change_quota_round_trips() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("/mnt/data"),
            qgroup_id: "0/256".to_owned(),
            limit: Some(1_073_741_824),
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        let InternalOp::ChangeQuota {
            mount_point,
            qgroup_id,
            limit,
        } = decoded
        else {
            panic!("wrong variant after round-trip");
        };
        assert_eq!(mount_point, PathBuf::from("/mnt/data"));
        assert_eq!(qgroup_id, "0/256");
        assert_eq!(limit, Some(1_073_741_824));
    }

    #[test]
    fn internal_op_change_quota_none_limit_round_trips() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("/mnt/x"),
            qgroup_id: "0/512".to_owned(),
            limit: None,
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        let InternalOp::ChangeQuota { limit, .. } = decoded else {
            panic!("wrong variant");
        };
        assert!(limit.is_none());
    }

    #[test]
    fn internal_op_create_subvolume_round_trips() {
        let op = InternalOp::CreateSubvolume {
            fs_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            fs_mount: PathBuf::from("/mnt/root"),
            name: "@newsub".to_owned(),
            mount_point: PathBuf::from("/home/user/newsub"),
            quota: Some(10_737_418_240),
            compress: true,
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        let InternalOp::CreateSubvolume { name, compress, .. } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(name, "@newsub");
        assert!(compress);
    }

    #[test]
    fn internal_op_unmount_subvolume_round_trips() {
        let op = InternalOp::UnmountSubvolume {
            mount_point: PathBuf::from("/home/user/old"),
            subvol_name: "@old".to_owned(),
        };
        let json = serde_json::to_string(&op).unwrap();
        // Wire format uses "RemoveSubvolume" for backwards-compat with older sudo children.
        assert!(
            json.contains("\"RemoveSubvolume\""),
            "expected RemoveSubvolume in wire JSON, got: {json}"
        );
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        assert!(matches!(decoded, InternalOp::UnmountSubvolume { .. }));
    }

    #[test]
    fn internal_op_create_snapshot_round_trips() {
        let op = InternalOp::CreateSnapshot {
            source_mount: PathBuf::from("/home/user/data"),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            snapshot_name: "@data-snap-20260405-1200".to_owned(),
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        let InternalOp::CreateSnapshot { snapshot_name, .. } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(snapshot_name, "@data-snap-20260405-1200");
    }

    #[test]
    fn internal_op_delete_snapshot_round_trips() {
        let op = InternalOp::DeleteSnapshot {
            fs_mount: PathBuf::from("/mnt/btrfs"),
            snapshot_name: "@snap-old".to_owned(),
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        assert!(matches!(decoded, InternalOp::DeleteSnapshot { .. }));
    }

    #[test]
    fn internal_op_start_scrub_round_trips() {
        let op = InternalOp::StartScrub {
            mount_point: PathBuf::from("/mnt/data"),
        };
        let json = serde_json::to_string(&op).unwrap();
        let decoded: InternalOp = serde_json::from_str(&json).unwrap();
        assert!(matches!(decoded, InternalOp::StartScrub { .. }));
    }

    #[test]
    fn op_result_success_serialises_correctly() {
        let r = OpResult::ok("quota updated");
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("quota updated"));
    }

    #[test]
    fn op_result_error_serialises_correctly() {
        let r = OpResult::err("permission denied");
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":false"));
        assert!(json.contains("permission denied"));
    }

    // -----------------------------------------------------------------------
    // InternalOp::validate
    // -----------------------------------------------------------------------

    #[test]
    fn validate_change_quota_valid() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("/mnt/data"),
            qgroup_id: "0/256".to_owned(),
            limit: Some(1024),
        };
        assert!(op.validate().is_ok());
    }

    #[test]
    fn validate_change_quota_relative_path_fails() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("relative/path"),
            qgroup_id: "0/256".to_owned(),
            limit: None,
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_change_quota_bad_qgroup_id_fails() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("/mnt/data"),
            qgroup_id: "not-a-qgroup".to_owned(),
            limit: None,
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_create_subvolume_invalid_name_fails() {
        let op = InternalOp::CreateSubvolume {
            fs_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            name: "a/b".to_owned(), // contains slash
            mount_point: PathBuf::from("/home/user/ab"),
            quota: None,
            compress: false,
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_create_subvolume_invalid_uuid_fails() {
        let op = InternalOp::CreateSubvolume {
            fs_uuid: "not!a!uuid".to_owned(),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            name: "@valid".to_owned(),
            mount_point: PathBuf::from("/home/user/valid"),
            quota: None,
            compress: false,
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_unmount_subvolume_valid() {
        let op = InternalOp::UnmountSubvolume {
            mount_point: PathBuf::from("/home/user/old"),
            subvol_name: "@old".to_owned(),
        };
        assert!(op.validate().is_ok());
    }

    // -----------------------------------------------------------------------
    // validate_qgroup_id
    // -----------------------------------------------------------------------

    #[test]
    fn validate_qgroup_id_accepts_valid() {
        assert!(validate_qgroup_id("0/256").is_ok());
        assert!(validate_qgroup_id("1/0").is_ok());
    }

    #[test]
    fn validate_qgroup_id_rejects_no_slash() {
        assert!(validate_qgroup_id("0256").is_err());
    }

    #[test]
    fn validate_qgroup_id_rejects_non_numeric_level() {
        assert!(validate_qgroup_id("abc/256").is_err());
    }

    #[test]
    fn validate_qgroup_id_rejects_non_numeric_id() {
        assert!(validate_qgroup_id("0/abc").is_err());
    }

    // -----------------------------------------------------------------------
    // validate_qgroup_id: additional edge cases
    // -----------------------------------------------------------------------

    #[test]
    fn validate_qgroup_id_rejects_empty_string() {
        assert!(validate_qgroup_id("").is_err());
    }

    #[test]
    fn validate_qgroup_id_rejects_single_slash() {
        // "/" splits into ["", ""] — both are non-numeric.
        assert!(validate_qgroup_id("/").is_err());
    }

    #[test]
    fn validate_qgroup_id_rejects_multiple_slashes() {
        // "0/1/2" — splitn(2) yields ["0", "1/2"]; "1/2" is not a u64.
        assert!(validate_qgroup_id("0/1/2").is_err());
    }

    #[test]
    fn validate_qgroup_id_rejects_only_slash_no_digits() {
        assert!(validate_qgroup_id("a/b").is_err());
    }

    #[test]
    fn validate_qgroup_id_accepts_large_numeric_values() {
        // u64::MAX / u64::MAX should still parse correctly.
        let large = format!("{}/{}", u64::MAX, u64::MAX);
        assert!(validate_qgroup_id(&large).is_ok());
    }

    // -----------------------------------------------------------------------
    // InternalOp::validate: path traversal attempts
    // -----------------------------------------------------------------------

    #[test]
    fn validate_create_subvolume_dotdot_in_mount_point_is_absolute_so_passes() {
        // PathBuf::from("/home/../data") is_absolute() == true; validation only
        // requires absolute path and no NUL, so this passes the validate check.
        // (Path canonicalization happens at the OS level, not in validate.)
        let op = InternalOp::CreateSubvolume {
            fs_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            name: "@data".to_owned(),
            mount_point: PathBuf::from("/home/../data"),
            quota: None,
            compress: false,
        };
        // validate() passes because the path IS absolute (starts with /).
        // The ".." traversal is a filesystem-level concern, not a field-format concern.
        assert!(op.validate().is_ok());
    }

    #[test]
    fn validate_create_subvolume_relative_fs_mount_fails() {
        let op = InternalOp::CreateSubvolume {
            fs_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            fs_mount: PathBuf::from("not/absolute"),
            name: "@home".to_owned(),
            mount_point: PathBuf::from("/home/user"),
            quota: None,
            compress: false,
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_snapshot_relative_source_mount_fails() {
        let op = InternalOp::CreateSnapshot {
            source_mount: PathBuf::from("relative/source"),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            snapshot_name: "@snap".to_owned(),
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_snapshot_slash_in_name_fails() {
        let op = InternalOp::CreateSnapshot {
            source_mount: PathBuf::from("/mnt/home"),
            fs_mount: PathBuf::from("/mnt/btrfs"),
            snapshot_name: "bad/name".to_owned(),
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_delete_snapshot_empty_name_fails() {
        let op = InternalOp::DeleteSnapshot {
            fs_mount: PathBuf::from("/mnt/btrfs"),
            snapshot_name: String::new(),
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_unmount_subvolume_empty_name_fails() {
        let op = InternalOp::UnmountSubvolume {
            mount_point: PathBuf::from("/mnt/old"),
            subvol_name: String::new(),
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_start_scrub_relative_path_fails() {
        let op = InternalOp::StartScrub {
            mount_point: PathBuf::from("mnt/data"),
        };
        assert!(op.validate().is_err());
    }

    #[test]
    fn validate_start_scrub_valid_absolute_path_passes() {
        let op = InternalOp::StartScrub {
            mount_point: PathBuf::from("/mnt/data"),
        };
        assert!(op.validate().is_ok());
    }

    // -----------------------------------------------------------------------
    // OpResult: data field populated vs. absent
    // -----------------------------------------------------------------------

    #[test]
    fn op_result_with_data_round_trips() {
        let r = OpResult::ok_with_data("snapshot created", "@home-snap-20260405-1200");
        assert!(r.success);
        assert_eq!(r.data.as_deref(), Some("@home-snap-20260405-1200"));

        let json = serde_json::to_string(&r).unwrap();
        let decoded: OpResult = serde_json::from_str(&json).unwrap();
        assert!(decoded.success);
        assert_eq!(decoded.data.as_deref(), Some("@home-snap-20260405-1200"));
    }

    #[test]
    fn op_result_error_has_no_data() {
        let r = OpResult::err("mount failed");
        assert!(!r.success);
        assert!(r.data.is_none());
    }

    #[test]
    fn op_result_success_has_none_data_by_default() {
        let r = OpResult::ok("quota removed");
        assert!(r.success);
        assert!(r.data.is_none());
    }

    // -----------------------------------------------------------------------
    // execute_op validation gate: invalid op returns error OpResult, no syscall
    // -----------------------------------------------------------------------

    #[test]
    fn execute_op_validation_failure_returns_error_op_result() {
        // A relative mount_point must fail validation before any btrfs command runs.
        let op = InternalOp::StartScrub {
            mount_point: PathBuf::from("not/absolute"),
        };
        let result = PrivilegeGate::execute_op(op, std::path::Path::new("/etc/fstab"));
        assert!(!result.success);
        assert!(result.message.contains("validation error"));
    }

    #[test]
    fn execute_op_bad_qgroup_id_returns_validation_error() {
        let op = InternalOp::ChangeQuota {
            mount_point: PathBuf::from("/mnt/data"),
            qgroup_id: "badformat".to_owned(),
            limit: Some(1024),
        };
        let result = PrivilegeGate::execute_op(op, std::path::Path::new("/etc/fstab"));
        assert!(!result.success);
        assert!(result.message.contains("validation error"));
    }

    // -----------------------------------------------------------------------
    // InternalOp serde: unknown variant produces an error (forward compatibility)
    // -----------------------------------------------------------------------

    #[test]
    fn deserialize_unknown_internal_op_variant_returns_error() {
        let json = r#"{"UnknownOp":{"field":"value"}}"#;
        let result: Result<InternalOp, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // OpResult: JSON field names match the contract ("success", "message", "data")
    // -----------------------------------------------------------------------

    #[test]
    fn op_result_json_has_expected_field_names() {
        let r = OpResult::ok("test");
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\""));
        assert!(json.contains("\"message\""));
        assert!(json.contains("\"data\""));
    }

    // -----------------------------------------------------------------------
    // is_root
    // -----------------------------------------------------------------------

    #[test]
    fn is_root_returns_false_in_normal_test_context() {
        // Tests are run as a normal user; EUID != 0.
        assert!(!PrivilegeGate::is_root());
    }
}
