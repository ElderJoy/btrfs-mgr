//! Domain model types for the btrfs-mgr application.
//!
//! These structs represent the merged, application-level view of the system.
//! They are populated by [`crate::btrfs`] and consumed read-only by screen renderers.

use std::path::PathBuf;

/// A btrfs filesystem spanning one device, containing subvolumes.
#[derive(Debug, Clone)]
#[allow(dead_code)] // All fields used by Phase 2+ screens.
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

/// A btrfs subvolume with its quota and mount information.
#[derive(Debug, Clone)]
#[allow(dead_code)] // All fields used by Phase 2+ screens.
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

/// Quota (qgroup) information for a subvolume.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // All fields used by Phase 2 quota-change screen.
pub struct QuotaInfo {
    pub qgroup_id: String,
    pub referenced: u64,
    pub exclusive: u64,
    /// `None` when the raw qgroup max_referenced is 0 (meaning no limit set).
    pub max_referenced: Option<u64>,
    /// `None` when the raw qgroup max_exclusive is 0 (meaning no limit set).
    pub max_exclusive: Option<u64>,
}

/// Parsed scrub status for a filesystem.
#[derive(Debug, Clone)]
#[allow(dead_code)] // Used by Phase 4 health screen.
pub struct ScrubInfo {
    pub status: ScrubStatus,
    pub started: Option<String>,
    pub finished: Option<String>,
    pub duration_secs: Option<u64>,
    pub total_bytes_scrubbed: u64,
    pub errors: u64,
    pub rate_bytes_per_sec: Option<u64>,
}

/// Current state of a btrfs scrub operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Used by Phase 4 health screen.
pub enum ScrubStatus {
    Idle,
    Running,
    Finished,
    Aborted,
    Unknown(String),
}

/// Device error counters from `btrfs device stats --format json`.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // Used by Phase 4 health screen.
pub struct DeviceStats {
    pub device: String,
    pub write_io_errs: u64,
    pub read_io_errs: u64,
    pub flush_io_errs: u64,
    pub corruption_errs: u64,
    pub generation_errs: u64,
}

/// Compression statistics from `compsize` for a single mount point.
#[derive(Debug, Clone)]
#[allow(dead_code)] // Used by Phase 5 compression screen.
pub struct CompStats {
    pub disk_usage: u64,
    pub uncompressed: u64,
    pub referenced: u64,
    pub compression_ratio: f64,
    pub compression_type: String,
}

/// A parsed line from /etc/fstab.
#[derive(Debug, Clone)]
#[allow(dead_code)] // Used by Phase 2 FstabEditor.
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
