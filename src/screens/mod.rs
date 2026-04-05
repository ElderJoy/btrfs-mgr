//! Screen routing: the [`Screen`] enum and dispatch to per-screen render/key handlers.

use crossterm::event::KeyEvent;
use ratatui::{layout::Rect, Frame};

use crate::app::{AppState, Message};

pub mod change_quota;
pub mod create_subvol;
pub mod dashboard;
pub mod health;
pub mod mount_subvol;
pub mod purge_subvol;
pub mod unmount_subvol;

/// All screens in the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)] // Non-dashboard variants are implemented in Phases 2–5.
pub enum Screen {
    #[default]
    Dashboard,
    ChangeQuota,
    CreateSubvolume,
    UnmountSubvolume,
    /// Permanently delete an unmounted subvolume (type-name confirmation). Implemented in Phase 3.
    PurgeSubvolume,
    /// Mount an unmounted subvolume at a new or restored mount point. Implemented in Phase 4.
    MountSubvolume,
    Snapshots,
    Compression,
    Health,
}

/// Dispatch rendering to the active screen.
///
/// Each screen module exposes free functions `render` and `handle_key`
/// that match this calling convention.
pub fn render(state: &AppState, frame: &mut Frame, area: Rect) {
    match state.active_screen {
        Screen::Dashboard => dashboard::render(state, frame, area),
        Screen::ChangeQuota => change_quota::render(state, frame, area),
        Screen::CreateSubvolume => create_subvol::render(state, frame, area),
        Screen::UnmountSubvolume => unmount_subvol::render(state, frame, area),
        Screen::PurgeSubvolume => purge_subvol::render(state, frame, area),
        Screen::MountSubvolume => mount_subvol::render(state, frame, area),
        Screen::Health => health::render(state, frame, area),
        // Remaining screens are implemented in later phases.
        _ => render_placeholder(state.active_screen, frame, area),
    }
}

/// Dispatch a key event to the active screen.
///
/// Returns `Some(Message)` if the key was consumed by the screen.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    match state.active_screen {
        Screen::Dashboard => dashboard::handle_key(state, key),
        Screen::ChangeQuota => change_quota::handle_key(state, key),
        Screen::CreateSubvolume => create_subvol::handle_key(state, key),
        Screen::UnmountSubvolume => unmount_subvol::handle_key(state, key),
        Screen::PurgeSubvolume => purge_subvol::handle_key(state, key),
        Screen::MountSubvolume => mount_subvol::handle_key(state, key),
        Screen::Health => health::handle_key(state, key),
        _ => None,
    }
}

/// Shared status bar: shows error (red) or status (yellow) message from AppState.
pub fn render_status_bar(state: &AppState, frame: &mut Frame, area: Rect) {
    use ratatui::{
        style::{Color, Modifier, Style},
        text::{Line, Span},
        widgets::Paragraph,
    };

    let (text, style) = if let Some(err) = &state.error_message {
        let spans = vec![
            Span::styled(
                " ERROR ",
                Style::default()
                    .bg(Color::Red)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(err.as_str(), Style::default().fg(Color::Red)),
        ];
        (Line::from(spans), Style::default())
    } else if let Some(status) = &state.status_message {
        let spans = vec![
            Span::styled(" ● ", Style::default().fg(Color::Yellow)),
            Span::styled(status.as_str(), Style::default().fg(Color::Yellow)),
        ];
        (Line::from(spans), Style::default())
    } else {
        (Line::from(""), Style::default())
    };

    frame.render_widget(Paragraph::new(text).style(style), area);
}

fn render_placeholder(screen: Screen, frame: &mut Frame, area: Rect) {
    use ratatui::widgets::Paragraph;
    let name = match screen {
        Screen::Snapshots => "Snapshots",
        Screen::Compression => "Compression Stats",
        Screen::Dashboard
        | Screen::ChangeQuota
        | Screen::CreateSubvolume
        | Screen::UnmountSubvolume
        | Screen::PurgeSubvolume
        | Screen::MountSubvolume
        | Screen::Health => {
            unreachable!("screen {screen:?} has a dedicated renderer")
        }
    };
    let text = format!("{name} screen — coming in a later phase");
    frame.render_widget(Paragraph::new(text), area);
}
