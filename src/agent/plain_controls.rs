//! Deterministic command, approval and spinner controls for the plain renderer.
//!
//! This module only formats text. It never decides whether an action runs and
//! never changes the executable command. The Ledger keeps using its own
//! progress/approval presentation; callers opt into these helpers only when the
//! plain transcript is active.

use super::display::{self, DisplayCaps};
use super::plain_theme::THEME;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SYNC_BEGIN: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandMarker {
    /// Command shown while executing an already-approved action.
    Execution,
    /// Complete command repeated immediately above an approval prompt.
    Approval,
}

fn bar(caps: DisplayCaps) -> &'static str {
    if caps.unicode {
        "│"
    } else {
        "|"
    }
}

fn marker(caps: DisplayCaps, marker: CommandMarker) -> String {
    let (glyph, style) = match marker {
        CommandMarker::Execution => ("$", THEME.prompt),
        CommandMarker::Approval => (">", THEME.accent),
    };
    display::paint(caps, style, glyph)
}

/// A literal command with a left bar. The first line carries the execution
/// `$` or approval `>` marker; continuation lines align under the text. Calling
/// this function never removes a printable byte from the command.
pub(crate) fn command_lines(
    command: &str,
    caps: DisplayCaps,
    marker_kind: CommandMarker,
) -> Vec<String> {
    let bar = display::paint(caps, THEME.muted, bar(caps));
    let marker = marker(caps, marker_kind);
    let mut out = Vec::new();
    for (index, line) in command.lines().enumerate() {
        let line = display::sanitize_command_text(line);
        let highlighted = display::highlight_shell_line(&line, caps);
        if index == 0 {
            out.push(format!("{bar} {marker} {highlighted}"));
        } else {
            out.push(format!("{bar}   {highlighted}"));
        }
    }
    if out.is_empty() {
        out.push(format!("{bar} {marker}"));
    }
    out
}

/// Mini's existing approval wording, styled with the plain theme. The visible
/// text is unchanged, including the destructive typed-`y` gate.
pub(crate) fn approval_prompt(
    caps: DisplayCaps,
    action_count: usize,
    risk: &super::risk::RiskAssessment,
) -> String {
    let bar = display::paint(caps, THEME.muted, bar(caps));
    let marker = display::paint(caps, THEME.accent, ">");
    if risk.requires_typed_confirm {
        format!(
            "{bar} {} {}\n{bar} {marker} ",
            display::paint(caps, THEME.warning, "Execute destructive action?"),
            display::paint(
                caps,
                THEME.risk,
                &format!("[destructive: {} — type y to confirm]", risk.summary)
            )
        )
    } else {
        format!(
            "{bar} {} {} {} or {} to show available commands\n{bar} {marker} ",
            display::paint(
                caps,
                THEME.warning,
                &format!("Execute {action_count} action(s)?")
            ),
            display::paint(caps, THEME.green, "Enter to confirm,"),
            display::paint(caps, THEME.red, "type comment to reject,"),
            display::paint(caps, THEME.accent, "/h")
        )
    }
}

fn ellipsis(caps: DisplayCaps) -> &'static str {
    if caps.unicode {
        "…"
    } else {
        "..."
    }
}

fn take_columns(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for character in text.chars() {
        let width = UnicodeWidthChar::width(character).unwrap_or(0);
        if used + width > max {
            break;
        }
        used += width;
        out.push(character);
    }
    out
}

fn truncate_to_width(text: &str, max: usize, caps: DisplayCaps) -> String {
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    let ellipsis = ellipsis(caps);
    let ellipsis_width = UnicodeWidthStr::width(ellipsis);
    if max <= ellipsis_width {
        return if ellipsis_width <= max {
            ellipsis.to_string()
        } else {
            take_columns(text, max)
        };
    }
    format!("{}{}", take_columns(text, max - ellipsis_width), ellipsis)
}

fn spinner_frames(caps: DisplayCaps) -> &'static [&'static str] {
    if caps.unicode {
        &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
    } else {
        &["|", "/", "-", "\\"]
    }
}

/// The visible text of one spinner frame, bounded to `width` terminal columns.
/// Wide characters and truncation are measured in columns, so a narrow terminal
/// cannot wrap the transient line into permanent scrollback.
fn spinner_text(
    caps: DisplayCaps,
    frame: usize,
    elapsed_secs: f64,
    label: &str,
    preview: Option<&str>,
    width: usize,
) -> String {
    let width = width.max(1);
    let frames = spinner_frames(caps);
    let glyph = frames[frame % frames.len()];
    let clock = format!("{elapsed_secs:.1} s");
    let label = display::sanitize_terminal_text(label).replace(['\n', '\r'], " ");
    let prefix = format!("{glyph} {label} · {clock}");
    if UnicodeWidthStr::width(prefix.as_str()) >= width {
        return display::paint(caps, THEME.muted, &truncate_to_width(&prefix, width, caps));
    }

    let mut out = format!(
        "{} {} · {}",
        display::paint(caps, THEME.accent, glyph),
        display::paint(caps, THEME.bold, &label),
        display::paint(caps, THEME.muted, &clock)
    );
    let preview = preview
        .map(|line| display::sanitize_terminal_text(line).replace(['\n', '\r'], " "))
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty());
    if let Some(preview) = preview {
        let separator = " · ";
        let used = UnicodeWidthStr::width(prefix.as_str());
        let room = width.saturating_sub(used + UnicodeWidthStr::width(separator));
        if room > 0 {
            let preview = truncate_to_width(&preview, room, caps);
            out.push_str(&display::paint(caps, THEME.muted, separator));
            out.push_str(&display::paint(caps, THEME.muted, &preview));
        }
    }
    out
}

/// One synchronized, clear-then-draw spinner frame for a capable TTY.
pub(crate) fn spinner_frame(
    caps: DisplayCaps,
    frame: usize,
    elapsed_secs: f64,
    label: &str,
    preview: Option<&str>,
    width: usize,
) -> String {
    format!(
        "{SYNC_BEGIN}\r\x1b[2K{}{SYNC_END}",
        spinner_text(caps, frame, elapsed_secs, label, preview, width)
    )
}

/// Final synchronized clear of the transient spinner line.
pub(crate) fn spinner_erase() -> &'static str {
    concat!("\x1b[?2026h", "\r\x1b[2K", "\x1b[?2026l")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::risk::{assess_risk, RiskAssessment};
    use insta::assert_snapshot;

    fn strip_controls(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(character) = chars.next() {
            if character == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            } else {
                out.push(character);
            }
        }
        out
    }

    fn destructive_risk() -> RiskAssessment {
        assess_risk("rm -rf /tmp/plain-demo")
    }

    #[test]
    fn spinner_frame_and_erase_color_snapshot() {
        let caps = DisplayCaps::ansi();
        let frame = spinner_frame(caps, 0, 1.2, "running", Some("wide 世界 output"), 32);
        let text = format!("{frame}\n{}", spinner_erase());
        assert_snapshot!("spinner_frame_erase_ansi", text);
    }

    #[test]
    fn spinner_frame_and_erase_no_color_snapshot() {
        let caps = DisplayCaps::resolve(true, true, true, Some("xterm"));
        let frame = spinner_frame(caps, 0, 1.2, "running", Some("wide 世界 output"), 32);
        let text = format!("{frame}\n{}", spinner_erase());
        for sgr in ["\x1b[0m", "\x1b[1m", "\x1b[2m", "\x1b[1;38;5;208m"] {
            assert!(!text.contains(sgr), "NO_COLOR emitted {sgr:?}: {text:?}");
        }
        assert_snapshot!("spinner_frame_erase_no_color", text);
    }

    #[test]
    fn spinner_stays_inside_narrow_width_with_wide_characters() {
        let caps = DisplayCaps::ansi();
        for width in [8usize, 12, 20, 32] {
            for preview in [
                None,
                Some("short"),
                Some("很宽很宽的预览文字 repeated wide preview"),
            ] {
                let text = spinner_text(caps, 3, 12.34, "thinking", preview, width);
                assert!(
                    UnicodeWidthStr::width(strip_controls(&text).as_str()) <= width,
                    "spinner wrapped at width {width}: {text:?}"
                );
            }
        }
    }

    #[test]
    fn synchronized_controls_are_paired_for_draw_and_erase() {
        let frame = spinner_frame(DisplayCaps::ansi(), 0, 0.0, "thinking", None, 40);
        assert_eq!(frame.matches("\x1b[?2026h").count(), 1);
        assert_eq!(frame.matches("\x1b[?2026l").count(), 1);
        assert!(frame.find("\x1b[?2026h").unwrap() < frame.find("\x1b[?2026l").unwrap());
        assert_eq!(spinner_erase().matches("\x1b[?2026h").count(), 1);
        assert_eq!(spinner_erase().matches("\x1b[?2026l").count(), 1);
    }

    #[test]
    fn command_color_snapshot() {
        let command = "printf '%s\\n' \"wide 世界\" | sed -n '1p' > out.txt";
        let text = [
            command_lines(command, DisplayCaps::ansi(), CommandMarker::Execution),
            command_lines(command, DisplayCaps::ansi(), CommandMarker::Approval),
        ]
        .concat()
        .join("\n");
        assert_snapshot!("command_barred_ansi", text);
    }

    #[test]
    fn command_no_color_snapshot_and_literal_text() {
        let command = "printf '%s\\n' \"wide 世界\" | sed -n '1p' > out.txt";
        let text = [
            command_lines(command, DisplayCaps::plain(), CommandMarker::Execution),
            command_lines(command, DisplayCaps::plain(), CommandMarker::Approval),
        ]
        .concat()
        .join("\n");
        assert!(!text.contains('\x1b'));
        assert_eq!(
            strip_controls(&text),
            format!("| $ {command}\n| > {command}")
        );
        assert_snapshot!("command_barred_no_color", text);
    }

    #[test]
    fn approval_color_snapshot() {
        let command = "rm -rf /tmp/plain-demo";
        let risk = destructive_risk();
        let mut text =
            command_lines(command, DisplayCaps::ansi(), CommandMarker::Approval).join("\n");
        text.push('\n');
        text.push_str(&approval_prompt(DisplayCaps::ansi(), 1, &risk));
        assert!(strip_controls(&text).contains("│ Execute destructive action?"));
        assert_snapshot!("approval_typed_y_ansi", text);
    }

    #[test]
    fn approval_no_color_snapshot_keeps_mini_wording() {
        let command = "rm -rf /tmp/plain-demo";
        let risk = destructive_risk();
        let mut text =
            command_lines(command, DisplayCaps::plain(), CommandMarker::Approval).join("\n");
        text.push('\n');
        text.push_str(&approval_prompt(DisplayCaps::plain(), 1, &risk));
        assert!(!text.contains('\x1b'));
        assert!(text.contains("| Execute destructive action?"));
        assert!(text.contains("[destructive: deletes — type y to confirm]"));
        assert!(text.contains("| > "));
        assert_snapshot!("approval_typed_y_no_color", text);
    }

    #[test]
    fn approval_normal_color_snapshot() {
        let command = "echo plain-demo";
        let risk = assess_risk(command);
        assert!(!risk.requires_typed_confirm);
        let mut text =
            command_lines(command, DisplayCaps::ansi(), CommandMarker::Approval).join("\n");
        text.push('\n');
        text.push_str(&approval_prompt(DisplayCaps::ansi(), 1, &risk));
        let visible = strip_controls(&text);
        assert!(visible.contains("│ Execute 1 action(s)? Enter to confirm,"));
        assert!(visible.contains("│ > "));
        assert_snapshot!("approval_normal_ansi", text);
    }

    #[test]
    fn approval_normal_no_color_snapshot_keeps_mini_wording() {
        let command = "echo plain-demo";
        let risk = assess_risk(command);
        assert!(!risk.requires_typed_confirm);
        let mut text =
            command_lines(command, DisplayCaps::plain(), CommandMarker::Approval).join("\n");
        text.push('\n');
        text.push_str(&approval_prompt(DisplayCaps::plain(), 1, &risk));
        assert!(!text.contains('\x1b'));
        assert!(text.contains(
            "| Execute 1 action(s)? Enter to confirm, type comment to reject, or /h to show available commands"
        ));
        assert!(text.contains("| > "));
        assert_snapshot!("approval_normal_no_color", text);
    }
}
