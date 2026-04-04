//! Serde deserialization structs for JSON output of btrfs and lsblk commands.
//!
//! All types here are internal to the btrfs module; they are parsed and
//! immediately converted to domain types in [`crate::model`].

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
// btrfs qgroup show --format json
// ---------------------------------------------------------------------------

/// Top-level wrapper for `btrfs qgroup show --format json` output.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // header field is intentionally unused (metadata).
pub struct QgroupShowOutput {
    /// Metadata header — present in some versions, ignored.
    #[serde(rename = "__header")]
    pub header: Option<serde_json::Value>,
    pub qgroup_show: Vec<QgroupEntry>,
}

/// A single qgroup entry from `btrfs qgroup show`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // path field used by Phase 2+ quota-change screen.
pub struct QgroupEntry {
    pub qgroupid: String,
    pub referenced: u64,
    /// `0` means no limit set; callers must map this to `Option<u64>`.
    pub max_referenced: u64,
    pub exclusive: u64,
    /// `0` means no limit set; callers must map this to `Option<u64>`.
    pub max_exclusive: u64,
    pub path: Option<String>,
}

// ---------------------------------------------------------------------------
// btrfs subvolume list --format json
// ---------------------------------------------------------------------------

/// Top-level wrapper for `btrfs subvolume list --format json` output.
#[derive(Debug, Deserialize)]
pub struct SubvolListOutput {
    pub subvolume_list: Vec<SubvolEntry>,
}

/// A single subvolume entry from `btrfs subvolume list`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // top_level used by Phase 3+ for snapshot parent detection.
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

// ---------------------------------------------------------------------------
// btrfs filesystem df --format json
// ---------------------------------------------------------------------------

/// Top-level wrapper for `btrfs filesystem df --format json` output.
#[derive(Debug, Deserialize)]
pub struct FsDfOutput {
    pub filesystem_df: Vec<FsDfEntry>,
}

/// One block group type/profile row from `btrfs filesystem df`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // bg_type/bg_profile used by Phase 4+ health screen.
pub struct FsDfEntry {
    pub bg_type: String,
    pub bg_profile: String,
    pub bg_used: u64,
    pub bg_total: u64,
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
    fn parse_qgroup_show_output() {
        let json = r#"{
            "qgroup_show": [
                {
                    "qgroupid": "0/5",
                    "referenced": 1073741824,
                    "max_referenced": 0,
                    "exclusive": 536870912,
                    "max_exclusive": 0,
                    "path": null
                },
                {
                    "qgroupid": "0/256",
                    "referenced": 2147483648,
                    "max_referenced": 10737418240,
                    "exclusive": 1073741824,
                    "max_exclusive": 0,
                    "path": "home"
                }
            ]
        }"#;

        let out: QgroupShowOutput = serde_json::from_str(json).expect("qgroup parse failed");
        assert_eq!(out.qgroup_show.len(), 2);
        assert_eq!(out.qgroup_show[0].qgroupid, "0/5");
        assert_eq!(out.qgroup_show[0].max_referenced, 0);
        assert_eq!(out.qgroup_show[1].max_referenced, 10737418240);
        assert_eq!(out.qgroup_show[1].path.as_deref(), Some("home"));
    }

    #[test]
    fn parse_subvol_list_output() {
        let json = r#"{
            "subvolume_list": [
                {
                    "id": 256,
                    "gen": 100,
                    "top_level": 5,
                    "path": "home",
                    "uuid": "1111-2222-3333-4444",
                    "parent_uuid": null,
                    "readonly": false
                },
                {
                    "id": 257,
                    "gen": 50,
                    "top_level": 5,
                    "path": "@snapshots/home-snap-20260101-1200",
                    "uuid": "aaaa-bbbb-cccc-dddd",
                    "parent_uuid": "1111-2222-3333-4444",
                    "readonly": true
                }
            ]
        }"#;

        let out: SubvolListOutput = serde_json::from_str(json).expect("subvol list parse failed");
        assert_eq!(out.subvolume_list.len(), 2);
        assert!(!out.subvolume_list[0].readonly);
        assert!(out.subvolume_list[1].readonly);
        assert_eq!(
            out.subvolume_list[1].parent_uuid.as_deref(),
            Some("1111-2222-3333-4444")
        );
    }

    #[test]
    fn parse_fs_df_output() {
        let json = r#"{
            "filesystem_df": [
                {
                    "bg_type": "Data",
                    "bg_profile": "single",
                    "bg_used": 10737418240,
                    "bg_total": 21474836480
                },
                {
                    "bg_type": "Metadata",
                    "bg_profile": "DUP",
                    "bg_used": 524288000,
                    "bg_total": 1073741824
                }
            ]
        }"#;

        let out: FsDfOutput = serde_json::from_str(json).expect("fs df parse failed");
        assert_eq!(out.filesystem_df.len(), 2);
        assert_eq!(out.filesystem_df[0].bg_type, "Data");
        assert_eq!(out.filesystem_df[0].bg_used, 10737418240);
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

    // -----------------------------------------------------------------------
    // Edge-case tests added in Phase 1 testing
    // -----------------------------------------------------------------------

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
    fn parse_qgroup_show_output_empty_array() {
        let json = r#"{"qgroup_show": []}"#;
        let out: QgroupShowOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.qgroup_show.is_empty());
    }

    #[test]
    fn parse_qgroup_show_output_with_header_field() {
        // __header is optional metadata; its presence must not break parsing.
        let json = r#"{
            "__header": {"version": "1", "command": "qgroup show"},
            "qgroup_show": [{
                "qgroupid": "0/5",
                "referenced": 0,
                "max_referenced": 0,
                "exclusive": 0,
                "max_exclusive": 0,
                "path": null
            }]
        }"#;
        let out: QgroupShowOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.header.is_some());
        assert_eq!(out.qgroup_show.len(), 1);
    }

    #[test]
    fn parse_qgroup_entry_with_nonzero_max_exclusive() {
        let json = r#"{
            "qgroup_show": [{
                "qgroupid": "0/300",
                "referenced": 1048576,
                "max_referenced": 0,
                "exclusive": 524288,
                "max_exclusive": 5368709120,
                "path": "data"
            }]
        }"#;
        let out: QgroupShowOutput = serde_json::from_str(json).expect("parse failed");
        assert_eq!(out.qgroup_show[0].max_exclusive, 5368709120);
    }

    #[test]
    fn parse_subvol_list_output_empty_array() {
        let json = r#"{"subvolume_list": []}"#;
        let out: SubvolListOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.subvolume_list.is_empty());
    }

    #[test]
    fn parse_subvol_entry_readonly_defaults_to_false_when_absent() {
        // readonly has #[serde(default)]; omitting it must deserialize as false.
        let json = r#"{
            "subvolume_list": [{
                "id": 300,
                "gen": 10,
                "top_level": 5,
                "path": "var",
                "uuid": "beef-cafe",
                "parent_uuid": null
            }]
        }"#;
        let out: SubvolListOutput = serde_json::from_str(json).expect("parse failed");
        assert!(!out.subvolume_list[0].readonly);
    }

    #[test]
    fn parse_subvol_entry_unicode_path() {
        let json = r#"{
            "subvolume_list": [{
                "id": 400,
                "gen": 5,
                "top_level": 5,
                "path": "пользователи/иван",
                "uuid": "aaaa-1111",
                "parent_uuid": null,
                "readonly": false
            }]
        }"#;
        let out: SubvolListOutput = serde_json::from_str(json).expect("parse failed");
        assert_eq!(out.subvolume_list[0].path, "пользователи/иван");
    }

    #[test]
    fn parse_fs_df_output_empty_array() {
        let json = r#"{"filesystem_df": []}"#;
        let out: FsDfOutput = serde_json::from_str(json).expect("parse failed");
        assert!(out.filesystem_df.is_empty());
    }

    #[test]
    fn parse_fs_df_entry_all_zeros() {
        let json = r#"{
            "filesystem_df": [{
                "bg_type": "Data",
                "bg_profile": "single",
                "bg_used": 0,
                "bg_total": 0
            }]
        }"#;
        let out: FsDfOutput = serde_json::from_str(json).expect("parse failed");
        assert_eq!(out.filesystem_df[0].bg_used, 0);
        assert_eq!(out.filesystem_df[0].bg_total, 0);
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
}
