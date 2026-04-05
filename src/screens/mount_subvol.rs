//! Mount-subvolume screen: enter a mount point path and optionally enable compression.
//!
//! The mount point input is pre-filled from the last commented fstab entry for
//! the selected subvolume. The user can edit it freely. Pressing Enter submits;
//! Esc cancels without any side effect.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::app::{AppState, Message};

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Render the mount-subvolume screen into `area`.
pub fn render(state: &AppState, frame: &mut Frame, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),    // content
            Constraint::Length(1), // status / error
            Constraint::Length(1), // help bar
        ])
        .split(area);

    render_content(state, frame, chunks[0]);
    super::render_status_bar(state, frame, chunks[1]);
    render_help_bar(frame, chunks[2]);
}

/// Handle a key event on the mount-subvolume screen. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    match key.code {
        KeyCode::Esc => Some(Message::GoBack),

        KeyCode::Enter => {
            // Always dispatch — update() validates the path and shows an error if invalid.
            Some(Message::MountSubmit)
        }

        // Tab toggles compression on/off.
        KeyCode::Tab => Some(Message::MountToggleCompress),

        KeyCode::Backspace => {
            let mut new_input = state.mount_input.clone();
            new_input.pop();
            Some(Message::MountInputChanged(new_input))
        }

        KeyCode::Char(c) if !c.is_whitespace() => {
            let new_input = format!("{}{c}", state.mount_input);
            Some(Message::MountInputChanged(new_input))
        }

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Content rendering
// ---------------------------------------------------------------------------

fn render_content(state: &AppState, frame: &mut Frame, area: Rect) {
    let block = Block::default()
        .title(" Mount Subvolume ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(60, 140, 200)));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let sv = state
        .selected_fs()
        .and_then(|fs| fs.subvolumes.get(state.selected_sv_idx));

    match sv {
        Some(sv) => {
            let fs_device = state
                .selected_fs()
                .map(|fs| fs.device_path.as_str())
                .unwrap_or("unknown");
            render_mount_dialog(
                frame,
                inner,
                &sv.name,
                &sv.path,
                fs_device,
                &state.mount_input,
                state.mount_compress,
            );
        }
        None => {
            frame.render_widget(
                Paragraph::new(" No subvolume selected. Press Esc to go back.")
                    .style(Style::default().fg(Color::Rgb(200, 200, 200))),
                inner,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mount_dialog(
    frame: &mut Frame,
    area: Rect,
    subvol_name: &str,
    subvol_path: &str,
    fs_device: &str,
    mount_input: &str,
    compress: bool,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // section header
            Constraint::Length(1), // blank
            Constraint::Length(1), // subvol name
            Constraint::Length(1), // subvol path
            Constraint::Length(1), // filesystem
            Constraint::Length(1), // blank
            Constraint::Length(1), // mount point label
            Constraint::Length(1), // mount point input
            Constraint::Length(1), // blank
            Constraint::Length(1), // compression label
            Constraint::Length(1), // blank
            Constraint::Length(1), // validation hint
            Constraint::Min(0),
        ])
        .split(area);

    // Section header.
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " Mount an unmounted subvolume",
            Style::default()
                .fg(Color::Rgb(100, 180, 240))
                .add_modifier(Modifier::BOLD),
        ))),
        chunks[0],
    );

    // Subvolume name.
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Name:           ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                subvol_name,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        chunks[2],
    );

    // Subvolume path.
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Path:           ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(subvol_path, Style::default().fg(Color::Rgb(200, 200, 200))),
        ])),
        chunks[3],
    );

    // Filesystem device.
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Filesystem:     ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(fs_device, Style::default().fg(Color::Rgb(200, 200, 200))),
        ])),
        chunks[4],
    );

    // Mount point label.
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "  Mount point (absolute path): ",
            Style::default().fg(Color::Rgb(200, 200, 200)),
        ))),
        chunks[6],
    );

    // Mount point input with cursor.
    let path_valid = mount_input.starts_with('/');
    let input_color = if mount_input.is_empty() {
        Color::Rgb(140, 140, 140) // dim placeholder
    } else if path_valid {
        Color::Rgb(80, 200, 120) // green — valid absolute path
    } else {
        Color::Rgb(220, 80, 80) // red — not absolute
    };
    let display_text = if mount_input.is_empty() {
        "\u{258F}".to_owned() // thin block cursor placeholder
    } else {
        format!("{mount_input}\u{258F}")
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  > ", Style::default().fg(Color::Rgb(160, 160, 160))),
            Span::styled(
                display_text,
                Style::default()
                    .fg(input_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        chunks[7],
    );

    // Compression toggle.
    let (compress_label, compress_color) = if compress {
        ("y  (zstd:3)", Color::Rgb(80, 200, 120))
    } else {
        ("n  (none)", Color::Rgb(160, 160, 160))
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Compression:    ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                compress_label,
                Style::default()
                    .fg(compress_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  [Tab to toggle]",
                Style::default().fg(Color::Rgb(100, 100, 100)),
            ),
        ])),
        chunks[9],
    );

    // Validation hint / submit instruction.
    let hint = if mount_input.is_empty() {
        Span::styled(
            "  Enter an absolute path, then press Enter.",
            Style::default().fg(Color::Rgb(120, 120, 120)),
        )
    } else if path_valid {
        Span::styled(
            "  \u{2713} Path is valid — press Enter to mount.",
            Style::default()
                .fg(Color::Rgb(80, 200, 120))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            "  Path must start with '/' (absolute).",
            Style::default().fg(Color::Rgb(220, 80, 80)),
        )
    };
    frame.render_widget(Paragraph::new(Line::from(hint)), chunks[11]);
}

// ---------------------------------------------------------------------------
// Help bar
// ---------------------------------------------------------------------------

fn render_help_bar(frame: &mut Frame, area: Rect) {
    let keys: &[(&str, &str)] = &[
        (" Enter ", "mount"),
        (" Tab ", "toggle compression"),
        (" Esc ", "cancel"),
    ];
    let mut spans: Vec<Span> = Vec::new();
    for (key, desc) in keys {
        spans.push(Span::styled(
            *key,
            Style::default().bg(Color::Rgb(80, 80, 80)).fg(Color::White),
        ));
        spans.push(Span::styled(
            format!(" {desc}  "),
            Style::default().fg(Color::Rgb(120, 120, 120)),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppState, Message};
    use crate::config::AppConfig;
    use std::path::PathBuf;

    fn make_state() -> AppState {
        AppState::new(AppConfig {
            fstab_path: PathBuf::from("/etc/fstab"),
            tick_rate_ms: 250,
            cmd_timeout_secs: 30,
            compsize_timeout_secs: 120,
            scrub_poll_secs: 2,
            username: "test".to_owned(),
            home_dir: PathBuf::from("/home/test"),
            min_btrfs_version: (6, 1),
        })
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    // -----------------------------------------------------------------------
    // Esc always returns GoBack
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_esc_returns_go_back() {
        let state = make_state();
        let msg = handle_key(&state, key(KeyCode::Esc));
        assert!(matches!(msg, Some(Message::GoBack)));
    }

    // -----------------------------------------------------------------------
    // Enter dispatches MountSubmit
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_enter_dispatches_mount_submit() {
        let mut state = make_state();
        state.mount_input = "/mnt/home".to_owned();
        let msg = handle_key(&state, key(KeyCode::Enter));
        assert!(matches!(msg, Some(Message::MountSubmit)));
    }

    #[test]
    fn test_mount_enter_with_empty_input_dispatches_mount_submit() {
        // Validation happens in update(), not in handle_key.
        let state = make_state();
        let msg = handle_key(&state, key(KeyCode::Enter));
        assert!(matches!(msg, Some(Message::MountSubmit)));
    }

    // -----------------------------------------------------------------------
    // Character input appends to mount_input
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_char_input_appends() {
        let mut state = make_state();
        state.mount_input = "/mnt".to_owned();
        let msg = handle_key(&state, key(KeyCode::Char('/')));
        assert!(
            matches!(msg, Some(Message::MountInputChanged(s)) if s == "/mnt/"),
            "expected MountInputChanged(/mnt/)"
        );
    }

    // -----------------------------------------------------------------------
    // Backspace truncates mount_input
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_backspace_removes_last_char() {
        let mut state = make_state();
        state.mount_input = "/mnt/home".to_owned();
        let msg = handle_key(&state, key(KeyCode::Backspace));
        assert!(
            matches!(msg, Some(Message::MountInputChanged(s)) if s == "/mnt/hom"),
            "expected MountInputChanged(/mnt/hom)"
        );
    }

    // -----------------------------------------------------------------------
    // Tab toggles compression
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_tab_toggles_compress() {
        let state = make_state();
        let msg = handle_key(&state, key(KeyCode::Tab));
        assert!(matches!(msg, Some(Message::MountToggleCompress)));
    }

    #[test]
    fn test_mount_y_goes_to_path_input() {
        let state = make_state();
        let msg = handle_key(&state, key(KeyCode::Char('y')));
        assert!(matches!(msg, Some(Message::MountInputChanged(_))));
    }

    // -----------------------------------------------------------------------
    // Ctrl modifier is ignored
    // -----------------------------------------------------------------------

    #[test]
    fn test_mount_ctrl_modifier_returns_none() {
        let state = make_state();
        let k = KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL);
        assert!(handle_key(&state, k).is_none());
    }
}
