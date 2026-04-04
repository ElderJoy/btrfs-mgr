//! Text-output parsers for btrfs commands that do not support `--format json`.
//!
//! Currently Phase 1 implements only [`parse_btrfs_version`]. Parsers for
//! `btrfs scrub status` and `compsize` are added in later phases.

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
    use super::*;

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

    // -----------------------------------------------------------------------
    // Edge-case tests added in Phase 1 testing
    // -----------------------------------------------------------------------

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
}
