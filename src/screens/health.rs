//! Health screen (FR-7): filesystem scrub status and device error counters.
//!
//! Layout (vertical):
//!   - Title block
//!   - Scrub status panel
//!   - Device stats panel
//!   - Status bar
//!   - Help bar

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use crate::app::{AppState, Message};
use crate::model::{DeviceStats, ScrubInfo, ScrubStatus};
use crate::screens::dashboard::format_bytes;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Render the health screen into `area`.
pub fn render(state: &AppState, frame: &mut Frame, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8), // scrub status panel
            Constraint::Min(5),    // device stats panel
            Constraint::Length(1), // status / error bar
            Constraint::Length(1), // help bar
        ])
        .split(area);

    let fs_uuid = state.selected_fs().map(|fs| fs.uuid.as_str()).unwrap_or("");

    let scrub = if fs_uuid.is_empty() {
        None
    } else {
        state.scrub_info.get(fs_uuid)
    };

    let dev_stats = if fs_uuid.is_empty() {
        None
    } else {
        state.device_stats.get(fs_uuid)
    };

    render_scrub_panel(state, frame, chunks[0], scrub);
    render_device_stats_panel(frame, chunks[1], dev_stats);
    super::render_status_bar(state, frame, chunks[2]);
    render_help_bar(frame, chunks[3]);
}

/// Handle a key event on the health screen. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    match key.code {
        KeyCode::Char('s') | KeyCode::Char('S') => {
            // Start a scrub on the selected filesystem.
            state.selected_fs().map(|fs| Message::StartScrub {
                mount_point: fs.any_mount_point.clone(),
                fs_uuid: fs.uuid.clone(),
            })
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            // Refresh scrub status and device stats for the selected filesystem.
            state.selected_fs().map(|fs| Message::RefreshHealth {
                mount_point: fs.any_mount_point.clone(),
                fs_uuid: fs.uuid.clone(),
            })
        }
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => Some(Message::GoBack),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Scrub panel
// ---------------------------------------------------------------------------

fn render_scrub_panel(state: &AppState, frame: &mut Frame, area: Rect, info: Option<&ScrubInfo>) {
    let fs_label = state
        .selected_fs()
        .map(|fs| format!(" Scrub — {} ", fs.label))
        .unwrap_or_else(|| " Scrub ".to_owned());

    let block = Block::default()
        .title(fs_label)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(100, 160, 220)));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let content = match info {
        None => {
            let line = if state.loading {
                Line::from(Span::styled(
                    " Loading scrub status…",
                    Style::default().fg(Color::Rgb(180, 180, 60)),
                ))
            } else {
                Line::from(Span::styled(
                    " No scrub data — press r to refresh",
                    Style::default().fg(Color::Rgb(120, 120, 120)),
                ))
            };
            frame.render_widget(Paragraph::new(vec![line]), inner);
            return;
        }
        Some(info) => info,
    };

    // Build a 2-column key/value display.
    let (status_str, status_color) = scrub_status_display(&content.status);
    let bytes_str = format_bytes(content.total_bytes_scrubbed);
    let errors_str = content.errors.to_string();
    let rate_str = content
        .rate_bytes_per_sec
        .map(|r| format!("{}/s", format_bytes(r)))
        .unwrap_or_else(|| "-".to_owned());
    let started_str = content.started.as_deref().unwrap_or("-").to_owned();
    let finished_str = content.finished.as_deref().unwrap_or("-").to_owned();
    let duration_str = content
        .duration_secs
        .map(format_duration)
        .unwrap_or_else(|| "-".to_owned());

    let error_color = if content.errors > 0 {
        Color::Rgb(220, 60, 60)
    } else {
        Color::Rgb(80, 200, 120)
    };

    let rows = [
        ("Status", status_str, status_color),
        ("Started", started_str, Color::White),
        ("Finished", finished_str, Color::White),
        ("Duration", duration_str, Color::White),
        ("Bytes scrubbed", bytes_str, Color::White),
        ("Errors", errors_str, error_color),
        ("Rate", rate_str, Color::White),
    ];

    let label_style = Style::default()
        .fg(Color::Rgb(160, 160, 160))
        .add_modifier(Modifier::BOLD);

    let lines: Vec<Line> = rows
        .iter()
        .map(|(label, value, color)| {
            Line::from(vec![
                Span::styled(format!("  {label:<16}"), label_style),
                Span::styled(value.clone(), Style::default().fg(*color)),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------------------
// Device stats panel
// ---------------------------------------------------------------------------

fn render_device_stats_panel(frame: &mut Frame, area: Rect, stats: Option<&DeviceStats>) {
    let block = Block::default()
        .title(" Device Errors ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(100, 160, 220)));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let stats = match stats {
        None => {
            let line = Line::from(Span::styled(
                " No device stats — press r to refresh",
                Style::default().fg(Color::Rgb(120, 120, 120)),
            ));
            frame.render_widget(Paragraph::new(vec![line]), inner);
            return;
        }
        Some(s) => s,
    };

    let header_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);

    let header = Row::new(vec![
        Cell::from("Device"),
        Cell::from("Write I/O"),
        Cell::from("Read I/O"),
        Cell::from("Flush"),
        Cell::from("Corruption"),
        Cell::from("Generation"),
    ])
    .style(header_style);

    let has_errors = stats.write_io_errs > 0
        || stats.read_io_errs > 0
        || stats.flush_io_errs > 0
        || stats.corruption_errs > 0
        || stats.generation_errs > 0;

    // Color cells red if nonzero, green if all clean.
    let err_cell = |n: u64| -> Cell {
        let color = if n > 0 {
            Color::Rgb(220, 60, 60)
        } else {
            Color::Rgb(80, 200, 120)
        };
        Cell::from(n.to_string()).style(Style::default().fg(color))
    };

    let device_color = if has_errors {
        Color::Rgb(220, 60, 60)
    } else {
        Color::Rgb(80, 200, 120)
    };

    let row = Row::new(vec![
        Cell::from(stats.device.clone()).style(Style::default().fg(device_color)),
        err_cell(stats.write_io_errs),
        err_cell(stats.read_io_errs),
        err_cell(stats.flush_io_errs),
        err_cell(stats.corruption_errs),
        err_cell(stats.generation_errs),
    ]);

    let widths = [
        Constraint::Min(20),    // Device
        Constraint::Length(10), // Write I/O
        Constraint::Length(10), // Read I/O
        Constraint::Length(8),  // Flush
        Constraint::Length(12), // Corruption
        Constraint::Length(12), // Generation
    ];

    let table = Table::new(vec![row], widths).header(header);
    frame.render_widget(table, inner);
}

// ---------------------------------------------------------------------------
// Help bar
// ---------------------------------------------------------------------------

fn render_help_bar(frame: &mut Frame, area: Rect) {
    let keys: &[(&str, &str)] = &[
        (" s ", "start scrub"),
        (" r ", "refresh"),
        (" Esc ", "back"),
    ];

    let mut spans: Vec<Span> = Vec::new();
    for (key, desc) in keys {
        spans.push(Span::styled(
            *key,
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

/// Return a display string and color for a `ScrubStatus` variant.
fn scrub_status_display(status: &ScrubStatus) -> (String, Color) {
    match status {
        ScrubStatus::Idle => ("Idle".to_owned(), Color::Rgb(120, 120, 120)),
        ScrubStatus::Running => ("Running".to_owned(), Color::Rgb(180, 180, 60)),
        ScrubStatus::Finished => ("Finished".to_owned(), Color::Rgb(80, 200, 120)),
        ScrubStatus::Aborted => ("Aborted".to_owned(), Color::Rgb(220, 60, 60)),
        ScrubStatus::Unknown(s) => (format!("Unknown ({s})"), Color::Rgb(180, 120, 60)),
    }
}

/// Format a duration in seconds as `Xh Ym Zs` (or just `Ym Zs` / `Zs` for short durations).
fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m}m {s}s")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}
