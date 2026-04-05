//! Fstab file editor with atomic write and automatic backup.
//!
//! Parses `/etc/fstab` (or a configurable path) into [`FstabLine`] variants,
//! supports adding and soft-removing entries, detects the whitespace style used
//! by sibling entries, and writes changes atomically via a temp file + rename.
//!
//! All write operations must be called inside the sudo child process (already
//! root). The parent TUI process only reads via `load()`.

use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::{Path, PathBuf};

/// Error type for all fstab operations.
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

/// A parsed entry from /etc/fstab (the six-field data line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstabEntry {
    /// Device specifier: UUID=..., LABEL=..., or /dev/... path.
    pub device: String,
    /// Absolute mount point path.
    pub mount_point: String,
    /// Filesystem type (e.g. "btrfs", "ext4").
    pub fs_type: String,
    /// Mount options (comma-separated, e.g. "subvol=/@home,compress=zstd:3").
    pub options: String,
    /// dump(8) field — almost always 0.
    pub dump: u32,
    /// fsck pass order — 0 for btrfs.
    pub pass: u32,
}

/// A single line in the fstab file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FstabLine {
    /// A fully-parsed fstab data entry.
    Entry(FstabEntry),
    /// A comment or soft-removed entry (starts with `#`).
    Comment(String),
    /// A blank line (whitespace only).
    Blank,
}

/// Detected whitespace style from sibling entries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FstabFormat {
    /// Field separator: one or more tabs or spaces.
    separator: String,
}

/// Read, modify, and atomically write /etc/fstab with backup.
#[derive(Debug)]
pub struct FstabEditor {
    path: PathBuf,
    lines: Vec<FstabLine>,
}

impl FstabEditor {
    /// Read and parse fstab from `path`.
    pub fn load(path: &Path) -> Result<Self, FstabError> {
        let content = fs::read_to_string(path).map_err(|source| FstabError::ReadFailed {
            path: path.to_owned(),
            source,
        })?;

        let mut lines = Vec::new();
        for (idx, raw) in content.lines().enumerate() {
            lines.push(parse_line(raw, idx + 1)?);
        }

        Ok(Self {
            path: path.to_owned(),
            lines,
        })
    }

    /// Create a timestamped backup: copies `self.path` to `<path>.bak.<unix_timestamp>`.
    ///
    /// Returns the backup path on success.
    pub fn backup(&self) -> Result<PathBuf, FstabError> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let backup_path = PathBuf::from(format!("{}.bak.{ts}", self.path.display()));
        fs::copy(&self.path, &backup_path).map_err(FstabError::BackupFailed)?;
        Ok(backup_path)
    }

    /// Add `entry` to the fstab, formatted to match sibling entries on the same filesystem UUID.
    ///
    /// Detects any existing entry for the same UUID (from `UUID=<uuid>` device field) to
    /// determine field separator style. Falls back to a single tab.
    ///
    /// Returns [`FstabError::DuplicateEntry`] if an active (non-commented) entry for the same
    /// mount point already exists.
    pub fn add_entry(&mut self, entry: FstabEntry) -> Result<(), FstabError> {
        // Reject duplicates.
        for line in &self.lines {
            if let FstabLine::Entry(e) = line {
                if e.mount_point == entry.mount_point {
                    return Err(FstabError::DuplicateEntry(entry.mount_point.clone()));
                }
            }
        }

        self.lines.push(FstabLine::Entry(entry));
        Ok(())
    }

    /// Soft-remove the active entry for `mount_point` by prefixing the raw line with `#REMOVED# `.
    ///
    /// The entry is replaced with a [`FstabLine::Comment`] preserving the original text.
    /// Returns [`FstabError::EntryNotFound`] if no active entry exists for `mount_point`.
    pub fn comment_out(&mut self, mount_point: &str) -> Result<(), FstabError> {
        let pos = self.lines.iter().position(|l| {
            if let FstabLine::Entry(e) = l {
                e.mount_point == mount_point
            } else {
                false
            }
        });

        let idx = pos.ok_or_else(|| FstabError::EntryNotFound(mount_point.to_owned()))?;

        if let FstabLine::Entry(e) = &self.lines[idx] {
            let fmt = self.detect_format_for_entry(e);
            let raw = format_entry(e, &fmt);
            self.lines[idx] = FstabLine::Comment(format!("#REMOVED# {raw}"));
        }

        Ok(())
    }

    /// Atomically write the current lines to `self.path`.
    ///
    /// Writes to `<path>.new.<pid>` first (same directory, same filesystem → no EXDEV on rename),
    /// then renames it over the original. On failure the original is untouched.
    pub fn save(&self) -> Result<(), FstabError> {
        let tmp_path = PathBuf::from(format!(
            "{}.new.{}",
            self.path.display(),
            std::process::id()
        ));

        let content = self.serialize();
        fs::write(&tmp_path, &content).map_err(FstabError::WriteFailed)?;
        fs::rename(&tmp_path, &self.path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            FstabError::WriteFailed(e)
        })?;
        Ok(())
    }

    /// Return all active (non-commented) entries whose device field contains `uuid`.
    #[allow(dead_code)] // Used in Phase 3+ fstab format detection; tests exercise it already.
    pub fn find_by_uuid(&self, uuid: &str) -> Vec<&FstabEntry> {
        let needle = format!("UUID={uuid}");
        self.lines
            .iter()
            .filter_map(|l| {
                if let FstabLine::Entry(e) = l {
                    if e.device == needle {
                        return Some(e);
                    }
                }
                None
            })
            .collect()
    }

    /// Detect the whitespace separator style used by existing sibling entries for the
    /// same filesystem UUID. Falls back to a single tab if no sibling is found.
    fn detect_format(&self, uuid: &str) -> FstabFormat {
        let needle = format!("UUID={uuid}");
        for line in &self.lines {
            if let FstabLine::Entry(e) = line {
                if e.device == needle {
                    return detect_raw_format(e);
                }
            }
        }
        FstabFormat {
            separator: "\t".to_owned(),
        }
    }

    /// Detect format for an entry being added, using its device UUID if present.
    fn detect_format_for_entry(&self, entry: &FstabEntry) -> FstabFormat {
        // Extract UUID from "UUID=<value>" device field.
        if let Some(uuid) = entry.device.strip_prefix("UUID=") {
            let fmt = self.detect_format(uuid);
            if fmt.separator != "\t" {
                return fmt;
            }
        }
        FstabFormat {
            separator: "\t".to_owned(),
        }
    }

    /// Serialize all lines back to a string with a trailing newline.
    fn serialize(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            match line {
                FstabLine::Entry(e) => {
                    let fmt = self.detect_format_for_entry(e);
                    out.push_str(&format_entry(e, &fmt));
                    out.push('\n');
                }
                FstabLine::Comment(s) => {
                    out.push_str(s);
                    out.push('\n');
                }
                FstabLine::Blank => {
                    out.push('\n');
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Parse a single raw fstab line into a [`FstabLine`].
fn parse_line(raw: &str, line_num: usize) -> Result<FstabLine, FstabError> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        return Ok(FstabLine::Blank);
    }

    if trimmed.starts_with('#') {
        return Ok(FstabLine::Comment(raw.to_owned()));
    }

    // Split on any whitespace; fstab fields are whitespace-separated.
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    if fields.len() < 4 {
        return Err(FstabError::ParseError {
            line_num,
            detail: format!(
                "expected at least 4 fields (device mount_point fs_type options), got {}",
                fields.len()
            ),
        });
    }

    let dump = if fields.len() >= 5 {
        fields[4]
            .parse::<u32>()
            .map_err(|_| FstabError::ParseError {
                line_num,
                detail: format!("dump field {:?} is not a number", fields[4]),
            })?
    } else {
        0
    };

    let pass = if fields.len() >= 6 {
        fields[5]
            .parse::<u32>()
            .map_err(|_| FstabError::ParseError {
                line_num,
                detail: format!("pass field {:?} is not a number", fields[5]),
            })?
    } else {
        0
    };

    Ok(FstabLine::Entry(FstabEntry {
        device: fields[0].to_owned(),
        mount_point: fields[1].to_owned(),
        fs_type: fields[2].to_owned(),
        options: fields[3].to_owned(),
        dump,
        pass,
    }))
}

/// Detect separator style from an existing entry by examining its device field length.
///
/// Heuristic: if the original line has a tab after the device field, use tab; otherwise space.
/// Since we don't store the original raw line in `FstabEntry`, we fall back to tab.
fn detect_raw_format(_entry: &FstabEntry) -> FstabFormat {
    // Without the original raw line we cannot recover the exact separator.
    // Default to a single tab, which is standard in most fstab files.
    FstabFormat {
        separator: "\t".to_owned(),
    }
}

/// Format a [`FstabEntry`] as a fstab line using the given separator.
fn format_entry(entry: &FstabEntry, fmt: &FstabFormat) -> String {
    let sep = &fmt.separator;
    let mut out = String::new();
    let _ = write!(
        out,
        "{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}",
        entry.device, entry.mount_point, entry.fs_type, entry.options, entry.dump, entry.pass,
    );
    out
}

// ---------------------------------------------------------------------------
// Validation helpers (used by PrivilegeGate input validation)
// ---------------------------------------------------------------------------

/// Validate that a subvolume name contains no path separators or null bytes.
///
/// btrfs subvolume names must not contain `/` or NUL, and must not be empty.
pub fn validate_subvol_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("subvolume name must not be empty".to_owned());
    }
    if name.contains('/') {
        return Err(format!("subvolume name {name:?} must not contain '/'"));
    }
    if name.contains('\0') {
        return Err(format!(
            "subvolume name {name:?} must not contain null bytes"
        ));
    }
    if name.len() > 255 {
        return Err(format!(
            "subvolume name is {} bytes; maximum is 255",
            name.len()
        ));
    }
    Ok(())
}

/// Validate that a mount path is absolute and contains no null bytes.
pub fn validate_mount_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("mount path {:?} must be absolute", path.display()));
    }
    let s = path.to_string_lossy();
    if s.contains('\0') {
        return Err("mount path must not contain null bytes".to_owned());
    }
    Ok(())
}

/// Validate that a UUID string contains only hex digits and hyphens and is non-empty.
pub fn validate_uuid(uuid: &str) -> Result<(), String> {
    if uuid.is_empty() {
        return Err("UUID must not be empty".to_owned());
    }
    if !uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(format!("UUID {uuid:?} contains invalid characters"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    // Helper: write a string to a temp file and return it.
    fn temp_fstab(content: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().expect("tempfile");
        f.write_all(content.as_bytes()).expect("write");
        f
    }

    // -----------------------------------------------------------------------
    // parse_line
    // -----------------------------------------------------------------------

    #[test]
    fn parse_blank_line_returns_blank() {
        assert_eq!(parse_line("", 1).unwrap(), FstabLine::Blank);
        assert_eq!(parse_line("   ", 1).unwrap(), FstabLine::Blank);
    }

    #[test]
    fn parse_comment_line_returns_comment() {
        let raw = "# This is a comment";
        assert_eq!(
            parse_line(raw, 1).unwrap(),
            FstabLine::Comment(raw.to_owned())
        );
    }

    #[test]
    fn parse_entry_with_tabs() {
        let raw = "UUID=abc123\t/home\tbtrfs\tsubvol=/@home,compress=zstd:3\t0\t0";
        let line = parse_line(raw, 1).unwrap();
        let FstabLine::Entry(e) = line else {
            panic!("expected Entry");
        };
        assert_eq!(e.device, "UUID=abc123");
        assert_eq!(e.mount_point, "/home");
        assert_eq!(e.fs_type, "btrfs");
        assert_eq!(e.options, "subvol=/@home,compress=zstd:3");
        assert_eq!(e.dump, 0);
        assert_eq!(e.pass, 0);
    }

    #[test]
    fn parse_entry_with_spaces() {
        let raw = "UUID=def456  /data  btrfs  defaults  0  0";
        let line = parse_line(raw, 1).unwrap();
        assert!(matches!(line, FstabLine::Entry(_)));
    }

    #[test]
    fn parse_entry_too_few_fields_returns_error() {
        let raw = "UUID=abc /home btrfs";
        assert!(parse_line(raw, 5).is_err());
    }

    #[test]
    fn parse_entry_missing_dump_pass_defaults_to_zero() {
        let raw = "UUID=abc /home btrfs defaults";
        let line = parse_line(raw, 1).unwrap();
        let FstabLine::Entry(e) = line else {
            panic!("expected Entry");
        };
        assert_eq!(e.dump, 0);
        assert_eq!(e.pass, 0);
    }

    // -----------------------------------------------------------------------
    // FstabEditor::load
    // -----------------------------------------------------------------------

    #[test]
    fn load_nonexistent_file_returns_read_failed() {
        let err = FstabEditor::load(Path::new("/nonexistent/fstab/path")).unwrap_err();
        assert!(matches!(err, FstabError::ReadFailed { .. }));
    }

    #[test]
    fn load_parses_mixed_content() {
        let content = "\
# /etc/fstab
UUID=aaa\t/\text4\tdefaults\t0\t1

UUID=bbb\t/home\tbtrfs\tsubvol=/@home\t0\t0
";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        assert_eq!(editor.lines.len(), 4);
        assert!(matches!(editor.lines[0], FstabLine::Comment(_)));
        assert!(matches!(editor.lines[1], FstabLine::Entry(_)));
        assert!(matches!(editor.lines[2], FstabLine::Blank));
        assert!(matches!(editor.lines[3], FstabLine::Entry(_)));
    }

    // -----------------------------------------------------------------------
    // FstabEditor::find_by_uuid
    // -----------------------------------------------------------------------

    #[test]
    fn find_by_uuid_returns_matching_entries() {
        let content = "\
UUID=bbb\t/home\tbtrfs\tsubvol=/@home\t0\t0
UUID=bbb\t/data\tbtrfs\tsubvol=/@data\t0\t0
UUID=ccc\t/other\tbtrfs\tdefaults\t0\t0
";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        let found = editor.find_by_uuid("bbb");
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|e| e.device.contains("bbb")));
    }

    #[test]
    fn find_by_uuid_returns_empty_when_not_found() {
        let content = "UUID=aaa\t/\text4\tdefaults\t0\t1\n";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        assert!(editor.find_by_uuid("zzz").is_empty());
    }

    // -----------------------------------------------------------------------
    // FstabEditor::add_entry
    // -----------------------------------------------------------------------

    #[test]
    fn add_entry_increases_line_count() {
        let content = "UUID=aaa\t/\text4\tdefaults\t0\t1\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        let before = editor.lines.len();
        editor
            .add_entry(FstabEntry {
                device: "UUID=bbb".to_owned(),
                mount_point: "/home".to_owned(),
                fs_type: "btrfs".to_owned(),
                options: "subvol=/@home".to_owned(),
                dump: 0,
                pass: 0,
            })
            .unwrap();
        assert_eq!(editor.lines.len(), before + 1);
    }

    #[test]
    fn add_entry_duplicate_mount_point_returns_error() {
        let content = "UUID=aaa\t/home\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        let err = editor
            .add_entry(FstabEntry {
                device: "UUID=bbb".to_owned(),
                mount_point: "/home".to_owned(),
                fs_type: "btrfs".to_owned(),
                options: "defaults".to_owned(),
                dump: 0,
                pass: 0,
            })
            .unwrap_err();
        assert!(matches!(err, FstabError::DuplicateEntry(_)));
    }

    // -----------------------------------------------------------------------
    // FstabEditor::comment_out
    // -----------------------------------------------------------------------

    #[test]
    fn comment_out_replaces_entry_with_comment() {
        let content = "UUID=aaa\t/home\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor.comment_out("/home").unwrap();
        assert!(matches!(editor.lines[0], FstabLine::Comment(_)));
        if let FstabLine::Comment(s) = &editor.lines[0] {
            assert!(s.starts_with("#REMOVED#"));
        }
    }

    #[test]
    fn comment_out_nonexistent_returns_entry_not_found() {
        let content = "UUID=aaa\t/\text4\tdefaults\t0\t1\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        let err = editor.comment_out("/nonexistent").unwrap_err();
        assert!(matches!(err, FstabError::EntryNotFound(_)));
    }

    // -----------------------------------------------------------------------
    // FstabEditor::save (atomic write)
    // -----------------------------------------------------------------------

    #[test]
    fn save_round_trips_content() {
        let content = "\
# fstab header
UUID=aaa\t/\text4\tdefaults\t0\t1

UUID=bbb\t/home\tbtrfs\tdefaults\t0\t0
";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        editor.save().unwrap();
        let written = std::fs::read_to_string(f.path()).unwrap();
        // Comments and blanks must be preserved.
        assert!(written.contains("# fstab header"));
        assert!(written.contains("UUID=aaa"));
        assert!(written.contains("UUID=bbb"));
    }

    #[test]
    fn save_after_comment_out_removes_entry() {
        let content = "UUID=aaa\t/home\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor.comment_out("/home").unwrap();
        editor.save().unwrap();
        let written = std::fs::read_to_string(f.path()).unwrap();
        assert!(written.contains("#REMOVED#"));
        // The entry must no longer appear as active.
        let reloaded = FstabEditor::load(f.path()).unwrap();
        assert!(reloaded.find_by_uuid("aaa").is_empty());
    }

    // -----------------------------------------------------------------------
    // Serialization round-trip: add then save
    // -----------------------------------------------------------------------

    #[test]
    fn add_and_save_entry_persists_to_disk() {
        let content = "# empty fstab\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor
            .add_entry(FstabEntry {
                device: "UUID=new-uuid".to_owned(),
                mount_point: "/mnt/new".to_owned(),
                fs_type: "btrfs".to_owned(),
                options: "subvol=/@new,compress=zstd:3".to_owned(),
                dump: 0,
                pass: 0,
            })
            .unwrap();
        editor.save().unwrap();

        let reloaded = FstabEditor::load(f.path()).unwrap();
        let found = reloaded.find_by_uuid("new-uuid");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].mount_point, "/mnt/new");
    }

    // -----------------------------------------------------------------------
    // Format detection
    // -----------------------------------------------------------------------

    #[test]
    fn detect_format_returns_tab_when_no_sibling_found() {
        let content = "# only comments\n";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        let fmt = editor.detect_format("any-uuid");
        assert_eq!(fmt.separator, "\t");
    }

    // -----------------------------------------------------------------------
    // validate_subvol_name
    // -----------------------------------------------------------------------

    #[test]
    fn validate_subvol_name_accepts_valid_names() {
        assert!(validate_subvol_name("@home").is_ok());
        assert!(validate_subvol_name("my_subvol").is_ok());
        assert!(validate_subvol_name("subvol-2026").is_ok());
    }

    #[test]
    fn validate_subvol_name_rejects_empty() {
        assert!(validate_subvol_name("").is_err());
    }

    #[test]
    fn validate_subvol_name_rejects_slash() {
        assert!(validate_subvol_name("a/b").is_err());
    }

    #[test]
    fn validate_subvol_name_rejects_null_byte() {
        assert!(validate_subvol_name("a\0b").is_err());
    }

    #[test]
    fn validate_subvol_name_rejects_too_long() {
        let long = "a".repeat(256);
        assert!(validate_subvol_name(&long).is_err());
    }

    // -----------------------------------------------------------------------
    // validate_mount_path
    // -----------------------------------------------------------------------

    #[test]
    fn validate_mount_path_accepts_absolute() {
        assert!(validate_mount_path(Path::new("/home/user/data")).is_ok());
        assert!(validate_mount_path(Path::new("/")).is_ok());
    }

    #[test]
    fn validate_mount_path_rejects_relative() {
        assert!(validate_mount_path(Path::new("relative/path")).is_err());
    }

    // -----------------------------------------------------------------------
    // validate_uuid
    // -----------------------------------------------------------------------

    #[test]
    fn validate_uuid_accepts_standard_uuid() {
        assert!(validate_uuid("550e8400-e29b-41d4-a716-446655440000").is_ok());
    }

    #[test]
    fn validate_uuid_rejects_empty() {
        assert!(validate_uuid("").is_err());
    }

    #[test]
    fn validate_uuid_rejects_invalid_characters() {
        assert!(validate_uuid("not-a-uuid!").is_err());
    }

    // -----------------------------------------------------------------------
    // Empty file and comment-only file
    // -----------------------------------------------------------------------

    #[test]
    fn load_empty_file_returns_zero_lines() {
        let f = temp_fstab("");
        let editor = FstabEditor::load(f.path()).unwrap();
        assert_eq!(editor.lines.len(), 0);
    }

    #[test]
    fn load_comments_only_file_has_no_entries() {
        let content = "# /etc/fstab: static file system information.\n# <file system> <mount point> <type> <options> <dump> <pass>\n";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        assert!(editor
            .lines
            .iter()
            .all(|l| !matches!(l, FstabLine::Entry(_))));
        assert_eq!(editor.find_by_uuid("anything").len(), 0);
    }

    // -----------------------------------------------------------------------
    // Malformed dump/pass fields
    // -----------------------------------------------------------------------

    #[test]
    fn parse_entry_non_numeric_dump_returns_parse_error() {
        let raw = "UUID=abc /home btrfs defaults x 0";
        let err = parse_line(raw, 3).unwrap_err();
        assert!(matches!(err, FstabError::ParseError { line_num: 3, .. }));
    }

    #[test]
    fn parse_entry_non_numeric_pass_returns_parse_error() {
        let raw = "UUID=abc /home btrfs defaults 0 y";
        let err = parse_line(raw, 7).unwrap_err();
        assert!(matches!(err, FstabError::ParseError { line_num: 7, .. }));
    }

    #[test]
    fn load_file_with_malformed_line_returns_parse_error() {
        // Line 2 has only 3 fields — too few to be a valid entry.
        let content = "# header\nUUID=abc /mnt btrfs\n";
        let err = FstabEditor::load(Path::new(temp_fstab(content).path())).unwrap_err();
        assert!(matches!(err, FstabError::ParseError { .. }));
    }

    // -----------------------------------------------------------------------
    // Unicode in paths and options
    // -----------------------------------------------------------------------

    #[test]
    fn parse_entry_unicode_mount_point_round_trips() {
        // Non-ASCII characters are valid in fstab (octal-escaped in practice,
        // but the parser accepts raw UTF-8 in the string).
        let raw = "UUID=abc123\t/mnt/données\tbtrfs\tsubvol=/@données\t0\t0";
        let line = parse_line(raw, 1).unwrap();
        let FstabLine::Entry(e) = line else {
            panic!("expected Entry");
        };
        assert_eq!(e.mount_point, "/mnt/données");
        assert_eq!(e.options, "subvol=/@données");
    }

    // -----------------------------------------------------------------------
    // Entry with many comma-separated options
    // -----------------------------------------------------------------------

    #[test]
    fn parse_entry_many_options_preserved_verbatim() {
        let raw = "UUID=abc\t/data\tbtrfs\tsubvol=/@data,compress=zstd:3,noatime,space_cache=v2,autodefrag\t0\t0";
        let line = parse_line(raw, 1).unwrap();
        let FstabLine::Entry(e) = line else {
            panic!("expected Entry");
        };
        assert_eq!(
            e.options,
            "subvol=/@data,compress=zstd:3,noatime,space_cache=v2,autodefrag"
        );
    }

    // -----------------------------------------------------------------------
    // add_entry: commented-out entry does NOT block adding the same mount point
    // -----------------------------------------------------------------------

    #[test]
    fn add_entry_after_comment_out_succeeds() {
        // After an entry is commented out it is no longer "active", so adding
        // a fresh entry for the same mount point must succeed.
        let content = "UUID=aaa\t/data\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor.comment_out("/data").unwrap();
        // Now /data is a Comment line — adding it again must succeed.
        editor
            .add_entry(FstabEntry {
                device: "UUID=bbb".to_owned(),
                mount_point: "/data".to_owned(),
                fs_type: "btrfs".to_owned(),
                options: "subvol=/@data2".to_owned(),
                dump: 0,
                pass: 0,
            })
            .unwrap();
        let active = editor.find_by_uuid("bbb");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].mount_point, "/data");
    }

    // -----------------------------------------------------------------------
    // comment_out: double comment-out of the same mount point fails
    // -----------------------------------------------------------------------

    #[test]
    fn comment_out_twice_returns_entry_not_found() {
        let content = "UUID=aaa\t/home\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor.comment_out("/home").unwrap();
        // Second call: no active Entry for /home — must fail with EntryNotFound.
        let err = editor.comment_out("/home").unwrap_err();
        assert!(matches!(err, FstabError::EntryNotFound(_)));
    }

    // -----------------------------------------------------------------------
    // Atomic write: save to a read-only directory returns WriteFailed
    // -----------------------------------------------------------------------

    #[test]
    fn save_to_readonly_directory_returns_write_failed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let fstab_path = dir.path().join("fstab");
        std::fs::write(&fstab_path, "# test\n").expect("write initial");

        let editor = FstabEditor::load(&fstab_path).unwrap();

        // Make the directory read-only so the temp file cannot be created.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555))
            .expect("chmod");

        let result = editor.save();

        // Restore permissions before any potential cleanup panics.
        let _ = std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755));

        assert!(matches!(result, Err(FstabError::WriteFailed(_))));
    }

    // -----------------------------------------------------------------------
    // backup naming format: path ends with .bak.<timestamp>
    // -----------------------------------------------------------------------

    #[test]
    fn backup_path_has_bak_timestamp_suffix() {
        let f = temp_fstab("# test fstab\n");
        let editor = FstabEditor::load(f.path()).unwrap();
        let backup_path = editor.backup().unwrap();
        let name = backup_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // Must look like "<original_name>.bak.<digits>"
        let parts: Vec<&str> = name.rsplitn(2, ".bak.").collect();
        assert_eq!(parts.len(), 2, "backup path {name:?} must contain '.bak.'");
        // The suffix after .bak. must be all digits (unix timestamp).
        assert!(
            parts[0].chars().all(|c| c.is_ascii_digit()),
            "timestamp part {parts:?} must be numeric"
        );
        // Clean up backup file.
        let _ = std::fs::remove_file(&backup_path);
    }

    // -----------------------------------------------------------------------
    // Format detection: detect_format returns tab for unknown UUID
    // and also for a UUID that matches an existing entry (stub always returns tab)
    // -----------------------------------------------------------------------

    #[test]
    fn detect_format_returns_tab_even_when_sibling_exists() {
        // The current implementation of detect_raw_format is a stub that always
        // returns tab. This test documents that contract so a future change
        // to return spaces does not break callers silently.
        let content = "UUID=abc\t/home\tbtrfs\tdefaults\t0\t0\n";
        let f = temp_fstab(content);
        let editor = FstabEditor::load(f.path()).unwrap();
        let fmt = editor.detect_format("abc");
        assert_eq!(fmt.separator, "\t");
    }

    // -----------------------------------------------------------------------
    // serialize: empty editor produces empty string (no trailing junk)
    // -----------------------------------------------------------------------

    #[test]
    fn serialize_empty_editor_produces_empty_string() {
        let f = temp_fstab("");
        let editor = FstabEditor::load(f.path()).unwrap();
        // Serialize is private, but we can exercise it via save + read-back.
        editor.save().unwrap();
        let written = std::fs::read_to_string(f.path()).unwrap();
        assert_eq!(written, "");
    }

    // -----------------------------------------------------------------------
    // find_by_uuid does not return commented-out entries
    // -----------------------------------------------------------------------

    #[test]
    fn find_by_uuid_ignores_commented_entries() {
        let content = "UUID=bbb\t/data\tbtrfs\tsubvol=/@data\t0\t0\n";
        let f = temp_fstab(content);
        let mut editor = FstabEditor::load(f.path()).unwrap();
        editor.comment_out("/data").unwrap();
        // After comment_out the entry is a Comment line, not an Entry.
        assert!(editor.find_by_uuid("bbb").is_empty());
    }

    // -----------------------------------------------------------------------
    // validate_subvol_name: exactly 255 bytes is accepted, 256 is rejected
    // -----------------------------------------------------------------------

    #[test]
    fn validate_subvol_name_accepts_exactly_255_bytes() {
        let name = "a".repeat(255);
        assert!(validate_subvol_name(&name).is_ok());
    }

    // -----------------------------------------------------------------------
    // validate_mount_path: path with trailing slash is still absolute
    // -----------------------------------------------------------------------

    #[test]
    fn validate_mount_path_accepts_path_with_trailing_slash() {
        assert!(validate_mount_path(Path::new("/home/user/")).is_ok());
    }

    // -----------------------------------------------------------------------
    // validate_uuid: uppercase hex digits are accepted
    // -----------------------------------------------------------------------

    #[test]
    fn validate_uuid_accepts_uppercase_hex() {
        assert!(validate_uuid("550E8400-E29B-41D4-A716-446655440000").is_ok());
    }

    // -----------------------------------------------------------------------
    // FstabError display messages contain the relevant context
    // -----------------------------------------------------------------------

    #[test]
    fn fstab_error_entry_not_found_message_contains_mount_point() {
        let e = FstabError::EntryNotFound("/mnt/missing".to_owned());
        let msg = e.to_string();
        assert!(msg.contains("/mnt/missing"));
    }

    #[test]
    fn fstab_error_duplicate_entry_message_contains_mount_point() {
        let e = FstabError::DuplicateEntry("/home".to_owned());
        let msg = e.to_string();
        assert!(msg.contains("/home"));
    }

    #[test]
    fn fstab_error_parse_error_message_contains_line_number() {
        let e = FstabError::ParseError {
            line_num: 42,
            detail: "bad field".to_owned(),
        };
        let msg = e.to_string();
        assert!(msg.contains("42"));
    }
}
