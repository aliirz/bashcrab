//! Recognise unified-diff command output for the plain frontend.
//!
//! A command that prints `git diff` or `diff -u` already contains the best
//! possible description of a change. This module turns *real* unified diffs
//! into the same bounded, numbered presentation used by the plain output
//! renderer. Anything that only resembles a diff (for example prose with a few
//! `+`/`-` bullets) is left to the ordinary output preview.
//!
//! Parsing is intentionally small and defensive: headers must occur as a
//! `---`/`+++` pair, and at least one syntactically valid `@@` hunk must have
//! line counts that agree with its body. A cheap substring check rejects
//! ordinary command output before any line-oriented work, and the parser keeps
//! only the rows that can be shown (first/last [`display::PREVIEW_HEAD`] and
//! [`display::PREVIEW_TAIL`] lines) as borrowed slices. The rest is validated
//! and counted without retaining or sanitizing every line. Raw command text is
//! sanitized only when a retained line is rendered.

use std::collections::VecDeque;

use crate::agent::display;

const META: &str = "2";
const HEADER_OLD: &str = "31";
const HEADER_NEW: &str = "32";
const HUNK: &str = "2";
const CONTEXT: &str = "2";
const REMOVED: &str = "31";
const ADDED: &str = "32";
const NO_NEWLINE: &str = "2";

/// Render a command's stdout as a unified diff when it is one.
///
/// Returns `None` for empty output, malformed hunks, or text that merely
/// contains diff-like punctuation. The caller can then fall back to
/// [`display::output_lines_with_location`] without changing the raw output.
pub(super) fn output(
    meta: display::OutputMeta,
    raw: &str,
    caps: display::DisplayCaps,
    location: Option<&str>,
) -> Option<Vec<String>> {
    if !looks_like_diff(raw) {
        return None;
    }

    let parsed = parse(raw)?;
    let old_width = parsed.max_old.to_string().len().max(3);
    let new_width = parsed.max_new.to_string().len().max(3);

    let mut out = vec![display::output_header(meta, caps)];
    let limit = display::PREVIEW_HEAD + display::PREVIEW_TAIL;
    if parsed.rows.count <= limit {
        for line in parsed.rows.head.iter().chain(parsed.rows.tail.iter()) {
            out.push(render_line(line, caps, old_width, new_width));
        }
    } else {
        let omitted = parsed.rows.count - limit;
        for line in &parsed.rows.head {
            out.push(render_line(line, caps, old_width, new_width));
        }
        let mut marker = format!(
            "… {omitted} more line{}",
            if omitted == 1 { "" } else { "s" }
        );
        if let Some(location) = location {
            let location = display::sanitize_terminal_text(location).replace(['\n', '\r'], " ");
            marker.push_str(&format!(" · full output: {location}"));
        }
        out.push(format!("  {}", display::paint(caps, META, &marker)));
        for line in &parsed.rows.tail {
            out.push(render_line(line, caps, old_width, new_width));
        }
    }
    Some(out)
}

/// Fast reject for the overwhelmingly common non-diff case. This is only a
/// precheck; [`parse`] still validates the actual structure.
fn looks_like_diff(raw: &str) -> bool {
    !raw.is_empty() && raw.contains("--- ") && raw.contains("+++ ") && raw.contains("@@ ")
}

#[derive(Debug)]
struct ParsedDiff<'a> {
    rows: BodyRows<'a>,
    max_old: u64,
    max_new: u64,
}

#[derive(Debug, Default)]
struct BodyRows<'a> {
    head: Vec<BodyLine<'a>>,
    tail: VecDeque<BodyLine<'a>>,
    count: usize,
}

impl<'a> BodyRows<'a> {
    fn push(&mut self, line: BodyLine<'a>) {
        if self.head.len() < display::PREVIEW_HEAD {
            self.head.push(line);
        } else {
            if self.tail.len() == display::PREVIEW_TAIL {
                self.tail.pop_front();
            }
            self.tail.push_back(line);
        }
        self.count += 1;
    }
}

#[derive(Debug)]
enum BodyLine<'a> {
    Meta(&'a str),
    HeaderOld(&'a str),
    HeaderNew(&'a str),
    Hunk(&'a str),
    Context { old: u64, new: u64, text: &'a str },
    Removed { old: u64, text: &'a str },
    Added { new: u64, text: &'a str },
    NoNewline(&'a str),
    Other(&'a str),
}

struct HunkState {
    old_start: u64,
    new_start: u64,
    old_remaining: u64,
    new_remaining: u64,
}

fn parse(raw: &str) -> Option<ParsedDiff<'_>> {
    let mut lines = raw.lines().peekable();
    let mut parsed = ParsedDiff {
        rows: BodyRows::default(),
        max_old: 0,
        max_new: 0,
    };
    let mut headers_seen = false;
    let mut any_header_pair = false;
    let mut valid_hunks = 0usize;
    let mut hunk: Option<HunkState> = None;
    let mut pending: Option<&str> = None;

    loop {
        let raw_line = match pending.take() {
            Some(line) => line,
            None => match lines.next() {
                Some(line) => line,
                None => break,
            },
        };

        if let Some(state) = hunk.as_mut() {
            if state.old_remaining == 0 && state.new_remaining == 0 {
                valid_hunks += 1;
                hunk = None;
                // Re-process this line outside the completed hunk.
                pending = Some(raw_line);
                continue;
            }

            match raw_line.as_bytes().first().copied() {
                Some(b'\\') => {
                    parsed.rows.push(BodyLine::NoNewline(raw_line));
                    continue;
                }
                Some(b' ') if state.old_remaining > 0 && state.new_remaining > 0 => {
                    let old = state.old_start;
                    let new = state.new_start;
                    state.old_remaining -= 1;
                    state.new_remaining -= 1;
                    // A final line at u64::MAX has no successor to number.
                    if state.old_remaining > 0 {
                        state.old_start = state.old_start.checked_add(1)?;
                    }
                    if state.new_remaining > 0 {
                        state.new_start = state.new_start.checked_add(1)?;
                    }
                    parsed.rows.push(BodyLine::Context {
                        old,
                        new,
                        text: &raw_line[1..],
                    });
                    continue;
                }
                Some(b'-') if state.old_remaining > 0 => {
                    let old = state.old_start;
                    state.old_remaining -= 1;
                    if state.old_remaining > 0 {
                        state.old_start = state.old_start.checked_add(1)?;
                    }
                    parsed.rows.push(BodyLine::Removed {
                        old,
                        text: &raw_line[1..],
                    });
                    continue;
                }
                Some(b'+') if state.new_remaining > 0 => {
                    let new = state.new_start;
                    state.new_remaining -= 1;
                    if state.new_remaining > 0 {
                        state.new_start = state.new_start.checked_add(1)?;
                    }
                    parsed.rows.push(BodyLine::Added {
                        new,
                        text: &raw_line[1..],
                    });
                    continue;
                }
                _ => return None,
            }
        }

        if raw_line.starts_with("diff --git ") {
            headers_seen = false;
            parsed.rows.push(BodyLine::Meta(raw_line));
            continue;
        }

        if raw_line.starts_with("--- ") && lines.peek().is_some_and(|next| next.starts_with("+++ "))
        {
            headers_seen = true;
            any_header_pair = true;
            parsed.rows.push(BodyLine::HeaderOld(raw_line));
            parsed.rows.push(BodyLine::HeaderNew(lines.next()?));
            continue;
        }

        if let Some((old_start, old_count, new_start, new_count)) = hunk_header(raw_line) {
            if !headers_seen {
                return None;
            }
            let old_last = old_start.checked_add(old_count.saturating_sub(1))?;
            let new_last = new_start.checked_add(new_count.saturating_sub(1))?;
            parsed.max_old = parsed.max_old.max(old_last);
            parsed.max_new = parsed.max_new.max(new_last);
            parsed.rows.push(BodyLine::Hunk(raw_line));
            hunk = Some(HunkState {
                old_start,
                new_start,
                old_remaining: old_count,
                new_remaining: new_count,
            });
            continue;
        }

        if raw_line.starts_with('\\') {
            parsed.rows.push(BodyLine::NoNewline(raw_line));
        } else if is_metadata_line(raw_line) {
            parsed.rows.push(BodyLine::Meta(raw_line));
        } else {
            parsed.rows.push(BodyLine::Other(raw_line));
        }
    }

    if let Some(state) = hunk {
        if state.old_remaining == 0 && state.new_remaining == 0 {
            valid_hunks += 1;
        } else {
            return None;
        }
    }

    if !any_header_pair || valid_hunks == 0 {
        return None;
    }

    Some(parsed)
}

fn hunk_header(line: &str) -> Option<(u64, u64, u64, u64)> {
    if !line.starts_with("@@ ") {
        return None;
    }
    let rest = &line[3..];
    let end = rest.find(" @@")?;
    let ranges = &rest[..end];
    let mut parts = ranges.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    if parts.next().is_some() {
        return None;
    }
    let (old_start, old_count) = parse_range(old)?;
    let (new_start, new_count) = parse_range(new)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_range(range: &str) -> Option<(u64, u64)> {
    let mut parts = range.split(',');
    let start = parts.next()?.parse::<u64>().ok()?;
    let count = match parts.next() {
        Some(value) => value.parse::<u64>().ok()?,
        None => 1,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((start, count))
}

fn is_metadata_line(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "index ",
        "new file mode ",
        "deleted file mode ",
        "old mode ",
        "new mode ",
        "similarity index ",
        "dissimilarity index ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
        "Binary files ",
        "GIT binary patch",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

fn render_line(
    line: &BodyLine<'_>,
    caps: display::DisplayCaps,
    old_width: usize,
    new_width: usize,
) -> String {
    let separator = if caps.unicode { "│" } else { "|" };
    match line {
        BodyLine::Meta(text) => format!("  {}", paint_sanitized(caps, META, text)),
        BodyLine::HeaderOld(text) => format!("  {}", paint_sanitized(caps, HEADER_OLD, text)),
        BodyLine::HeaderNew(text) => format!("  {}", paint_sanitized(caps, HEADER_NEW, text)),
        BodyLine::Hunk(text) => format!("  {}", paint_sanitized(caps, HUNK, text)),
        BodyLine::Context { old, new, text } => {
            let text = display::sanitize_terminal_text(text);
            format!(
                "  {}",
                display::paint(
                    caps,
                    CONTEXT,
                    &format!("{old:>old_width$} {new:>new_width$} {separator}  {text}"),
                )
            )
        }
        BodyLine::Removed { old, text } => {
            let text = display::sanitize_terminal_text(text);
            format!(
                "  {}",
                display::paint(
                    caps,
                    REMOVED,
                    &format!("{old:>old_width$} {:>new_width$} {separator} -{text}", ""),
                )
            )
        }
        BodyLine::Added { new, text } => {
            let text = display::sanitize_terminal_text(text);
            format!(
                "  {}",
                display::paint(
                    caps,
                    ADDED,
                    &format!("{:>old_width$} {new:>new_width$} {separator} +{text}", ""),
                )
            )
        }
        BodyLine::NoNewline(text) => format!("  {}", paint_sanitized(caps, NO_NEWLINE, text)),
        BodyLine::Other(text) => format!("  {}", display::sanitize_terminal_text(text)),
    }
}

fn paint_sanitized(caps: display::DisplayCaps, code: &str, text: &str) -> String {
    display::paint(caps, code, &display::sanitize_terminal_text(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use insta::assert_snapshot;

    fn meta() -> display::OutputMeta {
        display::OutputMeta {
            returncode: 0,
            duration_ms: 12,
            timed_out: false,
            lines: 10,
        }
    }

    const GIT_DIFF: &str = "\
diff --git a/src/app.rs b/src/app.rs
index 1234567..89abcde 100644
--- a/src/app.rs
+++ b/src/app.rs
@@ -1,3 +1,3 @@
 fn main() {
-    old_call();
+    new_call();
 }
";

    const MULTI_FILE_DIFF: &str = "\
--- a/src/app.rs
+++ b/src/app.rs
@@ -1 +1 @@
-old
+new
--- a/README.md
+++ b/README.md
@@ -2 +2 @@
-old prose
+new prose
";
    #[test]
    fn git_diff_colour_snapshot() {
        let rendered = output(meta(), GIT_DIFF, display::DisplayCaps::ansi(), None).unwrap();
        assert_snapshot!("plain_diff_git_ansi", rendered.join("\n"));
    }

    #[test]
    fn git_diff_no_colour_snapshot() {
        let rendered = output(meta(), GIT_DIFF, display::DisplayCaps::plain(), None).unwrap();
        assert_snapshot!("plain_diff_git_no_color", rendered.join("\n"));
    }

    #[test]
    fn diff_u_assigns_old_and_new_line_numbers() {
        let raw = "\
--- old.txt\t2024-01-01 00:00:00
+++ new.txt\t2024-01-02 00:00:00
@@ -10,3 +10,3 @@
 context
-gone
+here
 tail
";
        let rendered = output(meta(), raw, display::DisplayCaps::plain(), None).unwrap();
        assert!(rendered
            .iter()
            .any(|line| line.contains("10  10 |  context")));
        assert!(rendered.iter().any(|line| line.contains("11     | -gone")));
        assert!(rendered.iter().any(|line| line.contains("11 | +here")));
        assert!(rendered.iter().any(|line| line.contains("12  12 |  tail")));
    }

    #[test]
    fn supports_multiple_files() {
        let rendered =
            output(meta(), MULTI_FILE_DIFF, display::DisplayCaps::plain(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(joined.contains("--- a/src/app.rs"));
        assert!(joined.contains("+++ b/src/app.rs"));
        assert!(joined.contains("--- a/README.md"));
        assert!(joined.contains("+++ b/README.md"));
        assert_eq!(joined.matches("+new").count(), 2);
    }

    #[test]
    fn rejects_prose_and_malformed_hunks() {
        assert!(output(
            meta(),
            "this is +not -a diff\n",
            display::DisplayCaps::plain(),
            None
        )
        .is_none());
        assert!(output(
            meta(),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n-only one line\n",
            display::DisplayCaps::plain(),
            None,
        )
        .is_none());
        assert!(output(
            meta(),
            "diff --git a/f b/f\n+hunkless prose\n",
            display::DisplayCaps::plain(),
            None,
        )
        .is_none());
        assert!(output(
            meta(),
            "--- a\n+++ b\n@@ -1,x +1,1 @@\n-old\n+new\n",
            display::DisplayCaps::plain(),
            None,
        )
        .is_none());
    }

    #[test]
    fn preserves_other_lines_and_no_newline_marker() {
        let raw = r#"Leading mail header
--- a.txt
+++ b.txt
@@ -1 +1 @@
-old
\ No newline at end of file
+new
\ No newline at end of file
trailing note
"#;
        let rendered = output(meta(), raw, display::DisplayCaps::plain(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(joined.contains("Leading mail header"));
        assert!(joined.contains("trailing note"));
        assert_eq!(joined.matches("\\ No newline at end of file").count(), 2);
    }

    #[test]
    fn long_diff_is_bounded_and_names_full_output() {
        let mut raw = String::from("--- a.txt\n+++ b.txt\n@@ -1,20 +1,20 @@\n");
        for number in 1..=20 {
            raw.push_str(&format!(" context {number}\n"));
        }
        let rendered = output(
            meta(),
            &raw,
            display::DisplayCaps::plain(),
            Some("/tmp/full diff.txt"),
        )
        .unwrap();
        assert_eq!(
            rendered.len(),
            1 + display::PREVIEW_HEAD + 1 + display::PREVIEW_TAIL
        );
        assert!(rendered
            .iter()
            .any(|line| line.contains("… 13 more lines · full output: /tmp/full diff.txt")));
    }

    #[test]
    fn retained_tail_keeps_numbering_from_later_hunks() {
        let mut raw = String::from("--- a.txt\n+++ b.txt\n@@ -50,30 +50,30 @@\n");
        for number in 0..30 {
            raw.push_str(&format!(" context {number}\n"));
        }
        let rendered = output(meta(), &raw, display::DisplayCaps::plain(), None).unwrap();
        assert_eq!(
            rendered.len(),
            1 + display::PREVIEW_HEAD + 1 + display::PREVIEW_TAIL
        );
        assert!(rendered[4].contains("50  50 |  context 0"));
        assert!(rendered.last().unwrap().contains("79  79 |  context 29"));
        assert!(rendered.iter().any(|line| line.contains("… 23 more lines")));
    }

    #[test]
    fn rejects_hunk_ranges_with_overflowing_end_line() {
        let raw = "\
--- a.txt
+++ b.txt
@@ -18446744073709551615,2 +1,1 @@
-old
+new
";
        assert!(output(meta(), raw, display::DisplayCaps::plain(), None).is_none());

        let raw = "\
--- a.txt
+++ b.txt
@@ -1,1 +18446744073709551615,2 @@
-old
+new
";
        assert!(output(meta(), raw, display::DisplayCaps::plain(), None).is_none());
    }

    #[test]
    fn accepts_last_representable_line_number() {
        let raw = "\
--- a.txt
+++ b.txt
@@ -18446744073709551615 +18446744073709551615 @@
-old
+new
";
        let rendered = output(meta(), raw, display::DisplayCaps::plain(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(joined.contains("18446744073709551615"));
        assert!(joined.contains("-old"));
        assert!(joined.contains("+new"));
    }

    #[test]
    fn sanitizes_untrusted_diff_text_before_colouring() {
        let raw = "--- a.txt\n+++ b.txt\n@@ -1 +1 @@\n-old\u{1b}[2J\n+new\u{1b}]0;pwned\u{07}\n";
        let rendered = output(meta(), raw, display::DisplayCaps::ansi(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(!joined.contains("\u{1b}[2J"));
        assert!(!joined.contains('\u{07}'));
        assert!(joined.contains("old"));
        assert!(joined.contains("new"));
        assert!(joined.contains("\u{1b}[31m"));
        assert!(joined.contains("\u{1b}[32m"));
    }
}
