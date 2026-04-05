//! Unmount-subvolume screen (FR-4): confirmation dialog before unmounting a subvolume.
//!
//! "Unmount" means:
//!   - Unmount the subvolume
//!   - Comment-out its fstab entry
//!
//! Data remains on disk. The user sees the subvolume name, mount point, and current
//! usage, then confirms with Enter or cancels with Esc.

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

/// Render the unmount-subvolume confirmation screen into `area`.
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

/// Handle a key event on the unmount-subvolume screen. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    // Only respond to keys when a ConfirmAction::UnmountSubvolume is pending.
    let Some(ConfirmAction::UnmountSubvolume { .. }) = &state.confirm_action else {
        // Fall through to GoBack for Esc, otherwise consume nothing.
        if key.code == KeyCode::Esc {
            return Some(Message::GoBack);
        }
        return None;
    };

    match key.code {
        KeyCode::Enter => Some(Message::Confirm(true)),
        KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => Some(Message::Confirm(false)),
        KeyCode::Char('y') | KeyCode::Char('Y') => Some(Message::Confirm(true)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Content rendering
// ---------------------------------------------------------------------------

fn render_content(state: &AppState, frame: &mut Frame, area: Rect) {
    let block = Block::default()
        .title(" Unmount Subvolume ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match &state.confirm_action {
        Some(ConfirmAction::UnmountSubvolume {
            subvol_name,
            mount_point,
            usage_bytes,
            ..
        }) => {
            render_confirm_dialog(frame, inner, subvol_name, mount_point, *usage_bytes);
        }
        _ => {
            // No pending action — show the selected subvolume details as a pre-confirmation view.
            render_subvol_details(state, frame, inner);
        }
    }
}

fn render_confirm_dialog(
    frame: &mut Frame,
    area: Rect,
    subvol_name: &str,
    mount_point: &std::path::Path,
    usage_bytes: u64,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // info header
            Constraint::Length(1), // blank
            Constraint::Length(1), // name
            Constraint::Length(1), // mount
            Constraint::Length(1), // usage
            Constraint::Length(1), // blank
            Constraint::Length(2), // operations list
            Constraint::Length(1), // blank
            Constraint::Length(1), // prompt
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " This will unmount the subvolume and remove it from fstab. Data remains on disk.",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ))),
        chunks[0],
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Name:         ",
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
                "  Mount point:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                mount_point.to_string_lossy().as_ref(),
                Style::default().fg(Color::White),
            ),
        ])),
        chunks[3],
    );

    let usage_str = if usage_bytes > 0 {
        format_bytes(usage_bytes)
    } else {
        "—".to_owned()
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Usage:        ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(usage_str, Style::default().fg(Color::White)),
        ])),
        chunks[4],
    );

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "  This will:",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            )),
            Line::from(Span::styled(
                "    1. Unmount the subvolume   2. Comment out its fstab entry",
                Style::default().fg(Color::Rgb(230, 160, 0)),
            )),
        ]),
        chunks[6],
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " Confirm? ",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "[Enter/Y]",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" yes  ", Style::default().fg(Color::Rgb(160, 160, 160))),
            Span::styled("[Esc/N]", Style::default().fg(Color::Green)),
            Span::styled(
                " no — cancel",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
        ])),
        chunks[8],
    );
}

fn render_subvol_details(state: &AppState, frame: &mut Frame, area: Rect) {
    let Some(fs) = state.selected_fs() else {
        frame.render_widget(
            Paragraph::new(" No filesystem selected. Press Esc to go back.")
                .style(Style::default().fg(Color::Rgb(200, 200, 200))),
            area,
        );
        return;
    };

    let Some(sv) = fs.subvolumes.get(state.selected_sv_idx) else {
        frame.render_widget(
            Paragraph::new(" No subvolume selected. Press Esc to go back.")
                .style(Style::default().fg(Color::Rgb(200, 200, 200))),
            area,
        );
        return;
    };

    let mount_str = sv
        .mount_point
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "not mounted".to_owned());

    let usage_str = if sv.quota.referenced > 0 {
        format_bytes(sv.quota.referenced)
    } else {
        "—".to_owned()
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Selected subvolume:")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Name:         ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                &sv.name,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        chunks[1],
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Mount point:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(mount_str, Style::default().fg(Color::White)),
        ])),
        chunks[2],
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "  Usage:        ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(usage_str, Style::default().fg(Color::White)),
        ])),
        chunks[3],
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " Press Enter to unmount or Esc to cancel.",
            Style::default().fg(Color::Rgb(160, 200, 160)),
        ))),
        chunks[4],
    );
}

// ---------------------------------------------------------------------------
// Status and help bars
// ---------------------------------------------------------------------------

fn render_help_bar(frame: &mut Frame, area: Rect) {
    let keys: &[(&str, &str)] = &[(" Enter/Y ", "confirm unmount"), (" Esc/N ", "cancel")];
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

    fn unmount_action() -> ConfirmAction {
        ConfirmAction::UnmountSubvolume {
            fs_uuid: "uuid-x".to_owned(),
            subvol_name: "@home".to_owned(),
            mount_point: PathBuf::from("/home"),
            usage_bytes: 1024 * 1024 * 1024,
        }
    }

    fn key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    // -----------------------------------------------------------------------
    // With a pending UnmountSubvolume action
    // -----------------------------------------------------------------------

    #[test]
    fn test_unmount_subvol_handle_key_enter_with_action_confirms_true() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Enter));
        assert!(matches!(msg, Some(Message::Confirm(true))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_y_with_action_confirms_true() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('y')));
        assert!(matches!(msg, Some(Message::Confirm(true))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_uppercase_y_with_action_confirms_true() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('Y')));
        assert!(matches!(msg, Some(Message::Confirm(true))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_esc_with_action_confirms_false() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Esc));
        assert!(matches!(msg, Some(Message::Confirm(false))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_n_with_action_confirms_false() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('n')));
        assert!(matches!(msg, Some(Message::Confirm(false))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_uppercase_n_with_action_confirms_false() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('N')));
        assert!(matches!(msg, Some(Message::Confirm(false))));
    }

    #[test]
    fn test_unmount_subvol_handle_key_other_key_with_action_returns_none() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        // 'r' has no binding on this screen.
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('r')));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Without a pending UnmountSubvolume action
    // -----------------------------------------------------------------------

    #[test]
    fn test_unmount_subvol_handle_key_esc_without_action_returns_go_back() {
        let state = make_state(); // confirm_action is None
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Esc));
        assert!(matches!(msg, Some(Message::GoBack)));
    }

    #[test]
    fn test_unmount_subvol_handle_key_enter_without_action_returns_none() {
        let state = make_state();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Enter));
        assert!(msg.is_none());
    }

    #[test]
    fn test_unmount_subvol_handle_key_ctrl_modifier_returns_none() {
        let mut state = make_state();
        state.confirm_action = Some(unmount_action());
        let k = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('y'),
            crossterm::event::KeyModifiers::CONTROL,
        );
        assert!(handle_key(&state, k).is_none());
    }
}
