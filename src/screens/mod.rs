//! Screen routing: the [`Screen`] enum and dispatch to per-screen render/key handlers.

use crossterm::event::KeyEvent;
use ratatui::{layout::Rect, Frame};

use crate::app::{AppState, Message};

pub mod dashboard;

/// All screens in the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)] // Non-dashboard variants are implemented in Phases 2–5.
pub enum Screen {
    #[default]
    Dashboard,
    ChangeQuota,
    CreateSubvolume,
    RemoveSubvolume,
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
        // All other screens are implemented in later phases.
        _ => render_placeholder(state.active_screen, frame, area),
    }
}

/// Dispatch a key event to the active screen.
///
/// Returns `Some(Message)` if the key was consumed by the screen.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    match state.active_screen {
        Screen::Dashboard => dashboard::handle_key(state, key),
        _ => None,
    }
}

fn render_placeholder(screen: Screen, frame: &mut Frame, area: Rect) {
    use ratatui::widgets::Paragraph;
    let name = match screen {
        Screen::ChangeQuota => "Change Quota",
        Screen::CreateSubvolume => "Create Subvolume",
        Screen::RemoveSubvolume => "Remove Subvolume",
        Screen::Snapshots => "Snapshots",
        Screen::Compression => "Compression Stats",
        Screen::Health => "Health",
        Screen::Dashboard => unreachable!("dashboard handled above"),
    };
    let text = format!("{name} screen — coming in a later phase");
    frame.render_widget(Paragraph::new(text), area);
}
