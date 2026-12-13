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
//! only the final rows that can be shown as borrowed slices. The rest is
//! validated and counted without retaining or sanitizing every line. A clipped
//! diff also keeps the applicable file and hunk headers, outside the body-line
//! budget, so the retained tail still has file and line context. Raw command
//! text is sanitized only when a retained line is rendered.

use std::collections::{HashSet, VecDeque};

use crate::agent::display;
use crate::agent::plain_theme::THEME;

const SUCCESS_TAIL: usize = 5;
const FAILURE_TAIL: usize = 15;

/// Where a clipped preview's omitted lines can be found. The caller resolves
/// this lazily so an all-shown diff never creates a redundant copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OmissionLocation {
    /// A private file, or a trajectory verified to already hold the bytes.
    FullOutput(String),
    /// The trajectory will contain the output once this step is saved.
    TrajectoryAfterStep(String),
}

/// Number of final output lines the plain renderer keeps for this result.
pub(super) fn tail_limit(meta: display::OutputMeta) -> usize {
    if meta.timed_out || meta.returncode != 0 {
        FAILURE_TAIL
    } else {
        SUCCESS_TAIL
    }
}

/// Render a command's stdout as a unified diff when it is one.
///
/// Returns `None` for empty output, malformed hunks, or text that merely
/// contains diff-like punctuation. The caller can then fall back to
/// [`output_lines`] without changing the raw output.
pub(super) fn output(
    meta: display::OutputMeta,
    raw: &str,
    caps: display::DisplayCaps,
    location: &mut dyn FnMut(usize) -> Option<OmissionLocation>,
) -> Option<Vec<String>> {
    if !looks_like_diff(raw) {
        return None;
    }

    let limit = tail_limit(meta);
    let parsed = parse(raw, limit)?;
    let old_width = parsed.max_old.to_string().len().max(3);
    let new_width = parsed.max_new.to_string().len().max(3);

    let mut out = vec![display::output_header(meta, caps)];
    if parsed.rows.count <= limit {
        for row in parsed.rows.iter() {
            out.push(render_line(&row.kind, caps, old_width, new_width));
        }
    } else {
        let mut body = Vec::new();
        let mut rendered_headers = HashSet::new();
        let mut tail_headers = 0usize;
        for row in parsed.rows.iter() {
            match &row.kind {
                BodyLine::HeaderOld(text) => {
                    tail_headers += 1;
                    if rendered_headers.insert(source_row_key(text)) {
                        body.push(render_line(&row.kind, caps, old_width, new_width));
                    }
                }
                BodyLine::HeaderNew(text) => {
                    tail_headers += 1;
                    if let Some(file) = row.file {
                        push_header(
                            &mut body,
                            &mut rendered_headers,
                            BodyLine::HeaderOld(file.old),
                            caps,
                            old_width,
                            new_width,
                        );
                    }
                    if rendered_headers.insert(source_row_key(text)) {
                        body.push(render_line(&row.kind, caps, old_width, new_width));
                    }
                }
                BodyLine::Hunk(text) => {
                    tail_headers += 1;
                    push_file_headers(
                        &mut body,
                        &mut rendered_headers,
                        row.file,
                        caps,
                        old_width,
                        new_width,
                    );
                    if rendered_headers.insert(source_row_key(text)) {
                        body.push(render_line(&row.kind, caps, old_width, new_width));
                    }
                }
                BodyLine::Context { .. }
                | BodyLine::Removed { .. }
                | BodyLine::Added { .. }
                | BodyLine::NoNewline(_) => {
                    push_file_headers(
                        &mut body,
                        &mut rendered_headers,
                        row.file,
                        caps,
                        old_width,
                        new_width,
                    );
                    if let Some(hunk) = row.hunk {
                        push_header(
                            &mut body,
                            &mut rendered_headers,
                            BodyLine::Hunk(hunk),
                            caps,
                            old_width,
                            new_width,
                        );
                    }
                    body.push(render_line(&row.kind, caps, old_width, new_width));
                }
                BodyLine::Meta(_) | BodyLine::Other(_) => {
                    body.push(render_line(&row.kind, caps, old_width, new_width));
                }
            }
        }

        // Every non-header row in the retained tail is shown. Headers can also
        // be re-emitted above a body row, so count distinct header source rows
        // rather than assuming the whole tail is all that was displayed.
        let shown_originals = (parsed.rows.tail.len() - tail_headers) + rendered_headers.len();
        let omitted = parsed.rows.count.saturating_sub(shown_originals);
        if omitted > 0 {
            out.push(marker_line(omitted, location(omitted), caps));
        }
        out.extend(body);
    }
    Some(out)
}

/// Plain output preview for non-diff commands: the final five lines on success
/// or fifteen on failure/timeout, with the omitted count and location above.
pub(super) fn output_lines(
    meta: display::OutputMeta,
    raw: &str,
    caps: display::DisplayCaps,
    location: &mut dyn FnMut(usize) -> Option<OmissionLocation>,
) -> Vec<String> {
    let limit = tail_limit(meta);
    let mut out = vec![display::output_header(meta, caps)];
    let start = raw.lines().count().saturating_sub(limit);
    if start > 0 {
        out.push(marker_line(start, location(start), caps));
    }
    for line in raw.lines().skip(start) {
        out.push(format!(
            "  {}",
            display::paint(caps, THEME.muted, &display::sanitize_terminal_text(line))
        ));
    }
    out
}

fn marker_line(
    omitted: usize,
    location: Option<OmissionLocation>,
    caps: display::DisplayCaps,
) -> String {
    let mut marker = format!(
        "… {omitted} more line{}",
        if omitted == 1 { "" } else { "s" }
    );
    if let Some(location) = location {
        let (label, path) = match location {
            OmissionLocation::FullOutput(path) => ("full output", path),
            OmissionLocation::TrajectoryAfterStep(path) => ("trajectory after step", path),
        };
        let path = display::sanitize_terminal_text(&path).replace(['\n', '\r'], " ");
        marker.push_str(&format!(" · {label}: {path}"));
    }
    format!("  {}", display::paint(caps, THEME.muted, &marker))
}

/// Identify a header by its source row, never by its text. Identical headers
/// from different files or hunks are separate lines and must both be shown.
fn source_row_key(text: &str) -> (usize, usize) {
    (text.as_ptr() as usize, text.len())
}

fn push_header(
    out: &mut Vec<String>,
    rendered: &mut HashSet<(usize, usize)>,
    line: BodyLine<'_>,
    caps: display::DisplayCaps,
    old_width: usize,
    new_width: usize,
) {
    let key = match &line {
        BodyLine::HeaderOld(text) | BodyLine::HeaderNew(text) | BodyLine::Hunk(text) => {
            source_row_key(text)
        }
        _ => return,
    };
    if rendered.insert(key) {
        out.push(render_line(&line, caps, old_width, new_width));
    }
}

fn push_file_headers(
    out: &mut Vec<String>,
    rendered: &mut HashSet<(usize, usize)>,
    file: Option<FileContext<'_>>,
    caps: display::DisplayCaps,
    old_width: usize,
    new_width: usize,
) {
    if let Some(file) = file {
        push_header(
            out,
            rendered,
            BodyLine::HeaderOld(file.old),
            caps,
            old_width,
            new_width,
        );
        push_header(
            out,
            rendered,
            BodyLine::HeaderNew(file.new),
            caps,
            old_width,
            new_width,
        );
    }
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

#[derive(Debug)]
struct BodyRows<'a> {
    tail: VecDeque<Row<'a>>,
    count: usize,
    limit: usize,
}

impl<'a> BodyRows<'a> {
    fn new(limit: usize) -> Self {
        Self {
            tail: VecDeque::with_capacity(limit),
            count: 0,
            limit,
        }
    }

    fn push(&mut self, kind: BodyLine<'a>, file: Option<FileContext<'a>>, hunk: Option<&'a str>) {
        if self.tail.len() == self.limit {
            self.tail.pop_front();
        }
        self.tail.push_back(Row { kind, file, hunk });
        self.count += 1;
    }

    fn iter(&self) -> impl Iterator<Item = &Row<'a>> {
        self.tail.iter()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileContext<'a> {
    old: &'a str,
    new: &'a str,
}

#[derive(Debug)]
struct Row<'a> {
    kind: BodyLine<'a>,
    file: Option<FileContext<'a>>,
    hunk: Option<&'a str>,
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

fn parse(raw: &str, limit: usize) -> Option<ParsedDiff<'_>> {
    let mut lines = raw.lines().peekable();
    let mut parsed = ParsedDiff {
        rows: BodyRows::new(limit),
        max_old: 0,
        max_new: 0,
    };
    let mut headers_seen = false;
    let mut any_header_pair = false;
    let mut valid_hunks = 0usize;
    let mut hunk: Option<HunkState> = None;
    let mut pending: Option<&str> = None;
    let mut file: Option<FileContext<'_>> = None;
    let mut current_hunk: Option<&str> = None;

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
                    parsed
                        .rows
                        .push(BodyLine::NoNewline(raw_line), file, current_hunk);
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
                    parsed.rows.push(
                        BodyLine::Context {
                            old,
                            new,
                            text: &raw_line[1..],
                        },
                        file,
                        current_hunk,
                    );
                    continue;
                }
                Some(b'-') if state.old_remaining > 0 => {
                    let old = state.old_start;
                    state.old_remaining -= 1;
                    if state.old_remaining > 0 {
                        state.old_start = state.old_start.checked_add(1)?;
                    }
                    parsed.rows.push(
                        BodyLine::Removed {
                            old,
                            text: &raw_line[1..],
                        },
                        file,
                        current_hunk,
                    );
                    continue;
                }
                Some(b'+') if state.new_remaining > 0 => {
                    let new = state.new_start;
                    state.new_remaining -= 1;
                    if state.new_remaining > 0 {
                        state.new_start = state.new_start.checked_add(1)?;
                    }
                    parsed.rows.push(
                        BodyLine::Added {
                            new,
                            text: &raw_line[1..],
                        },
                        file,
                        current_hunk,
                    );
                    continue;
                }
                _ => return None,
            }
        }

        if raw_line.starts_with("diff --git ") {
            headers_seen = false;
            file = None;
            current_hunk = None;
            parsed.rows.push(BodyLine::Meta(raw_line), None, None);
            continue;
        }

        if raw_line.starts_with("--- ") && lines.peek().is_some_and(|next| next.starts_with("+++ "))
        {
            headers_seen = true;
            any_header_pair = true;
            let old = raw_line;
            let new = lines.next()?;
            file = Some(FileContext { old, new });
            current_hunk = None;
            parsed.rows.push(BodyLine::HeaderOld(old), file, None);
            parsed.rows.push(BodyLine::HeaderNew(new), file, None);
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
            current_hunk = Some(raw_line);
            parsed
                .rows
                .push(BodyLine::Hunk(raw_line), file, Some(raw_line));
            hunk = Some(HunkState {
                old_start,
                new_start,
                old_remaining: old_count,
                new_remaining: new_count,
            });
            continue;
        }

        if raw_line.starts_with('\\') {
            parsed
                .rows
                .push(BodyLine::NoNewline(raw_line), file, current_hunk);
        } else if is_metadata_line(raw_line) {
            parsed
                .rows
                .push(BodyLine::Meta(raw_line), file, current_hunk);
        } else {
            parsed
                .rows
                .push(BodyLine::Other(raw_line), file, current_hunk);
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
        BodyLine::Meta(text) => format!("  {}", paint_sanitized(caps, THEME.muted, text)),
        BodyLine::HeaderOld(text) => format!("  {}", paint_sanitized(caps, THEME.red, text)),
        BodyLine::HeaderNew(text) => format!("  {}", paint_sanitized(caps, THEME.green, text)),
        BodyLine::Hunk(text) => format!("  {}", paint_sanitized(caps, THEME.muted, text)),
        BodyLine::Context { old, new, text } => {
            let text = display::sanitize_terminal_text(text);
            format!(
                "  {}",
                display::paint(
                    caps,
                    THEME.muted,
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
                    THEME.red,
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
                    THEME.green,
                    &format!("{:>old_width$} {new:>new_width$} {separator} +{text}", ""),
                )
            )
        }
        BodyLine::NoNewline(text) => format!("  {}", paint_sanitized(caps, THEME.muted, text)),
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

    fn render(
        meta: display::OutputMeta,
        raw: &str,
        caps: display::DisplayCaps,
        location: Option<OmissionLocation>,
    ) -> Option<Vec<String>> {
        let mut location = |_: usize| location.clone();
        output(meta, raw, caps, &mut location)
    }

    fn render_lines(
        meta: display::OutputMeta,
        raw: &str,
        caps: display::DisplayCaps,
        location: Option<OmissionLocation>,
    ) -> Vec<String> {
        let mut location = |_: usize| location.clone();
        output_lines(meta, raw, caps, &mut location)
    }

    fn meta(returncode: i32) -> display::OutputMeta {
        display::OutputMeta {
            returncode,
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

    const CLIPPED_DIFF: &str = "\
--- a/first.txt
+++ b/first.txt
@@ -1,10 +1,10 @@
 context 1
 context 2
 context 3
 context 4
 context 5
 context 6
 context 7
 context 8
 context 9
 context 10
--- a/second.txt
+++ b/second.txt
@@ -20 +20 @@
 context second
";

    const ALL_SHOWN_DUPLICATE_HEADERS: &str = "\
--- a/same.txt
+++ b/same.txt
@@ -1 +1 @@
 same one
--- a/same.txt
+++ b/same.txt
@@ -1 +1 @@
 same two
";

    #[test]
    fn git_diff_colour_snapshot() {
        let rendered = render(meta(0), GIT_DIFF, display::DisplayCaps::ansi(), None).unwrap();
        assert_snapshot!("plain_diff_git_ansi", rendered.join("\n"));
    }

    #[test]
    fn git_diff_no_colour_snapshot() {
        let rendered = render(meta(0), GIT_DIFF, display::DisplayCaps::plain(), None).unwrap();
        assert_snapshot!("plain_diff_git_no_color", rendered.join("\n"));
    }

    #[test]
    fn clipped_diff_colour_snapshot() {
        let rendered = render(
            meta(0),
            CLIPPED_DIFF,
            display::DisplayCaps::ansi(),
            Some(OmissionLocation::FullOutput("/tmp/full diff.txt".into())),
        )
        .unwrap();
        assert_snapshot!("plain_diff_clipped_ansi", rendered.join("\n"));
    }

    #[test]
    fn clipped_diff_no_colour_snapshot() {
        let rendered = render(
            meta(0),
            CLIPPED_DIFF,
            display::DisplayCaps::plain(),
            Some(OmissionLocation::FullOutput("/tmp/full diff.txt".into())),
        )
        .unwrap();
        assert_snapshot!("plain_diff_clipped_no_color", rendered.join("\n"));
    }

    #[test]
    fn all_lines_shown_with_duplicate_headers_colour_snapshot() {
        let rendered = render(
            meta(0),
            ALL_SHOWN_DUPLICATE_HEADERS,
            display::DisplayCaps::ansi(),
            Some(OmissionLocation::FullOutput("/tmp/full diff.txt".into())),
        )
        .unwrap();
        let joined = rendered.join("\n");
        assert!(!joined.contains("more line"));
        assert!(!joined.contains("full output"));
        assert_eq!(joined.matches("--- a/same.txt").count(), 2);
        assert_eq!(joined.matches("+++ b/same.txt").count(), 2);
        assert_eq!(joined.matches("@@ -1 +1 @@").count(), 2);
        assert_snapshot!("plain_diff_all_shown_ansi", joined);
    }

    #[test]
    fn all_lines_shown_with_duplicate_headers_no_colour_snapshot() {
        let rendered = render(
            meta(0),
            ALL_SHOWN_DUPLICATE_HEADERS,
            display::DisplayCaps::plain(),
            Some(OmissionLocation::FullOutput("/tmp/full diff.txt".into())),
        )
        .unwrap();
        let joined = rendered.join("\n");
        assert!(!joined.contains("more line"));
        assert!(!joined.contains("full output"));
        assert_eq!(joined.matches("--- a/same.txt").count(), 2);
        assert_eq!(joined.matches("+++ b/same.txt").count(), 2);
        assert_eq!(joined.matches("@@ -1 +1 @@").count(), 2);
        assert_snapshot!("plain_diff_all_shown_no_color", joined);
    }

    #[test]
    fn omitted_count_is_stable_for_bare_no_color_and_dumb() {
        let cases = [
            display::DisplayCaps::resolve(true, true, true, Some("xterm")),
            display::DisplayCaps::resolve(true, true, false, Some("dumb")),
        ];
        for caps in cases {
            let git = render(
                meta(0),
                GIT_DIFF,
                caps,
                Some(OmissionLocation::FullOutput("/tmp/full.txt".into())),
            )
            .unwrap()
            .join("\n");
            assert!(git.contains("… 2 more lines · full output: /tmp/full.txt"));
            assert!(!git.contains("\u{1b}["));

            let clipped = render(
                meta(0),
                CLIPPED_DIFF,
                caps,
                Some(OmissionLocation::FullOutput("/tmp/full.txt".into())),
            )
            .unwrap()
            .join("\n");
            assert!(clipped.contains("… 9 more lines · full output: /tmp/full.txt"));
            assert!(!clipped.contains("\u{1b}["));

            let all_shown = render(
                meta(0),
                ALL_SHOWN_DUPLICATE_HEADERS,
                caps,
                Some(OmissionLocation::FullOutput("/tmp/full.txt".into())),
            )
            .unwrap()
            .join("\n");
            assert!(!all_shown.contains("more line"));
            assert!(!all_shown.contains("full output"));
        }
    }

    #[test]
    fn location_resolver_is_lazy_and_receives_the_actual_omitted_count() {
        let mut calls = Vec::new();
        let mut location = |omitted| {
            calls.push(omitted);
            Some(OmissionLocation::FullOutput("/tmp/full.txt".into()))
        };
        let rendered = output(
            meta(0),
            ALL_SHOWN_DUPLICATE_HEADERS,
            display::DisplayCaps::plain(),
            &mut location,
        )
        .unwrap();
        assert!(
            calls.is_empty(),
            "restored headers can make every line visible, so no location is needed"
        );
        assert!(!rendered.join("\n").contains("full output"));

        let ordinary = (1..=8)
            .map(|n| format!("ordinary {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut calls = Vec::new();
        let mut location = |omitted| {
            calls.push(omitted);
            Some(OmissionLocation::FullOutput("/tmp/ordinary.txt".into()))
        };
        let rendered = output_lines(
            meta(0),
            &ordinary,
            display::DisplayCaps::plain(),
            &mut location,
        );
        assert_eq!(calls, vec![3]);
        assert!(rendered
            .iter()
            .any(|line| line.contains("… 3 more lines · full output: /tmp/ordinary.txt")));

        let mut calls = Vec::new();
        let mut location = |omitted| {
            calls.push(omitted);
            Some(OmissionLocation::FullOutput("/tmp/clipped.txt".into()))
        };
        let rendered = output(
            meta(0),
            CLIPPED_DIFF,
            display::DisplayCaps::plain(),
            &mut location,
        )
        .unwrap();
        assert_eq!(calls, vec![9]);
        assert!(rendered
            .iter()
            .any(|line| line.contains("… 9 more lines · full output: /tmp/clipped.txt")));
    }

    #[test]
    fn output_locations_colour_snapshot() {
        assert_snapshot!(
            "plain_output_locations_ansi",
            render_locations(display::DisplayCaps::ansi())
        );
    }

    #[test]
    fn output_locations_no_colour_snapshot() {
        assert_snapshot!(
            "plain_output_locations_no_color",
            render_locations(display::DisplayCaps::plain())
        );
    }

    fn render_locations(caps: display::DisplayCaps) -> String {
        let ordinary = (1..=8)
            .map(|n| format!("ordinary {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut full = |_| Some(OmissionLocation::FullOutput("/tmp/ordinary.txt".into()));
        let mut future = |_| {
            Some(OmissionLocation::TrajectoryAfterStep(
                "/tmp/run.traj.json".into(),
            ))
        };
        [
            output_lines(meta(0), &ordinary, caps, &mut full),
            output(meta(0), CLIPPED_DIFF, caps, &mut future).unwrap(),
        ]
        .concat()
        .join("\n")
    }

    #[test]
    fn output_tail_colour_snapshot() {
        assert_snapshot!(
            "plain_output_tail_ansi",
            render_tails(display::DisplayCaps::ansi())
        );
    }

    #[test]
    fn output_tail_no_colour_snapshot() {
        assert_snapshot!(
            "plain_output_tail_no_color",
            render_tails(display::DisplayCaps::plain())
        );
    }

    fn render_tails(caps: display::DisplayCaps) -> String {
        let success = (1..=8)
            .map(|n| format!("success {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let failure = (1..=20)
            .map(|n| format!("failure {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        [
            render_lines(
                meta(0),
                &success,
                caps,
                Some(OmissionLocation::FullOutput("/tmp/success.txt".into())),
            ),
            render_lines(
                meta(7),
                &failure,
                caps,
                Some(OmissionLocation::FullOutput("/tmp/failure.txt".into())),
            ),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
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
        let rendered = render(meta(0), raw, display::DisplayCaps::plain(), None).unwrap();
        assert!(rendered
            .iter()
            .any(|line| line.contains("10  10 |  context")));
        assert!(rendered.iter().any(|line| line.contains("11     | -gone")));
        assert!(rendered.iter().any(|line| line.contains("11 | +here")));
        assert!(rendered.iter().any(|line| line.contains("12  12 |  tail")));
    }

    #[test]
    fn supports_multiple_files() {
        let rendered = render(
            meta(1),
            MULTI_FILE_DIFF,
            display::DisplayCaps::plain(),
            None,
        )
        .unwrap();
        let joined = rendered.join("\n");
        assert!(joined.contains("--- a/src/app.rs"));
        assert!(joined.contains("+++ b/src/app.rs"));
        assert!(joined.contains("--- a/README.md"));
        assert!(joined.contains("+++ b/README.md"));
        assert_eq!(joined.matches("+new").count(), 2);
    }

    #[test]
    fn rejects_prose_and_malformed_hunks() {
        assert!(render(
            meta(0),
            "this is +not -a diff\n",
            display::DisplayCaps::plain(),
            None
        )
        .is_none());
        assert!(render(
            meta(0),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n-only one line\n",
            display::DisplayCaps::plain(),
            None,
        )
        .is_none());
        assert!(render(
            meta(0),
            "diff --git a/f b/f\n+hunkless prose\n",
            display::DisplayCaps::plain(),
            None,
        )
        .is_none());
        assert!(render(
            meta(0),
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
        let rendered = render(meta(1), raw, display::DisplayCaps::plain(), None).unwrap();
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
        let rendered = render(
            meta(0),
            &raw,
            display::DisplayCaps::plain(),
            Some(OmissionLocation::FullOutput("/tmp/full diff.txt".into())),
        )
        .unwrap();
        assert_eq!(rendered.len(), 1 + 1 + 2 + 1 + SUCCESS_TAIL);
        assert!(rendered
            .iter()
            .any(|line| line.contains("… 15 more lines · full output: /tmp/full diff.txt")));
        assert!(rendered[1].contains("… 15 more lines"));
        assert!(rendered
            .iter()
            .any(|line| line.contains("16  16 |  context 16")));
        assert!(!rendered
            .iter()
            .any(|line| line.contains("context 1\n") || line.ends_with("context 1")));
    }

    #[test]
    fn retained_tail_keeps_numbering_from_later_hunks() {
        let mut raw = String::from("--- a.txt\n+++ b.txt\n@@ -50,30 +50,30 @@\n");
        for number in 0..30 {
            raw.push_str(&format!(" context {number}\n"));
        }
        let rendered = render(meta(0), &raw, display::DisplayCaps::plain(), None).unwrap();
        assert_eq!(rendered.len(), 1 + 1 + 2 + 1 + SUCCESS_TAIL);
        assert!(rendered
            .iter()
            .any(|line| line.contains("75  75 |  context 25")));
        assert!(rendered.last().unwrap().contains("79  79 |  context 29"));
        assert!(rendered.iter().any(|line| line.contains("… 25 more lines")));
    }

    #[test]
    fn failure_keeps_fifteen_final_rows() {
        let mut raw = String::from("--- a.txt\n+++ b.txt\n@@ -1,20 +1,20 @@\n");
        for number in 1..=20 {
            raw.push_str(&format!(" context {number}\n"));
        }
        let rendered = render(meta(1), &raw, display::DisplayCaps::plain(), None).unwrap();
        assert!(rendered.iter().any(|line| line.contains("… 5 more lines")));
        assert!(rendered
            .iter()
            .any(|line| line.contains("6   6 |  context 6")));
        assert!(rendered
            .iter()
            .any(|line| line.contains("20  20 |  context 20")));
        assert!(!rendered.iter().any(|line| line.contains("context 5")));
    }

    #[test]
    fn clipping_at_a_hunk_header_does_not_repeat_it() {
        let mut raw = String::from("--- a.txt\n+++ b.txt\n@@ -1,16 +1,16 @@\n");
        for number in 1..=16 {
            raw.push_str(&format!(" context {number}\n"));
        }
        let rendered = render(meta(0), &raw, display::DisplayCaps::plain(), None).unwrap();
        let joined = rendered.join("\n");
        assert_eq!(joined.matches("@@ -1,16 +1,16 @@").count(), 1);
        assert_eq!(joined.matches("--- a.txt").count(), 1);
        assert_eq!(joined.matches("+++ b.txt").count(), 1);
        assert!(joined.contains("… 11 more lines"));
        assert!(joined.contains("context 12"));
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
        assert!(render(meta(0), raw, display::DisplayCaps::plain(), None).is_none());

        let raw = "\
--- a.txt
+++ b.txt
@@ -1,1 +18446744073709551615,2 @@
-old
+new
";
        assert!(render(meta(0), raw, display::DisplayCaps::plain(), None).is_none());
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
        let rendered = render(meta(0), raw, display::DisplayCaps::plain(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(joined.contains("18446744073709551615"));
        assert!(joined.contains("-old"));
        assert!(joined.contains("+new"));
    }

    #[test]
    fn sanitizes_untrusted_diff_text_before_colouring() {
        let raw = "--- a.txt\n+++ b.txt\n@@ -1 +1 @@\n-old\u{1b}[2J\n+new\u{1b}]0;pwned\u{07}\n";
        let rendered = render(meta(0), raw, display::DisplayCaps::ansi(), None).unwrap();
        let joined = rendered.join("\n");
        assert!(!joined.contains("\u{1b}[2J"));
        assert!(!joined.contains('\u{07}'));
        assert!(joined.contains("old"));
        assert!(joined.contains("new"));
        assert!(joined.contains("\u{1b}[31m"));
        assert!(joined.contains("\u{1b}[32m"));
    }
}
