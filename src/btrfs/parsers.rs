//! Text-output parsers for btrfs commands that do not support `--format json`.
//!
//! Currently implements:
//! - [`parse_btrfs_version`] — parses `btrfs --version` output
//! - [`parse_mountinfo`] — parses `/proc/self/mountinfo` for btrfs mounts
//! - [`parse_fs_df_raw`] — parses `btrfs filesystem df --raw` text output
//!
//! Parsers for `btrfs scrub status` and `compsize` are added in later phases.

use std::path::PathBuf;

use crate::btrfs::types::{FsDfEntry, MountInfo, SubvolListEntry};
use crate::model::{CompStats, ScrubInfo, ScrubStatus};

/// Error type for parser failures.
#[derive(Debug, thiserror::Error)]
#[allow(dead_code)] // MissingField used by Phase 4+ scrub/compsize parsers.
pub enum ParseError {
    #[error("unexpected format in {context}: {detail}")]
    UnexpectedFormat {
        context: &'static str,
        detail: String,
    },

    #[error("missing field in {context}: {field}")]
    MissingField {
        context: &'static str,
        field: &'static str,
    },
}

/// Parse `btrfs --version` output and return `(major, minor)`.
///
/// Accepts lines of the form:
/// - `btrfs-progs v6.6`
/// - `btrfs-progs v6.1.3`
///
/// Returns [`ParseError::UnexpectedFormat`] if no version token is found.
pub fn parse_btrfs_version(output: &str) -> Result<(u32, u32), ParseError> {
    // Find the first token that starts with 'v' and contains a dot.
    let version_token = output
        .split_whitespace()
        .find(|t| t.starts_with('v') && t.contains('.'))
        .ok_or_else(|| ParseError::UnexpectedFormat {
            context: "btrfs --version",
            detail: format!("no version token found in: {output:?}"),
        })?;

    // Strip leading 'v' and split on '.' to get major/minor.
    let stripped = version_token.trim_start_matches('v');
    let mut parts = stripped.splitn(3, '.');

    let major_str = parts.next().ok_or_else(|| ParseError::UnexpectedFormat {
        context: "btrfs --version",
        detail: format!("no major version in token {version_token:?}"),
    })?;
    let minor_str = parts.next().ok_or_else(|| ParseError::UnexpectedFormat {
        context: "btrfs --version",
        detail: format!("no minor version in token {version_token:?}"),
    })?;

    let major = major_str
        .parse::<u32>()
        .map_err(|e| ParseError::UnexpectedFormat {
            context: "btrfs --version",
            detail: format!("cannot parse major {major_str:?}: {e}"),
        })?;
    let minor = minor_str
        .parse::<u32>()
        .map_err(|e| ParseError::UnexpectedFormat {
            context: "btrfs --version",
            detail: format!("cannot parse minor {minor_str:?}: {e}"),
        })?;

    Ok((major, minor))
}

/// Parse `/proc/self/mountinfo` and return entries for all btrfs mounts.
///
/// Each line of mountinfo has the form:
/// ```text
/// <mount_id> <parent_id> <major>:<minor> <root> <mount_point> <mount_options>
///   [optional_fields] - <fs_type> <source> <super_options>
/// ```
///
/// Lines that are not btrfs, or that cannot be parsed, are silently skipped.
pub fn parse_mountinfo(content: &str) -> Vec<MountInfo> {
    content.lines().filter_map(parse_mountinfo_line).collect()
}

/// Parse a single `/proc/self/mountinfo` line.
///
/// Returns `None` for non-btrfs lines or lines that do not match the expected format.
fn parse_mountinfo_line(line: &str) -> Option<MountInfo> {
    // Split on " - " to separate the fixed fields from the filesystem info.
    // There is exactly one " - " separator per line per the kernel spec.
    let (pre, post) = line.split_once(" - ")?;

    // Post-dash: <fs_type> <source> <super_options>
    let mut post_parts = post.splitn(3, ' ');
    let fs_type = post_parts.next()?;
    if fs_type != "btrfs" {
        return None;
    }
    let device = post_parts.next()?;
    let super_options = post_parts.next().unwrap_or("");

    // Pre-dash fields (space-separated): mount_id parent_id major:minor root mount_point
    // mount_options [optional_fields...]
    let mut pre_parts = pre.split(' ');
    pre_parts.next()?; // mount_id
    pre_parts.next()?; // parent_id
    pre_parts.next()?; // major:minor
    pre_parts.next()?; // root
    let mount_point_str = pre_parts.next()?;

    // Parse subvol=, subvolid=, compress= from super_options (comma-separated key=value pairs).
    let subvol_path = extract_option_value(super_options, "subvol");
    let subvol_id =
        extract_option_value(super_options, "subvolid").and_then(|v| v.parse::<u64>().ok());
    let compress = extract_option_value(super_options, "compress");

    Some(MountInfo {
        mount_point: PathBuf::from(mount_point_str),
        fs_type: fs_type.to_owned(),
        device: device.to_owned(),
        subvol_path,
        subvol_id,
        compress,
        super_options: super_options.to_owned(),
    })
}

/// Extract the value for a named key from a comma-separated options string.
///
/// For example, `extract_option_value("rw,subvol=/@home,ssd", "subvol")` returns
/// `Some("/@home")`.
fn extract_option_value(options: &str, key: &str) -> Option<String> {
    options.split(',').find_map(|opt| {
        let (k, v) = opt.split_once('=')?;
        if k.trim() == key {
            Some(v.trim().to_owned())
        } else {
            None
        }
    })
}

/// Parsed qgroup entry from `btrfs qgroup show --raw -re` text output.
#[derive(Debug, Clone)]
pub struct QgroupInfo {
    pub qgroupid: String,
    pub referenced: u64,
    pub exclusive: u64,
    pub max_referenced: u64,
    pub max_exclusive: u64,
}

/// Parse `btrfs qgroup show --raw -re` text output.
///
/// Expected format (whitespace-separated columns):
/// ```text
/// qgroupid         rfer         excl     max_rfer     max_excl
/// --------         ----         ----     --------     --------
/// 0/256       537395200000    537395200000  536870912000            0
/// ```
///
/// Lines that don't parse as data rows are silently skipped (headers, separators).
#[allow(dead_code)] // Used by tests and potentially by future root-mode qgroup loading.
pub fn parse_qgroup_show(output: &str) -> Vec<QgroupInfo> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            // Data lines start with "0/" (qgroup ID format).
            if !line.starts_with("0/") {
                return None;
            }
            let mut cols = line.split_whitespace();
            let qgroupid = cols.next()?.to_owned();
            let referenced = cols.next()?.parse::<u64>().ok()?;
            let exclusive = cols.next()?.parse::<u64>().ok()?;
            let max_referenced = cols.next()?.parse::<u64>().unwrap_or(0);
            let max_exclusive = cols.next()?.parse::<u64>().unwrap_or(0);
            Some(QgroupInfo {
                qgroupid,
                referenced,
                exclusive,
                max_referenced,
                max_exclusive,
            })
        })
        .collect()
}

/// Parse `btrfs subvolume list -u <mount_point>` text output.
///
/// Each line has the labeled token-pair format:
/// ```text
/// ID 256 gen 51184 top level 5 uuid 48dab75c-07b7-5343-af71-c0c2ed57486a path @home
/// ```
///
/// Tokens are parsed as key-value pairs: when a token matches a known label
/// (`ID`, `gen`, `top`, `uuid`, `path`), the following token(s) are consumed
/// as the value. The `path` label consumes the rest of the line to support
/// subvolume paths that contain spaces.
///
/// Lines that do not start with `ID` are silently skipped (e.g. blank lines or
/// any header output that btrfs-progs might prepend in future versions).
pub fn parse_subvol_list(output: &str) -> Vec<SubvolListEntry> {
    output.lines().filter_map(parse_subvol_list_line).collect()
}

/// Parse a single `btrfs subvolume list -u` line.
///
/// Returns `None` for blank lines, lines that don't start with `ID`, or lines
/// that are missing required fields.
fn parse_subvol_list_line(line: &str) -> Option<SubvolListEntry> {
    let line = line.trim();

    // Data lines start with the "ID" label.
    if !line.starts_with("ID ") && line != "ID" {
        return None;
    }

    let mut id: Option<u64> = None;
    let mut generation: Option<u64> = None;
    let mut top_level_id: Option<u64> = None;
    let mut uuid: Option<String> = None;

    // We split only up to the "path" label; everything after "path " is the
    // path verbatim (to handle subvolume paths that contain spaces).
    let (before_path, path) = if let Some(idx) = find_path_label_offset(line) {
        (
            &line[..idx],
            Some(line[idx + "path ".len()..].trim().to_owned()),
        )
    } else {
        (line, None)
    };

    // Parse the tokens before "path".
    let mut tokens = before_path.split_whitespace();
    while let Some(token) = tokens.next() {
        match token {
            "ID" => {
                if let Some(val) = tokens.next() {
                    id = val.parse::<u64>().ok();
                }
            }
            "gen" => {
                if let Some(val) = tokens.next() {
                    generation = val.parse::<u64>().ok();
                }
            }
            "top" => {
                // "top level <n>" — consume the "level" keyword then the value.
                let next = tokens.next()?;
                if next != "level" {
                    return None;
                }
                if let Some(val) = tokens.next() {
                    top_level_id = val.parse::<u64>().ok();
                }
            }
            "uuid" => {
                if let Some(val) = tokens.next() {
                    uuid = Some(val.to_owned());
                }
            }
            _ => {
                // Unknown token — skip. This tolerates future btrfs-progs additions.
            }
        }
    }

    Some(SubvolListEntry {
        id: id?,
        generation: generation.unwrap_or(0),
        top_level_id: top_level_id.unwrap_or(0),
        uuid: uuid.unwrap_or_default(),
        path: path.unwrap_or_default(),
    })
}

/// Find the byte offset of the ` path ` label in a `btrfs subvolume list -u` line.
///
/// The label must appear as a whole word between spaces (not inside a UUID).
/// We search for ` path ` (space on both sides) to avoid matching UUID hex that
/// ends in "path" by coincidence — UUIDs are hex-only so this cannot happen,
/// but the space-bounded search is more robust.
fn find_path_label_offset(line: &str) -> Option<usize> {
    // We look for " path " but want to return the offset of "path " (without the
    // leading space), so we add 1 to any match of " path ".
    let needle = " path ";
    line.find(needle).map(|pos| pos + 1)
}

/// Parse `btrfs filesystem df --raw` text output into a list of [`FsDfEntry`] values.
///
/// Each line has the form:
/// ```text
/// Data, single: total=153553469440, used=150546546688
/// ```
///
/// Lines that do not match this format are silently skipped.
#[allow(dead_code)] // Used by Phase 4+ health screen for block group details.
pub fn parse_fs_df_raw(output: &str) -> Vec<FsDfEntry> {
    output.lines().filter_map(parse_fs_df_line).collect()
}

/// Parse a single `btrfs filesystem df --raw` line.
///
/// Returns `None` for blank lines or lines that do not match the expected format.
#[allow(dead_code)]
fn parse_fs_df_line(line: &str) -> Option<FsDfEntry> {
    // Line format: `<BgType>, <BgProfile>: total=<N>, used=<N>`
    // Split on ": " to separate the type/profile header from the key=value pairs.
    let (header, kv_part) = line.split_once(": ")?;

    // Header is `<BgType>, <BgProfile>`.
    let (bg_type, bg_profile) = header.split_once(", ")?;

    let bg_total = extract_kv_u64(kv_part, "total")?;
    let bg_used = extract_kv_u64(kv_part, "used")?;

    Some(FsDfEntry {
        bg_type: bg_type.trim().to_owned(),
        bg_profile: bg_profile.trim().to_owned(),
        bg_used,
        bg_total,
    })
}

/// Extract a `key=<integer>` value from a comma-separated string.
#[allow(dead_code)]
fn extract_kv_u64(s: &str, key: &str) -> Option<u64> {
    s.split(',').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        if k.trim() == key {
            v.trim().parse::<u64>().ok()
        } else {
            None
        }
    })
}

/// Parse `btrfs scrub status` text output into [`ScrubInfo`].
#[allow(dead_code)] // Used by Phase 4 health screen.
///
/// This parser is intentionally conservative: it matches known keys and skips
/// unknown lines rather than failing, since the format may vary across versions.
///
/// Placeholder implementation — full parser added in Phase 4.
pub fn parse_scrub_status(_output: &str) -> Result<ScrubInfo, ParseError> {
    Ok(ScrubInfo {
        status: ScrubStatus::Unknown("not yet implemented".to_owned()),
        started: None,
        finished: None,
        duration_secs: None,
        total_bytes_scrubbed: 0,
        errors: 0,
        rate_bytes_per_sec: None,
    })
}

/// Parse `compsize` text output into [`CompStats`].
///
/// Placeholder implementation — full parser added in Phase 5.
#[allow(dead_code)] // Used by Phase 5 compression screen.
pub fn parse_compsize(_output: &str) -> Result<CompStats, ParseError> {
    Err(ParseError::UnexpectedFormat {
        context: "compsize",
        detail: "parser not yet implemented (Phase 5)".to_owned(),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    // -----------------------------------------------------------------------
    // parse_btrfs_version
    // -----------------------------------------------------------------------

    #[test]
    fn version_simple() {
        let (maj, min) = parse_btrfs_version("btrfs-progs v6.6\n").unwrap();
        assert_eq!((maj, min), (6, 6));
    }

    #[test]
    fn version_with_patch() {
        let (maj, min) = parse_btrfs_version("btrfs-progs v6.1.3\n").unwrap();
        assert_eq!((maj, min), (6, 1));
    }

    #[test]
    fn version_extra_spaces() {
        let (maj, min) = parse_btrfs_version("  btrfs-progs   v5.19  ").unwrap();
        assert_eq!((maj, min), (5, 19));
    }

    #[test]
    fn version_no_token_returns_error() {
        let err = parse_btrfs_version("btrfs-progs no-version-here");
        assert!(err.is_err());
    }

    #[test]
    fn version_empty_string_returns_error() {
        let err = parse_btrfs_version("");
        assert!(
            err.is_err(),
            "empty input should return UnexpectedFormat error"
        );
    }

    #[test]
    fn version_newline_only_returns_error() {
        let err = parse_btrfs_version("\n");
        assert!(err.is_err());
    }

    #[test]
    fn version_v_prefix_without_dot_returns_error() {
        // Token starts with 'v' but has no dot — must not be matched.
        let err = parse_btrfs_version("btrfs-progs v66");
        assert!(err.is_err());
    }

    #[test]
    fn version_token_mid_line_is_parsed() {
        // Some systems print extra metadata before the version.
        let (maj, min) = parse_btrfs_version("btrfs-progs (c) 2008-2024 v6.8.1").unwrap();
        assert_eq!((maj, min), (6, 8));
    }

    #[test]
    fn version_patch_level_is_ignored() {
        // Patch level (third component) must be stripped; only major.minor returned.
        let (maj, min) = parse_btrfs_version("btrfs-progs v5.15.2\n").unwrap();
        assert_eq!((maj, min), (5, 15));
    }

    #[test]
    fn version_error_variant_is_unexpected_format() {
        let err = parse_btrfs_version("not a version string").unwrap_err();
        assert!(
            matches!(err, super::ParseError::UnexpectedFormat { .. }),
            "expected UnexpectedFormat, got {err:?}"
        );
    }

    #[test]
    fn parse_scrub_status_placeholder_returns_ok() {
        // The placeholder must return Ok (not panic) for any input.
        let result = super::parse_scrub_status("UUID: abc\nStatus: running\n");
        assert!(result.is_ok());
    }

    #[test]
    fn parse_compsize_placeholder_returns_error() {
        // Phase 5 placeholder is intentionally unimplemented — must return Err.
        let result = super::parse_compsize("some compsize output");
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // parse_mountinfo
    // -----------------------------------------------------------------------

    // Sample data from the real system (from the hotfix brief).
    const SAMPLE_MOUNTINFO: &str = "\
92 32 0:40 /@games /home/user/games rw,noatime shared:62 - btrfs /dev/sdb1 rw,ssd,discard=async,space_cache=v2,subvolid=256,subvol=/@games
117 32 0:39 /@documents /home/user/Documents rw,noatime shared:66 - btrfs /dev/sda2 rw,compress=zstd:3,ssd,discard=async,space_cache=v2,subvolid=257,subvol=/@documents
240 32 0:39 /@dev /home/user/dev rw,noatime shared:68 - btrfs /dev/sda2 rw,compress=zstd:3,ssd,discard=async,space_cache=v2,subvolid=256,subvol=/@dev
123 32 0:39 /@media /home/user/media rw,noatime shared:70 - btrfs /dev/sda2 rw,compress=zstd:3,ssd,discard=async,space_cache=v2,subvolid=258,subvol=/@media
247 32 0:39 /@ai /home/user/ai rw,noatime shared:72 - btrfs /dev/sda2 rw,compress=zstd:3,ssd,discard=async,space_cache=v2,subvolid=259,subvol=/@ai";

    #[test]
    fn parse_mountinfo_returns_only_btrfs_entries() {
        let content = format!(
            "{}\n42 1 8:1 / /boot rw shared:1 - ext4 /dev/sda1 rw",
            SAMPLE_MOUNTINFO
        );
        let entries = parse_mountinfo(&content);
        assert!(
            entries.iter().all(|e| e.fs_type == "btrfs"),
            "non-btrfs entries must be filtered out"
        );
        assert_eq!(entries.len(), 5);
    }

    #[test]
    fn parse_mountinfo_empty_input_returns_empty() {
        let entries = parse_mountinfo("");
        assert!(entries.is_empty());
    }

    #[test]
    fn parse_mountinfo_extracts_mount_points() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let mount_points: Vec<&Path> = entries.iter().map(|e| e.mount_point.as_path()).collect();
        assert!(mount_points.contains(&Path::new("/home/user/games")));
        assert!(mount_points.contains(&Path::new("/home/user/Documents")));
        assert!(mount_points.contains(&Path::new("/home/user/dev")));
    }

    #[test]
    fn parse_mountinfo_extracts_devices() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let games = entries
            .iter()
            .find(|e| e.mount_point == Path::new("/home/user/games"))
            .expect("games entry not found");
        assert_eq!(games.device, "/dev/sdb1");
    }

    #[test]
    fn parse_mountinfo_extracts_subvol_path() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let docs = entries
            .iter()
            .find(|e| e.mount_point == Path::new("/home/user/Documents"))
            .expect("Documents entry not found");
        assert_eq!(docs.subvol_path.as_deref(), Some("/@documents"));
    }

    #[test]
    fn parse_mountinfo_extracts_subvol_id() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let docs = entries
            .iter()
            .find(|e| e.mount_point == Path::new("/home/user/Documents"))
            .expect("Documents entry not found");
        assert_eq!(docs.subvol_id, Some(257));
    }

    #[test]
    fn parse_mountinfo_extracts_compress_option() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        // sda2 mounts use compress=zstd:3
        let dev = entries
            .iter()
            .find(|e| e.mount_point == Path::new("/home/user/Documents"))
            .expect("Documents entry not found");
        assert_eq!(dev.compress.as_deref(), Some("zstd:3"));
    }

    #[test]
    fn parse_mountinfo_no_compress_returns_none() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        // games is on sdb1 without compress=
        let games = entries
            .iter()
            .find(|e| e.mount_point == Path::new("/home/user/games"))
            .expect("games entry not found");
        assert!(
            games.compress.is_none(),
            "games entry has no compress option"
        );
    }

    #[test]
    fn parse_mountinfo_skips_malformed_lines() {
        // A line missing the " - " separator must be ignored, not panic.
        let content = "this line has no separator\n92 32 0:40 /@x /mnt/x rw shared:1 - btrfs /dev/sda1 rw,subvol=/@x";
        let entries = parse_mountinfo(content);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].mount_point, Path::new("/mnt/x"));
    }

    // -----------------------------------------------------------------------
    // parse_qgroup_show
    // -----------------------------------------------------------------------

    const SAMPLE_QGROUP: &str = "\
qgroupid         rfer         excl     max_rfer     max_excl
--------         ----         ----     --------     --------
0/5                 16384        16384            0            0
0/256       537395200000  537395200000  536870912000            0
0/257       107374182400  107374182400  322122547200            0";

    #[test]
    fn parse_qgroup_show_returns_data_rows_only() {
        let result = parse_qgroup_show(SAMPLE_QGROUP);
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn parse_qgroup_show_parses_ids() {
        let result = parse_qgroup_show(SAMPLE_QGROUP);
        assert_eq!(result[0].qgroupid, "0/5");
        assert_eq!(result[1].qgroupid, "0/256");
        assert_eq!(result[2].qgroupid, "0/257");
    }

    #[test]
    fn parse_qgroup_show_parses_values() {
        let result = parse_qgroup_show(SAMPLE_QGROUP);
        assert_eq!(result[1].referenced, 537_395_200_000);
        assert_eq!(result[1].exclusive, 537_395_200_000);
        assert_eq!(result[1].max_referenced, 536_870_912_000);
        assert_eq!(result[1].max_exclusive, 0);
    }

    #[test]
    fn parse_qgroup_show_empty_returns_empty() {
        assert!(parse_qgroup_show("").is_empty());
    }

    #[test]
    fn parse_qgroup_show_headers_only_returns_empty() {
        let input = "qgroupid  rfer  excl\n--------  ----  ----\n";
        assert!(parse_qgroup_show(input).is_empty());
    }

    // -----------------------------------------------------------------------
    // parse_fs_df_raw
    // -----------------------------------------------------------------------

    const SAMPLE_FS_DF: &str = "\
Data, single: total=153553469440, used=150546546688
System, DUP: total=8388608, used=32768
Metadata, DUP: total=4294967296, used=2285027328
GlobalReserve, single: total=402784256, used=0";

    #[test]
    fn parse_fs_df_raw_parses_all_lines() {
        let entries = parse_fs_df_raw(SAMPLE_FS_DF);
        assert_eq!(entries.len(), 4);
    }

    #[test]
    fn parse_fs_df_raw_data_single_entry() {
        let entries = parse_fs_df_raw(SAMPLE_FS_DF);
        let data = &entries[0];
        assert_eq!(data.bg_type, "Data");
        assert_eq!(data.bg_profile, "single");
        assert_eq!(data.bg_total, 153_553_469_440);
        assert_eq!(data.bg_used, 150_546_546_688);
    }

    #[test]
    fn parse_fs_df_raw_dup_profile() {
        let entries = parse_fs_df_raw(SAMPLE_FS_DF);
        let metadata = &entries[2];
        assert_eq!(metadata.bg_type, "Metadata");
        assert_eq!(metadata.bg_profile, "DUP");
        assert_eq!(metadata.bg_total, 4_294_967_296);
        assert_eq!(metadata.bg_used, 2_285_027_328);
    }

    #[test]
    fn parse_fs_df_raw_global_reserve_used_zero() {
        let entries = parse_fs_df_raw(SAMPLE_FS_DF);
        let global = &entries[3];
        assert_eq!(global.bg_type, "GlobalReserve");
        assert_eq!(global.bg_used, 0);
    }

    #[test]
    fn parse_fs_df_raw_empty_input_returns_empty() {
        let entries = parse_fs_df_raw("");
        assert!(entries.is_empty());
    }

    #[test]
    fn parse_fs_df_raw_skips_malformed_lines() {
        // Lines without the expected format are silently ignored.
        let content = "this is not valid\nData, single: total=1000, used=500";
        let entries = parse_fs_df_raw(content);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].bg_total, 1000);
        assert_eq!(entries[0].bg_used, 500);
    }

    // -----------------------------------------------------------------------
    // parse_subvol_list
    // -----------------------------------------------------------------------

    // Real-world output from `btrfs subvolume list -u` on a typical @/@home setup.
    const SAMPLE_SUBVOL_LIST: &str = "\
ID 256 gen 51184 top level 5 uuid 48dab75c-07b7-5343-af71-c0c2ed57486a path @
ID 257 gen 51185 top level 5 uuid a38aca56-6d40-6445-a93b-06d7174c6727 path @home
ID 258 gen 49200 top level 5 uuid c1234567-0000-1111-2222-333344445555 path @dev
ID 259 gen 48000 top level 5 uuid d9876543-aaaa-bbbb-cccc-ddddeeeeffff path @media";

    #[test]
    fn parse_subvol_list_returns_all_entries() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        assert_eq!(result.len(), 4);
    }

    #[test]
    fn parse_subvol_list_parses_id() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        assert_eq!(result[0].id, 256);
        assert_eq!(result[1].id, 257);
        assert_eq!(result[3].id, 259);
    }

    #[test]
    fn parse_subvol_list_parses_generation() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        assert_eq!(result[0].generation, 51184);
        assert_eq!(result[1].generation, 51185);
    }

    #[test]
    fn parse_subvol_list_parses_top_level_id() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        // All entries in the sample have top level 5 (filesystem root).
        for entry in &result {
            assert_eq!(entry.top_level_id, 5);
        }
    }

    #[test]
    fn parse_subvol_list_parses_uuid() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        assert_eq!(result[0].uuid, "48dab75c-07b7-5343-af71-c0c2ed57486a");
        assert_eq!(result[1].uuid, "a38aca56-6d40-6445-a93b-06d7174c6727");
    }

    #[test]
    fn parse_subvol_list_parses_path() {
        let result = parse_subvol_list(SAMPLE_SUBVOL_LIST);
        assert_eq!(result[0].path, "@");
        assert_eq!(result[1].path, "@home");
        assert_eq!(result[2].path, "@dev");
    }

    #[test]
    fn parse_subvol_list_empty_input_returns_empty() {
        assert!(parse_subvol_list("").is_empty());
    }

    #[test]
    fn parse_subvol_list_skips_blank_lines() {
        let input =
            "\nID 256 gen 100 top level 5 uuid aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee path @\n\n";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn parse_subvol_list_skips_non_id_lines() {
        // A header line or other text must be silently ignored.
        let input = "at subvolume /\nID 256 gen 100 top level 5 uuid aaaaaaaa-0000-0000-0000-000000000000 path @";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, 256);
    }

    #[test]
    fn parse_subvol_list_handles_path_with_space() {
        // Subvolume paths containing spaces must be captured fully.
        let input =
            "ID 260 gen 100 top level 5 uuid ffffffff-0000-0000-0000-000000000000 path my subvol";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, "my subvol");
    }

    #[test]
    fn parse_subvol_list_handles_nested_path() {
        let input = "ID 261 gen 200 top level 256 uuid 11111111-2222-3333-4444-555555555555 path @/nested/sub";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, "@/nested/sub");
        assert_eq!(result[0].top_level_id, 256);
    }

    #[test]
    fn parse_subvol_list_missing_uuid_defaults_to_empty() {
        // A line that has no uuid field produces uuid = "".
        let input = "ID 262 gen 300 top level 5 path @bare";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].uuid, "");
        assert_eq!(result[0].path, "@bare");
    }

    #[test]
    fn parse_subvol_list_missing_gen_defaults_to_zero() {
        let input = "ID 263 top level 5 uuid 00000000-0000-0000-0000-000000000000 path @x";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].generation, 0);
    }

    #[test]
    fn parse_subvol_list_single_entry() {
        let input = "ID 256 gen 51184 top level 5 uuid 48dab75c-07b7-5343-af71-c0c2ed57486a path @";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 1);
        let e = &result[0];
        assert_eq!(e.id, 256);
        assert_eq!(e.generation, 51184);
        assert_eq!(e.top_level_id, 5);
        assert_eq!(e.uuid, "48dab75c-07b7-5343-af71-c0c2ed57486a");
        assert_eq!(e.path, "@");
    }

    #[test]
    fn parse_subvol_list_real_world_multi_filesystem() {
        // Simulates output mixing multiple top-level IDs (nested subvolumes).
        let input = "\
ID 256 gen 1000 top level 5 uuid aaaaaaaa-1111-2222-3333-444444444444 path @
ID 257 gen 2000 top level 256 uuid bbbbbbbb-5555-6666-7777-888888888888 path @/snapshots/2026-01-01";
        let result = parse_subvol_list(input);
        assert_eq!(result.len(), 2);
        assert_eq!(result[1].top_level_id, 256);
        assert_eq!(result[1].path, "@/snapshots/2026-01-01");
    }
}
