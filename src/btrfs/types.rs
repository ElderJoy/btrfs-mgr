//! Serde deserialization structs for JSON output of btrfs and lsblk commands,
//! plus plain data structs populated by text parsers.
//!
//! All types here are internal to the btrfs module; they are parsed and
//! immediately converted to domain types in [`crate::model`].

use std::path::PathBuf;

use serde::Deserialize;

// ---------------------------------------------------------------------------
// lsblk -J output
// ---------------------------------------------------------------------------

/// Top-level wrapper for `lsblk -J` output.
#[derive(Debug, Deserialize)]
pub struct LsblkOutput {
    pub blockdevices: Vec<LsblkDevice>,
}

/// A block device as reported by `lsblk -J`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // All fields may be read by Phase 2+ filesystem discovery.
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

// ---------------------------------------------------------------------------
// /proc/self/mountinfo — btrfs mount entries
// ---------------------------------------------------------------------------

/// Parsed entry from `/proc/self/mountinfo` for a btrfs mount.
///
/// The mountinfo format per line is:
/// `<mount_id> <parent_id> <major>:<minor> <root> <mount_point> <mount_options>
///  [optional fields] - <fs_type> <source> <super_options>`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub device: String,
    /// Subvolume path within the filesystem, from `subvol=` in super_options.
    pub subvol_path: Option<String>,
    /// Subvolume numeric ID, from `subvolid=` in super_options.
    pub subvol_id: Option<u64>,
    /// Compression algorithm and level, from `compress=` in super_options (e.g. `"zstd:3"`).
    pub compress: Option<String>,
    /// Full super_options string (everything after source in the post-dash segment).
    pub super_options: String,
}

// ---------------------------------------------------------------------------
// btrfs subvolume list -u  (text output)
// ---------------------------------------------------------------------------

/// Parsed entry from `btrfs subvolume list -u <mount_point>` text output.
///
/// Example line:
/// ```text
/// ID 256 gen 51184 top level 5 uuid 48dab75c-07b7-5343-af71-c0c2ed57486a path @
/// ```
///
/// The `path` field is relative to the filesystem root (no leading `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubvolListEntry {
    /// Numeric subvolume ID (the `subvolid=` value used in mount options).
    pub id: u64,
    /// Generation number at time of listing.
    pub generation: u64,
    /// ID of the parent subvolume (the "top level" field in the output).
    pub top_level_id: u64,
    /// UUID of this subvolume (36-char hyphenated hex string).
    pub uuid: String,
    /// Path relative to the filesystem root, e.g. `@home` or `nested/sub`.
    pub path: String,
}

// ---------------------------------------------------------------------------
// btrfs filesystem df --raw  (text output)
// ---------------------------------------------------------------------------

/// One block group type/profile row parsed from `btrfs filesystem df --raw` text output.
///
/// Example line: `Data, single: total=153553469440, used=150546546688`
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // bg_type/bg_profile used by Phase 4+ health screen.
pub struct FsDfEntry {
    pub bg_type: String,
    pub bg_profile: String,
    pub bg_used: u64,
    pub bg_total: u64,
}

/// Collection of block group entries parsed from `btrfs filesystem df --raw`.
#[derive(Debug, Clone)]
#[allow(dead_code)] // Used by Phase 4+ health screen for block group details.
pub struct FsDfOutput {
    pub filesystem_df: Vec<FsDfEntry>,
}

// ---------------------------------------------------------------------------
// btrfs device stats --format json
// ---------------------------------------------------------------------------

/// Top-level wrapper for `btrfs device stats --format json` output.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // Used by Phase 4 health screen.
pub struct DeviceStatsOutput {
    pub device_stats: Vec<DeviceStatsEntry>,
}

/// Per-device error counters from `btrfs device stats`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // Used by Phase 4 health screen.
pub struct DeviceStatsEntry {
    pub device: String,
    pub write_io_errs: u64,
    pub read_io_errs: u64,
    pub flush_io_errs: u64,
    pub corruption_errs: u64,
    pub generation_errs: u64,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lsblk_output() {
        let json = r#"{
            "blockdevices": [
                {
                    "name": "sda",
                    "model": "Generic SSD 500GB",
                    "size": "500G",
                    "type": "disk",
                    "mountpoints": [null],
                    "label": null,
                    "uuid": null,
                    "fstype": null,
                    "children": [
                        {
                            "name": "sda1",
                            "model": null,
                            "size": "500G",
                            "type": "part",
                            "mountpoints": ["/home"],
                            "label": "data",
                            "uuid": "aaaa-bbbb-cccc-dddd",
                            "fstype": "btrfs",
                            "children": null
                        }
                    ]
                }
            ]
        }"#;

        let out: LsblkOutput = serde_json::from_str(json).expect("lsblk parse failed");
        assert_eq!(out.blockdevices.len(), 1);
        let disk = &out.blockdevices[0];
        assert_eq!(disk.name, "sda");
        assert_eq!(disk.model.as_deref(), Some("Generic SSD 500GB"));
        let part = &disk.children.as_ref().unwrap()[0];
        assert_eq!(part.fstype.as_deref(), Some("btrfs"));
        assert_eq!(part.label.as_deref(), Some("data"));
    }

    #[test]
    fn parse_lsblk_output_empty_blockdevices() {
        let json = r#"{"blockdevices": []}"#;
        let out: LsblkOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.blockdevices.is_empty());
    }

    #[test]
    fn parse_lsblk_output_no_children_field() {
        // children is Option<Vec<...>>; omitting the field entirely must succeed.
        let json = r#"{
            "blockdevices": [{
                "name": "sdc",
                "model": null,
                "size": "1T",
                "type": "disk",
                "mountpoints": [null],
                "label": null,
                "uuid": null,
                "fstype": null
            }]
        }"#;
        let out: LsblkOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.blockdevices[0].children.is_none());
    }

    #[test]
    fn parse_lsblk_output_unicode_label() {
        let json = r#"{
            "blockdevices": [{
                "name": "sdb1",
                "model": null,
                "size": "200G",
                "type": "part",
                "mountpoints": ["/mnt/данные"],
                "label": "данные",
                "uuid": "1234-abcd",
                "fstype": "btrfs",
                "children": null
            }]
        }"#;
        let out: LsblkOutput = serde_json::from_str(json).expect("parse failed");
        assert_eq!(out.blockdevices[0].label.as_deref(), Some("данные"));
    }

    #[test]
    fn parse_lsblk_output_multiple_null_mountpoints() {
        // lsblk can emit multiple null slots for a disk with no mounted partitions.
        let json = r#"{
            "blockdevices": [{
                "name": "sdc",
                "model": null,
                "size": "2T",
                "type": "disk",
                "mountpoints": [null, null],
                "label": null,
                "uuid": null,
                "fstype": null,
                "children": null
            }]
        }"#;
        let out: LsblkOutput = serde_json::from_str(json).expect("parse failed");
        let mp = &out.blockdevices[0].mountpoints;
        assert!(mp.as_ref().unwrap().iter().all(|x| x.is_none()));
    }

    #[test]
    fn parse_lsblk_output_rejects_missing_required_field() {
        // `name` is required (not Option); missing it must fail.
        let json = r#"{
            "blockdevices": [{
                "model": null,
                "size": "100G",
                "type": "disk",
                "mountpoints": [null],
                "label": null,
                "uuid": null,
                "fstype": null
            }]
        }"#;
        let result: Result<LsblkOutput, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }

    #[test]
    fn parse_device_stats_output() {
        let json = r#"{
            "device_stats": [
                {
                    "device": "/dev/sda1",
                    "write_io_errs": 0,
                    "read_io_errs": 0,
                    "flush_io_errs": 0,
                    "corruption_errs": 0,
                    "generation_errs": 0
                }
            ]
        }"#;

        let out: DeviceStatsOutput = serde_json::from_str(json).expect("device stats parse failed");
        assert_eq!(out.device_stats.len(), 1);
        assert_eq!(out.device_stats[0].device, "/dev/sda1");
        assert_eq!(out.device_stats[0].corruption_errs, 0);
    }

    #[test]
    fn parse_device_stats_output_empty_array() {
        let json = r#"{"device_stats": []}"#;
        let out: DeviceStatsOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.device_stats.is_empty());
    }

    #[test]
    fn parse_device_stats_entry_nonzero_errors() {
        let json = r#"{
            "device_stats": [{
                "device": "/dev/sdc2",
                "write_io_errs": 3,
                "read_io_errs": 1,
                "flush_io_errs": 0,
                "corruption_errs": 7,
                "generation_errs": 2
            }]
        }"#;
        let out: DeviceStatsOutput = serde_json::from_str(json).expect("parse failed");
        assert_eq!(out.device_stats[0].write_io_errs, 3);
        assert_eq!(out.device_stats[0].corruption_errs, 7);
    }
}
