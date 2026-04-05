//! Purge-subvolume screen: type-name confirmation before permanent deletion.
//!
//! The user must type the exact subvolume name to unlock the Enter key.
//! The typed text turns green when it matches and stays red while it does not.
//! Esc cancels without any destructive action.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::app::{AppState, ConfirmAction, Message};
use crate::screens::dashboard::format_bytes;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Render the purge-subvolume confirmation screen into `area`.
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

/// Handle a key event on the purge-subvolume screen. Returns `Some(Message)` if consumed.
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
            // Only dispatch if the typed name matches exactly.
            let name_matches = matches!(
                &state.confirm_action,
                Some(ConfirmAction::PurgeSubvolume { subvol_name, .. })
                    if *subvol_name == state.purge_input
            );
            if name_matches {
                Some(Message::PurgeSubmit)
            } else {
                // Typed name does not match — do nothing; the visual feedback is enough.
                None
            }
        }
        KeyCode::Backspace => {
            let mut new_input = state.purge_input.clone();
            new_input.pop();
            Some(Message::PurgeInputChanged(new_input))
        }
        KeyCode::Char(c) => {
            let new_input = format!("{}{c}", state.purge_input);
            Some(Message::PurgeInputChanged(new_input))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Content rendering
// ---------------------------------------------------------------------------

fn render_content(state: &AppState, frame: &mut Frame, area: Rect) {
    let block = Block::default()
        .title(" Purge Subvolume ")
        .borders(Borders::ALL)
        // Red border signals a destructive operation.
        .border_style(Style::default().fg(Color::Rgb(200, 60, 60)));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match &state.confirm_action {
        Some(ConfirmAction::PurgeSubvolume {
            subvol_name,
            any_mount_point,
            usage_bytes,
            fs_device,
            ..
        }) => {
            render_purge_dialog(
                frame,
                inner,
                subvol_name,
                &any_mount_point.to_string_lossy(),
                fs_device,
                *usage_bytes,
                &state.purge_input,
            );
        }
        _ => {
            frame.render_widget(
                Paragraph::new(" No subvolume selected for purge. Press Esc to go back.")
                    .style(Style::default().fg(Color::Rgb(200, 200, 200))),
                inner,
            );
        }
    }
}

fn render_purge_dialog(
    frame: &mut Frame,
    area: Rect,
    subvol_name: &str,
    any_mount_point: &str,
    fs_device: &str,
    usage_bytes: u64,
    typed_input: &str,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // warning header
            Constraint::Length(1), // blank
            Constraint::Length(1), // name
            Constraint::Length(1), // fs device
            Constraint::Length(1), // usage
            Constraint::Length(1), // blank
            Constraint::Length(1), // confirmation prompt label
            Constraint::Length(1), // text input
            Constraint::Length(1), // blank
            Constraint::Length(1), // match hint
            Constraint::Min(0),
        ])
        .split(area);

    // Warning header — two lines.
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                " \u{26A0}  This will PERMANENTLY DELETE the subvolume and ALL its data.",
                Style::default()
                    .fg(Color::Rgb(240, 80, 80))
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "    This cannot be undone.",
                Style::default()
                    .fg(Color::Rgb(240, 80, 80))
                    .add_modifier(Modifier::BOLD),
            )),
        ]),
        chunks[0],
    );

    // Subvolume details.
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

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Filesystem:     ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                format!("{fs_device}  (mounted at {any_mount_point})"),
                Style::default().fg(Color::Rgb(200, 200, 200)),
            ),
        ])),
        chunks[3],
    );

    let usage_str = if usage_bytes > 0 {
        format_bytes(usage_bytes)
    } else {
        "\u{2014}".to_owned() // —
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Usage:          ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(usage_str, Style::default().fg(Color::Rgb(200, 200, 200))),
        ])),
        chunks[4],
    );

    // Confirmation prompt.
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "  Type the subvolume name to confirm: ",
            Style::default().fg(Color::Rgb(200, 200, 200)),
        ))),
        chunks[6],
    );

    // Text input with color feedback: green when matching, red when not.
    let input_matches = typed_input == subvol_name;
    let input_color = if input_matches {
        Color::Rgb(80, 200, 120) // green — match
    } else {
        Color::Rgb(220, 80, 80) // red — no match yet
    };
    let cursor = if input_matches { "" } else { "\u{258F}" }; // thin block cursor
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  > ", Style::default().fg(Color::Rgb(160, 160, 160))),
            Span::styled(
                format!("{typed_input}{cursor}"),
                Style::default()
                    .fg(input_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        chunks[7],
    );

    // Hint line.
    let hint = if input_matches {
        Span::styled(
            "  \u{2713} Name matches — press Enter to permanently purge.",
            Style::default()
                .fg(Color::Rgb(80, 200, 120))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!("  Type '{subvol_name}' exactly, then press Enter."),
            Style::default().fg(Color::Rgb(160, 160, 160)),
        )
    };
    frame.render_widget(Paragraph::new(Line::from(hint)), chunks[9]);
}

// ---------------------------------------------------------------------------
// Help bar
// ---------------------------------------------------------------------------

fn render_help_bar(frame: &mut Frame, area: Rect) {
    let keys: &[(&str, &str)] = &[
        (" Enter ", "purge (when name matches)"),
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
    use crate::app::{AppState, ConfirmAction, Message};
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

    fn purge_action(name: &str) -> ConfirmAction {
        ConfirmAction::PurgeSubvolume {
            subvol_id: 256,
            subvol_name: name.to_owned(),
            any_mount_point: PathBuf::from("/mnt"),
            usage_bytes: 1024 * 1024 * 100,
            fs_device: "/dev/sda1".to_owned(),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    // -----------------------------------------------------------------------
    // Esc always returns GoBack
    // -----------------------------------------------------------------------

    #[test]
    fn test_purge_esc_without_action_returns_go_back() {
        let state = make_state();
        let msg = handle_key(&state, key(KeyCode::Esc));
        assert!(matches!(msg, Some(Message::GoBack)));
    }

    #[test]
    fn test_purge_esc_with_action_returns_go_back() {
        let mut state = make_state();
        state.confirm_action = Some(purge_action("@dev"));
        let msg = handle_key(&state, key(KeyCode::Esc));
        assert!(matches!(msg, Some(Message::GoBack)));
    }

    // -----------------------------------------------------------------------
    // Enter only submits when input matches
    // -----------------------------------------------------------------------

    #[test]
    fn test_purge_enter_with_matching_input_returns_purge_submit() {
        let mut state = make_state();
        state.confirm_action = Some(purge_action("@dev"));
        state.purge_input = "@dev".to_owned();
        let msg = handle_key(&state, key(KeyCode::Enter));
        assert!(matches!(msg, Some(Message::PurgeSubmit)));
    }

    #[test]
    fn test_purge_enter_with_wrong_input_returns_none() {
        let mut state = make_state();
        state.confirm_action = Some(purge_action("@dev"));
        state.purge_input = "@DE".to_owned(); // wrong case — must match exactly
        let msg = handle_key(&state, key(KeyCode::Enter));
        assert!(
            msg.is_none(),
            "enter with wrong name must not dispatch PurgeSubmit"
        );
    }

    #[test]
    fn test_purge_enter_with_empty_input_returns_none() {
        let mut state = make_state();
        state.confirm_action = Some(purge_action("@dev"));
        state.purge_input = String::new();
        let msg = handle_key(&state, key(KeyCode::Enter));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Character input appends to purge_input
    // -----------------------------------------------------------------------

    #[test]
    fn test_purge_char_input_appends() {
        let mut state = make_state();
        state.purge_input = "@".to_owned();
        let msg = handle_key(&state, key(KeyCode::Char('d')));
        assert!(
            matches!(msg, Some(Message::PurgeInputChanged(s)) if s == "@d"),
            "expected PurgeInputChanged(@d)"
        );
    }

    // -----------------------------------------------------------------------
    // Backspace truncates purge_input
    // -----------------------------------------------------------------------

    #[test]
    fn test_purge_backspace_removes_last_char() {
        let mut state = make_state();
        state.purge_input = "@de".to_owned();
        let msg = handle_key(&state, key(KeyCode::Backspace));
        assert!(
            matches!(msg, Some(Message::PurgeInputChanged(s)) if s == "@d"),
            "expected PurgeInputChanged(@d)"
        );
    }

    #[test]
    fn test_purge_backspace_on_empty_input_stays_empty() {
        let mut state = make_state();
        state.purge_input = String::new();
        let msg = handle_key(&state, key(KeyCode::Backspace));
        assert!(
            matches!(msg, Some(Message::PurgeInputChanged(s)) if s.is_empty()),
            "expected PurgeInputChanged(\"\")"
        );
    }

    // -----------------------------------------------------------------------
    // Ctrl modifier is ignored
    // -----------------------------------------------------------------------

    #[test]
    fn test_purge_ctrl_modifier_returns_none() {
        let mut state = make_state();
        state.confirm_action = Some(purge_action("@dev"));
        state.purge_input = "@dev".to_owned();
        let k = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(handle_key(&state, k).is_none());
    }
}
