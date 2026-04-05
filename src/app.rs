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

    // Purge screen — typed name confirmation
    pub purge_input: String,

    // Mount screen — mount point text input and compression toggle
    pub mount_input: String,
    pub mount_compress: bool,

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
            purge_input: String::new(),
            mount_input: String::new(),
            mount_compress: false,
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
#[allow(dead_code)] // Phase 4: DeleteSnapshot variant and some fields (fs_uuid, current_usage, exclusive_bytes)
pub enum ConfirmAction {
    UnmountSubvolume {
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
    /// Purge a subvolume — permanently deletes all its data. Requires the user
    /// to type the exact subvolume name as confirmation.
    PurgeSubvolume {
        subvol_id: u64,
        subvol_name: String,
        any_mount_point: PathBuf,
        usage_bytes: u64,
        /// The filesystem device path (shown in the UI for context).
        fs_device: String,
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
#[allow(dead_code)] // Phase 5 variants: SnapshotsLoaded, CompStatsLoaded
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
    SubvolUnmounted(Result<(), String>),
    SubvolPurged(Result<(), String>),
    SubvolMounted(Result<(), String>),
    SnapshotCreated(Result<String, String>),
    SnapshotDeleted(Result<(), String>),
    ScrubStarted {
        result: Result<(), String>,
        /// Filesystem UUID — used to trigger polling after a successful start.
        fs_uuid: String,
        /// Mount point — used to spawn the first poll immediately after start.
        mount_point: PathBuf,
    },

    // -- UI state --
    Confirm(bool),
    ClearError,
    ClearStatus,

    // -- Quota screen --
    /// Update the quota text input field.
    QuotaInputChanged(String),
    /// Attempt to submit the quota change from the current input.
    QuotaSubmit,

    // -- Purge-subvolume screen --
    /// Update the purge name-confirmation text input.
    PurgeInputChanged(String),
    /// Submit the purge request (only dispatched when input matches the subvol name).
    PurgeSubmit,

    // -- Mount-subvolume screen --
    /// Update the mount point text input.
    MountInputChanged(String),
    /// Toggle compression on/off for the pending mount operation.
    MountToggleCompress,
    /// Submit the mount request (validated: path must be absolute).
    MountSubmit,

    // -- Health screen --
    /// Trigger a scrub start on the given filesystem (dispatched by health screen 's' key).
    StartScrub {
        mount_point: PathBuf,
        fs_uuid: String,
    },
    /// Reload scrub status and device stats for the given filesystem (health screen 'r' key).
    RefreshHealth {
        mount_point: PathBuf,
        fs_uuid: String,
    },

    // -- Generic error display --
    /// Display an error message without navigating away.
    SetError(String),

    // -- Create-subvolume wizard --
    /// Advance to the next wizard step (validated).
    WizardNext,
    /// Go back one wizard step (or exit the wizard).
    WizardBack,
    /// Update wizard state in response to character input.
    WizardInput(CreateWizardState),
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

/// Side effects returned by [`update`] to be executed by the event loop.
#[derive(Debug)]
#[allow(dead_code)] // Phase 5 variants: LoadSnapshots, LoadCompStats, CreateSnapshot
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
    /// Unmount subvolume (privileged): unmounts and comments out fstab entry. Data stays on disk.
    UnmountSubvolume {
        mount_point: PathBuf,
        subvol_name: String,
    },
    /// Permanently delete an unmounted subvolume by ID. IRREVERSIBLE.
    PurgeSubvolume {
        subvol_id: u64,
        any_mount_point: PathBuf,
        subvol_name: String,
    },
    /// Mount an unmounted subvolume at the given path (privileged).
    MountSubvolume {
        device_path: PathBuf,
        subvol_name: String,
        mount_point: PathBuf,
        compress: bool,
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
    /// Poll scrub status periodically until the scrub is no longer running.
    ///
    /// Spawns a background interval task that sends `LoadScrubStatus` every
    /// `config.scrub_poll_secs` seconds while the status is `Running`.
    PollScrubStatus {
        mount_point: PathBuf,
        fs_uuid: String,
    },
    /// Quit the application.
    Quit,
}

// ---------------------------------------------------------------------------
// Update function
// ---------------------------------------------------------------------------

/// Format a byte count as a compact human-readable size string for input pre-population.
///
/// Uses the largest unit where the value is a whole number, to produce
/// clean strings like "500G" rather than "512000.0M".
fn format_limit_bytes(bytes: u64) -> String {
    const TIB: u64 = 1u64 << 40;
    const GIB: u64 = 1u64 << 30;
    const MIB: u64 = 1u64 << 20;
    const KIB: u64 = 1u64 << 10;

    if bytes >= TIB && bytes.is_multiple_of(TIB) {
        format!("{}T", bytes / TIB)
    } else if bytes >= GIB && bytes.is_multiple_of(GIB) {
        format!("{}G", bytes / GIB)
    } else if bytes >= MIB && bytes.is_multiple_of(MIB) {
        format!("{}M", bytes / MIB)
    } else if bytes >= KIB && bytes.is_multiple_of(KIB) {
        format!("{}K", bytes / KIB)
    } else {
        format!("{bytes}")
    }
}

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

                    // Kick off compsize for all mounted subvols to populate
                    // the dashboard Compr column with ratios.
                    let mut cmds = Vec::new();
                    for fs in &state.filesystems {
                        for sv in &fs.subvolumes {
                            if let Some(mp) = &sv.mount_point {
                                if sv.is_mounted
                                    && !state.comp_loading.contains(mp.as_path())
                                    && !state.comp_stats.contains_key(mp.as_path())
                                {
                                    state.comp_loading.insert(mp.clone());
                                    cmds.push(Command::LoadCompStats {
                                        mount_point: mp.clone(),
                                    });
                                }
                            }
                        }
                    }
                    if cmds.is_empty() {
                        return Command::None;
                    }
                    return Command::Batch(cmds);
                }
                Err(err) => {
                    state.error_message = Some(format!("Failed to load data: {err}"));
                }
            }
            Command::None
        }

        Message::ChangeScreen(screen) => {
            // Block privileged screens when not running as root.
            #[cfg(not(test))]
            if matches!(
                screen,
                crate::screens::Screen::ChangeQuota
                    | crate::screens::Screen::CreateSubvolume
                    | crate::screens::Screen::UnmountSubvolume
                    | crate::screens::Screen::PurgeSubvolume
                    | crate::screens::Screen::MountSubvolume
            ) && !crate::privilege::PrivilegeGate::is_root()
            {
                state.error_message =
                    Some("This operation requires root. Run: sudo btrfs-mgr".to_owned());
                return Command::None;
            }

            // Per-screen guards run BEFORE changing active_screen so that
            // a rejected guard keeps the user on the current screen.
            match screen {
                crate::screens::Screen::UnmountSubvolume => {
                    if let Some(fs) = state.selected_fs() {
                        let mounted_count = fs.subvolumes.iter().filter(|sv| sv.is_mounted).count();
                        if mounted_count <= 1 {
                            state.error_message = Some(
                                "Cannot unmount: this is the last mounted subvolume on the filesystem.".to_owned(),
                            );
                            return Command::None;
                        }
                    }
                }
                crate::screens::Screen::PurgeSubvolume => {
                    let sv_is_mounted = state
                        .selected_fs()
                        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                        .map(|sv| sv.is_mounted)
                        .unwrap_or(true);
                    if sv_is_mounted {
                        state.error_message =
                            Some("Cannot purge a mounted subvolume. Unmount it first.".to_owned());
                        return Command::None;
                    }
                }
                crate::screens::Screen::MountSubvolume => {
                    let sv_is_mounted = state
                        .selected_fs()
                        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                        .map(|sv| sv.is_mounted)
                        .unwrap_or(false);
                    if sv_is_mounted {
                        state.error_message = Some("This subvolume is already mounted.".to_owned());
                        return Command::None;
                    }
                }
                _ => {}
            }

            state.previous_screen = Some(state.active_screen);
            state.active_screen = screen;
            // Screen-specific initialization on entry.
            match screen {
                crate::screens::Screen::ChangeQuota => {
                    // Clear the input field and pre-populate with current limit if set.
                    let current_limit_str = state
                        .selected_fs()
                        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                        .and_then(|sv| sv.quota.max_referenced)
                        .map(format_limit_bytes)
                        .unwrap_or_default();
                    state.quota_input = current_limit_str;
                    state.error_message = None;
                }
                crate::screens::Screen::CreateSubvolume => {
                    state.create_wizard = CreateWizardState::default();
                    state.error_message = None;
                }
                crate::screens::Screen::UnmountSubvolume => {
                    // Pre-load the ConfirmAction with the selected subvolume details.
                    // (Last-mounted guard already ran above.)
                    let action = state.selected_fs().and_then(|fs| {
                        fs.subvolumes.get(state.selected_sv_idx).map(|sv| {
                            ConfirmAction::UnmountSubvolume {
                                fs_uuid: fs.uuid.clone(),
                                subvol_name: sv.name.clone(),
                                mount_point: sv
                                    .mount_point
                                    .clone()
                                    .unwrap_or_else(|| std::path::PathBuf::from(&sv.path)),
                                usage_bytes: sv.quota.referenced,
                            }
                        })
                    });
                    state.confirm_action = action;
                    state.error_message = None;
                }
                crate::screens::Screen::PurgeSubvolume => {
                    // Pre-populate purge confirmation state.
                    // (Mounted guard already ran above.)
                    state.purge_input = String::new();
                    let action = state.selected_fs().and_then(|fs| {
                        fs.subvolumes.get(state.selected_sv_idx).map(|sv| {
                            ConfirmAction::PurgeSubvolume {
                                subvol_id: sv.id,
                                subvol_name: sv.name.clone(),
                                any_mount_point: fs.any_mount_point.clone(),
                                usage_bytes: sv.quota.referenced,
                                fs_device: fs.device_path.clone(),
                            }
                        })
                    });
                    state.confirm_action = action;
                    state.error_message = None;
                }
                crate::screens::Screen::MountSubvolume => {
                    // (Mounted guard already ran above.)

                    // Clear input and set compression default from subvol's compress field.
                    state.mount_input = String::new();
                    state.mount_compress = state
                        .selected_fs()
                        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                        .and_then(|sv| sv.compress.as_deref())
                        .is_some_and(|c| c != "off");

                    // Pre-fill mount point from commented fstab entry if available.
                    // Fstab is world-readable; this runs synchronously in update() — no privilege needed.
                    let fstab_path = state.config.fstab_path.clone();
                    let subvol_name = state
                        .selected_fs()
                        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                        .map(|sv| sv.name.clone());

                    if let Some(name) = subvol_name {
                        if let Ok(editor) = crate::fstab::FstabEditor::load(&fstab_path) {
                            if let Some(entry) = editor.find_commented_by_subvol_name(&name) {
                                state.mount_input = entry.mount_point;
                            }
                        }
                        // If load fails or no entry found, mount_input stays empty (typed manually).
                    }

                    state.error_message = None;
                }
                crate::screens::Screen::Health => {
                    state.error_message = None;
                    // Eagerly load scrub status and device stats on entry.
                    if let Some(fs) = state.selected_fs() {
                        return Command::Batch(vec![
                            Command::LoadScrubStatus {
                                mount_point: fs.any_mount_point.clone(),
                                fs_uuid: fs.uuid.clone(),
                            },
                            Command::LoadDeviceStats {
                                mount_point: fs.any_mount_point.clone(),
                                fs_uuid: fs.uuid.clone(),
                            },
                        ]);
                    }
                }

                _ => {}
            }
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
        Message::QuotaChanged(result) => match result {
            Ok(()) => {
                state.status_message = Some("Quota updated successfully.".to_owned());
                Command::LoadData
            }
            Err(err) => {
                state.error_message = Some(format!("Quota change failed: {err}"));
                Command::None
            }
        },

        Message::SubvolCreated(result) => match result {
            Ok(()) => {
                state.status_message = Some("Subvolume created successfully.".to_owned());
                Command::LoadData
            }
            Err(err) => {
                state.error_message = Some(format!("Create subvolume failed: {err}"));
                Command::None
            }
        },

        Message::SubvolUnmounted(result) => match result {
            Ok(()) => {
                state.status_message = Some("Subvolume unmounted.".to_owned());
                Command::LoadData
            }
            Err(err) => {
                state.error_message = Some(format!("Unmount subvolume failed: {err}"));
                Command::None
            }
        },

        Message::SubvolPurged(result) => match result {
            Ok(()) => {
                state.status_message = Some("Subvolume purged.".to_owned());
                state.active_screen = crate::screens::Screen::Dashboard;
                Command::LoadData
            }
            Err(err) => {
                state.error_message = Some(format!("Purge subvolume failed: {err}"));
                Command::None
            }
        },

        Message::SubvolMounted(result) => match result {
            Ok(()) => {
                state.status_message = Some("Subvolume mounted successfully.".to_owned());
                state.active_screen = crate::screens::Screen::Dashboard;
                Command::LoadData
            }
            Err(err) => {
                state.error_message = Some(format!("Mount subvolume failed: {err}"));
                Command::None
            }
        },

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

        Message::ScrubStarted {
            result,
            fs_uuid,
            mount_point,
        } => match result {
            Ok(()) => {
                state.status_message = Some("Scrub started.".to_owned());
                // Immediately load scrub status and start the polling loop.
                Command::Batch(vec![
                    Command::LoadScrubStatus {
                        mount_point: mount_point.clone(),
                        fs_uuid: fs_uuid.clone(),
                    },
                    Command::PollScrubStatus {
                        mount_point,
                        fs_uuid,
                    },
                ])
            }
            Err(err) => {
                state.error_message = Some(format!("Scrub start failed: {err}"));
                Command::None
            }
        },

        Message::StartScrub {
            mount_point,
            fs_uuid,
        } => {
            state.status_message = Some("Starting scrub…".to_owned());
            state.error_message = None;
            Command::StartScrub {
                mount_point,
                fs_uuid,
            }
        }

        Message::RefreshHealth {
            mount_point,
            fs_uuid,
        } => Command::Batch(vec![
            Command::LoadScrubStatus {
                mount_point: mount_point.clone(),
                fs_uuid: fs_uuid.clone(),
            },
            Command::LoadDeviceStats {
                mount_point,
                fs_uuid,
            },
        ]),

        Message::Confirm(confirmed) => {
            let action = state.confirm_action.take();
            if !confirmed {
                // User cancelled — go back without executing anything.
                return Command::None;
            }
            match action {
                Some(ConfirmAction::UnmountSubvolume {
                    mount_point,
                    subvol_name,
                    ..
                }) => {
                    state.status_message = Some("Unmounting subvolume…".to_owned());
                    state.active_screen = crate::screens::Screen::Dashboard;
                    Command::UnmountSubvolume {
                        mount_point,
                        subvol_name,
                    }
                }
                Some(ConfirmAction::SetQuotaBelowUsage {
                    fs_uuid,
                    qgroup_id,
                    new_limit,
                    ..
                }) => {
                    // Look up the filesystem mount point from the uuid.
                    let mount_point = match state.filesystems.iter().find(|fs| fs.uuid == fs_uuid) {
                        Some(fs) => fs.any_mount_point.clone(),
                        None => {
                            state.error_message =
                                Some(format!("Filesystem {fs_uuid} no longer found"));
                            state.active_screen = crate::screens::Screen::Dashboard;
                            return Command::None;
                        }
                    };
                    state.status_message = Some("Changing quota…".to_owned());
                    state.active_screen = crate::screens::Screen::Dashboard;
                    Command::ChangeQuota {
                        mount_point,
                        qgroup_id,
                        limit: Some(new_limit),
                    }
                }
                Some(ConfirmAction::DeleteSnapshot {
                    fs_uuid,
                    snapshot_name,
                    ..
                }) => {
                    // Phase 4 will complete this path; snapshot FS mount is
                    // looked up from `state.filesystems` at confirm time.
                    let fs_mount = match state.filesystems.iter().find(|fs| fs.uuid == fs_uuid) {
                        Some(fs) => PathBuf::from(&fs.device_path),
                        None => {
                            state.error_message =
                                Some(format!("Filesystem {fs_uuid} no longer found"));
                            state.active_screen = crate::screens::Screen::Dashboard;
                            return Command::None;
                        }
                    };
                    state.status_message = Some("Deleting snapshot…".to_owned());
                    state.active_screen = crate::screens::Screen::Dashboard;
                    Command::DeleteSnapshot {
                        fs_mount,
                        snapshot_name,
                    }
                }
                // PurgeSubvolume does not use the Y/N Confirm flow — it uses
                // the type-name flow via PurgeSubmit. If somehow Confirm fires
                // for a PurgeSubvolume action, treat it as a no-op.
                Some(ConfirmAction::PurgeSubvolume { .. }) => Command::None,
                None => Command::None,
            }
        }

        Message::SetError(msg) => {
            state.error_message = Some(msg);
            Command::None
        }

        // ----------------------------------------------------------------
        // Purge-subvolume screen messages
        // ----------------------------------------------------------------
        Message::PurgeInputChanged(input) => {
            state.purge_input = input;
            Command::None
        }

        Message::PurgeSubmit => {
            // Validate: typed name must match the pending confirm action's subvol_name.
            let Some(ConfirmAction::PurgeSubvolume {
                subvol_id,
                subvol_name,
                any_mount_point,
                usage_bytes,
                fs_device,
            }) = state.confirm_action.take()
            else {
                state.error_message = Some("No purge action pending.".to_owned());
                return Command::None;
            };
            if state.purge_input != subvol_name {
                // Put the action back — user typed the wrong name.
                state.confirm_action = Some(ConfirmAction::PurgeSubvolume {
                    subvol_id,
                    subvol_name: subvol_name.clone(),
                    any_mount_point,
                    usage_bytes,
                    fs_device,
                });
                state.error_message = Some(format!(
                    "Name mismatch: type '{subvol_name}' exactly to confirm."
                ));
                return Command::None;
            }
            state.status_message = Some("Purging subvolume…".to_owned());
            state.active_screen = crate::screens::Screen::Dashboard;
            Command::PurgeSubvolume {
                subvol_id,
                any_mount_point,
                subvol_name,
            }
        }

        // ----------------------------------------------------------------
        // Mount-subvolume screen messages
        // ----------------------------------------------------------------
        Message::MountInputChanged(input) => {
            state.mount_input = input;
            state.error_message = None;
            Command::None
        }

        Message::MountToggleCompress => {
            state.mount_compress = !state.mount_compress;
            Command::None
        }

        Message::MountSubmit => {
            // Validate: mount path must be absolute.
            if !state.mount_input.starts_with('/') {
                state.error_message = Some(if state.mount_input.is_empty() {
                    "Mount point is required. Enter an absolute path.".to_owned()
                } else {
                    "Mount point must be an absolute path (start with '/').".to_owned()
                });
                return Command::None;
            }

            let Some(fs) = state.selected_fs() else {
                state.error_message = Some("No filesystem selected.".to_owned());
                return Command::None;
            };
            let Some(sv) = fs.subvolumes.get(state.selected_sv_idx) else {
                state.error_message = Some("No subvolume selected.".to_owned());
                return Command::None;
            };

            let device_path = PathBuf::from(&fs.device_path);
            let subvol_name = sv.name.clone();
            let mount_point = PathBuf::from(&state.mount_input);
            let compress = state.mount_compress;

            state.status_message = Some("Mounting subvolume…".to_owned());
            state.active_screen = crate::screens::Screen::Dashboard;
            Command::MountSubvolume {
                device_path,
                subvol_name,
                mount_point,
                compress,
            }
        }

        // ----------------------------------------------------------------
        // Quota screen messages
        // ----------------------------------------------------------------
        Message::QuotaInputChanged(input) => {
            state.quota_input = input;
            state.error_message = None;
            Command::None
        }

        Message::QuotaSubmit => {
            use crate::screens::change_quota::parse_size;

            // Determine the subvolume being edited.
            let Some(fs) = state.selected_fs() else {
                state.error_message = Some("No filesystem selected.".to_owned());
                return Command::None;
            };
            let Some(sv) = fs.subvolumes.get(state.selected_sv_idx) else {
                state.error_message = Some("No subvolume selected.".to_owned());
                return Command::None;
            };

            // Empty input means "remove limit".
            let (limit, qgroup_id, mount_point, fs_uuid) = if state.quota_input.is_empty() {
                (
                    None,
                    sv.quota.qgroup_id.clone(),
                    fs.any_mount_point.clone(),
                    fs.uuid.clone(),
                )
            } else {
                match parse_size(&state.quota_input) {
                    Ok(bytes) => (
                        Some(bytes),
                        sv.quota.qgroup_id.clone(),
                        fs.any_mount_point.clone(),
                        fs.uuid.clone(),
                    ),
                    Err(e) => {
                        state.error_message = Some(format!("Invalid size: {e}"));
                        return Command::None;
                    }
                }
            };

            // If the new limit is below current usage, require extra confirmation.
            // On the first Enter, set the confirm_action and show the warning.
            // On the second Enter (confirm_action already matches), proceed.
            if let Some(new_limit) = limit {
                if sv.quota.referenced > 0 && new_limit < sv.quota.referenced {
                    if let Some(ConfirmAction::SetQuotaBelowUsage {
                        new_limit: pending_limit,
                        ..
                    }) = &state.confirm_action
                    {
                        if *pending_limit == new_limit {
                            // Second Enter — user confirmed. Fall through to execute.
                            state.confirm_action = None;
                        }
                    } else {
                        state.confirm_action = Some(ConfirmAction::SetQuotaBelowUsage {
                            fs_uuid,
                            qgroup_id,
                            current_usage: sv.quota.referenced,
                            new_limit,
                        });
                        // Stay on the quota screen; the warning is now visible.
                        return Command::None;
                    }
                }
            }

            // Normal case: execute immediately.
            state.status_message = Some("Changing quota…".to_owned());
            state.active_screen = crate::screens::Screen::Dashboard;
            Command::ChangeQuota {
                mount_point,
                qgroup_id,
                limit,
            }
        }

        // ----------------------------------------------------------------
        // Create-subvolume wizard messages
        // ----------------------------------------------------------------
        Message::WizardInput(wiz) => {
            state.create_wizard = wiz;
            Command::None
        }

        Message::WizardBack => {
            match state.create_wizard.step {
                CreateWizardStep::Name => {
                    // Exit the wizard entirely.
                    state.create_wizard = CreateWizardState::default();
                    return update(state, Message::GoBack);
                }
                CreateWizardStep::MountPoint => {
                    state.create_wizard.step = CreateWizardStep::Name;
                }
                CreateWizardStep::Quota => {
                    state.create_wizard.step = CreateWizardStep::MountPoint;
                }
                CreateWizardStep::TargetFilesystem => {
                    state.create_wizard.step = CreateWizardStep::Quota;
                }
                CreateWizardStep::Compression => {
                    state.create_wizard.step = CreateWizardStep::TargetFilesystem;
                }
                CreateWizardStep::Confirm => {
                    state.create_wizard.step = CreateWizardStep::Compression;
                }
            }
            state.create_wizard.error = None;
            Command::None
        }

        Message::WizardNext => {
            use crate::screens::change_quota::parse_size;

            match state.create_wizard.step {
                CreateWizardStep::Name => {
                    let name = state.create_wizard.name.clone();
                    if name.is_empty() {
                        state.create_wizard.error = Some("Subvolume name is required.".to_owned());
                        return Command::None;
                    }
                    if name.contains('/') {
                        state.create_wizard.error = Some("Name must not contain '/'.".to_owned());
                        return Command::None;
                    }
                    state.create_wizard.error = None;
                    state.create_wizard.step = CreateWizardStep::MountPoint;
                }
                CreateWizardStep::MountPoint => {
                    let mp = state.create_wizard.mount_point.clone();
                    if mp.is_empty() {
                        state.create_wizard.error = Some("Mount point is required.".to_owned());
                        return Command::None;
                    }
                    if !mp.starts_with('/') {
                        state.create_wizard.error =
                            Some("Mount point must be an absolute path.".to_owned());
                        return Command::None;
                    }
                    state.create_wizard.error = None;
                    state.create_wizard.step = CreateWizardStep::Quota;
                }
                CreateWizardStep::Quota => {
                    let quota = state.create_wizard.quota.clone();
                    if !quota.is_empty() {
                        if let Err(e) = parse_size(&quota) {
                            state.create_wizard.error = Some(format!("Invalid quota: {e}"));
                            return Command::None;
                        }
                    }
                    state.create_wizard.error = None;
                    state.create_wizard.step = CreateWizardStep::TargetFilesystem;
                    // Default to the currently selected filesystem.
                    state.create_wizard.target_fs_idx = state.selected_fs_idx;
                }
                CreateWizardStep::TargetFilesystem => {
                    if state.filesystems.is_empty() {
                        state.create_wizard.error = Some("No filesystems available.".to_owned());
                        return Command::None;
                    }
                    state.create_wizard.error = None;
                    state.create_wizard.step = CreateWizardStep::Compression;
                    // Default compression: inherit from selected filesystem if any
                    // subvolume uses compression, otherwise default off.
                    if state.create_wizard.compress.is_none() {
                        let target_idx = state.create_wizard.target_fs_idx;
                        let any_compressed = state
                            .filesystems
                            .get(target_idx)
                            .map(|fs| {
                                fs.subvolumes
                                    .iter()
                                    .any(|sv| sv.compress.as_deref().is_some_and(|c| c != "off"))
                            })
                            .unwrap_or(false);
                        state.create_wizard.compress = Some(any_compressed);
                    }
                }
                CreateWizardStep::Compression => {
                    if state.create_wizard.compress.is_none() {
                        state.create_wizard.error =
                            Some("Press Y or N to choose compression.".to_owned());
                        return Command::None;
                    }
                    state.create_wizard.error = None;
                    state.create_wizard.step = CreateWizardStep::Confirm;
                }
                CreateWizardStep::Confirm => {
                    // Submit the creation command.
                    let wiz = state.create_wizard.clone();
                    let Some(fs) = state.filesystems.get(wiz.target_fs_idx) else {
                        state.create_wizard.error = Some("Target filesystem not found.".to_owned());
                        return Command::None;
                    };

                    let quota_bytes = if wiz.quota.is_empty() {
                        None
                    } else {
                        match parse_size(&wiz.quota) {
                            Ok(b) => Some(b),
                            Err(e) => {
                                state.create_wizard.error = Some(format!("Invalid quota: {e}"));
                                return Command::None;
                            }
                        }
                    };

                    let cmd = Command::CreateSubvolume {
                        fs_uuid: fs.uuid.clone(),
                        fs_mount: PathBuf::from(&fs.device_path),
                        name: wiz.name.clone(),
                        mount_point: std::path::PathBuf::from(&wiz.mount_point),
                        quota: quota_bytes,
                        compress: wiz.compress.unwrap_or(false),
                    };

                    // Reset wizard and navigate back to dashboard.
                    state.create_wizard = CreateWizardState::default();
                    state.status_message = Some("Creating subvolume…".to_owned());
                    state.active_screen = crate::screens::Screen::Dashboard;
                    return cmd;
                }
            }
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
        assert!(matches!(cmd, Command::None));
    }

    #[test]
    fn test_update_subvol_created_ok_triggers_reload() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::SubvolCreated(Ok(())));
        assert!(matches!(cmd, Command::LoadData));
    }

    #[test]
    fn test_update_subvol_unmounted_ok_triggers_reload() {
        let mut state = AppState::new(make_config());
        let cmd = update(&mut state, Message::SubvolUnmounted(Ok(())));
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
        let cmd = update(
            &mut state,
            Message::ScrubStarted {
                result: Ok(()),
                fs_uuid: "test-uuid".to_owned(),
                mount_point: PathBuf::from("/mnt/test"),
            },
        );
        // ScrubStarted success triggers scrub polling, not a full data reload.
        assert!(!matches!(cmd, Command::LoadData));
    }

    // -----------------------------------------------------------------------
    // Helpers shared by Phase 3 tests
    // -----------------------------------------------------------------------

    fn make_subvolume(
        name: &str,
        qgroup_id: &str,
        referenced: u64,
        max_referenced: Option<u64>,
        compress: Option<&str>,
        mount_point: Option<PathBuf>,
    ) -> crate::model::Subvolume {
        use crate::model::{QuotaInfo, Subvolume};
        Subvolume {
            id: 256,
            name: name.to_owned(),
            path: name.to_owned(),
            mount_point,
            is_mounted: false,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid: format!("sv-{name}"),
            generation: 1,
            quota: QuotaInfo {
                qgroup_id: qgroup_id.to_owned(),
                referenced,
                exclusive: 0,
                max_referenced,
                max_exclusive: None,
            },
            compress: compress.map(str::to_owned),
            fs_uuid: "uuid-x".to_owned(),
        }
    }

    // -----------------------------------------------------------------------
    // format_limit_bytes (tested indirectly via ChangeScreen(ChangeQuota))
    // -----------------------------------------------------------------------

    #[test]
    fn test_format_limit_bytes_round_trip_exact_gib() {
        // 500 GiB is a multiple of GiB — should format as "500G" and parse back.
        let bytes = 500u64 * (1u64 << 30);
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        // format_limit_bytes(500 * GiB) should produce "500G".
        assert_eq!(state.quota_input, "500G");
    }

    #[test]
    fn test_format_limit_bytes_round_trip_exact_tib() {
        let bytes = 2u64 * (1u64 << 40);
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert_eq!(state.quota_input, "2T");
    }

    #[test]
    fn test_format_limit_bytes_round_trip_exact_mib() {
        let bytes = 256u64 * (1u64 << 20);
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert_eq!(state.quota_input, "256M");
    }

    #[test]
    fn test_format_limit_bytes_non_multiple_uses_byte_representation() {
        // 1025 bytes is not a multiple of KiB — should format as "1025".
        let bytes = 1025u64;
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert_eq!(state.quota_input, "1025");
    }

    #[test]
    fn test_format_limit_bytes_exact_kib() {
        let bytes = 512u64 * 1024;
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert_eq!(state.quota_input, "512K");
    }

    // -----------------------------------------------------------------------
    // update() — ChangeScreen(ChangeQuota) pre-population
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_change_screen_quota_prepopulates_with_current_limit() {
        let limit_bytes = 100u64 * (1u64 << 30); // 100 GiB
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, Some(limit_bytes), None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert!(
            !state.quota_input.is_empty(),
            "quota_input should be pre-populated"
        );
        // The pre-populated string must round-trip back to the same byte count.
        let parsed = crate::screens::change_quota::parse_size(&state.quota_input).unwrap();
        assert_eq!(parsed, limit_bytes);
    }

    #[test]
    fn test_update_change_screen_quota_no_limit_leaves_input_empty() {
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert!(state.quota_input.is_empty());
    }

    #[test]
    fn test_update_change_screen_quota_clears_error_message() {
        let mut state = AppState::new(make_config());
        state.error_message = Some("old error".to_owned());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::ChangeQuota),
        );
        assert!(state.error_message.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — ChangeScreen(CreateSubvolume)
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_change_screen_create_subvol_resets_wizard() {
        let mut state = AppState::new(make_config());
        state.create_wizard.name = "stale-name".to_owned();
        state.create_wizard.step = CreateWizardStep::Confirm;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::CreateSubvolume),
        );
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name);
        assert!(state.create_wizard.name.is_empty());
    }

    #[test]
    fn test_update_change_screen_create_subvol_clears_error() {
        let mut state = AppState::new(make_config());
        state.error_message = Some("stale".to_owned());
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::CreateSubvolume),
        );
        assert!(state.error_message.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — ChangeScreen(UnmountSubvolume)
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_change_screen_unmount_subvol_sets_confirm_action_with_subvol_details() {
        let mut state = AppState::new(make_config());
        // Need at least 2 mounted subvolumes to pass the last-mounted guard.
        let mut sv1 = make_subvolume(
            "@home",
            "0/256",
            512 * 1024 * 1024,
            None,
            None,
            Some(PathBuf::from("/home")),
        );
        sv1.is_mounted = true;
        let mut sv2 = make_subvolume("@root", "0/257", 0, None, None, Some(PathBuf::from("/")));
        sv2.is_mounted = true;
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv1, sv2])];
        state.selected_fs_idx = 0;
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::UnmountSubvolume),
        );
        match &state.confirm_action {
            Some(ConfirmAction::UnmountSubvolume {
                subvol_name,
                mount_point,
                usage_bytes,
                ..
            }) => {
                assert_eq!(subvol_name, "@home");
                assert_eq!(mount_point, &PathBuf::from("/home"));
                assert_eq!(*usage_bytes, 512 * 1024 * 1024);
            }
            other => panic!("expected UnmountSubvolume confirm_action, got {other:?}"),
        }
    }

    #[test]
    fn test_update_change_screen_unmount_subvol_uses_sv_path_when_no_mount_point() {
        let mut state = AppState::new(make_config());
        // No mount_point set on the selected subvolume; should fall back to sv.path.
        // Still need 2 mounted subvolumes to pass the guard.
        let mut sv1 = make_subvolume("@data", "0/257", 0, None, None, None);
        sv1.is_mounted = true;
        let mut sv2 = make_subvolume("@root", "0/258", 0, None, None, Some(PathBuf::from("/")));
        sv2.is_mounted = true;
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv1, sv2])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::UnmountSubvolume),
        );
        match &state.confirm_action {
            Some(ConfirmAction::UnmountSubvolume { mount_point, .. }) => {
                assert_eq!(mount_point, &PathBuf::from("@data"));
            }
            other => panic!("expected UnmountSubvolume, got {other:?}"),
        }
    }

    #[test]
    fn test_update_change_screen_unmount_subvol_no_filesystems_sets_none() {
        let mut state = AppState::new(make_config());
        // state.filesystems is empty — guard passes vacuously (mounted_count = 0 ≤ 1),
        // so error is set; confirm_action stays None.
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::UnmountSubvolume),
        );
        assert!(state.confirm_action.is_none());
    }

    #[test]
    fn test_update_change_screen_unmount_subvol_last_mounted_sets_error() {
        let mut state = AppState::new(make_config());
        // Only one mounted subvolume — the guard should block navigation.
        let mut sv = make_subvolume(
            "@home",
            "0/256",
            0,
            None,
            None,
            Some(PathBuf::from("/home")),
        );
        sv.is_mounted = true;
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.selected_sv_idx = 0;
        update(
            &mut state,
            Message::ChangeScreen(crate::screens::Screen::UnmountSubvolume),
        );
        assert!(state.error_message.is_some());
        assert!(state.confirm_action.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — QuotaInputChanged
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_quota_input_changed_updates_quota_input() {
        let mut state = AppState::new(make_config());
        state.quota_input = "old".to_owned();
        update(&mut state, Message::QuotaInputChanged("500G".to_owned()));
        assert_eq!(state.quota_input, "500G");
    }

    #[test]
    fn test_update_quota_input_changed_clears_error_message() {
        let mut state = AppState::new(make_config());
        state.error_message = Some("bad input".to_owned());
        update(&mut state, Message::QuotaInputChanged("100M".to_owned()));
        assert!(state.error_message.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — QuotaSubmit
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_quota_submit_no_fs_sets_error_and_returns_none() {
        let mut state = AppState::new(make_config());
        state.quota_input = "500G".to_owned();
        let cmd = update(&mut state, Message::QuotaSubmit);
        assert!(matches!(cmd, Command::None));
        assert!(state.error_message.is_some());
    }

    #[test]
    fn test_update_quota_submit_invalid_input_sets_error_and_returns_none() {
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.quota_input = "notasize".to_owned();
        let cmd = update(&mut state, Message::QuotaSubmit);
        assert!(matches!(cmd, Command::None));
        assert!(state.error_message.is_some());
    }

    #[test]
    fn test_update_quota_submit_valid_input_returns_change_quota_and_navigates_to_dashboard() {
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.quota_input = "500G".to_owned();
        let cmd = update(&mut state, Message::QuotaSubmit);
        match cmd {
            Command::ChangeQuota {
                qgroup_id, limit, ..
            } => {
                assert_eq!(qgroup_id, "0/256");
                assert_eq!(limit, Some(500 * 1024 * 1024 * 1024));
            }
            other => panic!("expected ChangeQuota, got {other:?}"),
        }
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
    }

    #[test]
    fn test_update_quota_submit_empty_input_removes_limit() {
        let mut state = AppState::new(make_config());
        let sv = make_subvolume("home", "0/256", 0, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.quota_input = String::new();
        let cmd = update(&mut state, Message::QuotaSubmit);
        match cmd {
            Command::ChangeQuota { limit, .. } => {
                assert_eq!(limit, None);
            }
            other => panic!("expected ChangeQuota with limit=None, got {other:?}"),
        }
    }

    #[test]
    fn test_update_quota_submit_below_usage_sets_confirm_action_and_returns_none() {
        let mut state = AppState::new(make_config());
        // referenced = 1 GiB, new limit = 512 MiB → below usage.
        let sv = make_subvolume("home", "0/256", 1024 * 1024 * 1024, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.quota_input = "512M".to_owned();
        let cmd = update(&mut state, Message::QuotaSubmit);
        assert!(matches!(cmd, Command::None));
        match &state.confirm_action {
            Some(ConfirmAction::SetQuotaBelowUsage {
                new_limit,
                current_usage,
                ..
            }) => {
                assert_eq!(*new_limit, 512 * 1024 * 1024);
                assert_eq!(*current_usage, 1024 * 1024 * 1024);
            }
            other => panic!("expected SetQuotaBelowUsage confirm_action, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // update() — Confirm(true/false) for UnmountSubvolume
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_confirm_true_unmount_subvolume_returns_unmount_command() {
        let mut state = AppState::new(make_config());
        state.confirm_action = Some(ConfirmAction::UnmountSubvolume {
            fs_uuid: "uuid-x".to_owned(),
            subvol_name: "@home".to_owned(),
            mount_point: PathBuf::from("/home"),
            usage_bytes: 0,
        });
        let cmd = update(&mut state, Message::Confirm(true));
        match cmd {
            Command::UnmountSubvolume {
                mount_point,
                subvol_name,
            } => {
                assert_eq!(mount_point, PathBuf::from("/home"));
                assert_eq!(subvol_name, "@home");
            }
            other => panic!("expected UnmountSubvolume command, got {other:?}"),
        }
    }

    #[test]
    fn test_update_confirm_true_unmount_subvolume_transitions_to_dashboard() {
        let mut state = AppState::new(make_config());
        state.confirm_action = Some(ConfirmAction::UnmountSubvolume {
            fs_uuid: "uuid-x".to_owned(),
            subvol_name: "@home".to_owned(),
            mount_point: PathBuf::from("/home"),
            usage_bytes: 0,
        });
        update(&mut state, Message::Confirm(true));
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
    }

    #[test]
    fn test_update_confirm_true_clears_confirm_action() {
        let mut state = AppState::new(make_config());
        state.confirm_action = Some(ConfirmAction::UnmountSubvolume {
            fs_uuid: "uuid-x".to_owned(),
            subvol_name: "@home".to_owned(),
            mount_point: PathBuf::from("/home"),
            usage_bytes: 0,
        });
        update(&mut state, Message::Confirm(true));
        assert!(state.confirm_action.is_none());
    }

    #[test]
    fn test_update_confirm_false_returns_none_and_clears_confirm_action() {
        let mut state = AppState::new(make_config());
        state.confirm_action = Some(ConfirmAction::UnmountSubvolume {
            fs_uuid: "uuid-x".to_owned(),
            subvol_name: "@home".to_owned(),
            mount_point: PathBuf::from("/home"),
            usage_bytes: 0,
        });
        let cmd = update(&mut state, Message::Confirm(false));
        assert!(matches!(cmd, Command::None));
        assert!(state.confirm_action.is_none());
    }

    #[test]
    fn test_update_confirm_true_no_action_returns_none() {
        let mut state = AppState::new(make_config());
        state.confirm_action = None;
        let cmd = update(&mut state, Message::Confirm(true));
        assert!(matches!(cmd, Command::None));
    }

    // -----------------------------------------------------------------------
    // update() — Confirm(true) for SetQuotaBelowUsage
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_confirm_true_set_quota_below_usage_returns_change_quota() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.confirm_action = Some(ConfirmAction::SetQuotaBelowUsage {
            fs_uuid: "uuid-x".to_owned(),
            qgroup_id: "0/256".to_owned(),
            current_usage: 1024 * 1024 * 1024,
            new_limit: 512 * 1024 * 1024,
        });
        let cmd = update(&mut state, Message::Confirm(true));
        match cmd {
            Command::ChangeQuota {
                qgroup_id,
                limit,
                mount_point,
            } => {
                assert_eq!(qgroup_id, "0/256");
                assert_eq!(limit, Some(512 * 1024 * 1024));
                assert_eq!(mount_point, PathBuf::from("/mnt"));
            }
            other => panic!("expected ChangeQuota, got {other:?}"),
        }
    }

    #[test]
    fn test_update_confirm_true_set_quota_below_usage_unknown_uuid_uses_empty_path() {
        let mut state = AppState::new(make_config());
        // No filesystems loaded — uuid won't be found.
        state.confirm_action = Some(ConfirmAction::SetQuotaBelowUsage {
            fs_uuid: "uuid-unknown".to_owned(),
            qgroup_id: "0/256".to_owned(),
            current_usage: 1024,
            new_limit: 512,
        });
        let cmd = update(&mut state, Message::Confirm(true));
        assert!(matches!(cmd, Command::None));
        assert!(state
            .error_message
            .as_ref()
            .unwrap()
            .contains("no longer found"));
    }

    // -----------------------------------------------------------------------
    // update() — Confirm(true) for DeleteSnapshot
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_confirm_true_delete_snapshot_returns_delete_snapshot_command() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.confirm_action = Some(ConfirmAction::DeleteSnapshot {
            fs_uuid: "uuid-x".to_owned(),
            snapshot_name: "home-snap-2026".to_owned(),
            exclusive_bytes: 0,
        });
        let cmd = update(&mut state, Message::Confirm(true));
        match cmd {
            Command::DeleteSnapshot {
                snapshot_name,
                fs_mount,
            } => {
                assert_eq!(snapshot_name, "home-snap-2026");
                assert_eq!(fs_mount, PathBuf::from("/dev/sda1"));
            }
            other => panic!("expected DeleteSnapshot, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // update() — WizardInput
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_input_replaces_wizard_state() {
        let mut state = AppState::new(make_config());
        let new_wiz = CreateWizardState {
            name: "new-name".to_owned(),
            step: CreateWizardStep::MountPoint,
            ..Default::default()
        };
        update(&mut state, Message::WizardInput(new_wiz));
        assert_eq!(state.create_wizard.name, "new-name");
        assert_eq!(state.create_wizard.step, CreateWizardStep::MountPoint);
    }

    // -----------------------------------------------------------------------
    // update() — WizardBack
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_back_from_name_exits_wizard_and_goes_back() {
        let mut state = AppState::new(make_config());
        state.active_screen = crate::screens::Screen::CreateSubvolume;
        state.previous_screen = Some(crate::screens::Screen::Dashboard);
        state.create_wizard.step = CreateWizardStep::Name;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name); // reset
    }

    #[test]
    fn test_update_wizard_back_from_mount_point_goes_to_name() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::MountPoint;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name);
    }

    #[test]
    fn test_update_wizard_back_from_quota_goes_to_mount_point() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Quota;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.create_wizard.step, CreateWizardStep::MountPoint);
    }

    #[test]
    fn test_update_wizard_back_from_target_fs_goes_to_quota() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.create_wizard.step, CreateWizardStep::Quota);
    }

    #[test]
    fn test_update_wizard_back_from_compression_goes_to_target_fs() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Compression;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.create_wizard.step, CreateWizardStep::TargetFilesystem);
    }

    #[test]
    fn test_update_wizard_back_from_confirm_goes_to_compression() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Confirm;
        update(&mut state, Message::WizardBack);
        assert_eq!(state.create_wizard.step, CreateWizardStep::Compression);
    }

    #[test]
    fn test_update_wizard_back_clears_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::MountPoint;
        state.create_wizard.error = Some("prev error".to_owned());
        update(&mut state, Message::WizardBack);
        assert!(state.create_wizard.error.is_none());
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: Name step validation
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_name_empty_sets_error_and_stays() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Name;
        state.create_wizard.name = String::new();
        let cmd = update(&mut state, Message::WizardNext);
        assert!(matches!(cmd, Command::None));
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name);
    }

    #[test]
    fn test_update_wizard_next_name_with_slash_sets_error_and_stays() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Name;
        state.create_wizard.name = "home/sub".to_owned();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name);
    }

    #[test]
    fn test_update_wizard_next_name_valid_advances_to_mount_point() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Name;
        state.create_wizard.name = "@home".to_owned();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::MountPoint);
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: MountPoint step validation
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_mount_point_empty_sets_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::MountPoint;
        state.create_wizard.mount_point = String::new();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::MountPoint);
    }

    #[test]
    fn test_update_wizard_next_mount_point_not_absolute_sets_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::MountPoint;
        state.create_wizard.mount_point = "home/user".to_owned();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::MountPoint);
    }

    #[test]
    fn test_update_wizard_next_mount_point_valid_advances_to_quota() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::MountPoint;
        state.create_wizard.mount_point = "/home/user".to_owned();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Quota);
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: Quota step validation
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_quota_empty_advances_no_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Quota;
        state.create_wizard.quota = String::new();
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::TargetFilesystem);
    }

    #[test]
    fn test_update_wizard_next_quota_invalid_sets_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Quota;
        state.create_wizard.quota = "notasize".to_owned();
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Quota);
    }

    #[test]
    fn test_update_wizard_next_quota_valid_advances_to_target_fs() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Quota;
        state.create_wizard.quota = "100G".to_owned();
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::TargetFilesystem);
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: TargetFilesystem step
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_target_fs_no_filesystems_sets_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        // filesystems is empty by default.
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::TargetFilesystem);
    }

    #[test]
    fn test_update_wizard_next_target_fs_with_filesystems_advances_to_compression() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Compression);
    }

    #[test]
    fn test_update_wizard_next_target_fs_detects_compression_from_subvolumes() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        // One subvolume with compression enabled.
        let sv = make_subvolume("@home", "0/256", 0, None, Some("zstd:3"), None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.create_wizard.target_fs_idx = 0;
        update(&mut state, Message::WizardNext);
        // Default compress should be set to true because the FS has a compressed subvolume.
        assert_eq!(state.create_wizard.compress, Some(true));
    }

    #[test]
    fn test_update_wizard_next_target_fs_defaults_compress_off_when_no_compression() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        let sv = make_subvolume("@home", "0/256", 0, None, None, None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        state.create_wizard.target_fs_idx = 0;
        update(&mut state, Message::WizardNext);
        assert_eq!(state.create_wizard.compress, Some(false));
    }

    #[test]
    fn test_update_wizard_next_target_fs_does_not_override_user_set_compress() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::TargetFilesystem;
        state.create_wizard.compress = Some(false); // user already chose
        let sv = make_subvolume("@home", "0/256", 0, None, Some("zstd:3"), None);
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![sv])];
        update(&mut state, Message::WizardNext);
        // compress was already Some — should not be changed.
        assert_eq!(state.create_wizard.compress, Some(false));
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: Compression step
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_compression_none_sets_error() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Compression;
        state.create_wizard.compress = None;
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_some());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Compression);
    }

    #[test]
    fn test_update_wizard_next_compression_set_advances_to_confirm() {
        let mut state = AppState::new(make_config());
        state.create_wizard.step = CreateWizardStep::Compression;
        state.create_wizard.compress = Some(true);
        update(&mut state, Message::WizardNext);
        assert!(state.create_wizard.error.is_none());
        assert_eq!(state.create_wizard.step, CreateWizardStep::Confirm);
    }

    // -----------------------------------------------------------------------
    // update() — WizardNext: Confirm step (submission)
    // -----------------------------------------------------------------------

    #[test]
    fn test_update_wizard_next_confirm_returns_create_subvolume_command() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.create_wizard = CreateWizardState {
            step: CreateWizardStep::Confirm,
            name: "@photos".to_owned(),
            mount_point: "/home/user/photos".to_owned(),
            quota: "50G".to_owned(),
            target_fs_idx: 0,
            compress: Some(true),
            error: None,
        };
        let cmd = update(&mut state, Message::WizardNext);
        match cmd {
            Command::CreateSubvolume {
                name,
                mount_point,
                quota,
                compress,
                ..
            } => {
                assert_eq!(name, "@photos");
                assert_eq!(mount_point, PathBuf::from("/home/user/photos"));
                assert_eq!(quota, Some(50 * 1024 * 1024 * 1024));
                assert!(compress);
            }
            other => panic!("expected CreateSubvolume, got {other:?}"),
        }
    }

    #[test]
    fn test_update_wizard_next_confirm_resets_wizard_and_goes_to_dashboard() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.create_wizard = CreateWizardState {
            step: CreateWizardStep::Confirm,
            name: "@photos".to_owned(),
            mount_point: "/photos".to_owned(),
            quota: String::new(),
            target_fs_idx: 0,
            compress: Some(false),
            error: None,
        };
        update(&mut state, Message::WizardNext);
        assert_eq!(state.active_screen, crate::screens::Screen::Dashboard);
        assert_eq!(state.create_wizard.step, CreateWizardStep::Name);
        assert!(state.create_wizard.name.is_empty());
    }

    #[test]
    fn test_update_wizard_next_confirm_no_fs_sets_error() {
        let mut state = AppState::new(make_config());
        // filesystems is empty but target_fs_idx = 0 — lookup will fail.
        state.create_wizard = CreateWizardState {
            step: CreateWizardStep::Confirm,
            name: "@photos".to_owned(),
            mount_point: "/photos".to_owned(),
            quota: String::new(),
            target_fs_idx: 0,
            compress: Some(false),
            error: None,
        };
        let cmd = update(&mut state, Message::WizardNext);
        assert!(matches!(cmd, Command::None));
        assert!(state.create_wizard.error.is_some());
    }

    #[test]
    fn test_update_wizard_next_confirm_invalid_quota_sets_error() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.create_wizard = CreateWizardState {
            step: CreateWizardStep::Confirm,
            name: "@photos".to_owned(),
            mount_point: "/photos".to_owned(),
            quota: "notasize".to_owned(), // will fail parse_size at submit time
            target_fs_idx: 0,
            compress: Some(false),
            error: None,
        };
        let cmd = update(&mut state, Message::WizardNext);
        assert!(matches!(cmd, Command::None));
        assert!(state.create_wizard.error.is_some());
    }

    #[test]
    fn test_update_wizard_next_confirm_empty_quota_means_no_quota() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem("root", "uuid-x", vec![])];
        state.create_wizard = CreateWizardState {
            step: CreateWizardStep::Confirm,
            name: "@photos".to_owned(),
            mount_point: "/photos".to_owned(),
            quota: String::new(),
            target_fs_idx: 0,
            compress: Some(false),
            error: None,
        };
        let cmd = update(&mut state, Message::WizardNext);
        match cmd {
            Command::CreateSubvolume { quota, .. } => assert_eq!(quota, None),
            other => panic!("expected CreateSubvolume with quota=None, got {other:?}"),
        }
    }
}
