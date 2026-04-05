//! Btrfs command execution layer.
//!
//! [`BtrfsRunner`] spawns async tasks to execute btrfs and related commands,
//! sending results back to the event loop via a bounded mpsc channel.
//!
//! All subprocess arguments are passed via [`tokio::process::Command::arg`] —
//! never interpolated into a shell command string — to prevent injection.

pub mod parsers;
pub mod types;

use std::path::{Path, PathBuf};

use tokio::process::Command;
use tokio::sync::mpsc;

use crate::app::Message;
use crate::config::AppConfig;
use crate::model::{Filesystem, QuotaInfo, Subvolume};
use crate::privilege::{InternalOp, PrivilegeGate};

use self::types::{LsblkDevice, LsblkOutput, MountInfo, SubvolListEntry};

/// Error type for btrfs command execution and parsing failures.
#[derive(Debug, thiserror::Error)]
#[allow(dead_code)] // VersionTooOld constructed in main.rs version check (via parsers).
pub enum BtrfsError {
    #[error("btrfs command failed: {cmd} — {stderr}")]
    CommandFailed { cmd: String, stderr: String },

    #[error("failed to parse btrfs output: {context} — {detail}")]
    ParseError { context: String, detail: String },

    #[error(
        "btrfs-progs version {found_major}.{found_minor} is below minimum {min_major}.{min_minor}"
    )]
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

/// Executes btrfs and related commands as async tasks, sending results via channel.
///
/// The sender end of the bounded channel is cloned per spawned task; the bounded
/// capacity (64) provides back-pressure and prevents unbounded memory growth if
/// commands complete faster than the event loop processes them.
pub struct BtrfsRunner {
    tx: mpsc::Sender<Message>,
    config: AppConfig,
}

impl BtrfsRunner {
    pub fn new(tx: mpsc::Sender<Message>, config: AppConfig) -> Self {
        Self { tx, config }
    }

    /// Execute a command by spawning appropriate async tasks.
    ///
    /// Results are sent back via the channel as [`Message`] variants.
    /// This method returns immediately; work happens in the background.
    pub fn execute(&self, cmd: crate::app::Command) {
        match cmd {
            crate::app::Command::LoadData => self.spawn_load_data(),
            crate::app::Command::Quit => { /* handled by event loop directly */ }
            crate::app::Command::None => {}
            crate::app::Command::Batch(cmds) => {
                for c in cmds {
                    self.execute(c);
                }
            }

            // Privileged commands — dispatched via PrivilegeGate.
            crate::app::Command::ChangeQuota {
                mount_point,
                qgroup_id,
                limit,
            } => {
                let op = InternalOp::ChangeQuota {
                    mount_point,
                    qgroup_id,
                    limit,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::QuotaChanged(Ok(()))
                    } else {
                        Message::QuotaChanged(Err(result.message))
                    }
                });
            }

            crate::app::Command::CreateSubvolume {
                fs_uuid,
                fs_mount,
                name,
                mount_point,
                quota,
                compress,
            } => {
                let op = InternalOp::CreateSubvolume {
                    fs_uuid,
                    fs_mount,
                    name,
                    mount_point,
                    quota,
                    compress,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SubvolCreated(Ok(()))
                    } else {
                        Message::SubvolCreated(Err(result.message))
                    }
                });
            }

            crate::app::Command::UnmountSubvolume {
                mount_point,
                subvol_name,
            } => {
                let op = InternalOp::UnmountSubvolume {
                    mount_point,
                    subvol_name,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SubvolUnmounted(Ok(()))
                    } else {
                        Message::SubvolUnmounted(Err(result.message))
                    }
                });
            }

            crate::app::Command::CreateSnapshot {
                source_mount,
                fs_mount,
                snapshot_name,
            } => {
                let op = InternalOp::CreateSnapshot {
                    source_mount,
                    fs_mount,
                    snapshot_name,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SnapshotCreated(Ok(result.data.unwrap_or_default()))
                    } else {
                        Message::SnapshotCreated(Err(result.message))
                    }
                });
            }

            crate::app::Command::DeleteSnapshot {
                fs_mount,
                snapshot_name,
            } => {
                let op = InternalOp::DeleteSnapshot {
                    fs_mount,
                    snapshot_name,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SnapshotDeleted(Ok(()))
                    } else {
                        Message::SnapshotDeleted(Err(result.message))
                    }
                });
            }

            crate::app::Command::StartScrub {
                mount_point,
                fs_uuid,
            } => {
                let op = InternalOp::StartScrub {
                    mount_point: mount_point.clone(),
                };
                self.spawn_privileged(op, move |result| {
                    if result.success {
                        Message::ScrubStarted {
                            result: Ok(()),
                            fs_uuid,
                            mount_point,
                        }
                    } else {
                        Message::ScrubStarted {
                            result: Err(result.message),
                            fs_uuid,
                            mount_point,
                        }
                    }
                });
            }

            crate::app::Command::PurgeSubvolume {
                subvol_id,
                any_mount_point,
                subvol_name,
            } => {
                let op = InternalOp::PurgeSubvolume {
                    subvol_id,
                    any_mount_point,
                    subvol_name,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SubvolPurged(Ok(()))
                    } else {
                        Message::SubvolPurged(Err(result.message))
                    }
                });
            }

            crate::app::Command::MountSubvolume {
                device_path,
                subvol_name,
                mount_point,
                compress,
            } => {
                let op = InternalOp::MountSubvolume {
                    device_path,
                    subvol_name,
                    mount_point,
                    compress,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SubvolMounted(Ok(()))
                    } else {
                        Message::SubvolMounted(Err(result.message))
                    }
                });
            }

            // Read-only data commands.
            crate::app::Command::LoadSnapshots { .. } => {}
            crate::app::Command::LoadCompStats { mount_point } => {
                self.spawn_load_comp_stats(mount_point);
            }

            crate::app::Command::LoadScrubStatus {
                mount_point,
                fs_uuid,
            } => self.spawn_load_scrub_status(mount_point, fs_uuid),

            crate::app::Command::LoadDeviceStats {
                mount_point,
                fs_uuid,
            } => self.spawn_load_device_stats(mount_point, fs_uuid),

            crate::app::Command::PollScrubStatus {
                mount_point,
                fs_uuid,
            } => self.spawn_poll_scrub(mount_point, fs_uuid),
        }
    }

    /// Spawn a task that runs `op` via `PrivilegeGate`, then maps the `OpResult`
    /// to a `Message` using `to_msg` and sends it on the channel.
    fn spawn_privileged<F>(&self, op: InternalOp, to_msg: F)
    where
        F: FnOnce(crate::privilege::OpResult) -> Message + Send + 'static,
    {
        let tx = self.tx.clone();
        let fstab_path = self.config.fstab_path.clone();

        tokio::spawn(async move {
            let msg = if PrivilegeGate::is_root() {
                // Already root (e.g. running via `sudo btrfs-mgr`): execute directly.
                let result = PrivilegeGate::execute_op(op, &fstab_path);
                to_msg(result)
            } else {
                // Not root — cannot perform privileged operations.
                to_msg(crate::privilege::OpResult {
                    success: false,
                    message: "This operation requires root. Run: sudo btrfs-mgr".to_owned(),
                    data: None,
                })
            };
            let _ = tx.send(msg).await;
        });
    }

    fn spawn_load_data(&self) {
        let tx = self.tx.clone();
        let timeout_secs = self.config.cmd_timeout_secs;

        tokio::spawn(async move {
            let result = load_all_data(timeout_secs).await;
            let msg = Message::DataLoaded(result.map_err(|e| e.to_string()));
            // send().await on a bounded channel blocks until space is available.
            // The only error case is receiver-dropped (app shutting down) — safe to ignore.
            let _ = tx.send(msg).await;
        });
    }

    /// Spawn a background task that runs `compsize <mount_point>` and sends the
    /// result back as [`Message::CompStatsLoaded`].
    ///
    /// `compsize` is a separate tool (not part of btrfs-progs). If it is not
    /// installed the error is surfaced as a user-readable message.
    fn spawn_load_comp_stats(&self, mount_point: std::path::PathBuf) {
        let tx = self.tx.clone();
        let timeout_secs = self.config.compsize_timeout_secs;

        tokio::spawn(async move {
            let result = run_compsize(&mount_point, timeout_secs).await;
            let msg = Message::CompStatsLoaded {
                mount_point,
                result: result.map_err(|e| e.to_string()),
            };
            let _ = tx.send(msg).await;
        });
    }

    /// Spawn a task that runs `btrfs scrub status -R <mount>` and sends
    /// [`Message::ScrubStatusLoaded`] with the parsed result.
    fn spawn_load_scrub_status(&self, mount_point: PathBuf, fs_uuid: String) {
        let tx = self.tx.clone();
        let timeout_secs = self.config.cmd_timeout_secs;

        tokio::spawn(async move {
            let result = run_scrub_status(&mount_point, timeout_secs).await;
            let msg = Message::ScrubStatusLoaded {
                fs_uuid,
                result: result.map_err(|e| e.to_string()),
            };
            let _ = tx.send(msg).await;
        });
    }

    /// Spawn a task that runs `btrfs device stats <mount>` and sends
    /// [`Message::DeviceStatsLoaded`] with the parsed result.
    fn spawn_load_device_stats(&self, mount_point: PathBuf, fs_uuid: String) {
        let tx = self.tx.clone();
        let timeout_secs = self.config.cmd_timeout_secs;

        tokio::spawn(async move {
            let result = run_device_stats(&mount_point, timeout_secs).await;
            let msg = Message::DeviceStatsLoaded {
                fs_uuid,
                result: result.map_err(|e| e.to_string()),
            };
            let _ = tx.send(msg).await;
        });
    }

    /// Spawn a background polling loop that sends [`Message::ScrubStatusLoaded`]
    /// every `scrub_poll_secs` seconds while the scrub is still running.
    ///
    /// The loop stops automatically when the stored scrub status transitions out
    /// of `Running` — it does this by re-running the status command and checking
    /// the result. The check is done inside the loop to avoid holding a lock or
    /// shared-state reference across the await point.
    fn spawn_poll_scrub(&self, mount_point: PathBuf, fs_uuid: String) {
        let tx = self.tx.clone();
        let timeout_secs = self.config.cmd_timeout_secs;
        let poll_interval = self.config.scrub_poll_secs;

        tokio::spawn(async move {
            use crate::model::ScrubStatus;
            use tokio::time::{sleep, Duration};

            loop {
                // Wait one interval before polling (the caller already issued an
                // immediate LoadScrubStatus on start).
                sleep(Duration::from_secs(poll_interval)).await;

                let result = run_scrub_status(&mount_point, timeout_secs).await;

                // Decide whether to continue polling before sending the message.
                let keep_polling = match &result {
                    Ok(info) => info.status == ScrubStatus::Running,
                    // On error keep polling — a transient failure should not kill the loop.
                    Err(_) => true,
                };

                let msg = Message::ScrubStatusLoaded {
                    fs_uuid: fs_uuid.clone(),
                    result: result.map_err(|e| e.to_string()),
                };
                // If the receiver is gone (app exited) we stop silently.
                if tx.send(msg).await.is_err() {
                    return;
                }

                if !keep_polling {
                    return;
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Data loading helpers
// ---------------------------------------------------------------------------

/// Read `/proc/self/mountinfo`, run `btrfs filesystem df --raw` per filesystem, then merge.
///
/// Subvolume data comes from mountinfo (no root required). Quota info is unavailable
/// without root — subvolumes receive `QuotaInfo::default()` (all zeros / no limits).
async fn load_all_data(timeout_secs: u64) -> Result<Vec<Filesystem>, BtrfsError> {
    // Discover btrfs devices via lsblk for device metadata (model, label, uuid).
    let lsblk_output = run_lsblk(timeout_secs).await?;
    let btrfs_devices = collect_btrfs_devices(&lsblk_output.blockdevices, None);

    // Read all btrfs mounts from /proc/self/mountinfo (no root required).
    let mountinfo_content = tokio::fs::read_to_string("/proc/self/mountinfo")
        .await
        .map_err(BtrfsError::Io)?;
    let all_mounts = parsers::parse_mountinfo(&mountinfo_content);

    let mut filesystems: Vec<Filesystem> = Vec::with_capacity(btrfs_devices.len());

    for (device, effective_model) in &btrfs_devices {
        let Some(uuid) = &device.uuid else {
            continue;
        };

        // Find all mountinfo entries for this device.
        let device_path = format!("/dev/{}", device.name);
        let device_mounts: Vec<&MountInfo> = all_mounts
            .iter()
            .filter(|m| m.device == device_path)
            .collect();

        if device_mounts.is_empty() {
            continue;
        }

        // Use the first available mount point to query filesystem usage via statvfs.
        let any_mount = device_mounts[0].mount_point.clone();

        let (total_bytes, used_bytes, free_bytes) = stat_fs_usage(&any_mount)?;

        // Read quota data from sysfs (no root required).
        let qgroup_list = read_qgroup_sysfs(uuid);

        // When running as root, augment with `btrfs subvolume list -u` to discover
        // unmounted subvolumes and fill in UUID/generation for mounted ones.
        let subvolumes = if PrivilegeGate::is_root() {
            match run_btrfs_subvol_list(&any_mount, timeout_secs).await {
                Ok(subvol_list) => {
                    merge_subvolumes_with_list(uuid, &device_mounts, &subvol_list, &qgroup_list)
                }
                Err(err) => {
                    // Graceful fallback: log the error and use mountinfo-only data.
                    eprintln!(
                        "WARN btrfs-mgr: fs_uuid={uuid} btrfs subvolume list failed; falling back to mountinfo-only data: {err}"
                    );
                    merge_subvolumes(uuid, &device_mounts, &qgroup_list)
                }
            }
        } else {
            merge_subvolumes(uuid, &device_mounts, &qgroup_list)
        };

        filesystems.push(Filesystem {
            label: device
                .label
                .clone()
                .unwrap_or_else(|| "(no label)".to_owned()),
            uuid: uuid.clone(),
            device_path,
            device_model: effective_model.unwrap_or("Unknown").to_owned(),
            total_bytes,
            used_bytes,
            free_bytes,
            subvolumes,
            any_mount_point: any_mount,
        });
    }

    Ok(filesystems)
}

/// Flatten the lsblk tree and return btrfs devices with inherited parent model.
///
/// Partitions (children) often have `model: null` — the model belongs to the
/// parent disk device. This function propagates the parent model downward.
fn collect_btrfs_devices<'a>(
    devices: &'a [LsblkDevice],
    parent_model: Option<&'a str>,
) -> Vec<(&'a LsblkDevice, Option<&'a str>)> {
    let mut result = Vec::new();
    for dev in devices {
        let effective_model = dev.model.as_deref().or(parent_model);
        if dev.fstype.as_deref() == Some("btrfs") {
            result.push((dev, effective_model));
        }
        if let Some(children) = &dev.children {
            result.extend(collect_btrfs_devices(children, effective_model));
        }
    }
    result
}

/// Return the first non-null mount point from an lsblk device entry.
#[allow(dead_code)] // Retained for tests and future use in Phase 2+ mount resolution.
fn first_mount_point(device: &LsblkDevice) -> Option<String> {
    device
        .mountpoints
        .as_ref()?
        .iter()
        .find_map(|mp| mp.clone())
}

/// Get filesystem usage via statvfs (same numbers as `df`).
///
/// Returns (total_bytes, used_bytes, free_bytes).
fn stat_fs_usage(mount_point: &Path) -> Result<(u64, u64, u64), BtrfsError> {
    let stat = nix::sys::statvfs::statvfs(mount_point).map_err(|e| BtrfsError::CommandFailed {
        cmd: format!("statvfs({})", mount_point.display()),
        stderr: e.to_string(),
    })?;
    let block_size = stat.fragment_size() as u64;
    let total = stat.blocks() as u64 * block_size;
    let free = stat.blocks_available() as u64 * block_size;
    let used = total.saturating_sub(free);
    Ok((total, used, free))
}

/// Build subvolume list from mountinfo entries for a single filesystem device.
///
/// Each mounted btrfs subvolume appears as one [`MountInfo`] entry. Quota info
/// comes from `btrfs qgroup show` (requires root; empty if unavailable).
fn merge_subvolumes(
    fs_uuid: &str,
    device_mounts: &[&MountInfo],
    qgroup_list: &[parsers::QgroupInfo],
) -> Vec<Subvolume> {
    device_mounts
        .iter()
        .filter_map(|m| {
            let id = m.subvol_id?;

            let path = m
                .subvol_path
                .clone()
                .unwrap_or_else(|| m.mount_point.to_string_lossy().into_owned());

            let name = path
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or(&path)
                .to_owned();

            // Look up quota from qgroup data (0/<subvol_id>).
            let qgroup_id = format!("0/{id}");
            let quota = qgroup_list
                .iter()
                .find(|q| q.qgroupid == qgroup_id)
                .map(|q| QuotaInfo {
                    qgroup_id: q.qgroupid.clone(),
                    referenced: q.referenced,
                    exclusive: q.exclusive,
                    max_referenced: if q.max_referenced == 0 {
                        None
                    } else {
                        Some(q.max_referenced)
                    },
                    max_exclusive: if q.max_exclusive == 0 {
                        None
                    } else {
                        Some(q.max_exclusive)
                    },
                })
                .unwrap_or_default();

            Some(Subvolume {
                id,
                name,
                path,
                mount_point: Some(m.mount_point.clone()),
                is_mounted: true,
                is_snapshot: false,
                is_readonly: false,
                parent_uuid: None,
                uuid: String::new(),
                generation: 0,
                quota,
                compress: m.compress.clone(),
                fs_uuid: fs_uuid.to_owned(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Subprocess runners
// ---------------------------------------------------------------------------

/// Read qgroup data from sysfs — no root required.
///
/// Path: `/sys/fs/btrfs/<uuid>/qgroups/0_<id>/{referenced,max_referenced,exclusive,max_exclusive}`
///
/// Returns an empty Vec if sysfs entries don't exist (quotas not enabled).
fn read_qgroup_sysfs(fs_uuid: &str) -> Vec<parsers::QgroupInfo> {
    let base = PathBuf::from(format!("/sys/fs/btrfs/{fs_uuid}/qgroups"));
    let entries = match std::fs::read_dir(&base) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };

    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // Qgroup dirs are named "0_<id>" (e.g. "0_256")
            if !name.starts_with("0_") {
                return None;
            }
            let dir = entry.path();
            let qgroupid = name.replace('_', "/"); // "0_256" -> "0/256"

            let referenced = read_sysfs_u64(&dir.join("referenced"))?;
            let max_referenced = read_sysfs_u64(&dir.join("max_referenced")).unwrap_or(0);
            let exclusive = read_sysfs_u64(&dir.join("exclusive")).unwrap_or(0);
            let max_exclusive = read_sysfs_u64(&dir.join("max_exclusive")).unwrap_or(0);

            Some(parsers::QgroupInfo {
                qgroupid,
                referenced,
                exclusive,
                max_referenced,
                max_exclusive,
            })
        })
        .collect()
}

/// Read a single u64 value from a sysfs file.
fn read_sysfs_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

async fn run_lsblk(timeout_secs: u64) -> Result<LsblkOutput, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("lsblk")
            .arg("-J")
            .arg("--output")
            .arg("NAME,MODEL,SIZE,TYPE,MOUNTPOINTS,LABEL,UUID,FSTYPE")
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: "lsblk".to_owned(),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound("lsblk".to_owned())
        } else {
            BtrfsError::Io(e)
        }
    })?;

    if !output.status.success() {
        return Err(BtrfsError::CommandFailed {
            cmd: "lsblk".to_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    serde_json::from_slice(&output.stdout).map_err(|e| BtrfsError::ParseError {
        context: "lsblk".to_owned(),
        detail: e.to_string(),
    })
}

/// Run `btrfs subvolume list -u <mount_point>` and return parsed entries.
///
/// Requires root — only call when [`PrivilegeGate::is_root()`] is true.
/// Returns [`BtrfsError::CommandFailed`] on non-zero exit or timeout.
async fn run_btrfs_subvol_list(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<Vec<SubvolListEntry>, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("subvolume")
            .arg("list")
            .arg("-u")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: format!("btrfs subvolume list -u {}", mount_point.display()),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound("btrfs".to_owned())
        } else {
            BtrfsError::Io(e)
        }
    })?;

    if !output.status.success() {
        return Err(BtrfsError::CommandFailed {
            cmd: format!("btrfs subvolume list -u {}", mount_point.display()),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parsers::parse_subvol_list(&text))
}

/// Run `compsize <mount_point>` and return parsed [`crate::model::CompStats`].
///
/// `compsize` is a separate tool (not part of btrfs-progs). If it is missing
/// from `PATH` a user-readable error is returned. The command may take up to
/// several minutes on subvolumes with millions of small files; the caller
/// supplies a configurable `timeout_secs`.
async fn run_compsize(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<crate::model::CompStats, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("compsize").arg(mount_point).output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: format!("compsize {}", mount_point.display()),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound(
                "compsize (install it with: sudo apt install btrfs-compsize)".to_owned(),
            )
        } else {
            BtrfsError::Io(e)
        }
    })?;

    // compsize exits non-zero when the path has no extents (empty subvolume) but
    // still prints a valid summary block. Treat non-zero exit as a warning, not
    // a hard failure: attempt to parse the output first.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    match parsers::parse_compsize(&stdout) {
        Ok(stats) => Ok(stats),
        Err(parse_err) => {
            // Could not parse output. Report the command failure if there is one,
            // otherwise surface the parse error.
            if !output.status.success() && !stderr.is_empty() {
                Err(BtrfsError::CommandFailed {
                    cmd: format!("compsize {}", mount_point.display()),
                    stderr: stderr.into_owned(),
                })
            } else {
                Err(BtrfsError::ParseError {
                    context: "compsize".to_owned(),
                    detail: parse_err.to_string(),
                })
            }
        }
    }
}

/// Run `btrfs scrub status -R <mount>` and return a parsed [`crate::model::ScrubInfo`].
///
/// The `-R` flag enables machine-readable output with raw byte counts.
/// This command does NOT require root — it reads scrub state from the kernel.
async fn run_scrub_status(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<crate::model::ScrubInfo, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("scrub")
            .arg("status")
            .arg("-R")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: format!("btrfs scrub status -R {}", mount_point.display()),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound("btrfs".to_owned())
        } else {
            BtrfsError::Io(e)
        }
    })?;

    // btrfs scrub status exits with code 1 when no scrub has ever run (Idle).
    // Treat this as a valid (empty) result rather than a hard error.
    let stdout = String::from_utf8_lossy(&output.stdout);
    parsers::parse_scrub_status(&stdout).map_err(|e| BtrfsError::ParseError {
        context: "btrfs scrub status".to_owned(),
        detail: e.to_string(),
    })
}

/// Run `btrfs device stats <mount>` and return a parsed [`crate::model::DeviceStats`].
///
/// Device stats are read-only and do not require root.
/// On filesystems with multiple devices this returns the aggregated first device entry.
async fn run_device_stats(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<crate::model::DeviceStats, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("device")
            .arg("stats")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: format!("btrfs device stats {}", mount_point.display()),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound("btrfs".to_owned())
        } else {
            BtrfsError::Io(e)
        }
    })?;

    if !output.status.success() {
        return Err(BtrfsError::CommandFailed {
            cmd: format!("btrfs device stats {}", mount_point.display()),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stats_list = parsers::parse_device_stats(&stdout);

    // Return the first device entry. For single-device filesystems (the common case)
    // there is exactly one. For multi-device filesystems the first entry is sufficient
    // to detect any errors; a future phase can aggregate all entries.
    stats_list
        .into_iter()
        .next()
        .ok_or_else(|| BtrfsError::ParseError {
            context: "btrfs device stats".to_owned(),
            detail: "no device entries found in output".to_owned(),
        })
}

/// Merge mountinfo entries with `btrfs subvolume list -u` output.
///
/// Mounted subvolumes (from mountinfo) get their `uuid` and `generation` filled
/// in from the subvol list. Subvolumes that appear in the subvol list but have
/// no corresponding mountinfo entry are added with `is_mounted = false` and
/// `mount_point = None`.
///
/// The join key is the subvolume path: mountinfo stores `subvol_path` as e.g.
/// `/@home` (with a leading `/`), while the subvol list gives `@home`. Both are
/// normalised by stripping the leading `/` before comparison.
fn merge_subvolumes_with_list(
    fs_uuid: &str,
    device_mounts: &[&MountInfo],
    subvol_list: &[SubvolListEntry],
    qgroup_list: &[parsers::QgroupInfo],
) -> Vec<Subvolume> {
    // Build a map from normalised path to subvol list entry for O(1) lookup.
    let subvol_by_path: std::collections::HashMap<&str, &SubvolListEntry> =
        subvol_list.iter().map(|e| (e.path.as_str(), e)).collect();

    // Build the set of subvol IDs that appear in mountinfo so we can skip them
    // when iterating the subvol list for unmounted entries.
    let mounted_ids: std::collections::HashSet<u64> =
        device_mounts.iter().filter_map(|m| m.subvol_id).collect();

    let mut result: Vec<Subvolume> = Vec::with_capacity(subvol_list.len());

    // Step 1: process all mountinfo entries (mounted subvolumes).
    for m in device_mounts {
        let Some(id) = m.subvol_id else {
            continue;
        };

        let path = m
            .subvol_path
            .clone()
            .unwrap_or_else(|| m.mount_point.to_string_lossy().into_owned());

        let name = path
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or(&path)
            .to_owned();

        // Normalise the mountinfo subvol_path by stripping the leading '/'.
        let normalised = path.trim_start_matches('/');

        // Look up uuid/generation from the subvol list if available.
        let (uuid, generation) = subvol_by_path
            .get(normalised)
            .map(|e| (e.uuid.clone(), e.generation))
            .unwrap_or_else(|| (String::new(), 0));

        let qgroup_id = format!("0/{id}");
        let quota = lookup_quota(&qgroup_id, qgroup_list);

        result.push(Subvolume {
            id,
            name,
            path,
            mount_point: Some(m.mount_point.clone()),
            is_mounted: true,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid,
            generation,
            quota,
            compress: m.compress.clone(),
            fs_uuid: fs_uuid.to_owned(),
        });
    }

    // Step 2: add unmounted subvolumes — those in the subvol list but not in mountinfo.
    for entry in subvol_list {
        if mounted_ids.contains(&entry.id) {
            // Already represented above as a mounted subvolume.
            continue;
        }

        let name = entry
            .path
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or(entry.path.as_str())
            .to_owned();

        let qgroup_id = format!("0/{}", entry.id);
        let quota = lookup_quota(&qgroup_id, qgroup_list);

        result.push(Subvolume {
            id: entry.id,
            name,
            // Unmounted subvolumes: store the path without a leading '/' to match
            // the convention in the `btrfs subvolume list` output.
            path: entry.path.clone(),
            mount_point: None,
            is_mounted: false,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid: entry.uuid.clone(),
            generation: entry.generation,
            quota,
            compress: None,
            fs_uuid: fs_uuid.to_owned(),
        });
    }

    result
}

/// Look up quota for a qgroup ID from the qgroup list.
///
/// Returns [`QuotaInfo::default()`] when no entry is found.
fn lookup_quota(qgroup_id: &str, qgroup_list: &[parsers::QgroupInfo]) -> QuotaInfo {
    qgroup_list
        .iter()
        .find(|q| q.qgroupid == qgroup_id)
        .map(|q| QuotaInfo {
            qgroup_id: q.qgroupid.clone(),
            referenced: q.referenced,
            exclusive: q.exclusive,
            max_referenced: if q.max_referenced == 0 {
                None
            } else {
                Some(q.max_referenced)
            },
            max_exclusive: if q.max_exclusive == 0 {
                None
            } else {
                Some(q.max_exclusive)
            },
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::btrfs::types::{LsblkDevice, MountInfo};

    fn make_lsblk_device(
        name: &str,
        fstype: Option<&str>,
        uuid: Option<&str>,
        mountpoints: Option<Vec<Option<&str>>>,
        children: Option<Vec<LsblkDevice>>,
    ) -> LsblkDevice {
        LsblkDevice {
            name: name.to_owned(),
            model: None,
            size: None,
            device_type: "part".to_owned(),
            mountpoints: mountpoints.map(|v| v.into_iter().map(|s| s.map(str::to_owned)).collect()),
            label: None,
            uuid: uuid.map(str::to_owned),
            fstype: fstype.map(str::to_owned),
            children,
        }
    }

    // -----------------------------------------------------------------------
    // collect_btrfs_devices
    // -----------------------------------------------------------------------

    #[test]
    fn test_collect_btrfs_devices_empty_list_returns_empty() {
        let result = collect_btrfs_devices(&[], None);
        assert!(result.is_empty());
    }

    #[test]
    fn test_collect_btrfs_devices_no_btrfs_returns_empty() {
        let devs = vec![
            make_lsblk_device("sda", Some("ext4"), None, None, None),
            make_lsblk_device("sdb", Some("xfs"), None, None, None),
        ];
        let result = collect_btrfs_devices(&devs, None);
        assert!(result.is_empty());
    }

    #[test]
    fn test_collect_btrfs_devices_flat_btrfs_device() {
        let devs = vec![
            make_lsblk_device("sda1", Some("btrfs"), Some("aaaa-1111"), None, None),
            make_lsblk_device("sda2", Some("ext4"), None, None, None),
        ];
        let result = collect_btrfs_devices(&devs, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0.name, "sda1");
    }

    #[test]
    fn test_collect_btrfs_devices_nested_partition_inherits_parent_model() {
        let child = make_lsblk_device("sdc2", Some("btrfs"), Some("bbbb-2222"), None, None);
        let mut disk = make_lsblk_device("sdc", None, None, None, Some(vec![child]));
        disk.model = Some("Generic SSD 1TB".to_owned());
        let devs = vec![disk];
        let result = collect_btrfs_devices(&devs, None);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0.name, "sdc2");
        // Partition has no model; it should inherit parent's model.
        assert_eq!(result[0].1, Some("Generic SSD 1TB"));
    }

    #[test]
    fn test_collect_btrfs_devices_multiple_btrfs_partitions() {
        let child1 = make_lsblk_device("sda1", Some("btrfs"), Some("uuid-1"), None, None);
        let child2 = make_lsblk_device("sda2", Some("btrfs"), Some("uuid-2"), None, None);
        let disk = make_lsblk_device("sda", None, None, None, Some(vec![child1, child2]));
        let devs = vec![disk];
        let result = collect_btrfs_devices(&devs, None);
        assert_eq!(result.len(), 2);
    }

    // -----------------------------------------------------------------------
    // first_mount_point
    // -----------------------------------------------------------------------

    #[test]
    fn test_first_mount_point_none_when_mountpoints_absent() {
        let dev = make_lsblk_device("sda1", Some("btrfs"), None, None, None);
        assert_eq!(first_mount_point(&dev), None);
    }

    #[test]
    fn test_first_mount_point_none_when_all_null() {
        let dev = make_lsblk_device("sda1", Some("btrfs"), None, Some(vec![None, None]), None);
        assert_eq!(first_mount_point(&dev), None);
    }

    #[test]
    fn test_first_mount_point_returns_first_non_null() {
        let dev = make_lsblk_device(
            "sda1",
            Some("btrfs"),
            None,
            Some(vec![None, Some("/mnt/data"), Some("/mnt/backup")]),
            None,
        );
        assert_eq!(first_mount_point(&dev).as_deref(), Some("/mnt/data"));
    }

    // -----------------------------------------------------------------------
    // merge_subvolumes — MountInfo-based
    // -----------------------------------------------------------------------

    fn make_mount_info(
        mount_point: &str,
        device: &str,
        subvol_path: Option<&str>,
        subvol_id: Option<u64>,
        compress: Option<&str>,
    ) -> MountInfo {
        MountInfo {
            mount_point: PathBuf::from(mount_point),
            fs_type: "btrfs".to_owned(),
            device: device.to_owned(),
            subvol_path: subvol_path.map(str::to_owned),
            subvol_id,
            compress: compress.map(str::to_owned),
            super_options: String::new(),
        }
    }

    #[test]
    fn test_merge_subvolumes_empty_list_returns_empty() {
        let result = merge_subvolumes("test-uuid", &[], &[]);
        assert!(result.is_empty());
    }

    #[test]
    fn test_merge_subvolumes_skips_entry_without_subvol_id() {
        let m = make_mount_info("/mnt/x", "/dev/sda1", Some("/@x"), None, None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert!(result.is_empty(), "entry without subvol_id must be skipped");
    }

    #[test]
    fn test_merge_subvolumes_populates_id_and_mount_point() {
        let m = make_mount_info(
            "/home/user/data",
            "/dev/sda1",
            Some("/@data"),
            Some(256),
            None,
        );
        let result = merge_subvolumes("fs-uuid", &[&m], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, 256);
        assert_eq!(
            result[0].mount_point,
            Some(PathBuf::from("/home/user/data"))
        );
        assert!(result[0].is_mounted);
    }

    #[test]
    fn test_merge_subvolumes_name_extracted_from_subvol_path() {
        let m = make_mount_info(
            "/mnt/docs",
            "/dev/sda1",
            Some("/@documents"),
            Some(257),
            None,
        );
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert_eq!(result[0].name, "@documents");
    }

    #[test]
    fn test_merge_subvolumes_fs_uuid_propagated() {
        let m1 = make_mount_info("/mnt/a", "/dev/sda1", Some("/@a"), Some(256), None);
        let m2 = make_mount_info("/mnt/b", "/dev/sda1", Some("/@b"), Some(257), None);
        let result = merge_subvolumes("my-fs-uuid", &[&m1, &m2], &[]);
        assert_eq!(result.len(), 2);
        for sv in &result {
            assert_eq!(sv.fs_uuid, "my-fs-uuid");
        }
    }

    #[test]
    fn test_merge_subvolumes_default_quota_when_no_qgroup_data() {
        let m = make_mount_info("/mnt/x", "/dev/sda1", Some("/@x"), Some(300), None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        let quota = &result[0].quota;
        assert_eq!(quota.referenced, 0);
        assert_eq!(quota.max_referenced, None);
        assert_eq!(quota.max_exclusive, None);
    }

    #[test]
    fn test_merge_subvolumes_populates_quota_from_qgroup_data() {
        let m = make_mount_info("/mnt/data", "/dev/sda1", Some("/@data"), Some(256), None);
        let qgroups = vec![crate::btrfs::parsers::QgroupInfo {
            qgroupid: "0/256".to_owned(),
            referenced: 537_395_200_000,
            exclusive: 537_395_200_000,
            max_referenced: 536_870_912_000,
            max_exclusive: 0,
        }];
        let result = merge_subvolumes("uuid", &[&m], &qgroups);
        assert_eq!(result[0].quota.referenced, 537_395_200_000);
        assert_eq!(result[0].quota.max_referenced, Some(536_870_912_000));
        // max_exclusive == 0 maps to None
        assert_eq!(result[0].quota.max_exclusive, None);
    }

    #[test]
    fn test_merge_subvolumes_all_non_snapshot_and_writable() {
        // Without root we cannot detect snapshots or readonly state.
        let m = make_mount_info("/mnt/snap", "/dev/sda1", Some("/@snap"), Some(400), None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert!(!result[0].is_snapshot);
        assert!(!result[0].is_readonly);
        assert!(result[0].parent_uuid.is_none());
    }

    #[test]
    fn test_merge_subvolumes_uuid_empty_string() {
        let m = make_mount_info("/mnt/x", "/dev/sda1", Some("/@x"), Some(256), None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert_eq!(result[0].uuid, "");
    }

    #[test]
    fn test_merge_subvolumes_generation_zero_sentinel() {
        let m = make_mount_info("/mnt/x", "/dev/sda1", Some("/@x"), Some(256), None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert_eq!(result[0].generation, 0);
    }

    #[test]
    fn test_merge_subvolumes_fallback_name_from_mount_point() {
        // When subvol_path is absent, path falls back to mount_point string.
        let m = make_mount_info("/mnt/fallback", "/dev/sda1", None, Some(500), None);
        let result = merge_subvolumes("uuid", &[&m], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "fallback");
    }

    // -----------------------------------------------------------------------
    // merge_subvolumes_with_list
    // -----------------------------------------------------------------------

    fn make_subvol_list_entry(
        id: u64,
        uuid: &str,
        generation: u64,
        top_level_id: u64,
        path: &str,
    ) -> SubvolListEntry {
        SubvolListEntry {
            id,
            uuid: uuid.to_owned(),
            generation,
            top_level_id,
            path: path.to_owned(),
        }
    }

    #[test]
    fn test_merge_with_list_empty_inputs_returns_empty() {
        let result = merge_subvolumes_with_list("fs-uuid", &[], &[], &[]);
        assert!(result.is_empty());
    }

    #[test]
    fn test_merge_with_list_mounted_subvol_gets_uuid_from_list() {
        // mountinfo has /@home (subvol_path = "/@home"); subvol list has path = "@home".
        let m = make_mount_info("/home", "/dev/sda1", Some("/@home"), Some(257), None);
        let entry = make_subvol_list_entry(
            257,
            "a38aca56-6d40-6445-a93b-06d7174c6727",
            51185,
            5,
            "@home",
        );
        let result = merge_subvolumes_with_list("fs-uuid", &[&m], &[entry], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].uuid, "a38aca56-6d40-6445-a93b-06d7174c6727");
        assert_eq!(result[0].generation, 51185);
        assert!(result[0].is_mounted);
        assert_eq!(result[0].mount_point, Some(PathBuf::from("/home")));
    }

    #[test]
    fn test_merge_with_list_unmounted_subvol_added() {
        // No mountinfo entries; subvol list has one entry — should be added as unmounted.
        let entry = make_subvol_list_entry(258, "uuid-of-dev", 100, 5, "@dev");
        let result = merge_subvolumes_with_list("fs-uuid", &[], &[entry], &[]);
        assert_eq!(result.len(), 1);
        assert!(!result[0].is_mounted);
        assert_eq!(result[0].mount_point, None);
        assert_eq!(result[0].uuid, "uuid-of-dev");
        assert_eq!(result[0].path, "@dev");
        assert_eq!(result[0].name, "@dev");
    }

    #[test]
    fn test_merge_with_list_mixed_mounted_and_unmounted() {
        let m = make_mount_info("/home", "/dev/sda1", Some("/@home"), Some(257), None);
        let mounted_entry = make_subvol_list_entry(257, "uuid-home", 200, 5, "@home");
        let unmounted_entry = make_subvol_list_entry(258, "uuid-dev", 100, 5, "@dev");
        let result =
            merge_subvolumes_with_list("fs-uuid", &[&m], &[mounted_entry, unmounted_entry], &[]);
        assert_eq!(result.len(), 2);

        let mounted = result.iter().find(|sv| sv.is_mounted).unwrap();
        assert_eq!(mounted.id, 257);
        assert_eq!(mounted.uuid, "uuid-home");

        let unmounted = result.iter().find(|sv| !sv.is_mounted).unwrap();
        assert_eq!(unmounted.id, 258);
        assert_eq!(unmounted.uuid, "uuid-dev");
    }

    #[test]
    fn test_merge_with_list_unmounted_subvol_has_no_mount_point() {
        let entry = make_subvol_list_entry(259, "uuid-x", 0, 5, "@media");
        let result = merge_subvolumes_with_list("fs-uuid", &[], &[entry], &[]);
        assert_eq!(result[0].mount_point, None);
        assert_eq!(result[0].compress, None);
        assert!(!result[0].is_mounted);
    }

    #[test]
    fn test_merge_with_list_unmounted_subvol_name_from_path() {
        let entry = make_subvol_list_entry(260, "", 0, 5, "@/snapshots/2026-01-01");
        let result = merge_subvolumes_with_list("fs-uuid", &[], &[entry], &[]);
        // Last path component is "2026-01-01"
        assert_eq!(result[0].name, "2026-01-01");
    }

    #[test]
    fn test_merge_with_list_mounted_subvol_without_matching_list_entry_keeps_empty_uuid() {
        // Mounted subvol whose subvol_path does not match any subvol list entry
        // (e.g. btrfs list -u returned partial results) — uuid stays "".
        let m = make_mount_info(
            "/mnt/orphan",
            "/dev/sda1",
            Some("/@orphan"),
            Some(999),
            None,
        );
        let result = merge_subvolumes_with_list("fs-uuid", &[&m], &[], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].uuid, "");
        assert_eq!(result[0].generation, 0);
        assert!(result[0].is_mounted);
    }

    #[test]
    fn test_merge_with_list_fs_uuid_propagated() {
        let entry = make_subvol_list_entry(300, "some-uuid", 0, 5, "@x");
        let result = merge_subvolumes_with_list("my-fs-uuid", &[], &[entry], &[]);
        assert_eq!(result[0].fs_uuid, "my-fs-uuid");
    }

    #[test]
    fn test_merge_with_list_quota_applied_to_unmounted() {
        let entry = make_subvol_list_entry(301, "uuid-q", 0, 5, "@q");
        let qgroups = vec![crate::btrfs::parsers::QgroupInfo {
            qgroupid: "0/301".to_owned(),
            referenced: 1_000_000,
            exclusive: 1_000_000,
            max_referenced: 500_000_000,
            max_exclusive: 0,
        }];
        let result = merge_subvolumes_with_list("fs", &[], &[entry], &qgroups);
        assert_eq!(result[0].quota.referenced, 1_000_000);
        assert_eq!(result[0].quota.max_referenced, Some(500_000_000));
        assert_eq!(result[0].quota.max_exclusive, None);
    }

    #[test]
    fn test_merge_with_list_subvol_path_normalisation() {
        // mountinfo uses "/@home" (leading slash); subvol list uses "@home" (no slash).
        // The join must succeed despite this difference.
        let m = make_mount_info("/home/user", "/dev/sda1", Some("/@home"), Some(257), None);
        let entry = make_subvol_list_entry(257, "uuid-match", 500, 5, "@home");
        let result = merge_subvolumes_with_list("fs", &[&m], &[entry], &[]);
        assert_eq!(result.len(), 1);
        // UUID is filled from the subvol list — proves normalisation worked.
        assert_eq!(result[0].uuid, "uuid-match");
    }
}
