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

use self::types::{LsblkDevice, LsblkOutput, MountInfo};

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

            crate::app::Command::RemoveSubvolume {
                mount_point,
                subvol_name,
            } => {
                let op = InternalOp::RemoveSubvolume {
                    mount_point,
                    subvol_name,
                };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::SubvolRemoved(Ok(()))
                    } else {
                        Message::SubvolRemoved(Err(result.message))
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
                fs_uuid: _,
            } => {
                let op = InternalOp::StartScrub { mount_point };
                self.spawn_privileged(op, |result| {
                    if result.success {
                        Message::ScrubStarted(Ok(()))
                    } else {
                        Message::ScrubStarted(Err(result.message))
                    }
                });
            }

            // Read-only data commands — Phase 3+ implementations.
            crate::app::Command::LoadSnapshots { .. } => {}
            crate::app::Command::LoadCompStats { .. } => {}
            crate::app::Command::LoadScrubStatus { .. } => {}
            crate::app::Command::LoadDeviceStats { .. } => {}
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
                // Already root (e.g. running entire app as root): execute directly.
                let result = PrivilegeGate::execute_op(op, &fstab_path);
                to_msg(result)
            } else {
                match PrivilegeGate::run_privileged(op, &fstab_path).await {
                    Ok(result) => to_msg(result),
                    Err(e) => {
                        // Convert PrivilegeError to a failure OpResult.
                        to_msg(crate::privilege::OpResult {
                            success: false,
                            message: e.to_string(),
                            data: None,
                        })
                    }
                }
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

        let subvolumes = merge_subvolumes(uuid, &device_mounts, &qgroup_list);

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
}
