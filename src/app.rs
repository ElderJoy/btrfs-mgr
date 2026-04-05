//! TEA (The Elm Architecture) state machine for btrfs-mgr.
//!
//! [`AppState`] is the single source of truth for all UI state.
//! [`Message`] encodes every event that can mutate it.
//! [`update`] is the pure transition function: `(state, msg) → Command`.
//! [`Command`] encodes side effects to be executed by the event loop.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crossterm::event::KeyEvent;

use crate::config::AppConfig;
use crate::model::{CompStats, DeviceStats, Filesystem, ScrubInfo, Subvolume};
use crate::screens::Screen;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Central application state, owned by the event loop.
#[derive(Debug)]
#[allow(dead_code)] // Fields used in Phase 2+ screens.
pub struct AppState {
    pub active_screen: Screen,
    pub previous_screen: Option<Screen>,
    pub filesystems: Vec<Filesystem>,
    pub selected_fs_idx: usize,
    pub selected_sv_idx: usize,
    pub loading: bool,
    pub error_message: Option<String>,
    pub status_message: Option<String>,

    // Screen-specific transient state
    pub quota_input: String,
    pub create_wizard: CreateWizardState,
    pub snapshot_list: Vec<Subvolume>,
    pub comp_stats: HashMap<PathBuf, CompStats>,
    pub comp_loading: HashSet<PathBuf>,
    pub scrub_info: HashMap<String, ScrubInfo>,
    pub device_stats: HashMap<String, DeviceStats>,
    pub confirm_action: Option<ConfirmAction>,

    // Config
    pub config: AppConfig,
}

impl AppState {
    pub fn new(config: AppConfig) -> Self {
        Self {
            active_screen: Screen::default(),
            previous_screen: None,
            filesystems: Vec::new(),
            selected_fs_idx: 0,
            selected_sv_idx: 0,
            loading: false,
            error_message: None,
            status_message: None,
            quota_input: String::new(),
            create_wizard: CreateWizardState::default(),
            snapshot_list: Vec::new(),
            comp_stats: HashMap::new(),
            comp_loading: HashSet::new(),
            scrub_info: HashMap::new(),
            device_stats: HashMap::new(),
            confirm_action: None,
            config,
        }
    }

    /// Return the currently selected filesystem, if any.
    pub fn selected_fs(&self) -> Option<&Filesystem> {
        self.filesystems.get(self.selected_fs_idx)
    }

    /// Number of subvolumes in the currently selected filesystem.
    pub fn current_fs_subvol_count(&self) -> usize {
        self.selected_fs()
            .map(|fs| fs.subvolumes.len())
            .unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------
// Wizard state (used in Phase 3+, defined here per architecture)
// ---------------------------------------------------------------------------

/// State for the multi-step subvolume creation wizard (FR-3).
#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // Used in Phase 3 create-subvolume screen.
pub struct CreateWizardState {
    pub step: CreateWizardStep,
    pub name: String,
    pub mount_point: String,
    pub quota: String,
    pub target_fs_idx: usize,
    pub compress: Option<bool>,
    pub error: Option<String>,
}

/// Steps in the subvolume creation wizard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(dead_code)] // Used in Phase 3 create-subvolume screen.
pub enum CreateWizardStep {
    #[default]
    Name,
    MountPoint,
    Quota,
    TargetFilesystem,
    Compression,
    Confirm,
}

/// Actions that require explicit user confirmation before execution.
#[derive(Debug, Clone)]
#[allow(dead_code)] // Used in Phase 3+ confirmation dialogs.
pub enum ConfirmAction {
    RemoveSubvolume {
        fs_uuid: String,
        subvol_name: String,
        mount_point: PathBuf,
        usage_bytes: u64,
    },
    DeleteSnapshot {
        fs_uuid: String,
        snapshot_name: String,
        exclusive_bytes: u64,
    },
    SetQuotaBelowUsage {
        fs_uuid: String,
        qgroup_id: String,
        current_usage: u64,
        new_limit: u64,
    },
}

// ---------------------------------------------------------------------------
// Message
// ---------------------------------------------------------------------------

/// Direction for subvolume list and filesystem navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection {
    Up,
    Down,
    NextFs,
    PrevFs,
}

/// All messages that flow through the TEA update loop.
#[derive(Debug)]
#[allow(dead_code)] // Many variants are sent only in Phase 2+ background tasks.
pub enum Message {
    // -- Input events --
    KeyPress(KeyEvent),
    Tick,

    // -- Navigation --
    Navigate(NavDirection),
    ChangeScreen(Screen),
    GoBack,

    // -- Data loading --
    Refresh,
    DataLoaded(Result<Vec<Filesystem>, String>),
    SnapshotsLoaded(Result<Vec<Subvolume>, String>),
    CompStatsLoaded {
        mount_point: PathBuf,
        result: Result<CompStats, String>,
    },
    ScrubStatusLoaded {
        fs_uuid: String,
        result: Result<ScrubInfo, String>,
    },
    DeviceStatsLoaded {
        fs_uuid: String,
        result: Result<DeviceStats, String>,
    },

    // -- Privileged operation results --
    QuotaChanged(Result<(), String>),
    SubvolCreated(Result<(), String>),
    SubvolRemoved(Result<(), String>),
    SnapshotCreated(Result<String, String>),
    SnapshotDeleted(Result<(), String>),
    ScrubStarted(Result<(), String>),

    // -- UI state --
    Confirm(bool),
    ClearError,
    ClearStatus,
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

/// Side effects returned by [`update`] to be executed by the event loop.
#[derive(Debug)]
#[allow(dead_code)] // Many variants are returned only in Phase 2+ operations.
pub enum Command {
    /// No side effect.
    None,
    /// Multiple commands to execute.
    Batch(Vec<Command>),
    /// Load all filesystem data (lsblk + subvol list + qgroup show + fs df).
    LoadData,
    /// Load snapshots for a filesystem.
    LoadSnapshots { mount_point: PathBuf },
    /// Load compression stats for a mount point.
    LoadCompStats { mount_point: PathBuf },
    /// Load scrub status for a filesystem.
    LoadScrubStatus {
        mount_point: PathBuf,
        fs_uuid: String,
    },
    /// Load device stats for a filesystem.
    LoadDeviceStats {
        mount_point: PathBuf,
        fs_uuid: String,
    },
    /// Change quota (privileged).
    ChangeQuota {
        mount_point: PathBuf,
        qgroup_id: String,
        limit: Option<u64>,
    },
    /// Create subvolume (privileged, multi-step).
    CreateSubvolume {
        fs_uuid: String,
        fs_mount: PathBuf,
        name: String,
        mount_point: PathBuf,
        quota: Option<u64>,
        compress: bool,
    },
    /// Remove subvolume (privileged).
    RemoveSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
    },
    /// Create snapshot (privileged).
    CreateSnapshot {
        source_mount: PathBuf,
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    /// Delete snapshot (privileged).
    DeleteSnapshot {
        fs_mount: PathBuf,
        snapshot_name: String,
    },
    /// Start scrub (privileged).
    StartScrub {
        mount_point: PathBuf,
        fs_uuid: String,
    },
    /// Quit the application.
    Quit,
}

// ---------------------------------------------------------------------------
// Update function
// ---------------------------------------------------------------------------

/// TEA update function: processes a message and returns a command to execute.
pub fn update(state: &mut AppState, msg: Message) -> Command {
    match msg {
        Message::KeyPress(key) => {
            use crossterm::event::{KeyCode, KeyModifiers};
            // Global keys handled before screen dispatch.
            if (key.code, key.modifiers) == (KeyCode::Char('c'), KeyModifiers::CONTROL) {
                return Command::Quit;
            }
            // 'q' quits from the dashboard; on other screens it's GoBack (Phase 2+).
            if key.code == KeyCode::Char('q') || key.code == KeyCode::Char('Q') {
                if state.active_screen == Screen::Dashboard {
                    return Command::Quit;
                } else {
                    return update(state, Message::GoBack);
                }
            }
            // Delegate to active screen.
            if let Some(screen_msg) = crate::screens::handle_key(state, key) {
                return update(state, screen_msg);
            }
            Command::None
        }

        Message::Tick => Command::None,

        Message::Navigate(direction) => {
            match direction {
                NavDirection::Down => {
                    let sv_count = state.current_fs_subvol_count();
                    if sv_count > 0 {
                        state.selected_sv_idx = (state.selected_sv_idx + 1).min(sv_count - 1);
                    }
                }
                NavDirection::Up => {
                    let sv_count = state.current_fs_subvol_count();
                    if sv_count > 0 {
                        state.selected_sv_idx = state.selected_sv_idx.saturating_sub(1);
                    }
                }
                NavDirection::NextFs => {
                    if !state.filesystems.is_empty() {
                        state.selected_fs_idx =
                            (state.selected_fs_idx + 1) % state.filesystems.len();
                        state.selected_sv_idx = 0;
                    }
                }
                NavDirection::PrevFs => {
                    if !state.filesystems.is_empty() {
                        let len = state.filesystems.len();
                        state.selected_fs_idx = (state.selected_fs_idx + len - 1) % len;
                        state.selected_sv_idx = 0;
                    }
                }
            }
            Command::None
        }

        Message::Refresh => {
            state.loading = true;
            state.status_message = Some("Loading filesystem data…".to_owned());
            Command::LoadData
        }

        Message::DataLoaded(result) => {
            state.loading = false;
            match result {
                Ok(filesystems) => {
                    // Clamp selection indices to stay in bounds after reload.
                    if state.selected_fs_idx >= filesystems.len() {
                        state.selected_fs_idx = filesystems.len().saturating_sub(1);
                    }
                    let sv_count = filesystems
                        .get(state.selected_fs_idx)
                        .map(|fs| fs.subvolumes.len())
                        .unwrap_or(0);
                    if state.selected_sv_idx >= sv_count {
                        state.selected_sv_idx = sv_count.saturating_sub(1);
                    }
                    state.filesystems = filesystems;
                    state.status_message = None;
                    state.error_message = None;
                }
                Err(err) => {
                    state.error_message = Some(format!("Failed to load data: {err}"));
                }
            }
            Command::None
        }

        Message::ChangeScreen(screen) => {
            state.previous_screen = Some(state.active_screen);
            state.active_screen = screen;
            Command::None
        }

        Message::GoBack => {
            if let Some(prev) = state.previous_screen.take() {
                state.active_screen = prev;
            } else {
                state.active_screen = Screen::Dashboard;
            }
            Command::None
        }

        Message::ClearError => {
            state.error_message = None;
            Command::None
        }

        Message::ClearStatus => {
            state.status_message = None;
            Command::None
        }

        Message::CompStatsLoaded {
            mount_point,
            result,
        } => {
            state.comp_loading.remove(&mount_point);
            match result {
                Ok(stats) => {
                    state.comp_stats.insert(mount_point, stats);
                }
                Err(err) => {
                    state.error_message = Some(format!("Compression stats error: {err}"));
                }
            }
            Command::None
        }

        Message::ScrubStatusLoaded { fs_uuid, result } => {
            match result {
                Ok(info) => {
                    state.scrub_info.insert(fs_uuid, info);
                }
                Err(err) => {
                    state.error_message = Some(format!("Scrub status error: {err}"));
                }
            }
            Command::None
        }

        Message::DeviceStatsLoaded { fs_uuid, result } => {
            match result {
                Ok(stats) => {
                    state.device_stats.insert(fs_uuid, stats);
                }
                Err(err) => {
                    state.error_message = Some(format!("Device stats error: {err}"));
                }
            }
            Command::None
        }

        Message::SnapshotsLoaded(result) => {
            match result {
                Ok(snaps) => {
                    state.snapshot_list = snaps;
                }
                Err(err) => {
                    state.error_message = Some(format!("Snapshots load error: {err}"));
                }
            }
            Command::None
        }

        // Privileged operation results — Phase 2+ messages. Store status for now.
        Message::QuotaChanged(result) => {
            match result {
                Ok(()) => {
                    state.status_message = Some("Quota updated successfully.".to_owned());
                }
                Err(err) => {
                    state.error_message = Some(format!("Quota change failed: {err}"));
                }
            }
            Command::LoadData
        }

        Message::SubvolCreated(result) => {
            match result {
                Ok(()) => {
                    state.status_message = Some("Subvolume created successfully.".to_owned());
                }
                Err(err) => {
                    state.error_message = Some(format!("Create subvolume failed: {err}"));
                }
            }
            Command::LoadData
        }

        Message::SubvolRemoved(result) => {
            match result {
                Ok(()) => {
                    state.status_message = Some("Subvolume removed.".to_owned());
                }
                Err(err) => {
                    state.error_message = Some(format!("Remove subvolume failed: {err}"));
                }
            }
            Command::LoadData
        }

        Message::SnapshotCreated(result) => {
            match result {
                Ok(name) => {
                    state.status_message = Some(format!("Snapshot created: {name}"));
                }
                Err(err) => {
                    state.error_message = Some(format!("Snapshot create failed: {err}"));
                }
            }
            Command::LoadData
        }

        Message::SnapshotDeleted(result) => {
            match result {
                Ok(()) => {
                    state.status_message = Some("Snapshot deleted.".to_owned());
                }
                Err(err) => {
                    state.error_message = Some(format!("Snapshot delete failed: {err}"));
                }
            }
            Command::LoadData
        }

        Message::ScrubStarted(result) => {
            match result {
                Ok(()) => {
                    state.status_message = Some("Scrub started.".to_owned());
                }
                Err(err) => {
                    state.error_message = Some(format!("Scrub start failed: {err}"));
                }
            }
            Command::None
        }

        Message::Confirm(_confirmed) => {
            // Phase 3+: handle confirmation dialogs.
            state.confirm_action = None;
            Command::None
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::model::Filesystem;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;

    fn make_config() -> AppConfig {
        AppConfig {
            fstab_path: PathBuf::from("/etc/fstab"),
            tick_rate_ms: 250,
            cmd_timeout_secs: 30,
            compsize_timeout_secs: 120,
            scrub_poll_secs: 2,
            username: "testuser".to_owned(),
            home_dir: PathBuf::from("/home/testuser"),
            min_btrfs_version: (6, 1),
        }
    }

    fn make_filesystem(
        label: &str,
        uuid: &str,
        subvolumes: Vec<crate::model::Subvolume>,
    ) -> Filesystem {
        Filesystem {
            label: label.to_owned(),
            uuid: uuid.to_owned(),
            device_path: "/dev/sda1".to_owned(),
            device_model: "Test Drive".to_owned(),
            total_bytes: 100 * (1u64 << 30),
            used_bytes: 50 * (1u64 << 30),
            free_bytes: 50 * (1u64 << 30),
            subvolumes,
            any_mount_point: PathBuf::from("/mnt"),
        }
    }

    // -----------------------------------------------------------------------
    // AppState::new
    // -----------------------------------------------------------------------

    #[test]
    fn test_appstate_new_starts_with_empty_filesystems() {
        let state = AppState::new(make_config());
        assert!(state.filesystems.is_empty());
    }

    #[test]
    fn test_appstate_new_starts_on_dashboard_screen() {
        let state = AppState::new(make_config());
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
    }

    #[test]
    fn test_appstate_new_loading_is_false() {
        let state = AppState::new(make_config());
        assert!(!state.loading);
    }

    // -----------------------------------------------------------------------
    // AppState::selected_fs
    // -----------------------------------------------------------------------

    #[test]
    fn test_appstate_selected_fs_empty_returns_none() {
        let state = AppState::new(make_config());
        assert!(state.selected_fs().is_none());
    }

    #[test]
    fn test_appstate_selected_fs_returns_correct_filesystem() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![
            make_filesystem("fs-a", "uuid-a", vec![]),
            make_filesystem("fs-b", "uuid-b", vec![]),
        ];
        state.selected_fs_idx = 1;
        assert_eq!(state.selected_fs().unwrap().label, "fs-b");
    }

    // -----------------------------------------------------------------------
    // AppState::current_fs_subvol_count
    // -----------------------------------------------------------------------

    #[test]
    fn test_appstate_subvol_count_empty_filesystems_returns_zero() {
        let state = AppState::new(make_config());
        assert_eq!(state.current_fs_subvol_count(), 0);
    }

    #[test]
    fn test_appstate_subvol_count_reflects_selected_filesystem() {
        use crate::model::{QuotaInfo, Subvolume};
        let sv = Subvolume {
            id: 256,
            name: "home".to_owned(),
            path: "home".to_owned(),
            mount_point: None,
            is_mounted: false,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid: "sv-uuid".to_owned(),
            generation: 1,
            quota: QuotaInfo::default(),
            compress: None,
            fs_uuid: "uuid-x".to_owned(),
        };
        let mut state = AppState::new(make_config());
        state.filesystems = vec![
            make_filesystem("fs-x", "uuid-x", vec![sv]),
            make_filesystem("fs-y", "uuid-y", vec![]),
        ];
        state.selected_fs_idx = 0;
        assert_eq!(state.current_fs_subvol_count(), 1);
        state.selected_fs_idx = 1;
        assert_eq!(state.current_fs_subvol_count(), 0);
    }

    // -----------------------------------------------------------------------
    // update() — Refresh
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_refresh_sets_loading_true_and_returns_load_data() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::Refresh);
        assert!(state.loading);
        assert!(state.status_message.is_some());
        assert!(matches!(cmd, Command::LoadData));
    }

    // -----------------------------------------------------------------------
    // update() — DataLoaded
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_data_loaded_ok_populates_filesystems_and_clears_loading() {
        let mut state = AppState::new(make_config());
        state.loading = true;
        let filesystems = vec![make_filesystem("root", "uuid-r", vec![])];
        let cmd = update(&mut state, Message::DataLoaded(Ok(filesystems)));
        assert!(!state.loading);
        assert_eq!(state.filesystems.len(), 1);
        assert_eq!(state.filesystems[0].label, "root");
        assert!(state.status_message.is_none());
        assert!(state.error_message.is_none());
        assert!(matches!(cmd, Command::None));
    }

    #[test]
    fn test_update_data_loaded_ok_resets_sv_idx_to_zero() {
        let mut state = AppState::new(make_config());
        state.selected_sv_idx = 5;
        let cmd = update(&mut state, Message::DataLoaded(Ok(vec![])));
        assert_eq!(state.selected_sv_idx, 0);
        assert!(matches!(cmd, Command::None));
    }

    #[test]
    fn test_update_data_loaded_ok_clamps_fs_idx_when_list_shrinks() {
        // After reload with fewer filesystems, selected_fs_idx must not go out of bounds.
        let mut state = AppState::new(make_config());
        state.filesystems = vec![
            make_filesystem("a", "u1", vec![]),
            make_filesystem("b", "u2", vec![]),
            make_filesystem("c", "u3", vec![]),
        ];
        state.selected_fs_idx = 2; // valid now

        // Reload returns only 1 filesystem.
        let new_fs = vec![make_filesystem("a", "u1", vec![])];
        update(&mut state, Message::DataLoaded(Ok(new_fs)));

        assert_eq!(state.selected_fs_idx, 0);
    }

    #[test]
    fn test_update_data_loaded_err_sets_error_message() {
        let mut state = AppState::new(make_config());
        state.loading = true;
        let cmd = update(
            &mut state,
            Message::DataLoaded(Err("lsblk not found".to_owned())),
        );
        assert!(!state.loading);
        assert!(state.error_message.is_some());
        assert!(state
            .error_message
            .as_ref()
            .unwrap()
            .contains("lsblk not found"));
        assert!(matches!(cmd, Command::None));
    }

    // -----------------------------------------------------------------------
    // update() — Tick
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_tick_returns_none_and_changes_no_state() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("fs", "u", vec![])];
        let before_len = state.filesystems.len();
        let cmd = update(&mut state, Message::Tick);
        assert!(matches!(cmd, Command::None));
        assert_eq!(state.filesystems.len(), before_len);
    }

    // -----------------------------------------------------------------------
    // update() — ChangeScreen / GoBack
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_change_screen_updates_active_and_records_previous() {
        let mut state = AppState::new(make_config());
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::Health),
        );
        assert_eq!(state.active_screen, crate::screens::Screen::Health);
        assert_eq!(
            state.previous_screen,
            Some(crate::screens::Screen::Dashboard)
        );
    }

    #[test]
    fn test_update_go_back_with_previous_screen_restores_it() {
        let mut state = AppState::new(make_config());
        state.active_screen = crate::screens::Screen::Health;
        state.previous_screen = Some(crate::screens::Screen::Dashboard);
        update(&mut state, Message::GoBack);
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
        assert!(state.previous_screen.is_none());
    }

    #[test]
    fn test_update_go_back_without_previous_goes_to_dashboard() {
        let mut state = AppState::new(make_config());
        state.active_screen = crate::screens::Screen::Health;
        state.previous_screen = None;
        update(&mut state, Message::GoBack);
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
    }

    // -----------------------------------------------------------------------
    // update() — ClearError / ClearStatus
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_clear_error_removes_error_message() {
        let mut state = AppState::new(make_config());
        state.error_message = Some("some error".to_owned());
        update(&mut state, Message::ClearError);
        assert!(state.error_message.is_none());
    }

    #[test]
    fn test_update_clear_status_removes_status_message() {
        let mut state = AppState::new(make_config());
        state.status_message = Some("loading…".to_owned());
        update(&mut state, Message::ClearStatus);
        assert!(state.status_message.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — Quit keys
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_key_press_ctrl_c_returns_quit() {
        let mut state = AppState::new(make_config());
        let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let cmd = update(&mut state, Message::KeyPress(key));
        assert!(matches!(cmd, Command::Quit));
    }

    #[test]
    fn test_update_key_press_q_on_dashboard_returns_quit() {
        let mut state = AppState::new(make_config());
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let cmd = update(&mut state, Message::KeyPress(key));
        assert!(matches!(cmd, Command::Quit));
    }

    #[test]
    fn test_update_key_press_q_on_other_screen_goes_back() {
        let mut state = AppState::new(make_config());
        state.active_screen = crate::screens::Screen::Health;
        state.previous_screen = Some(crate::screens::Screen::Dashboard);
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let cmd = update(&mut state, Message::KeyPress(key));
        assert!(matches!(cmd, Command::None));
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
    }

    // -----------------------------------------------------------------------
    // update() — Navigate
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_navigate_down_increments_sv_idx() {
        use crate::model::{QuotaInfo, Subvolume};
        let sv = Subvolume {
            id: 256,
            name: "a".to_owned(),
            path: "a".to_owned(),
            mount_point: None,
            is_mounted: false,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid: "u".to_owned(),
            generation: 1,
            quota: QuotaInfo::default(),
            compress: None,
            fs_uuid: "f".to_owned(),
        };
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("fs", "u", vec![sv.clone(), sv])];
        state.selected_sv_idx = 0;
        let cmd = update(&mut state, Message::Navigate(NavDirection::Down));
        assert!(matches!(cmd, Command::None));
        assert_eq!(state.selected_sv_idx, 1);
    }

    // -----------------------------------------------------------------------
    // update() — operation result messages trigger LoadData
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_quota_changed_ok_sets_status_and_returns_load_data() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::QuotaChanged(Ok(())));
        assert!(state.status_message.is_some());
        assert!(matches!(cmd, Command::LoadData));
    }

    #[test]
    fn test_update_quota_changed_err_sets_error_and_returns_load_data() {
        let mut state = AppState::new(make_config());
        let cmd = update(
            &mut state,
            Message::QuotaChanged(Err("permission denied".to_owned())),
        );
        assert!(state.error_message.is_some());
        assert!(matches!(cmd, Command::LoadData));
    }

    #[test]
    fn test_update_subvol_created_ok_triggers_reload() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::SubvolCreated(Ok(())));
        assert!(matches!(cmd, Command::LoadData));
    }

    #[test]
    fn test_update_subvol_removed_ok_triggers_reload() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::SubvolRemoved(Ok(())));
        assert!(matches!(cmd, Command::LoadData));
    }

    #[test]
    fn test_update_snapshot_created_ok_includes_name_in_status() {
        let mut state = AppState::new(make_config());
        let cmd = update(
            &mut state,
            Message::SnapshotCreated(Ok("home-snap-2026".to_owned())),
        );
        assert!(matches!(cmd, Command::LoadData));
        assert!(state
            .status_message
            .as_ref()
            .unwrap()
            .contains("home-snap-2026"));
    }

    #[test]
    fn test_update_scrub_started_ok_does_not_trigger_reload() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::ScrubStarted(Ok(())));
        // ScrubStarted returns Command::None, not LoadData.
        assert!(matches!(cmd, Command::None));
    }
}
