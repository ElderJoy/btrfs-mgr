//! Create-subvolume screen (FR-3): multi-step wizard for creating a new btrfs subvolume.
//!
//! Wizard steps:
//!   1. Name         — enter the subvolume name (e.g. `@photos`)
//!   2. MountPoint   — enter the desired mount point (e.g. `/home/user/photos`)
//!   3. Quota        — optional quota limit (human-readable size or empty for none)
//!   4. TargetFilesystem — select which filesystem to create the subvolume on
//!   5. Compression  — enable/disable compression (default inherited from filesystem)
//!   6. Confirm      — review all choices, press Enter to submit or Esc to go back

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::app::{AppState, CreateWizardStep, Message};
use crate::screens::change_quota::parse_size;
use crate::screens::dashboard::format_bytes;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Render the create-subvolume wizard into `area`.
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
    render_status_bar(state, frame, chunks[1]);
    render_help_bar(state, frame, chunks[2]);
}

/// Handle a key event in the wizard. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    match key.code {
        KeyCode::Esc => Some(Message::WizardBack),

        KeyCode::Enter => Some(Message::WizardNext),

        KeyCode::Backspace => {
            let mut wiz = state.create_wizard.clone();
            match wiz.step {
                CreateWizardStep::Name => {
                    wiz.name.pop();
                }
                CreateWizardStep::MountPoint => {
                    wiz.mount_point.pop();
                }
                CreateWizardStep::Quota => {
                    wiz.quota.pop();
                }
                CreateWizardStep::TargetFilesystem
                | CreateWizardStep::Compression
                | CreateWizardStep::Confirm => {
                    return None;
                }
            }
            Some(Message::WizardInput(wiz))
        }

        KeyCode::Char(c) => {
            let mut wiz = state.create_wizard.clone();
            match wiz.step {
                CreateWizardStep::Name => {
                    // Subvolume names may contain alphanumeric chars, @, -, _, .
                    if c.is_alphanumeric() || matches!(c, '@' | '-' | '_' | '.') {
                        wiz.name.push(c);
                        Some(Message::WizardInput(wiz))
                    } else {
                        None
                    }
                }
                CreateWizardStep::MountPoint => {
                    // Mount points: printable, no space
                    if !c.is_whitespace() {
                        wiz.mount_point.push(c);
                        Some(Message::WizardInput(wiz))
                    } else {
                        None
                    }
                }
                CreateWizardStep::Quota => {
                    if c.is_ascii_digit()
                        || matches!(c, '.' | 'k' | 'K' | 'm' | 'M' | 'g' | 'G' | 't' | 'T')
                    {
                        wiz.quota.push(c);
                        Some(Message::WizardInput(wiz))
                    } else {
                        None
                    }
                }
                CreateWizardStep::TargetFilesystem => {
                    // j/down = next, k/up = prev
                    let fs_count = state.filesystems.len();
                    if fs_count == 0 {
                        return None;
                    }
                    match c {
                        'j' => {
                            wiz.target_fs_idx = (wiz.target_fs_idx + 1).min(fs_count - 1);
                            Some(Message::WizardInput(wiz))
                        }
                        'k' => {
                            wiz.target_fs_idx = wiz.target_fs_idx.saturating_sub(1);
                            Some(Message::WizardInput(wiz))
                        }
                        _ => None,
                    }
                }
                CreateWizardStep::Compression => match c {
                    'y' | 'Y' => {
                        wiz.compress = Some(true);
                        Some(Message::WizardInput(wiz))
                    }
                    'n' | 'N' => {
                        wiz.compress = Some(false);
                        Some(Message::WizardInput(wiz))
                    }
                    _ => None,
                },
                CreateWizardStep::Confirm => None,
            }
        }

        KeyCode::Down => {
            if state.create_wizard.step == CreateWizardStep::TargetFilesystem {
                let fs_count = state.filesystems.len();
                if fs_count > 0 {
                    let mut wiz = state.create_wizard.clone();
                    wiz.target_fs_idx = (wiz.target_fs_idx + 1).min(fs_count - 1);
                    return Some(Message::WizardInput(wiz));
                }
            }
            None
        }

        KeyCode::Up => {
            if state.create_wizard.step == CreateWizardStep::TargetFilesystem {
                let mut wiz = state.create_wizard.clone();
                wiz.target_fs_idx = wiz.target_fs_idx.saturating_sub(1);
                return Some(Message::WizardInput(wiz));
            }
            None
        }

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Content rendering
// ---------------------------------------------------------------------------

fn render_content(state: &AppState, frame: &mut Frame, area: Rect) {
    let step_label = step_name(&state.create_wizard.step);
    let step_number = step_ordinal(&state.create_wizard.step);
    let title = format!(" Create Subvolume — Step {step_number}/6: {step_label} ");

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // step breadcrumb
            Constraint::Length(1), // separator
            Constraint::Min(3),    // step-specific input
        ])
        .split(inner);

    render_breadcrumb(state, frame, inner_chunks[0]);
    render_step_input(state, frame, inner_chunks[2]);
}

/// Render a compact step breadcrumb: Name > MountPoint > Quota > ...
fn render_breadcrumb(state: &AppState, frame: &mut Frame, area: Rect) {
    const STEPS: &[(&str, CreateWizardStep)] = &[
        ("Name", CreateWizardStep::Name),
        ("Mount", CreateWizardStep::MountPoint),
        ("Quota", CreateWizardStep::Quota),
        ("FS", CreateWizardStep::TargetFilesystem),
        ("Compr", CreateWizardStep::Compression),
        ("Confirm", CreateWizardStep::Confirm),
    ];

    let current = &state.create_wizard.step;
    let mut spans: Vec<Span> = Vec::new();

    for (i, (label, step)) in STEPS.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(
                " › ",
                Style::default().fg(Color::Rgb(80, 80, 80)),
            ));
        }
        if step == current {
            spans.push(Span::styled(
                *label,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            ));
        } else if is_step_before(step, current) {
            spans.push(Span::styled(
                *label,
                Style::default().fg(Color::Rgb(160, 200, 160)),
            ));
        } else {
            spans.push(Span::styled(
                *label,
                Style::default().fg(Color::Rgb(80, 80, 80)),
            ));
        }
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_step_input(state: &AppState, frame: &mut Frame, area: Rect) {
    match &state.create_wizard.step {
        CreateWizardStep::Name => render_name_step(state, frame, area),
        CreateWizardStep::MountPoint => render_mount_step(state, frame, area),
        CreateWizardStep::Quota => render_quota_step(state, frame, area),
        CreateWizardStep::TargetFilesystem => render_fs_step(state, frame, area),
        CreateWizardStep::Compression => render_compression_step(state, frame, area),
        CreateWizardStep::Confirm => render_confirm_step(state, frame, area),
    }
}

fn render_name_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let hint = if wiz.name.is_empty() {
        Span::styled(
            " alphanumeric, @, -, _, . allowed",
            Style::default().fg(Color::Rgb(120, 120, 120)),
        )
    } else if let Some(err) = validate_name(&wiz.name) {
        Span::styled(format!(" {err}"), Style::default().fg(Color::Red))
    } else {
        Span::styled(" valid", Style::default().fg(Color::Green))
    };

    let input_line = Line::from(vec![
        Span::styled(
            format!(" > {}_", wiz.name),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::UNDERLINED),
        ),
        hint,
    ]);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Subvolume name (e.g. @photos):")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );
    frame.render_widget(Paragraph::new(input_line), chunks[1]);

    if let Some(err) = &wiz.error {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" Error: {err}"),
                Style::default().fg(Color::Red),
            ))),
            chunks[2],
        );
    }
}

fn render_mount_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let hint = if wiz.mount_point.is_empty() {
        Span::styled(
            " e.g. /home/user/photos",
            Style::default().fg(Color::Rgb(120, 120, 120)),
        )
    } else if let Some(err) = validate_mount_point(&wiz.mount_point) {
        Span::styled(format!(" {err}"), Style::default().fg(Color::Red))
    } else {
        Span::styled(" valid", Style::default().fg(Color::Green))
    };

    let input_line = Line::from(vec![
        Span::styled(
            format!(" > {}_", wiz.mount_point),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::UNDERLINED),
        ),
        hint,
    ]);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Mount point (absolute path):")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );
    frame.render_widget(Paragraph::new(input_line), chunks[1]);

    if let Some(err) = &wiz.error {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" Error: {err}"),
                Style::default().fg(Color::Red),
            ))),
            chunks[2],
        );
    }
}

fn render_quota_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let hint = if wiz.quota.is_empty() {
        Span::styled(
            " leave empty for no limit",
            Style::default().fg(Color::Rgb(120, 120, 120)),
        )
    } else {
        match parse_size(&wiz.quota) {
            Ok(bytes) => Span::styled(
                format!(" = {}", format_bytes(bytes)),
                Style::default().fg(Color::Green),
            ),
            Err(_) => Span::styled(
                " invalid — use e.g. 500G or 1.5T",
                Style::default().fg(Color::Red),
            ),
        }
    };

    let input_line = Line::from(vec![
        Span::styled(
            format!(" > {}_", wiz.quota),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::UNDERLINED),
        ),
        hint,
    ]);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Quota limit (e.g. 500G, 1.5T — optional):")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );
    frame.render_widget(Paragraph::new(input_line), chunks[1]);
}

fn render_fs_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Select target filesystem (j/k or Up/Down):")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );

    if state.filesystems.is_empty() {
        frame.render_widget(
            Paragraph::new(" No filesystems available.").style(Style::default().fg(Color::Red)),
            chunks[1],
        );
        return;
    }

    let lines: Vec<Line> = state
        .filesystems
        .iter()
        .enumerate()
        .map(|(i, fs)| {
            let selected = i == wiz.target_fs_idx;
            let prefix = if selected { " ► " } else { "   " };
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(200, 200, 200))
            };
            Line::from(Span::styled(
                format!(
                    "{prefix}{} ({}) — {}",
                    fs.label,
                    fs.device_path,
                    format_bytes(fs.free_bytes) + " free"
                ),
                style,
            ))
        })
        .collect();

    frame.render_widget(Paragraph::new(lines), chunks[1]);
}

fn render_compression_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let yes_style = if wiz.compress == Some(true) {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(160, 160, 160))
    };
    let no_style = if wiz.compress == Some(false) {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(160, 160, 160))
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(" Enable zstd compression for this subvolume?")
            .style(Style::default().fg(Color::Rgb(160, 160, 160))),
        chunks[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" [Y] ", yes_style),
            Span::styled(
                "Yes (zstd:3 — good balance of speed and ratio)",
                Style::default().fg(Color::Rgb(200, 200, 200)),
            ),
        ])),
        chunks[1],
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" [N] ", no_style),
            Span::styled(
                "No compression",
                Style::default().fg(Color::Rgb(200, 200, 200)),
            ),
        ])),
        chunks[2],
    );

    if wiz.compress.is_none() {
        frame.render_widget(
            Paragraph::new(" Press Y or N to select, then Enter to continue")
                .style(Style::default().fg(Color::Rgb(100, 100, 100))),
            chunks[3],
        );
    }
}

fn render_confirm_step(state: &AppState, frame: &mut Frame, area: Rect) {
    let wiz = &state.create_wizard;

    let target_fs = state.filesystems.get(wiz.target_fs_idx);
    let fs_label = target_fs
        .map(|fs| format!("{} ({})", fs.label, fs.device_path))
        .unwrap_or_else(|| "—".to_owned());

    let quota_str = if wiz.quota.is_empty() {
        "none".to_owned()
    } else {
        match parse_size(&wiz.quota) {
            Ok(bytes) => format!("{} ({})", wiz.quota, format_bytes(bytes)),
            Err(_) => format!("{} (invalid!)", wiz.quota),
        }
    };

    let compress_str = match wiz.compress {
        Some(true) => "yes (zstd:3)",
        Some(false) => "no",
        None => "—",
    };

    let lines = vec![
        Line::from(Span::styled(
            " Review your choices:",
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  Name:         ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                &wiz.name,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  Mount point:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(&wiz.mount_point, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Quota:        ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(quota_str, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Filesystem:   ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(fs_label, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Compression:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(compress_str, Style::default().fg(Color::White)),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  Press Enter to create, Esc to go back.",
            Style::default().fg(Color::Rgb(160, 200, 160)),
        )),
    ];

    frame.render_widget(Paragraph::new(lines), area);
}

// ---------------------------------------------------------------------------
// Status and help bars
// ---------------------------------------------------------------------------

fn render_status_bar(state: &AppState, frame: &mut Frame, area: Rect) {
    let line = if let Some(err) = &state.error_message {
        Line::from(vec![
            Span::styled(
                " ERROR ",
                Style::default()
                    .bg(Color::Red)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(err.as_str(), Style::default().fg(Color::Red)),
        ])
    } else if let Some(wiz_err) = &state.create_wizard.error {
        Line::from(vec![
            Span::styled(
                " VALIDATION ",
                Style::default()
                    .bg(Color::Rgb(200, 120, 0))
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                wiz_err.as_str(),
                Style::default().fg(Color::Rgb(230, 160, 0)),
            ),
        ])
    } else if let Some(status) = &state.status_message {
        Line::from(vec![
            Span::styled(" ● ", Style::default().fg(Color::Yellow)),
            Span::styled(status.as_str(), Style::default().fg(Color::Yellow)),
        ])
    } else {
        Line::from("")
    };

    frame.render_widget(Paragraph::new(line), area);
}

fn render_help_bar(state: &AppState, frame: &mut Frame, area: Rect) {
    let is_confirm = state.create_wizard.step == CreateWizardStep::Confirm;
    let enter_label = if is_confirm { "create" } else { "next step" };

    let keys: &[(&str, &str)] = &[(" Enter ", enter_label), (" Esc ", "back")];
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
// Validation helpers
// ---------------------------------------------------------------------------

/// Validate a subvolume name: non-empty, no path separators, reasonable characters.
fn validate_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("name is required".to_owned());
    }
    if name.contains('/') {
        return Some("name must not contain '/'".to_owned());
    }
    if name.len() > 255 {
        return Some("name too long (max 255 chars)".to_owned());
    }
    None
}

/// Validate a mount point: must be an absolute path.
fn validate_mount_point(mp: &str) -> Option<String> {
    if mp.is_empty() {
        return Some("mount point is required".to_owned());
    }
    if !mp.starts_with('/') {
        return Some("mount point must be an absolute path (start with '/')".to_owned());
    }
    None
}

/// Return the display name for a wizard step.
fn step_name(step: &CreateWizardStep) -> &'static str {
    match step {
        CreateWizardStep::Name => "Name",
        CreateWizardStep::MountPoint => "Mount Point",
        CreateWizardStep::Quota => "Quota",
        CreateWizardStep::TargetFilesystem => "Target Filesystem",
        CreateWizardStep::Compression => "Compression",
        CreateWizardStep::Confirm => "Confirm",
    }
}

/// Return the 1-based ordinal for a wizard step.
fn step_ordinal(step: &CreateWizardStep) -> u8 {
    match step {
        CreateWizardStep::Name => 1,
        CreateWizardStep::MountPoint => 2,
        CreateWizardStep::Quota => 3,
        CreateWizardStep::TargetFilesystem => 4,
        CreateWizardStep::Compression => 5,
        CreateWizardStep::Confirm => 6,
    }
}

/// Return true if `candidate` comes before `current` in wizard order.
fn is_step_before(candidate: &CreateWizardStep, current: &CreateWizardStep) -> bool {
    step_ordinal(candidate) < step_ordinal(current)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppState, CreateWizardStep, Message};
    use crate::config::AppConfig;
    use std::path::PathBuf;

    fn make_state(step: CreateWizardStep) -> AppState {
        let mut state = AppState::new(AppConfig {
            fstab_path: PathBuf::from("/etc/fstab"),
            tick_rate_ms: 250,
            cmd_timeout_secs: 30,
            compsize_timeout_secs: 120,
            scrub_poll_secs: 2,
            username: "test".to_owned(),
            home_dir: PathBuf::from("/home/test"),
            min_btrfs_version: (6, 1),
        });
        state.create_wizard.step = step;
        state
    }

    fn key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    // -----------------------------------------------------------------------
    // Esc always emits WizardBack
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_esc_returns_wizard_back() {
        let state = make_state(CreateWizardStep::Name);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Esc));
        assert!(matches!(msg, Some(Message::WizardBack)));
    }

    // -----------------------------------------------------------------------
    // Enter always emits WizardNext
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_enter_returns_wizard_next() {
        let state = make_state(CreateWizardStep::Name);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Enter));
        assert!(matches!(msg, Some(Message::WizardNext)));
    }

    // -----------------------------------------------------------------------
    // Name step: character input
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_valid_char_in_name_step_appends() {
        let mut state = make_state(CreateWizardStep::Name);
        state.create_wizard.name = "@home".to_owned();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('-')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.name, "@home-"),
            other => panic!("expected WizardInput with name \"@home-\", got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_invalid_char_in_name_step_returns_none() {
        let state = make_state(CreateWizardStep::Name);
        // '/' and ' ' are not accepted in subvolume names.
        for c in ['/', ' ', '!', '#'] {
            let msg = handle_key(&state, key(crossterm::event::KeyCode::Char(c)));
            assert!(
                msg.is_none(),
                "expected None for invalid name char '{c}', got {msg:?}"
            );
        }
    }

    #[test]
    fn test_create_subvol_handle_key_backspace_in_name_step_pops_char() {
        let mut state = make_state(CreateWizardStep::Name);
        state.create_wizard.name = "@photo".to_owned();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Backspace));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.name, "@phot"),
            other => panic!("expected WizardInput with name \"@phot\", got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // MountPoint step: character input
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_printable_char_in_mount_step_appends() {
        let mut state = make_state(CreateWizardStep::MountPoint);
        state.create_wizard.mount_point = "/hom".to_owned();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('e')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.mount_point, "/home"),
            other => panic!("expected WizardInput with mount_point \"/home\", got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_space_in_mount_step_returns_none() {
        let state = make_state(CreateWizardStep::MountPoint);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char(' ')));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Quota step: digit and suffix characters
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_digit_in_quota_step_appends() {
        let mut state = make_state(CreateWizardStep::Quota);
        state.create_wizard.quota = "50".to_owned();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('0')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.quota, "500"),
            other => panic!("expected WizardInput with quota \"500\", got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_suffix_in_quota_step_appends() {
        let mut state = make_state(CreateWizardStep::Quota);
        state.create_wizard.quota = "500".to_owned();
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('G')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.quota, "500G"),
            other => panic!("expected WizardInput with quota \"500G\", got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_invalid_char_in_quota_step_returns_none() {
        let state = make_state(CreateWizardStep::Quota);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('x')));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // TargetFilesystem step: j/k navigation and Up/Down keys
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_j_in_fs_step_increments_idx() {
        let mut state = make_state(CreateWizardStep::TargetFilesystem);
        state.create_wizard.target_fs_idx = 0;
        // Add two dummy filesystems so there is a second slot.
        state.filesystems = vec![
            crate::model::Filesystem {
                label: "a".to_owned(),
                uuid: "u1".to_owned(),
                device_path: "/dev/sda".to_owned(),
                device_model: "m".to_owned(),
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                subvolumes: vec![],
                any_mount_point: PathBuf::from("/mnt/a"),
            },
            crate::model::Filesystem {
                label: "b".to_owned(),
                uuid: "u2".to_owned(),
                device_path: "/dev/sdb".to_owned(),
                device_model: "m".to_owned(),
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                subvolumes: vec![],
                any_mount_point: PathBuf::from("/mnt/b"),
            },
        ];
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('j')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.target_fs_idx, 1),
            other => panic!("expected WizardInput with target_fs_idx=1, got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_k_in_fs_step_decrements_idx() {
        let mut state = make_state(CreateWizardStep::TargetFilesystem);
        state.create_wizard.target_fs_idx = 1;
        state.filesystems = vec![
            crate::model::Filesystem {
                label: "a".to_owned(),
                uuid: "u1".to_owned(),
                device_path: "/dev/sda".to_owned(),
                device_model: "m".to_owned(),
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                subvolumes: vec![],
                any_mount_point: PathBuf::from("/mnt/a"),
            },
            crate::model::Filesystem {
                label: "b".to_owned(),
                uuid: "u2".to_owned(),
                device_path: "/dev/sdb".to_owned(),
                device_model: "m".to_owned(),
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                subvolumes: vec![],
                any_mount_point: PathBuf::from("/mnt/b"),
            },
        ];
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('k')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.target_fs_idx, 0),
            other => panic!("expected WizardInput with target_fs_idx=0, got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_j_in_fs_step_clamped_at_max() {
        let mut state = make_state(CreateWizardStep::TargetFilesystem);
        state.create_wizard.target_fs_idx = 0;
        state.filesystems = vec![crate::model::Filesystem {
            label: "a".to_owned(),
            uuid: "u1".to_owned(),
            device_path: "/dev/sda".to_owned(),
            device_model: "m".to_owned(),
            total_bytes: 0,
            used_bytes: 0,
            free_bytes: 0,
            subvolumes: vec![],
            any_mount_point: PathBuf::from("/mnt/a"),
        }];
        // j with only one FS: index stays 0.
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('j')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.target_fs_idx, 0),
            other => panic!("expected WizardInput with target_fs_idx=0 (clamped), got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_k_in_fs_step_saturates_at_zero() {
        let mut state = make_state(CreateWizardStep::TargetFilesystem);
        state.create_wizard.target_fs_idx = 0;
        state.filesystems = vec![crate::model::Filesystem {
            label: "a".to_owned(),
            uuid: "u1".to_owned(),
            device_path: "/dev/sda".to_owned(),
            device_model: "m".to_owned(),
            total_bytes: 0,
            used_bytes: 0,
            free_bytes: 0,
            subvolumes: vec![],
            any_mount_point: PathBuf::from("/mnt/a"),
        }];
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('k')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.target_fs_idx, 0),
            other => panic!("expected WizardInput with target_fs_idx=0, got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_j_in_fs_step_empty_filesystems_returns_none() {
        let state = make_state(CreateWizardStep::TargetFilesystem);
        // state.filesystems is empty (default).
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('j')));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Compression step: Y/N
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_y_in_compression_step_sets_compress_true() {
        let state = make_state(CreateWizardStep::Compression);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('y')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.compress, Some(true)),
            other => panic!("expected WizardInput with compress=Some(true), got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_n_in_compression_step_sets_compress_false() {
        let state = make_state(CreateWizardStep::Compression);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('n')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.compress, Some(false)),
            other => panic!("expected WizardInput with compress=Some(false), got {other:?}"),
        }
    }

    #[test]
    fn test_create_subvol_handle_key_uppercase_y_sets_compress_true() {
        let state = make_state(CreateWizardStep::Compression);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('Y')));
        match msg {
            Some(Message::WizardInput(wiz)) => assert_eq!(wiz.compress, Some(true)),
            other => panic!("expected WizardInput with compress=Some(true), got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Confirm step: no char input
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_char_in_confirm_step_returns_none() {
        let state = make_state(CreateWizardStep::Confirm);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Char('x')));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Backspace in non-text steps returns None
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_backspace_in_fs_step_returns_none() {
        let state = make_state(CreateWizardStep::TargetFilesystem);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Backspace));
        assert!(msg.is_none());
    }

    #[test]
    fn test_create_subvol_handle_key_backspace_in_compression_step_returns_none() {
        let state = make_state(CreateWizardStep::Compression);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Backspace));
        assert!(msg.is_none());
    }

    #[test]
    fn test_create_subvol_handle_key_backspace_in_confirm_step_returns_none() {
        let state = make_state(CreateWizardStep::Confirm);
        let msg = handle_key(&state, key(crossterm::event::KeyCode::Backspace));
        assert!(msg.is_none());
    }

    // -----------------------------------------------------------------------
    // Ctrl modifier is ignored
    // -----------------------------------------------------------------------

    #[test]
    fn test_create_subvol_handle_key_ctrl_modifier_returns_none() {
        let state = make_state(CreateWizardStep::Name);
        let key = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('c'),
            crossterm::event::KeyModifiers::CONTROL,
        );
        assert!(handle_key(&state, key).is_none());
    }
}
