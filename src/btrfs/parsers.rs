//! Text-output parsers for btrfs commands that do not support `--format json`.
//!
//! Currently implements:
//! - [`parse_btrfs_version`] — parses `btrfs --version` output
//! - [`parse_mountinfo`] — parses `/proc/self/mountinfo` for btrfs mounts
//! - [`parse_fs_df_raw`] — parses `btrfs filesystem df --raw` text output
//! - [`parse_scrub_status`] — parses `btrfs scrub status -R` text output
//! - [`parse_device_stats`] — parses `btrfs device stats` text output
//! - [`parse_compsize`] — parses `compsize <path>` text output

use std::path::PathBuf;

use crate::btrfs::types::{FsDfEntry, MountInfo, SubvolListEntry};
use crate::model::{CompStats, ScrubInfo, ScrubStatus};

/// Error type for parser failures.
#[derive(Debug, thiserror::Error)]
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

/// Parse `btrfs scrub status -R <mount>` text output into [`ScrubInfo`].
///
/// The `-R` (raw/machine-readable) flag produces byte counts as plain integers.
/// This parser is intentionally conservative: it matches known keys and skips
/// unknown lines without failing, since the exact set of output lines varies
/// between btrfs-progs versions.
///
/// When no scrub has ever run, btrfs prints only `UUID:` and `no stats available`.
/// This is parsed as `ScrubStatus::Idle` with all fields `None`/`0`.
pub fn parse_scrub_status(output: &str) -> Result<ScrubInfo, ParseError> {
    // If the output contains "no stats available" (never scrubbed) return Idle.
    if output.contains("no stats available") || output.trim().is_empty() {
        return Ok(ScrubInfo {
            status: ScrubStatus::Idle,
            started: None,
            finished: None,
            duration_secs: None,
            total_bytes_scrubbed: 0,
            errors: 0,
            rate_bytes_per_sec: None,
        });
    }

    let mut status = ScrubStatus::Idle;
    let mut started: Option<String> = None;
    let mut finished: Option<String> = None;
    let mut duration_secs: Option<u64> = None;
    let mut total_bytes_scrubbed: u64 = 0;
    let mut errors: u64 = 0;
    let mut rate_bytes_per_sec: Option<u64> = None;

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Lines are "Key:  value" — split on the first ':'.
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        match key {
            "Status" => {
                status = match value.to_ascii_lowercase().as_str() {
                    "running" => ScrubStatus::Running,
                    s if s.starts_with("finished") => ScrubStatus::Finished,
                    "aborted" => ScrubStatus::Aborted,
                    "idle" => ScrubStatus::Idle,
                    other => ScrubStatus::Unknown(other.to_owned()),
                };
            }
            "Scrub started" => {
                started = Some(value.to_owned());
            }
            "Scrub ended" | "Scrub finished" => {
                finished = Some(value.to_owned());
            }
            "Duration" => {
                // Value is the full "H:MM:SS" string (e.g. "0:01:23").
                // parse_hhmmss handles both "H:MM:SS" and "MM:SS" forms.
                duration_secs = parse_hhmmss(value);
            }
            "Bytes scrubbed" => {
                // Raw format: "10737418240  (2.12%)" — take only the first token.
                let raw = value.split_whitespace().next().unwrap_or("0");
                total_bytes_scrubbed = raw.parse::<u64>().unwrap_or(0);
            }
            "Rate" => {
                // Format: "2621440/s" — strip the "/s" suffix.
                let raw = value.trim_end_matches("/s");
                rate_bytes_per_sec = raw.parse::<u64>().ok();
            }
            "Error summary" => {
                // "no errors found" means 0 errors. Other strings may contain a count.
                if !value.to_ascii_lowercase().contains("no errors") {
                    errors = value
                        .split_whitespace()
                        .find_map(|t| t.parse::<u64>().ok())
                        .unwrap_or(0);
                }
            }
            "read errors" | "write errors" | "flush errors" | "corruption errors"
            | "generation errors" => {
                // Individual error counters may appear in verbose (-d) output.
                if let Ok(n) = value.parse::<u64>() {
                    errors = errors.saturating_add(n);
                }
            }
            _ => {
                // Unknown keys silently skipped for forward compatibility.
            }
        }
    }

    Ok(ScrubInfo {
        status,
        started,
        finished,
        duration_secs,
        total_bytes_scrubbed,
        errors,
        rate_bytes_per_sec,
    })
}

/// Parse a duration value from `btrfs scrub status -R` output.
///
/// The full `Duration:` line is `Duration:  H:MM:SS`. After splitting on the
/// first `:`, `value` holds `MM:SS` (the hours colon was consumed). This function
/// therefore accepts both `MM:SS` and `H:MM:SS` forms.
fn parse_hhmmss(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.splitn(3, ':').collect();
    match parts.as_slice() {
        [h, m, sec] => {
            let h: u64 = h.parse().ok()?;
            let m: u64 = m.parse().ok()?;
            let s: u64 = sec.split('.').next()?.parse().ok()?;
            Some(h * 3600 + m * 60 + s)
        }
        [m, sec] => {
            let m: u64 = m.parse().ok()?;
            let s: u64 = sec.split('.').next()?.parse().ok()?;
            Some(m * 60 + s)
        }
        _ => None,
    }
}

/// Parse `btrfs device stats <mount>` text output into a list of [`crate::model::DeviceStats`].
///
/// Each error counter appears on its own line with the format:
/// ```text
/// [/dev/sda2].write_io_errs    0
/// [/dev/sda2].read_io_errs     0
/// [/dev/sda2].flush_io_errs    0
/// [/dev/sda2].corruption_errs  0
/// [/dev/sda2].generation_errs  0
/// ```
///
/// Lines that do not match this format are silently skipped.
/// Results are returned in device-path order (alphabetical) for determinism.
pub fn parse_device_stats(output: &str) -> Vec<crate::model::DeviceStats> {
    use std::collections::BTreeMap;

    // Collect counter values per device path into a sorted map.
    let mut devices: BTreeMap<String, crate::model::DeviceStats> = BTreeMap::new();

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Format: `[<device>].<counter_name>   <value>`
        if !line.starts_with('[') {
            continue;
        }
        let Some(close_bracket) = line.find(']') else {
            continue;
        };
        let device = line[1..close_bracket].to_owned();

        // After `]` comes `.<counter_name>   <value>`.
        let rest = line[close_bracket + 1..].trim_start_matches('.');
        let Some((counter_name, value_str)) = rest.split_once(|c: char| c.is_whitespace()) else {
            continue;
        };
        let Ok(value) = value_str.trim().parse::<u64>() else {
            continue;
        };

        let entry = devices
            .entry(device.clone())
            .or_insert_with(|| crate::model::DeviceStats {
                device,
                write_io_errs: 0,
                read_io_errs: 0,
                flush_io_errs: 0,
                corruption_errs: 0,
                generation_errs: 0,
            });

        match counter_name.trim() {
            "write_io_errs" => entry.write_io_errs = value,
            "read_io_errs" => entry.read_io_errs = value,
            "flush_io_errs" => entry.flush_io_errs = value,
            "corruption_errs" => entry.corruption_errs = value,
            "generation_errs" => entry.generation_errs = value,
            _ => {} // Unknown counter — skipped for forward compatibility.
        }
    }

    devices.into_values().collect()
}

/// Parse `compsize <path>` text output into [`CompStats`].
///
/// `compsize` emits a summary block of the form:
/// ```text
/// Processed 12345 files, 678 regular extents (901 refs), 234 inline.
/// Type       Perc     Disk Usage   Uncompressed Referenced
/// TOTAL       45%      2.3G         5.1G         5.2G
/// none       100%      1.0G         1.0G         1.0G
/// zstd        30%      1.3G         4.1G         4.2G
/// ```
///
/// This parser extracts the `TOTAL` row for disk usage, uncompressed size, and
/// overall ratio, then picks the dominant non-`none` compression type from the
/// type rows (largest disk usage share). If all data is uncompressed the type
/// is reported as `"none"`.
///
/// Size suffixes recognised: `G`, `M`, `K`, `T` (decimal SI as compsize uses
/// powers of 1000 in display but actual values are stored as bytes internally;
/// compsize prints sizes with SI suffixes using 1 GiB = 1073741824, i.e. binary
/// prefixes with SI letters — this is the real-world format).
pub fn parse_compsize(output: &str) -> Result<CompStats, ParseError> {
    let mut total_disk: Option<u64> = None;
    let mut total_uncompressed: Option<u64> = None;
    let mut total_referenced: Option<u64> = None;

    // Track non-`none` type rows to determine dominant compression type.
    // Each entry is (type_name, disk_usage_bytes).
    let mut type_rows: Vec<(String, u64)> = Vec::new();

    for line in output.lines() {
        let line = line.trim();

        // Skip header and separator lines.
        if line.is_empty() || line.starts_with("Processed") || line.starts_with("Type") {
            continue;
        }

        let mut cols = line.split_whitespace();
        let Some(type_name) = cols.next() else {
            continue;
        };

        // Skip the percentage column.
        let _perc = cols.next();

        let Some(disk_str) = cols.next() else {
            continue;
        };
        let Some(uncomp_str) = cols.next() else {
            continue;
        };
        let Some(ref_str) = cols.next() else {
            continue;
        };

        let disk = parse_size(disk_str).ok_or_else(|| ParseError::UnexpectedFormat {
            context: "compsize",
            detail: format!("cannot parse disk size {disk_str:?} in line {line:?}"),
        })?;
        let uncomp = parse_size(uncomp_str).ok_or_else(|| ParseError::UnexpectedFormat {
            context: "compsize",
            detail: format!("cannot parse uncompressed size {uncomp_str:?} in line {line:?}"),
        })?;
        let referenced = parse_size(ref_str).ok_or_else(|| ParseError::UnexpectedFormat {
            context: "compsize",
            detail: format!("cannot parse referenced size {ref_str:?} in line {line:?}"),
        })?;

        if type_name.eq_ignore_ascii_case("TOTAL") {
            total_disk = Some(disk);
            total_uncompressed = Some(uncomp);
            total_referenced = Some(referenced);
        } else if !type_name.eq_ignore_ascii_case("none") {
            type_rows.push((type_name.to_owned(), disk));
        }
    }

    let disk_usage = total_disk.ok_or(ParseError::MissingField {
        context: "compsize",
        field: "TOTAL disk usage",
    })?;
    let uncompressed = total_uncompressed.ok_or(ParseError::MissingField {
        context: "compsize",
        field: "TOTAL uncompressed",
    })?;
    let referenced = total_referenced.ok_or(ParseError::MissingField {
        context: "compsize",
        field: "TOTAL referenced",
    })?;

    // Compression ratio: uncompressed / disk_usage. Clamp to 1.0 minimum to
    // avoid < 1 values from rounding in compsize output.
    let compression_ratio = if disk_usage > 0 {
        (uncompressed as f64 / disk_usage as f64).max(1.0)
    } else {
        1.0
    };

    // Dominant compression type: the non-`none` type with largest disk usage,
    // or "none" if all data is uncompressed.
    let compression_type = type_rows
        .iter()
        .max_by_key(|(_, size)| *size)
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| "none".to_owned());

    Ok(CompStats {
        disk_usage,
        uncompressed,
        referenced,
        compression_ratio,
        compression_type,
    })
}

/// Parse a size string with optional SI binary suffix into bytes.
///
/// Suffixes: `T` = × 2^40, `G` = × 2^30, `M` = × 2^20, `K` = × 2^10.
/// The value may be a float (e.g. `2.3G`). Returns `None` on parse failure.
fn parse_size(s: &str) -> Option<u64> {
    // compsize uses binary prefixes (GiB, MiB, …) with SI single-letter suffixes.
    const TIB: f64 = (1u64 << 40) as f64;
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    const KIB: f64 = (1u64 << 10) as f64;

    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    let (num_part, multiplier) = match s.chars().last()? {
        'T' | 't' => (&s[..s.len() - 1], TIB),
        'G' | 'g' => (&s[..s.len() - 1], GIB),
        'M' | 'm' => (&s[..s.len() - 1], MIB),
        'K' | 'k' => (&s[..s.len() - 1], KIB),
        c if c.is_ascii_digit() => (s, 1.0_f64),
        _ => return None,
    };

    let value: f64 = num_part.parse().ok()?;
    Some((value * multiplier).round() as u64)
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

    // -----------------------------------------------------------------------
    // parse_compsize
    // -----------------------------------------------------------------------

    /// Canonical compsize output with two compression types.
    const SAMPLE_COMPSIZE: &str = "\
Processed 12345 files, 678 regular extents (901 refs), 234 inline.
Type       Perc     Disk Usage   Uncompressed Referenced
TOTAL       45%      2.3G         5.1G         5.2G
none       100%      1.0G         1.0G         1.0G
zstd        30%      1.3G         4.1G         4.2G
";

    #[test]
    fn parse_compsize_total_row_parsed() {
        let stats = super::parse_compsize(SAMPLE_COMPSIZE).expect("should parse");
        // 2.3 GiB disk, 5.1 GiB uncompressed (rounded to nearest byte).
        let gib = 1u64 << 30;
        assert_eq!(stats.disk_usage, (2.3_f64 * gib as f64).round() as u64);
        assert_eq!(stats.uncompressed, (5.1_f64 * gib as f64).round() as u64);
        assert_eq!(stats.referenced, (5.2_f64 * gib as f64).round() as u64);
    }

    #[test]
    fn parse_compsize_ratio_computed() {
        let stats = super::parse_compsize(SAMPLE_COMPSIZE).expect("should parse");
        // Ratio = uncompressed / disk_usage ≈ 5.1/2.3 ≈ 2.217.
        assert!(
            (stats.compression_ratio - 5.1 / 2.3).abs() < 0.01,
            "ratio out of range: {}",
            stats.compression_ratio
        );
    }

    #[test]
    fn parse_compsize_dominant_type_is_zstd() {
        let stats = super::parse_compsize(SAMPLE_COMPSIZE).expect("should parse");
        // zstd has 1.3G disk usage vs none's 1.0G — zstd wins.
        assert_eq!(stats.compression_type, "zstd");
    }

    #[test]
    fn parse_compsize_all_uncompressed_type_is_none() {
        let input = "\
Processed 100 files, 50 regular extents (50 refs), 0 inline.
Type       Perc     Disk Usage   Uncompressed Referenced
TOTAL      100%      500M         500M         500M
none       100%      500M         500M         500M
";
        let stats = super::parse_compsize(input).expect("should parse");
        assert_eq!(stats.compression_type, "none");
        // ratio must be exactly 1.0 (no compression).
        assert!((stats.compression_ratio - 1.0).abs() < 0.001);
    }

    #[test]
    fn parse_compsize_missing_total_returns_error() {
        let input = "\
Type       Perc     Disk Usage   Uncompressed Referenced
none       100%      500M         500M         500M
";
        let result = super::parse_compsize(input);
        assert!(result.is_err(), "missing TOTAL row must be an error");
    }

    #[test]
    fn parse_compsize_empty_input_returns_error() {
        let result = super::parse_compsize("");
        assert!(result.is_err());
    }

    #[test]
    fn parse_size_gib() {
        assert_eq!(super::parse_size("1G"), Some(1u64 << 30));
    }

    #[test]
    fn parse_size_mib_float() {
        // 1.5M = 1.5 × 1MiB
        let expected = ((1.5_f64) * (1u64 << 20) as f64).round() as u64;
        assert_eq!(super::parse_size("1.5M"), Some(expected));
    }

    #[test]
    fn parse_size_plain_bytes() {
        assert_eq!(super::parse_size("4096"), Some(4096));
    }

    #[test]
    fn parse_size_invalid_returns_none() {
        assert_eq!(super::parse_size("abc"), None);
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

    // -----------------------------------------------------------------------
    // parse_scrub_status
    // -----------------------------------------------------------------------

    /// Sample output from `btrfs scrub status -R` while a scrub is running.
    const SAMPLE_SCRUB_RUNNING: &str = "\
UUID:             abc12345-0000-1111-2222-333333333333
Scrub started:    Mon Jan  1 12:00:00 2024
Status:           running
Duration:         0:01:23
Time left:        0:05:00
Total to scrub:   500000000000
Bytes scrubbed:   10737418240  (2.14%)
Rate:             2621440/s
Error summary:    no errors found
";

    /// Sample output from `btrfs scrub status -R` after a clean finish.
    const SAMPLE_SCRUB_FINISHED: &str = "\
UUID:             abc12345-0000-1111-2222-333333333333
Scrub started:    Mon Jan  1 12:00:00 2024
Status:           finished, no error found
Duration:         0:10:00
Bytes scrubbed:   500000000000
Error summary:    no errors found
";

    /// Sample output when no scrub has ever been run.
    const SAMPLE_SCRUB_NEVER: &str = "\
UUID:             abc12345-0000-1111-2222-333333333333
no stats available
";

    #[test]
    fn scrub_status_running_parsed() {
        let info = parse_scrub_status(SAMPLE_SCRUB_RUNNING).unwrap();
        assert_eq!(info.status, ScrubStatus::Running);
        assert_eq!(info.total_bytes_scrubbed, 10_737_418_240);
        assert_eq!(info.errors, 0);
        assert_eq!(info.rate_bytes_per_sec, Some(2_621_440));
        assert!(info.started.is_some());
    }

    #[test]
    fn scrub_status_finished_parsed() {
        let info = parse_scrub_status(SAMPLE_SCRUB_FINISHED).unwrap();
        assert_eq!(info.status, ScrubStatus::Finished);
        assert_eq!(info.total_bytes_scrubbed, 500_000_000_000);
        assert_eq!(info.errors, 0);
        // Duration: "0:10:00" — split_once(':') gives "10:00", parse_hhmmss gives 600s.
        assert_eq!(info.duration_secs, Some(600));
    }

    #[test]
    fn scrub_status_never_run_is_idle() {
        let info = parse_scrub_status(SAMPLE_SCRUB_NEVER).unwrap();
        assert_eq!(info.status, ScrubStatus::Idle);
        assert_eq!(info.total_bytes_scrubbed, 0);
        assert!(info.started.is_none());
    }

    #[test]
    fn scrub_status_empty_is_idle() {
        let info = parse_scrub_status("").unwrap();
        assert_eq!(info.status, ScrubStatus::Idle);
    }

    #[test]
    fn parse_hhmmss_full_form() {
        // "H:MM:SS" — split_once gives ("H", "MM:SS") so parse_hhmmss sees "MM:SS".
        // Test the helper directly with the "MM:SS" form.
        assert_eq!(super::parse_hhmmss("10:00"), Some(600));
        assert_eq!(super::parse_hhmmss("01:23"), Some(83));
    }

    #[test]
    fn parse_hhmmss_hms_form() {
        assert_eq!(super::parse_hhmmss("1:10:00"), Some(4200));
    }

    // -----------------------------------------------------------------------
    // parse_device_stats
    // -----------------------------------------------------------------------

    const SAMPLE_DEVICE_STATS: &str = "\
[/dev/sda2].write_io_errs    0
[/dev/sda2].read_io_errs     2
[/dev/sda2].flush_io_errs    0
[/dev/sda2].corruption_errs  1
[/dev/sda2].generation_errs  0
";

    #[test]
    fn device_stats_single_device() {
        let stats = parse_device_stats(SAMPLE_DEVICE_STATS);
        assert_eq!(stats.len(), 1);
        let s = &stats[0];
        assert_eq!(s.device, "/dev/sda2");
        assert_eq!(s.write_io_errs, 0);
        assert_eq!(s.read_io_errs, 2);
        assert_eq!(s.flush_io_errs, 0);
        assert_eq!(s.corruption_errs, 1);
        assert_eq!(s.generation_errs, 0);
    }

    #[test]
    fn device_stats_all_zeros() {
        let input = "\
[/dev/sda1].write_io_errs    0
[/dev/sda1].read_io_errs     0
[/dev/sda1].flush_io_errs    0
[/dev/sda1].corruption_errs  0
[/dev/sda1].generation_errs  0
";
        let stats = parse_device_stats(input);
        assert_eq!(stats.len(), 1);
        let s = &stats[0];
        assert_eq!(s.write_io_errs, 0);
        assert_eq!(s.corruption_errs, 0);
    }

    #[test]
    fn device_stats_two_devices() {
        let input = "\
[/dev/sda1].write_io_errs    0
[/dev/sda1].read_io_errs     0
[/dev/sda1].flush_io_errs    0
[/dev/sda1].corruption_errs  0
[/dev/sda1].generation_errs  0
[/dev/sdb2].write_io_errs    0
[/dev/sdb2].read_io_errs     0
[/dev/sdb2].flush_io_errs    0
[/dev/sdb2].corruption_errs  0
[/dev/sdb2].generation_errs  0
";
        let stats = parse_device_stats(input);
        assert_eq!(stats.len(), 2);
        // BTreeMap returns alphabetical order.
        assert_eq!(stats[0].device, "/dev/sda1");
        assert_eq!(stats[1].device, "/dev/sdb2");
    }

    #[test]
    fn device_stats_empty_input() {
        assert!(parse_device_stats("").is_empty());
    }

    #[test]
    fn device_stats_skips_malformed_lines() {
        let input = "this is not a device stats line\n[/dev/sda].write_io_errs    0\n";
        let stats = parse_device_stats(input);
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].device, "/dev/sda");
    }
}
