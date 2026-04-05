//! Change-quota screen (FR-2): edit the qgroup limit for the selected subvolume.
//!
//! Layout:
//!   - Header block showing current quota info (used, limit, qgroup ID)
//!   - Text input field for the new limit (accepts human-readable sizes: 10G, 1.5T, etc.)
//!   - Warning line when the new limit would be below current usage
//!   - Status / error bar + keybinding help bar at the bottom

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::app::{AppState, Message};
use crate::screens::dashboard::format_bytes;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Render the change-quota screen into `area`.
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

/// Handle a key event on the change-quota screen. Returns `Some(Message)` if consumed.
pub fn handle_key(state: &AppState, key: KeyEvent) -> Option<Message> {
    // Ignore modifier-augmented keys (except Shift for uppercase).
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }

    match key.code {
        KeyCode::Esc => Some(Message::GoBack),

        KeyCode::Backspace => {
            let mut input = state.quota_input.clone();
            input.pop();
            Some(Message::QuotaInputChanged(input))
        }

        KeyCode::Char(c) => {
            // Accept digits, decimal point, and SI suffix characters.
            if c.is_ascii_digit()
                || matches!(c, '.' | 'k' | 'K' | 'm' | 'M' | 'g' | 'G' | 't' | 'T')
            {
                let mut input = state.quota_input.clone();
                input.push(c);
                Some(Message::QuotaInputChanged(input))
            } else {
                None
            }
        }

        KeyCode::Enter => {
            // Attempt to submit if the input is non-empty.
            if state.quota_input.is_empty() {
                return None;
            }
            Some(Message::QuotaSubmit)
        }

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Content rendering
// ---------------------------------------------------------------------------

fn render_content(state: &AppState, frame: &mut Frame, area: Rect) {
    let Some(fs) = state.selected_fs() else {
        let msg = Paragraph::new("No filesystem selected. Press Esc to go back.")
            .style(Style::default().fg(Color::Rgb(200, 200, 200)));
        frame.render_widget(msg, area);
        return;
    };

    let Some(sv) = fs.subvolumes.get(state.selected_sv_idx) else {
        let msg = Paragraph::new("No subvolume selected. Press Esc to go back.")
            .style(Style::default().fg(Color::Rgb(200, 200, 200)));
        frame.render_widget(msg, area);
        return;
    };

    // Outer block
    let title = format!(" Change Quota — {} ", sv.name);
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Inner layout: info section + input + warning + spacer
    let inner_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5), // current info
            Constraint::Length(3), // text input box
            Constraint::Length(1), // warning line
            Constraint::Min(0),    // spacer
        ])
        .split(inner);

    render_quota_info(frame, inner_chunks[0], sv);
    render_input_box(state, frame, inner_chunks[1]);
    render_warning(state, frame, inner_chunks[2], sv);
}

fn render_quota_info(frame: &mut Frame, area: Rect, sv: &crate::model::Subvolume) {
    let used_str = if sv.quota.referenced > 0 {
        format_bytes(sv.quota.referenced)
    } else {
        "—".to_owned()
    };

    let limit_str = match sv.quota.max_referenced {
        Some(limit) => format_bytes(limit),
        None => "none".to_owned(),
    };

    let pct_str = match sv.quota.max_referenced {
        Some(limit) if limit > 0 && sv.quota.referenced > 0 => {
            let pct = (sv.quota.referenced as f64 / limit as f64 * 100.0) as u64;
            format!("{pct}%")
        }
        _ => "—".to_owned(),
    };

    let qgroup_str = if sv.quota.qgroup_id.is_empty() {
        "none".to_owned()
    } else {
        sv.quota.qgroup_id.clone()
    };

    let lines = vec![
        Line::from(vec![
            Span::styled(
                "  Subvolume:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(
                &sv.name,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  Qgroup ID:  ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(qgroup_str, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Used:       ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(used_str, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Limit:      ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(limit_str, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled(
                "  Usage:      ",
                Style::default().fg(Color::Rgb(160, 160, 160)),
            ),
            Span::styled(pct_str, Style::default().fg(Color::White)),
        ]),
    ];

    frame.render_widget(Paragraph::new(lines), area);
}

fn render_input_box(state: &AppState, frame: &mut Frame, area: Rect) {
    // Show parse feedback alongside the cursor.
    let feedback = if state.quota_input.is_empty() {
        Span::styled(
            " Enter new limit (e.g. 500G, 1.5T) or leave empty to remove limit",
            Style::default().fg(Color::Rgb(120, 120, 120)),
        )
    } else {
        match parse_size(&state.quota_input) {
            Ok(bytes) => Span::styled(
                format!(" = {}", format_bytes(bytes)),
                Style::default().fg(Color::Green),
            ),
            Err(_) => Span::styled(
                " invalid format — use e.g. 500G or 1.5T",
                Style::default().fg(Color::Red),
            ),
        }
    };

    let cursor_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::UNDERLINED);

    let input_span = Span::styled(format!(" > {}_", state.quota_input), cursor_style);

    let input_line = Line::from(vec![input_span, feedback]);

    let block = Block::default()
        .title(" New limit ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(100, 100, 200)));

    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(input_line), inner);
}

fn render_warning(state: &AppState, frame: &mut Frame, area: Rect, sv: &crate::model::Subvolume) {
    // Only show warning when input is valid and new limit < current usage.
    if state.quota_input.is_empty() {
        return;
    }
    let Ok(new_limit) = parse_size(&state.quota_input) else {
        return;
    };
    if sv.quota.referenced > 0 && new_limit < sv.quota.referenced {
        let warn = Line::from(vec![
            Span::styled(
                " WARNING ",
                Style::default()
                    .bg(Color::Rgb(200, 120, 0))
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " New limit {} is below current usage {}. Subvolume writes will fail.",
                    format_bytes(new_limit),
                    format_bytes(sv.quota.referenced)
                ),
                Style::default().fg(Color::Rgb(230, 160, 0)),
            ),
        ]);
        frame.render_widget(Paragraph::new(warn), area);
    }
}

// ---------------------------------------------------------------------------
// Status and help bars (shared pattern with dashboard)
// ---------------------------------------------------------------------------

fn render_help_bar(frame: &mut Frame, area: Rect) {
    let keys = [(" Enter ", "confirm"), (" Esc ", "cancel")];
    let mut spans: Vec<Span> = Vec::new();
    for (key, desc) in &keys {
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
// Size parsing utility (pub(crate) — also used by create_subvol.rs)
// ---------------------------------------------------------------------------

/// Parse a human-readable size string into bytes.
///
/// Accepted formats: `<number>[.<decimal>][<suffix>]`
/// where suffix is one of: K, M, G, T (case-insensitive).
/// No suffix means bytes.
///
/// Examples:
/// - `"500G"`  → 536_870_912_000
/// - `"1.5T"`  → 1_649_267_441_664
/// - `"256M"`  → 268_435_456
/// - `"1024"`  → 1024
pub(crate) fn parse_size(input: &str) -> Result<u64, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("empty input".to_owned());
    }

    // Split numeric part from optional suffix.
    let suffix_start = input
        .find(|c: char| c.is_alphabetic())
        .unwrap_or(input.len());
    let (num_part, suffix_part) = input.split_at(suffix_start);

    let value: f64 = num_part
        .parse()
        .map_err(|_| format!("invalid number: {num_part:?}"))?;

    if value < 0.0 {
        return Err("size must be non-negative".to_owned());
    }

    // 1024-based multipliers (IEC units by convention for disk quotas).
    let multiplier: f64 = match suffix_part.to_uppercase().as_str() {
        "" | "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        other => return Err(format!("unknown size suffix: {other:?}")),
    };

    let bytes = value * multiplier;
    if bytes > u64::MAX as f64 {
        return Err("size too large".to_owned());
    }

    Ok(bytes.round() as u64)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_size_bytes_no_suffix() {
        assert_eq!(parse_size("1024"), Ok(1024));
    }

    #[test]
    fn test_parse_size_kilobytes() {
        assert_eq!(parse_size("1K"), Ok(1024));
        assert_eq!(parse_size("1k"), Ok(1024));
    }

    #[test]
    fn test_parse_size_megabytes() {
        assert_eq!(parse_size("1M"), Ok(1024 * 1024));
        assert_eq!(parse_size("256M"), Ok(256 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_gigabytes() {
        assert_eq!(parse_size("1G"), Ok(1024 * 1024 * 1024));
        assert_eq!(parse_size("500G"), Ok(500 * 1024 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_terabytes() {
        assert_eq!(parse_size("1T"), Ok(1024u64 * 1024 * 1024 * 1024));
        assert_eq!(
            parse_size("1.5T"),
            Ok((1.5_f64 * 1024.0 * 1024.0 * 1024.0 * 1024.0).round() as u64)
        );
    }

    #[test]
    fn test_parse_size_fractional_gigabytes() {
        assert_eq!(
            parse_size("1.5G"),
            Ok((1.5_f64 * 1024.0 * 1024.0 * 1024.0).round() as u64)
        );
    }

    #[test]
    fn test_parse_size_uppercase_suffix() {
        assert_eq!(parse_size("100G"), parse_size("100g"));
    }

    #[test]
    fn test_parse_size_empty_returns_error() {
        assert!(parse_size("").is_err());
    }

    #[test]
    fn test_parse_size_invalid_number_returns_error() {
        assert!(parse_size("abcG").is_err());
    }

    #[test]
    fn test_parse_size_unknown_suffix_returns_error() {
        assert!(parse_size("100X").is_err());
    }

    #[test]
    fn test_parse_size_whitespace_trimmed() {
        assert_eq!(parse_size("  500G  "), Ok(500 * 1024 * 1024 * 1024));
    }

    // -----------------------------------------------------------------------
    // Phase 3 additions
    // -----------------------------------------------------------------------

    #[test]
    fn test_parse_size_zero_returns_zero_bytes() {
        assert_eq!(parse_size("0"), Ok(0));
    }

    #[test]
    fn test_parse_size_zero_with_suffix_returns_zero() {
        assert_eq!(parse_size("0G"), Ok(0));
        assert_eq!(parse_size("0T"), Ok(0));
    }

    #[test]
    fn test_parse_size_one_byte() {
        assert_eq!(parse_size("1"), Ok(1));
    }

    #[test]
    fn test_parse_size_whitespace_only_returns_error() {
        assert!(parse_size("   ").is_err());
    }

    #[test]
    fn test_parse_size_suffix_only_no_number_returns_error() {
        // "G" alone has no numeric part — the empty num_part fails f64::parse.
        assert!(parse_size("G").is_err());
    }

    #[test]
    fn test_parse_size_negative_returns_error() {
        assert!(parse_size("-1G").is_err());
    }

    #[test]
    fn test_parse_size_overflow_huge_number_returns_error() {
        // u64::MAX ≈ 1.84e19 bytes. 20_000_000 T = 2e7 * 2^40 ≈ 2.2e19 bytes — exceeds u64::MAX.
        assert!(parse_size("20000000T").is_err());
    }

    #[test]
    fn test_parse_size_kb_suffix_accepted() {
        assert_eq!(parse_size("1KB"), Ok(1024));
    }

    #[test]
    fn test_parse_size_mb_suffix_accepted() {
        assert_eq!(parse_size("1MB"), Ok(1024 * 1024));
    }

    #[test]
    fn test_parse_size_gb_suffix_accepted() {
        assert_eq!(parse_size("1GB"), Ok(1024 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_tb_suffix_accepted() {
        assert_eq!(parse_size("1TB"), Ok(1024u64 * 1024 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_kib_suffix_accepted() {
        assert_eq!(parse_size("2KIB"), Ok(2 * 1024));
    }

    #[test]
    fn test_parse_size_mib_suffix_accepted() {
        assert_eq!(parse_size("2MIB"), Ok(2 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_gib_suffix_accepted() {
        assert_eq!(parse_size("2GIB"), Ok(2 * 1024 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_tib_suffix_accepted() {
        assert_eq!(parse_size("2TIB"), Ok(2 * 1024u64 * 1024 * 1024 * 1024));
    }

    #[test]
    fn test_parse_size_bare_b_suffix_means_bytes() {
        assert_eq!(parse_size("512B"), Ok(512));
    }

    #[test]
    fn test_parse_size_dot_only_number_returns_error() {
        // "." is not a valid f64.
        assert!(parse_size(".G").is_err());
    }

    // -----------------------------------------------------------------------
    // handle_key
    // -----------------------------------------------------------------------

    use crate::app::AppState;
    use crate::config::AppConfig;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;

    fn make_state_for_handle_key() -> AppState {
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

    #[test]
    fn test_change_quota_handle_key_esc_returns_go_back() {
        let state = make_state_for_handle_key();
        let key = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        assert!(matches!(msg, Some(crate::app::Message::GoBack)));
    }

    #[test]
    fn test_change_quota_handle_key_enter_with_empty_input_returns_none() {
        let mut state = make_state_for_handle_key();
        state.quota_input = String::new();
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        assert!(msg.is_none());
    }

    #[test]
    fn test_change_quota_handle_key_enter_with_nonempty_input_returns_quota_submit() {
        let mut state = make_state_for_handle_key();
        state.quota_input = "100G".to_owned();
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        assert!(matches!(msg, Some(crate::app::Message::QuotaSubmit)));
    }

    #[test]
    fn test_change_quota_handle_key_digit_appends_to_input() {
        let mut state = make_state_for_handle_key();
        state.quota_input = "50".to_owned();
        let key = KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        match msg {
            Some(crate::app::Message::QuotaInputChanged(s)) => assert_eq!(s, "500"),
            other => panic!("expected QuotaInputChanged(\"500\"), got {other:?}"),
        }
    }

    #[test]
    fn test_change_quota_handle_key_valid_suffix_char_accepted() {
        let mut state = make_state_for_handle_key();
        state.quota_input = "100".to_owned();
        for c in ['k', 'K', 'm', 'M', 'g', 'G', 't', 'T'] {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            let msg = super::handle_key(&state, key);
            assert!(
                matches!(msg, Some(crate::app::Message::QuotaInputChanged(_))),
                "expected QuotaInputChanged for suffix char '{c}'"
            );
        }
    }

    #[test]
    fn test_change_quota_handle_key_invalid_char_returns_none() {
        let state = make_state_for_handle_key();
        for c in ['a', 'b', 'z', '!', ' ', '/'] {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            let msg = super::handle_key(&state, key);
            assert!(
                msg.is_none(),
                "expected None for invalid char '{c}', got {msg:?}"
            );
        }
    }

    #[test]
    fn test_change_quota_handle_key_backspace_pops_last_char() {
        let mut state = make_state_for_handle_key();
        state.quota_input = "500G".to_owned();
        let key = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        match msg {
            Some(crate::app::Message::QuotaInputChanged(s)) => assert_eq!(s, "500"),
            other => panic!("expected QuotaInputChanged(\"500\"), got {other:?}"),
        }
    }

    #[test]
    fn test_change_quota_handle_key_backspace_on_empty_produces_empty() {
        let mut state = make_state_for_handle_key();
        state.quota_input = String::new();
        let key = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        match msg {
            Some(crate::app::Message::QuotaInputChanged(s)) => assert_eq!(s, ""),
            other => panic!("expected QuotaInputChanged(\"\"), got {other:?}"),
        }
    }

    #[test]
    fn test_change_quota_handle_key_ctrl_modifier_returns_none() {
        let state = make_state_for_handle_key();
        let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let msg = super::handle_key(&state, key);
        assert!(msg.is_none());
    }

    #[test]
    fn test_change_quota_handle_key_alt_modifier_returns_none() {
        let state = make_state_for_handle_key();
        let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT);
        let msg = super::handle_key(&state, key);
        assert!(msg.is_none());
    }

    #[test]
    fn test_change_quota_handle_key_decimal_point_accepted() {
        let mut state = make_state_for_handle_key();
        state.quota_input = "1".to_owned();
        let key = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::NONE);
        let msg = super::handle_key(&state, key);
        match msg {
            Some(crate::app::Message::QuotaInputChanged(s)) => assert_eq!(s, "1."),
            other => panic!("expected QuotaInputChanged(\"1.\"), got {other:?}"),
        }
    }
}
