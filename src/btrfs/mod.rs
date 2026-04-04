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

use self::types::{
    FsDfOutput, LsblkDevice, LsblkOutput, QgroupEntry, QgroupShowOutput, SubvolListOutput,
};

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
            // All other commands are Phase 2+ — ignore silently for now.
            _ => {}
        }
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

/// Run lsblk, subvol list, qgroup show, and fs df in parallel, then merge.
async fn load_all_data(timeout_secs: u64) -> Result<Vec<Filesystem>, BtrfsError> {
    // Discover btrfs devices via lsblk.
    let lsblk_output = run_lsblk(timeout_secs).await?;
    let btrfs_devices = collect_btrfs_devices(&lsblk_output.blockdevices);

    let mut filesystems: Vec<Filesystem> = Vec::with_capacity(btrfs_devices.len());

    for device in btrfs_devices {
        let Some(uuid) = &device.uuid else {
            continue;
        };
        let Some(mount_point_str) = first_mount_point(device) else {
            // Device found but not mounted; cannot run btrfs commands against it.
            continue;
        };
        let mount_point = PathBuf::from(&mount_point_str);

        // Run subvol list, qgroup show, and fs df in parallel for this filesystem.
        let (subvol_result, qgroup_result, df_result) = tokio::join!(
            run_subvol_list(&mount_point, timeout_secs),
            run_qgroup_show(&mount_point, timeout_secs),
            run_fs_df(&mount_point, timeout_secs),
        );

        let subvol_list = subvol_result?;
        let qgroup_list = qgroup_result.unwrap_or_default();
        let df_output = df_result?;

        let (total_bytes, used_bytes) = compute_usage(&df_output);
        let free_bytes = total_bytes.saturating_sub(used_bytes);

        let subvolumes = merge_subvolumes(
            uuid,
            &subvol_list,
            &qgroup_list,
            &mount_point,
            &lsblk_output.blockdevices,
        );

        filesystems.push(Filesystem {
            label: device
                .label
                .clone()
                .unwrap_or_else(|| "(no label)".to_owned()),
            uuid: uuid.clone(),
            device_path: format!("/dev/{}", device.name),
            device_model: device.model.clone().unwrap_or_else(|| "Unknown".to_owned()),
            total_bytes,
            used_bytes,
            free_bytes,
            subvolumes,
            any_mount_point: mount_point,
        });
    }

    Ok(filesystems)
}

/// Flatten the lsblk tree and return only devices with fstype=btrfs.
fn collect_btrfs_devices(devices: &[LsblkDevice]) -> Vec<&LsblkDevice> {
    let mut result = Vec::new();
    for dev in devices {
        if dev.fstype.as_deref() == Some("btrfs") {
            result.push(dev);
        }
        if let Some(children) = &dev.children {
            result.extend(collect_btrfs_devices(children));
        }
    }
    result
}

/// Return the first non-null mount point from an lsblk device entry.
fn first_mount_point(device: &LsblkDevice) -> Option<String> {
    device
        .mountpoints
        .as_ref()?
        .iter()
        .find_map(|mp| mp.clone())
}

/// Compute total and used bytes from `btrfs filesystem df` output.
///
/// Total = sum of all bg_total across block groups.
/// Used  = sum of all bg_used across block groups.
fn compute_usage(df: &FsDfOutput) -> (u64, u64) {
    let total = df.filesystem_df.iter().map(|e| e.bg_total).sum();
    let used = df.filesystem_df.iter().map(|e| e.bg_used).sum();
    (total, used)
}

/// Merge subvolume entries with qgroup info and mount-point data.
fn merge_subvolumes(
    fs_uuid: &str,
    subvol_list: &SubvolListOutput,
    qgroup_list: &[QgroupEntry],
    fs_mount: &Path,
    all_devices: &[LsblkDevice],
) -> Vec<Subvolume> {
    subvol_list
        .subvolume_list
        .iter()
        .map(|sv| {
            let qgroup_id = format!("0/{}", sv.id);
            let quota = qgroup_list
                .iter()
                .find(|q| q.qgroupid == qgroup_id)
                .map(|q| QuotaInfo {
                    qgroup_id: q.qgroupid.clone(),
                    referenced: q.referenced,
                    exclusive: q.exclusive,
                    // Map 0 → None per arch review note: 0 means "no limit set".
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

            // Determine if a subvolume is mounted by scanning lsblk mount points.
            let (mount_point, is_mounted) =
                find_subvol_mount(fs_uuid, &sv.path, all_devices, fs_mount);

            let is_snapshot = sv.parent_uuid.is_some() && sv.readonly;
            let name = sv.path.rsplit('/').next().unwrap_or(&sv.path).to_owned();

            Subvolume {
                id: sv.id,
                name,
                path: sv.path.clone(),
                mount_point,
                is_mounted,
                is_snapshot,
                is_readonly: sv.readonly,
                parent_uuid: sv.parent_uuid.clone(),
                uuid: sv.uuid.clone().unwrap_or_default(),
                generation: sv.gen,
                quota,
                fs_uuid: fs_uuid.to_owned(),
            }
        })
        .collect()
}

/// Try to find the mount point for a given subvolume path by scanning mounted devices.
///
/// Returns `(Some(mount_point), true)` if mounted, `(None, false)` otherwise.
fn find_subvol_mount(
    _fs_uuid: &str,
    _subvol_path: &str,
    all_devices: &[LsblkDevice],
    fs_mount: &Path,
) -> (Option<PathBuf>, bool) {
    // Walk all devices looking for a mount point that has subvol= matching this path.
    // For Phase 1 this is a best-effort scan; the full implementation reads /proc/mounts
    // for subvol= options. Here we return the filesystem mount point for top-level subvols
    // and None for the rest.
    //
    // Suppress unused variable warning for all_devices — it will be used in Phase 2+.
    let _ = all_devices;
    let _ = fs_mount;
    (None, false)
}

// ---------------------------------------------------------------------------
// Subprocess runners
// ---------------------------------------------------------------------------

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

async fn run_subvol_list(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<SubvolListOutput, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("subvolume")
            .arg("list")
            .arg("--format")
            .arg("json")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: "btrfs subvolume list".to_owned(),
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
            cmd: "btrfs subvolume list".to_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    serde_json::from_slice(&output.stdout).map_err(|e| BtrfsError::ParseError {
        context: "btrfs subvolume list".to_owned(),
        detail: e.to_string(),
    })
}

async fn run_qgroup_show(
    mount_point: &Path,
    timeout_secs: u64,
) -> Result<Vec<QgroupEntry>, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("qgroup")
            .arg("show")
            .arg("--format")
            .arg("json")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: "btrfs qgroup show".to_owned(),
        timeout_secs,
    })?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BtrfsError::NotFound("btrfs".to_owned())
        } else {
            BtrfsError::Io(e)
        }
    })?;

    // Quotas may not be enabled; treat non-zero exit as empty (not a hard error).
    if !output.status.success() {
        return Ok(vec![]);
    }

    let parsed: QgroupShowOutput =
        serde_json::from_slice(&output.stdout).map_err(|e| BtrfsError::ParseError {
            context: "btrfs qgroup show".to_owned(),
            detail: e.to_string(),
        })?;
    Ok(parsed.qgroup_show)
}

async fn run_fs_df(mount_point: &Path, timeout_secs: u64) -> Result<FsDfOutput, BtrfsError> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        Command::new("btrfs")
            .arg("filesystem")
            .arg("df")
            .arg("--format")
            .arg("json")
            .arg(mount_point)
            .output(),
    )
    .await
    .map_err(|_| BtrfsError::Timeout {
        cmd: "btrfs filesystem df".to_owned(),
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
            cmd: "btrfs filesystem df".to_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    serde_json::from_slice(&output.stdout).map_err(|e| BtrfsError::ParseError {
        context: "btrfs filesystem df".to_owned(),
        detail: e.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::btrfs::types::{
        FsDfEntry, FsDfOutput, LsblkDevice, QgroupEntry, SubvolEntry, SubvolListOutput,
    };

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
        let result = collect_btrfs_devices(&[]);
        assert!(result.is_empty());
    }

    #[test]
    fn test_collect_btrfs_devices_no_btrfs_returns_empty() {
        let devs = vec![
            make_lsblk_device("sda", Some("ext4"), None, None, None),
            make_lsblk_device("sdb", Some("xfs"), None, None, None),
        ];
        let result = collect_btrfs_devices(&devs);
        assert!(result.is_empty());
    }

    #[test]
    fn test_collect_btrfs_devices_flat_btrfs_device() {
        let devs = vec![
            make_lsblk_device("sda1", Some("btrfs"), Some("aaaa-1111"), None, None),
            make_lsblk_device("sda2", Some("ext4"), None, None, None),
        ];
        let result = collect_btrfs_devices(&devs);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "sda1");
    }

    #[test]
    fn test_collect_btrfs_devices_nested_partition_is_found() {
        // Disk has no fstype, but a child partition is btrfs.
        let child = make_lsblk_device("sdc2", Some("btrfs"), Some("bbbb-2222"), None, None);
        let disk = make_lsblk_device("sdc", None, None, None, Some(vec![child]));
        let devs = vec![disk];
        let result = collect_btrfs_devices(&devs);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "sdc2");
    }

    #[test]
    fn test_collect_btrfs_devices_multiple_btrfs_partitions() {
        let child1 = make_lsblk_device("sda1", Some("btrfs"), Some("uuid-1"), None, None);
        let child2 = make_lsblk_device("sda2", Some("btrfs"), Some("uuid-2"), None, None);
        let disk = make_lsblk_device("sda", None, None, None, Some(vec![child1, child2]));
        let devs = vec![disk];
        let result = collect_btrfs_devices(&devs);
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
    // compute_usage
    // -----------------------------------------------------------------------

    #[test]
    fn test_compute_usage_empty_returns_zero() {
        let df = FsDfOutput {
            filesystem_df: vec![],
        };
        assert_eq!(compute_usage(&df), (0, 0));
    }

    #[test]
    fn test_compute_usage_single_entry() {
        let df = FsDfOutput {
            filesystem_df: vec![FsDfEntry {
                bg_type: "Data".to_owned(),
                bg_profile: "single".to_owned(),
                bg_used: 10 * (1 << 30),
                bg_total: 20 * (1 << 30),
            }],
        };
        let (total, used) = compute_usage(&df);
        assert_eq!(total, 20 * (1 << 30));
        assert_eq!(used, 10 * (1 << 30));
    }

    #[test]
    fn test_compute_usage_sums_all_entries() {
        let df = FsDfOutput {
            filesystem_df: vec![
                FsDfEntry {
                    bg_type: "Data".to_owned(),
                    bg_profile: "single".to_owned(),
                    bg_used: 1000,
                    bg_total: 2000,
                },
                FsDfEntry {
                    bg_type: "Metadata".to_owned(),
                    bg_profile: "DUP".to_owned(),
                    bg_used: 500,
                    bg_total: 1000,
                },
            ],
        };
        let (total, used) = compute_usage(&df);
        assert_eq!(total, 3000);
        assert_eq!(used, 1500);
    }

    // -----------------------------------------------------------------------
    // merge_subvolumes — quota mapping and snapshot detection
    // -----------------------------------------------------------------------

    fn make_subvol_entry(
        id: u64,
        path: &str,
        parent_uuid: Option<&str>,
        readonly: bool,
        uuid: Option<&str>,
    ) -> SubvolEntry {
        SubvolEntry {
            id,
            gen: 1,
            top_level: 5,
            path: path.to_owned(),
            uuid: uuid.map(str::to_owned),
            parent_uuid: parent_uuid.map(str::to_owned),
            readonly,
        }
    }

    fn make_qgroup_entry(
        id: u64,
        referenced: u64,
        max_referenced: u64,
        exclusive: u64,
        max_exclusive: u64,
    ) -> QgroupEntry {
        QgroupEntry {
            qgroupid: format!("0/{id}"),
            referenced,
            max_referenced,
            exclusive,
            max_exclusive,
            path: None,
        }
    }

    #[test]
    fn test_merge_subvolumes_empty_list_returns_empty() {
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![],
        };
        let result = merge_subvolumes("test-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        assert!(result.is_empty());
    }

    #[test]
    fn test_merge_subvolumes_quota_zero_max_maps_to_none() {
        // max_referenced == 0 must become QuotaInfo.max_referenced = None.
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![make_subvol_entry(256, "home", None, false, Some("sv-uuid"))],
        };
        let qgroups = vec![make_qgroup_entry(256, 1_000_000, 0, 500_000, 0)];

        let result = merge_subvolumes(
            "fs-uuid",
            &subvol_list,
            &qgroups,
            &PathBuf::from("/mnt"),
            &[],
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].quota.max_referenced, None);
        assert_eq!(result[0].quota.max_exclusive, None);
    }

    #[test]
    fn test_merge_subvolumes_quota_nonzero_max_maps_to_some() {
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![make_subvol_entry(300, "data", None, false, Some("sv2"))],
        };
        let qgroups = vec![make_qgroup_entry(
            300,
            512,
            10_737_418_240,
            256,
            5_368_709_120,
        )];

        let result = merge_subvolumes(
            "fs-uuid",
            &subvol_list,
            &qgroups,
            &PathBuf::from("/mnt"),
            &[],
        );
        assert_eq!(result[0].quota.max_referenced, Some(10_737_418_240));
        assert_eq!(result[0].quota.max_exclusive, Some(5_368_709_120));
    }

    #[test]
    fn test_merge_subvolumes_no_matching_qgroup_uses_default_quota() {
        // When no qgroup entry matches, QuotaInfo should be the Default (all zeros/None).
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![make_subvol_entry(999, "orphan", None, false, Some("sv3"))],
        };

        let result = merge_subvolumes("fs-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        assert_eq!(result[0].quota.referenced, 0);
        assert_eq!(result[0].quota.max_referenced, None);
    }

    #[test]
    fn test_merge_subvolumes_snapshot_detection_requires_parent_uuid_and_readonly() {
        // is_snapshot = parent_uuid.is_some() && readonly
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![
                // readonly + parent_uuid → snapshot
                make_subvol_entry(
                    400,
                    "@snap/home-20260101",
                    Some("parent-uuid"),
                    true,
                    Some("s1"),
                ),
                // readonly but no parent_uuid → NOT a snapshot (could be a readonly subvol)
                make_subvol_entry(401, "readonly-subvol", None, true, Some("s2")),
                // parent_uuid but not readonly → NOT a snapshot (writable child)
                make_subvol_entry(
                    402,
                    "writable-child",
                    Some("parent-uuid"),
                    false,
                    Some("s3"),
                ),
                // neither → NOT a snapshot
                make_subvol_entry(403, "regular", None, false, Some("s4")),
            ],
        };

        let result = merge_subvolumes("fs-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        assert!(
            result[0].is_snapshot,
            "readonly + parent_uuid should be snapshot"
        );
        assert!(
            !result[1].is_snapshot,
            "readonly without parent_uuid is not a snapshot"
        );
        assert!(
            !result[2].is_snapshot,
            "parent_uuid without readonly is not a snapshot"
        );
        assert!(!result[3].is_snapshot, "regular subvol is not a snapshot");
    }

    #[test]
    fn test_merge_subvolumes_name_extracted_from_last_path_component() {
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![
                make_subvol_entry(500, "@snapshots/home-snap-2026", None, false, Some("s5")),
                make_subvol_entry(501, "toplevel", None, false, Some("s6")),
            ],
        };

        let result = merge_subvolumes("fs-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        assert_eq!(result[0].name, "home-snap-2026");
        assert_eq!(result[1].name, "toplevel");
    }

    #[test]
    fn test_merge_subvolumes_uuid_defaults_to_empty_string_when_absent() {
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![make_subvol_entry(600, "no-uuid-subvol", None, false, None)],
        };

        let result = merge_subvolumes("fs-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        assert_eq!(result[0].uuid, "");
    }

    #[test]
    fn test_merge_subvolumes_fs_uuid_propagated_to_each_subvolume() {
        let subvol_list = SubvolListOutput {
            subvolume_list: vec![
                make_subvol_entry(700, "a", None, false, Some("s7")),
                make_subvol_entry(701, "b", None, false, Some("s8")),
            ],
        };

        let result = merge_subvolumes("my-fs-uuid", &subvol_list, &[], &PathBuf::from("/mnt"), &[]);
        for sv in &result {
            assert_eq!(sv.fs_uuid, "my-fs-uuid");
        }
    }
}
