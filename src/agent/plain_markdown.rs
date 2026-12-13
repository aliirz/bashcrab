//! Small, deliberately incomplete Markdown renderer for plain assistant prose.
//!
//! It only understands the constructs that make terminal answers readable:
//! bold, inline code, bullets and fenced code blocks. Anything it does not
//! understand is left exactly as written. All text is sanitized before styling
//! so model output cannot inject terminal controls into the transcript.

use super::display::{self, DisplayCaps};
use super::plain_theme::THEME;

/// Render one assistant reply as terminal lines. Fenced code keeps its body
/// byte-for-byte (after terminal-control sanitization); inline markers are only
/// consumed when they have a matching close marker.
pub(super) fn render(text: &str, caps: DisplayCaps) -> Vec<String> {
    let clean = super::change_diff::sanitize_terminal_text_preserving_tabs(text);
    if clean.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = clean.split('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if let Some(fence) = fence_marker(line) {
            if let Some(close) =
                (index + 1..lines.len()).find(|&next| fence_marker(lines[next]) == Some(fence))
            {
                out.push(display::paint(caps, THEME.muted, line));
                out.extend(
                    lines[index + 1..close]
                        .iter()
                        .map(|body| (*body).to_string()),
                );
                out.push(display::paint(caps, THEME.muted, lines[close]));
                index = close + 1;
                continue;
            }
            // An opener without a matching close is literal text through the
            // end, matching how Markdown leaves an unclosed fence open. Do not
            // let inline handling consume its markers or body.
            out.extend(lines[index..].iter().map(|body| (*body).to_string()));
            break;
        }
        out.push(prose_line(line, caps));
        index += 1;
    }
    out
}

fn fence_marker(line: &str) -> Option<char> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") {
        Some('`')
    } else if trimmed.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn prose_line(line: &str, caps: DisplayCaps) -> String {
    let line = display::sanitize_terminal_text(line);
    let start = line.len() - line.trim_start().len();
    let rest = &line[start..];
    for marker in ['-', '*', '+'] {
        if rest.starts_with(marker) && rest[marker.len_utf8()..].starts_with(' ') {
            let body_start = start + marker.len_utf8();
            return format!(
                "{}{}{}",
                &line[..start],
                display::paint(caps, THEME.accent, &rest[..marker.len_utf8()]),
                inline(&line[body_start..], caps)
            );
        }
    }
    inline(&line, caps)
}

fn inline(line: &str, caps: DisplayCaps) -> String {
    let mut out = String::new();
    let mut rest = line;
    let mut bold = false;
    while !rest.is_empty() {
        if rest.starts_with("**") {
            if bold {
                bold = false;
                rest = &rest[2..];
                continue;
            }
            if rest[2..].contains("**") {
                bold = true;
                rest = &rest[2..];
                continue;
            }
        }
        if rest.starts_with('`') {
            if let Some(end) = rest[1..].find('`') {
                let content = &rest[1..1 + end];
                out.push_str(&display::paint(caps, THEME.code, content));
                rest = &rest[1 + end + 1..];
                continue;
            }
        }

        let next = rest
            .char_indices()
            .skip(1)
            .find(|(index, _)| rest[*index..].starts_with('`') || rest[*index..].starts_with("**"))
            .map(|(index, _)| index)
            .unwrap_or(rest.len());
        let chunk = &rest[..next];
        if bold {
            out.push_str(&display::paint(caps, THEME.bold, chunk));
        } else {
            out.push_str(chunk);
        }
        rest = &rest[next..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use insta::assert_snapshot;

    fn sample() -> &'static str {
        "**Summary:** use `cargo test`.\n\
         - first item\n\
         * second item\n\
         ```rust\n\
         fn main() {\n\
             let **literal** = `x`;\n\
         }\n\
         ```\n\
         Unclosed **markup and `tick stay visible.\n\
         \x1b[31mhostile\x1b[0m text"
    }

    #[test]
    fn markdown_color_snapshot() {
        assert_snapshot!(
            "plain_markdown_basic_ansi",
            render(sample(), DisplayCaps::ansi()).join("\n")
        );
    }

    #[test]
    fn markdown_no_color_snapshot() {
        assert_snapshot!(
            "plain_markdown_basic_no_color",
            render(sample(), DisplayCaps::plain()).join("\n")
        );
    }

    #[test]
    fn fenced_body_is_untouched_by_inline_styling() {
        let rendered = render(
            "```sh\necho **not-bold** `literally`\n    indented\n```",
            DisplayCaps::ansi(),
        )
        .join("\n");
        assert!(rendered.contains("echo **not-bold** `literally`"));
        assert!(rendered.contains("    indented"));
        assert!(!rendered.contains("\x1b[1mecho"));
    }

    fn whitespace_sample() -> &'static str {
        "```make\nall:\n\techo **literal** `text`\n\n\n```\n\n"
    }

    #[test]
    fn fenced_tabs_and_trailing_blank_lines_color_snapshot() {
        assert_snapshot!(
            "plain_markdown_fenced_whitespace_ansi",
            render(whitespace_sample(), DisplayCaps::ansi()).join("\n")
        );
    }

    #[test]
    fn fenced_tabs_and_trailing_blank_lines_no_color_snapshot() {
        assert_snapshot!(
            "plain_markdown_fenced_whitespace_no_color",
            render(whitespace_sample(), DisplayCaps::plain()).join("\n")
        );
    }

    #[test]
    fn fenced_tabs_are_preserved_and_hostile_controls_removed() {
        let text = "```text\n\ttab\tkeep \x1b[31mred\x1b[0m \u{202e}rtl \x07bell\n\n```";
        let rendered = render(text, DisplayCaps::plain()).join("\n");
        assert!(
            rendered.contains("\ttab\tkeep red ?rtl ?bell"),
            "{rendered:?}"
        );
        assert!(!rendered.contains('\x1b'), "{rendered:?}");
        assert!(!rendered.contains('\u{202e}'), "{rendered:?}");
        assert!(!rendered.contains('\x07'), "{rendered:?}");
    }

    #[test]
    fn trailing_blank_lines_are_preserved() {
        assert_eq!(
            render("answer\n\n\n", DisplayCaps::plain()),
            vec!["answer", "", "", ""]
        );
    }

    #[test]
    fn unmatched_fence_marker_stays_literal() {
        let lines = render("```sh\nno close **here**", DisplayCaps::plain());
        assert_eq!(lines.first().map(String::as_str), Some("```sh"));
        assert!(lines.iter().any(|line| line.contains("**here**")));
    }

    #[test]
    fn hostile_controls_are_stripped_before_styling() {
        let rendered = render("safe \x1b[31mred?\x1b[0m \x07bell", DisplayCaps::plain()).join("\n");
        assert!(!rendered.contains('\x1b'));
        assert!(!rendered.contains('\x07'));
        assert!(rendered.contains("safe red?"), "{rendered:?}");
        assert!(rendered.contains("bell"), "{rendered:?}");
    }

    #[test]
    fn unmatched_markers_are_preserved_and_no_color_has_no_sgr() {
        let text = "**unclosed and `tick and - not a bullet";
        let rendered = render(text, DisplayCaps::plain()).join("\n");
        assert_eq!(rendered, text);
        assert!(!rendered.contains('\x1b'));
    }
}
