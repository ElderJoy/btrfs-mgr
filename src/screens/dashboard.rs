//! Dashboard screen (FR-1): read-only overview of all btrfs filesystems.
//!
//! Layout:
//!   - One block per filesystem: device info header + usage bar + subvolume table
//!   - Status/error bar above the keybindings help bar at the bottom

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use crate::app::{AppState, Message, NavDirection};
use crate::model::Filesystem;

// ---------------------------------------------------------------------------
// Public entry points (match ScreenRenderer convention)
// ---------------------------------------------------------------------------

/// Render the dashboard into `area`.
pub fn render(state: &AppState, frame: &mut Frame, area: Rect) {
    // Split the full area into: main content | status bar | help bar
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),    // main content
            Constraint::Length(1), // status / error line
            Constraint::Length(1), // keybinding help
        ])
        .split(area);

    render_main(state, frame, chunks[0]);
    super::render_status_bar(state, frame, chunks[1]);

    // Context-sensitive help bar: show keys relevant to the selected subvol's mount state.
    let selected_is_mounted = state
        .selected_fs()
        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
        .map(|sv| sv.is_mounted)
        .unwrap_or(true);
    render_help_bar(frame, chunks[2], selected_is_mounted);
}

/// Handle a key event on the dashboard. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    // Ignore modifier-augmented keys except Shift (for Shift+Tab, uppercase).
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    match key.code {
        // Navigation — routed through TEA update loop
        KeyCode::Char('j') | KeyCode::Down => Some(Message::Navigate(NavDirection::Down)),
        KeyCode::Char('k') | KeyCode::Up => Some(Message::Navigate(NavDirection::Up)),

        // Switch filesystem section
        KeyCode::Tab => Some(Message::Navigate(NavDirection::NextFs)),
        KeyCode::BackTab => Some(Message::Navigate(NavDirection::PrevFs)),

        // Refresh data
        KeyCode::Char('r') | KeyCode::Char('R') => Some(Message::Refresh),

        // Navigate to operation screens (only meaningful when a subvolume is selected).
        KeyCode::Char('e') | KeyCode::Char('E') => {
            let sv = state
                .selected_fs()
                .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx));
            match sv {
                Some(sv) if !sv.is_mounted => Some(Message::SetError(
                    "Cannot edit quota of an unmounted subvolume.".to_owned(),
                )),
                Some(_) => Some(Message::ChangeScreen(crate::screens::Screen::ChangeQuota)),
                None => None,
            }
        }
        KeyCode::Char('c') | KeyCode::Char('C') => {
            if !state.filesystems.is_empty() {
                Some(Message::ChangeScreen(
                    crate::screens::Screen::CreateSubvolume,
                ))
            } else {
                None
            }
        }
        KeyCode::Char('d') | KeyCode::Char('D') => {
            if state
                .selected_fs()
                .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                .is_some_and(|sv| sv.is_mounted)
            {
                Some(Message::ChangeScreen(
                    crate::screens::Screen::UnmountSubvolume,
                ))
            } else {
                None
            }
        }
        KeyCode::Char('p') | KeyCode::Char('P') => {
            if state
                .selected_fs()
                .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                .is_some_and(|sv| !sv.is_mounted)
            {
                Some(Message::ChangeScreen(
                    crate::screens::Screen::PurgeSubvolume,
                ))
            } else {
                None
            }
        }
        KeyCode::Char('m') | KeyCode::Char('M') => {
            if state
                .selected_fs()
                .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx))
                .is_some_and(|sv| !sv.is_mounted)
            {
                Some(Message::ChangeScreen(
                    crate::screens::Screen::MountSubvolume,
                ))
            } else {
                None
            }
        }

        // Navigate to Health screen for the selected filesystem.
        KeyCode::Char('h') | KeyCode::Char('H') => {
            if state.selected_fs().is_some() {
                Some(Message::ChangeScreen(crate::screens::Screen::Health))
            } else {
                None
            }
        }

        // Quit is handled as a global key in update() — not consumed here.
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Main content area
// ---------------------------------------------------------------------------

fn render_main(state: &AppState, frame: &mut Frame, area: Rect) {
    if state.loading && state.filesystems.is_empty() {
        let spinner =
            Paragraph::new("Loading filesystem data…").style(Style::default().fg(Color::Yellow));
        frame.render_widget(spinner, area);
        return;
    }

    if state.filesystems.is_empty() {
        let msg = Paragraph::new(
            "No mounted btrfs filesystems found.\n\nMake sure at least one btrfs filesystem is mounted.",
        )
        .style(Style::default().fg(Color::Rgb(80, 80, 80)));
        frame.render_widget(msg, area);
        return;
    }

    // One block per filesystem, stacked vertically.
    // Give each filesystem an equal share; this is simple and works for 1-3 filesystems.
    let fs_count = state.filesystems.len();
    let constraints: Vec<Constraint> = (0..fs_count)
        .map(|_| Constraint::Ratio(1, fs_count as u32))
        .collect();

    let fs_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    for (idx, fs) in state.filesystems.iter().enumerate() {
        let is_selected_fs = idx == state.selected_fs_idx;
        render_filesystem_block(
            state,
            frame,
            fs_chunks[idx],
            fs,
            is_selected_fs,
            state.selected_sv_idx,
        );
    }
}

fn render_filesystem_block(
    state: &AppState,
    frame: &mut Frame,
    area: Rect,
    fs: &Filesystem,
    is_selected: bool,
    selected_sv_idx: usize,
) {
    let border_style = if is_selected {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::Rgb(80, 80, 80))
    };

    let title = format!(
        " {} ({}) - {} ",
        fs.label,
        shorten_path(state, &fs.device_path),
        fs.device_model
    );

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Inner layout: usage bar (3 lines) + subvolume table (rest)
    let inner_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(inner);

    render_usage_bar(frame, inner_chunks[0], fs);
    render_subvolume_table(
        state,
        frame,
        inner_chunks[1],
        fs,
        is_selected,
        selected_sv_idx,
    );
}

fn render_usage_bar(frame: &mut Frame, area: Rect, fs: &Filesystem) {
    let ratio = if fs.total_bytes > 0 {
        (fs.used_bytes as f64 / fs.total_bytes as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let percent = (ratio * 100.0) as u16;
    let color = usage_color(ratio);

    let label = format!(
        "{} used / {} total ({}%)",
        format_bytes(fs.used_bytes),
        format_bytes(fs.total_bytes),
        percent,
    );

    // Render using background-colored spaces instead of Gauge's block
    // characters, which cause glyph-width artifacts in some terminals.
    let bar_width = area.width as usize;
    let filled = ((bar_width as f64) * ratio).round() as usize;
    let empty = bar_width.saturating_sub(filled);

    let filled_str: String = " ".repeat(filled);
    let empty_str: String = " ".repeat(empty);

    let bar_line = Line::from(vec![
        Span::styled(filled_str, Style::default().bg(color)),
        Span::styled(empty_str, Style::default().bg(Color::Rgb(80, 80, 80))),
    ]);

    // Use a 2-row layout: bar on top, label below
    if area.height >= 2 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(area);
        frame.render_widget(Paragraph::new(bar_line), chunks[0]);
        frame.render_widget(
            Paragraph::new(label).alignment(ratatui::layout::Alignment::Center),
            chunks[1],
        );
    } else {
        frame.render_widget(Paragraph::new(bar_line), area);
    }
}

fn render_subvolume_table(
    state: &AppState,
    frame: &mut Frame,
    area: Rect,
    fs: &Filesystem,
    is_selected_fs: bool,
    selected_sv_idx: usize,
) {
    let header_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);

    let header = Row::new(vec![
        Cell::from("St"),
        Cell::from("Mount / Path"),
        Cell::from("Used"),
        Cell::from("Limit"),
        Cell::from("Use%"),
        Cell::from("Compr"),
    ])
    .style(header_style);

    let rows: Vec<Row> = fs
        .subvolumes
        .iter()
        .enumerate()
        .map(|(idx, sv)| {
            // Status column: filled circle (mounted) or empty circle (unmounted).
            // True-color RGB avoids ANSI named-color glyph-width bugs in Konsole.
            let (status_symbol, status_color) = if sv.is_mounted {
                ("\u{25CF}", Color::Rgb(80, 200, 120)) // ● green
            } else {
                ("\u{25CB}", Color::Rgb(120, 120, 120)) // ○ gray
            };
            let status_cell = Cell::from(status_symbol).style(Style::default().fg(status_color));

            // Mount column: show mount path for mounted subvols, fs-relative path in dim gray for unmounted.
            let (mount_str, mount_color) = if sv.is_mounted {
                let mp = sv
                    .mount_point
                    .as_ref()
                    .map(|p| shorten_path(state, &p.to_string_lossy()))
                    .unwrap_or_else(|| sv.path.clone());
                (mp, Color::White)
            } else {
                (sv.path.clone(), Color::Rgb(120, 120, 120))
            };
            let mount_cell = Cell::from(mount_str).style(Style::default().fg(mount_color));

            // Usage
            let used_str = if sv.quota.referenced > 0 {
                format_bytes(sv.quota.referenced)
            } else {
                "-".to_owned()
            };

            // Quota limit
            let limit_str = match sv.quota.max_referenced {
                Some(limit) => format_bytes(limit),
                None => "none".to_owned(),
            };

            // Usage % relative to quota
            let pct_str = match sv.quota.max_referenced {
                Some(limit) if limit > 0 && sv.quota.referenced > 0 => {
                    let pct = (sv.quota.referenced as f64 / limit as f64 * 100.0) as u16;
                    format!("{pct}%")
                }
                _ => "-".to_owned(),
            };

            // Compression: algorithm + ratio from compsize if available
            let comp_str = {
                let algo = match &sv.compress {
                    Some(c) => c.as_str(),
                    None => "off",
                };
                if let Some(mp) = &sv.mount_point {
                    if state.comp_loading.contains(mp.as_path()) {
                        format!("{algo} (…)")
                    } else if let Some(stats) = state.comp_stats.get(mp.as_path()) {
                        let pct = (stats.compression_ratio * 100.0) as u32;
                        format!("{algo} ({pct}%)")
                    } else {
                        algo.to_owned()
                    }
                } else {
                    algo.to_owned()
                }
            };

            // Color the usage % cell
            let pct_cell = match sv.quota.max_referenced {
                Some(limit) if limit > 0 && sv.quota.referenced > 0 => {
                    let ratio = sv.quota.referenced as f64 / limit as f64;
                    let color = usage_color(ratio);
                    Cell::from(pct_str).style(Style::default().fg(color))
                }
                _ => Cell::from(pct_str),
            };

            let row = Row::new(vec![
                status_cell,
                mount_cell,
                Cell::from(used_str),
                Cell::from(limit_str),
                pct_cell,
                Cell::from(comp_str),
            ]);

            if is_selected_fs && idx == selected_sv_idx {
                row.style(Style::default().bg(Color::Rgb(80, 80, 80)).fg(Color::White))
            } else {
                row
            }
        })
        .collect();

    let widths = [
        Constraint::Length(2),  // St
        Constraint::Min(15),    // Mount / Path
        Constraint::Length(10), // Used
        Constraint::Length(10), // Limit
        Constraint::Length(6),  // Use%
        Constraint::Length(15), // Compr
    ];

    let table = Table::new(rows, widths).header(header);
    frame.render_widget(table, area);
}

// ---------------------------------------------------------------------------
// Status and help bars
// ---------------------------------------------------------------------------

/// Render the keybinding help bar.
///
/// `selected_is_mounted` controls which operation keys are shown: mounted
/// subvolumes offer `d=unmount` and `e=quota`; unmounted offer `m=mount` and `p=purge`.
fn render_help_bar(frame: &mut Frame, area: Rect, selected_is_mounted: bool) {
    // Common keys always shown.
    let mut keys: Vec<(&str, &str)> = vec![
        (" Up/Dn ", "navigate"),
        (" Tab ", "switch disk"),
        (" c ", "create"),
        (" h ", "health"),
        (" r ", "refresh"),
        (" q ", "quit"),
    ];

    // Context-sensitive keys inserted before 'c'.
    let mut context_keys: Vec<(&str, &str)> = if selected_is_mounted {
        vec![(" e ", "quota"), (" d ", "unmount")]
    } else {
        vec![(" m ", "mount"), (" p ", "purge")]
    };

    // Build final key list: context keys first, then common keys.
    context_keys.append(&mut keys);
    let all_keys = context_keys;

    let mut spans: Vec<Span> = Vec::new();
    for (key, desc) in all_keys {
        spans.push(Span::styled(
            key,
            Style::default().bg(Color::Rgb(80, 80, 80)).fg(Color::White),
        ));
        spans.push(Span::styled(
            format!(" {desc}  "),
            Style::default().fg(Color::Rgb(80, 80, 80)),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------

/// Choose a colour for usage bars based on fill ratio.
///
/// Thresholds per architecture spec: <60% green, 60-80% yellow, >80% red.
fn usage_color(ratio: f64) -> Color {
    if ratio < 0.60 {
        Color::Green
    } else if ratio < 0.80 {
        Color::Yellow
    } else {
        Color::Red
    }
}

/// Format a byte count as a human-readable string (GiB / MiB / KiB / B).
pub(crate) fn format_bytes(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    const KIB: u64 = 1 << 10;

    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Replace the user's home directory prefix with `~/` in path strings.
fn shorten_path(state: &AppState, path: &str) -> String {
    let home = state.config.home_dir.to_string_lossy();
    if !home.is_empty() && path.starts_with(home.as_ref()) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppState, Message, NavDirection};
    use crate::config::AppConfig;
    use crate::model::{Filesystem, QuotaInfo, Subvolume};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;

    fn key_msg_is_navigate(msg: &Option<Message>, expected_dir: NavDirection) -> bool {
        matches!(msg, Some(Message::Navigate(dir)) if *dir == expected_dir)
    }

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

    fn make_subvolume(id: u64, path: &str) -> Subvolume {
        Subvolume {
            id,
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: path.to_owned(),
            mount_point: None,
            is_mounted: false,
            is_snapshot: false,
            is_readonly: false,
            parent_uuid: None,
            uuid: format!("sv-uuid-{id}"),
            generation: 1,
            quota: QuotaInfo::default(),
            compress: None,
            fs_uuid: "test-fs-uuid".to_owned(),
        }
    }

    fn make_filesystem_with_subvols(count: usize) -> Filesystem {
        let subvolumes = (0..count)
            .map(|i| make_subvolume(256 + i as u64, &format!("subvol-{i}")))
            .collect();
        Filesystem {
            label: "test-label".to_owned(),
            uuid: "test-fs-uuid".to_owned(),
            device_path: "/dev/sda1".to_owned(),
            device_model: "Test Drive".to_owned(),
            total_bytes: 100 * (1u64 << 30),
            used_bytes: 50 * (1u64 << 30),
            free_bytes: 50 * (1u64 << 30),
            subvolumes,
            any_mount_point: PathBuf::from("/mnt"),
        }
    }

    fn plain_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn shift_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    // -----------------------------------------------------------------------
    // format_bytes
    // -----------------------------------------------------------------------

    #[test]
    fn test_format_bytes_zero() {
        assert_eq!(format_bytes(0), "0 B");
    }

    #[test]
    fn test_format_bytes_below_kib() {
        assert_eq!(format_bytes(999), "999 B");
    }

    #[test]
    fn test_format_bytes_exactly_kib() {
        assert_eq!(format_bytes(1024), "1.0 KiB");
    }

    #[test]
    fn test_format_bytes_exactly_mib() {
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
    }

    #[test]
    fn test_format_bytes_exactly_gib() {
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GiB");
    }

    #[test]
    fn test_format_bytes_fractional_gib() {
        // 1.5 GiB
        let bytes = (1.5_f64 * 1024.0 * 1024.0 * 1024.0) as u64;
        assert_eq!(format_bytes(bytes), "1.5 GiB");
    }

    #[test]
    fn test_format_bytes_just_below_mib_uses_kib() {
        assert_eq!(format_bytes(1024 * 1024 - 1), "1024.0 KiB");
    }

    // -----------------------------------------------------------------------
    // usage_color
    // -----------------------------------------------------------------------

    #[test]
    fn test_usage_color_below_sixty_percent_is_green() {
        assert_eq!(usage_color(0.0), Color::Green);
        assert_eq!(usage_color(0.59), Color::Green);
    }

    #[test]
    fn test_usage_color_exactly_sixty_percent_is_yellow() {
        assert_eq!(usage_color(0.60), Color::Yellow);
    }

    #[test]
    fn test_usage_color_between_sixty_and_eighty_is_yellow() {
        assert_eq!(usage_color(0.70), Color::Yellow);
        assert_eq!(usage_color(0.79), Color::Yellow);
    }

    #[test]
    fn test_usage_color_exactly_eighty_percent_is_red() {
        assert_eq!(usage_color(0.80), Color::Red);
    }

    #[test]
    fn test_usage_color_above_eighty_percent_is_red() {
        assert_eq!(usage_color(0.95), Color::Red);
        assert_eq!(usage_color(1.0), Color::Red);
    }

    // -----------------------------------------------------------------------
    // handle_key
    // -----------------------------------------------------------------------

    #[test]
    fn test_handle_key_q_not_consumed_by_dashboard() {
        // 'q' is handled as a global key in update(), not by dashboard::handle_key
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Char('q')));
        assert!(result.is_none());
    }

    #[test]
    fn test_handle_key_j_returns_navigate_down() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Char('j')));
        assert!(key_msg_is_navigate(&result, NavDirection::Down));
    }

    #[test]
    fn test_handle_key_down_arrow_returns_navigate_down() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Down));
        assert!(key_msg_is_navigate(&result, NavDirection::Down));
    }

    #[test]
    fn test_handle_key_k_returns_navigate_up() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Char('k')));
        assert!(key_msg_is_navigate(&result, NavDirection::Up));
    }

    #[test]
    fn test_handle_key_up_arrow_returns_navigate_up() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Up));
        assert!(key_msg_is_navigate(&result, NavDirection::Up));
    }

    #[test]
    fn test_handle_key_r_lowercase_returns_refresh() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Char('r')));
        assert!(matches!(result, Some(Message::Refresh)));
    }

    #[test]
    fn test_handle_key_r_uppercase_returns_refresh() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, shift_key(KeyCode::Char('R')));
        assert!(matches!(result, Some(Message::Refresh)));
    }

    #[test]
    fn test_handle_key_unrecognized_returns_none() {
        let state = AppState::new(make_config());
        let result = handle_key(&state, plain_key(KeyCode::Char('x')));
        assert!(result.is_none());
    }

    #[test]
    fn test_handle_key_ctrl_modifier_returns_none() {
        // Ctrl+j must not be treated as navigation (Ctrl is not SHIFT).
        let state = AppState::new(make_config());
        let key = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);
        let result = handle_key(&state, key);
        assert!(result.is_none());
    }

    // -----------------------------------------------------------------------
    // Navigation via Message::Navigate (routed through TEA update)
    // -----------------------------------------------------------------------

    #[test]
    fn test_navigate_down_increments_selection() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(3)];
        state.selected_sv_idx = 0;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Down));
        assert_eq!(state.selected_sv_idx, 1);
    }

    #[test]
    fn test_navigate_down_clamps_at_last_subvolume() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(3)];
        state.selected_sv_idx = 2;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Down));
        assert_eq!(state.selected_sv_idx, 2);
    }

    #[test]
    fn test_navigate_up_decrements_selection() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(3)];
        state.selected_sv_idx = 2;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Up));
        assert_eq!(state.selected_sv_idx, 1);
    }

    #[test]
    fn test_navigate_up_clamps_at_zero() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(3)];
        state.selected_sv_idx = 0;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Up));
        assert_eq!(state.selected_sv_idx, 0);
    }

    #[test]
    fn test_navigate_empty_subvolumes_is_noop() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(0)];
        state.selected_sv_idx = 0;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Down));
        assert_eq!(state.selected_sv_idx, 0);
    }

    #[test]
    fn test_navigate_no_filesystems_is_noop() {
        let mut state = AppState::new(make_config());
        state.selected_sv_idx = 0;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Down));
        assert_eq!(state.selected_sv_idx, 0);
    }

    #[test]
    fn test_navigate_single_subvolume_down_stays_at_zero() {
        let mut state = AppState::new(make_config());
        state.filesystems = vec![make_filesystem_with_subvols(1)];
        state.selected_sv_idx = 0;
        crate::app::update(&mut state, Message::Navigate(NavDirection::Down));
        assert_eq!(state.selected_sv_idx, 0);
    }
}
