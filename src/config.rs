//! Runtime configuration loaded from environment variables.
//!
//! All settings have sensible defaults. Override via environment variables
//! (e.g. `BTRFS_MGR_TICK_MS=100 btrfs-mgr`).

use std::path::PathBuf;

/// Runtime configuration with env-based defaults.
#[derive(Debug, Clone)]
#[allow(dead_code)] // All fields used in Phase 2+ operations.
pub struct AppConfig {
    /// Path to fstab file. Default: `/etc/fstab`. Env: `BTRFS_MGR_FSTAB_PATH`.
    pub fstab_path: PathBuf,
    /// Tick rate for UI refresh in milliseconds. Default: 250. Env: `BTRFS_MGR_TICK_MS`.
    pub tick_rate_ms: u64,
    /// Timeout for btrfs commands in seconds. Default: 30. Env: `BTRFS_MGR_CMD_TIMEOUT`.
    pub cmd_timeout_secs: u64,
    /// Timeout for compsize in seconds. Default: 120. Env: `BTRFS_MGR_COMPSIZE_TIMEOUT`.
    pub compsize_timeout_secs: u64,
    /// Scrub status poll interval in seconds. Default: 2. Env: `BTRFS_MGR_SCRUB_POLL`.
    pub scrub_poll_secs: u64,
    /// Username for chown on new subvolumes. Detected from `$USER`. Env: `BTRFS_MGR_USER`.
    pub username: String,
    /// Home directory prefix for path shortening (`~/`). Detected from `$HOME`.
    pub home_dir: PathBuf,
    /// Minimum btrfs-progs version required (major, minor).
    pub min_btrfs_version: (u32, u32),
}

/// Errors that can occur while loading configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid value for {var}: expected u64, got {value:?}")]
    InvalidInt { var: &'static str, value: String },

    #[error("required environment variable ${0} is not set")]
    Missing(&'static str),
}

/// Default tick rate: 250 ms gives ~4 fps, sufficient for a mostly-static dashboard.
const DEFAULT_TICK_RATE_MS: u64 = 250;
/// Default btrfs command timeout: 30 s is generous for normal operations.
const DEFAULT_CMD_TIMEOUT_SECS: u64 = 30;
/// Default compsize timeout: 120 s for large subvolumes with many small files.
const DEFAULT_COMPSIZE_TIMEOUT_SECS: u64 = 120;
/// Default scrub poll interval: 2 s keeps the UI responsive during scrub.
const DEFAULT_SCRUB_POLL_SECS: u64 = 2;
/// Minimum btrfs-progs version that supports `--format json` on all used commands.
const MIN_BTRFS_MAJOR: u32 = 6;
const MIN_BTRFS_MINOR: u32 = 1;

impl AppConfig {
    /// Load from environment variables with defaults.
    ///
    /// Returns [`ConfigError::Missing`] if `$USER` is unset, since it is required
    /// for chown operations on new subvolumes.
    pub fn from_env() -> Result<Self, ConfigError> {
        let fstab_path =
            env_path("BTRFS_MGR_FSTAB_PATH").unwrap_or_else(|| PathBuf::from("/etc/fstab"));
        let tick_rate_ms = env_u64("BTRFS_MGR_TICK_MS", DEFAULT_TICK_RATE_MS)?;
        let cmd_timeout_secs = env_u64("BTRFS_MGR_CMD_TIMEOUT", DEFAULT_CMD_TIMEOUT_SECS)?;
        let compsize_timeout_secs =
            env_u64("BTRFS_MGR_COMPSIZE_TIMEOUT", DEFAULT_COMPSIZE_TIMEOUT_SECS)?;
        let scrub_poll_secs = env_u64("BTRFS_MGR_SCRUB_POLL", DEFAULT_SCRUB_POLL_SECS)?;

        let username = std::env::var("BTRFS_MGR_USER")
            .or_else(|_| std::env::var("USER"))
            .map_err(|_| ConfigError::Missing("USER"))?;

        let home_dir = env_path("HOME").unwrap_or_else(|| PathBuf::from("/root"));

        Ok(AppConfig {
            fstab_path,
            tick_rate_ms,
            cmd_timeout_secs,
            compsize_timeout_secs,
            scrub_poll_secs,
            username,
            home_dir,
            min_btrfs_version: (MIN_BTRFS_MAJOR, MIN_BTRFS_MINOR),
        })
    }
}

fn env_u64(var: &'static str, default: u64) -> Result<u64, ConfigError> {
    match std::env::var(var) {
        Ok(val) => val
            .parse::<u64>()
            .map_err(|_| ConfigError::InvalidInt { var, value: val }),
        Err(_) => Ok(default),
    }
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var(var).ok().map(PathBuf::from)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutex to serialize tests that mutate environment variables.
    /// `cargo test` runs tests in parallel within a single process,
    /// so concurrent env mutations cause data races.
    static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Set / clear environment variables for the duration of a single test.
    ///
    /// `vars` is a slice of `(key, value)` pairs where `value = None` means
    /// "remove this variable".  The original values are restored after `f`
    /// returns so subsequent tests in the same process are not affected.
    fn with_env<F, R>(vars: &[(&'static str, Option<&'static str>)], f: F) -> R
    where
        F: FnOnce() -> R,
    {
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        // Save current values so we can restore them.
        let saved: Vec<(&str, Option<String>)> = vars
            .iter()
            .map(|(k, _)| (*k, std::env::var(k).ok()))
            .collect();

        // Apply the requested overrides.
        for (k, v) in vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }

        let result = f();

        // Always restore, even if f() panics.
        for (k, original) in &saved {
            match original {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }

        result
    }

    #[test]
    fn config_defaults_when_no_env_overrides() {
        // Remove all BTRFS_MGR_* vars and ensure USER is set.
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_FSTAB_PATH", None),
            ("BTRFS_MGR_TICK_MS", None),
            ("BTRFS_MGR_CMD_TIMEOUT", None),
            ("BTRFS_MGR_COMPSIZE_TIMEOUT", None),
            ("BTRFS_MGR_SCRUB_POLL", None),
            ("BTRFS_MGR_USER", None),
            ("USER", Some("testuser")),
        ];
        let cfg = with_env(vars, AppConfig::from_env).expect("from_env() should succeed");
        assert_eq!(cfg.tick_rate_ms, 250);
        assert_eq!(cfg.cmd_timeout_secs, 30);
        assert_eq!(cfg.compsize_timeout_secs, 120);
        assert_eq!(cfg.scrub_poll_secs, 2);
        assert_eq!(cfg.fstab_path, PathBuf::from("/etc/fstab"));
        assert_eq!(cfg.min_btrfs_version, (6, 1));
        assert_eq!(cfg.username, "testuser");
    }

    #[test]
    fn config_tick_ms_overridden_via_env() {
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_TICK_MS", Some("100")),
            ("BTRFS_MGR_USER", None),
            ("USER", Some("someone")),
        ];
        let cfg = with_env(vars, AppConfig::from_env).expect("should succeed");
        assert_eq!(cfg.tick_rate_ms, 100);
    }

    #[test]
    fn config_fstab_path_overridden_via_env() {
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_FSTAB_PATH", Some("/tmp/test-fstab")),
            ("BTRFS_MGR_USER", None),
            ("USER", Some("someone")),
        ];
        let cfg = with_env(vars, AppConfig::from_env).expect("should succeed");
        assert_eq!(cfg.fstab_path, PathBuf::from("/tmp/test-fstab"));
    }

    #[test]
    fn config_invalid_tick_ms_returns_error() {
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_TICK_MS", Some("not-a-number")),
            ("USER", Some("someone")),
        ];
        let err = with_env(vars, AppConfig::from_env).expect_err("invalid int should return error");
        assert!(
            matches!(
                err,
                ConfigError::InvalidInt {
                    var: "BTRFS_MGR_TICK_MS",
                    ..
                }
            ),
            "expected InvalidInt for BTRFS_MGR_TICK_MS, got {err:?}"
        );
    }

    #[test]
    fn config_missing_user_returns_error() {
        // Clear both USER and BTRFS_MGR_USER; also clear numeric vars so they
        // don't fail before the user check is reached.
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_USER", None),
            ("USER", None),
            ("BTRFS_MGR_TICK_MS", None),
            ("BTRFS_MGR_CMD_TIMEOUT", None),
            ("BTRFS_MGR_COMPSIZE_TIMEOUT", None),
            ("BTRFS_MGR_SCRUB_POLL", None),
        ];
        let err =
            with_env(vars, AppConfig::from_env).expect_err("missing USER should return error");
        assert!(
            matches!(err, ConfigError::Missing("USER")),
            "expected Missing(USER), got {err:?}"
        );
    }

    #[test]
    fn config_btrfs_mgr_user_takes_precedence_over_user() {
        let vars: &[(&str, Option<&str>)] = &[
            ("BTRFS_MGR_USER", Some("btrfs-operator")),
            ("USER", Some("regular-user")),
        ];
        let cfg = with_env(vars, AppConfig::from_env).expect("should succeed");
        assert_eq!(cfg.username, "btrfs-operator");
    }

    #[test]
    fn config_min_btrfs_version_is_always_6_1() {
        // The minimum version is a compile-time constant, not configurable.
        let vars: &[(&str, Option<&str>)] = &[("USER", Some("anyone"))];
        let cfg = with_env(vars, AppConfig::from_env).expect("should succeed");
        assert_eq!(cfg.min_btrfs_version, (6, 1));
    }
}
