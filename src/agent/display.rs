//! Readable terminal rendering for the plain frontend.
//!
//! This module is deliberately UI-only: it never mutates messages, actions or
//! trajectories. The Ledger and the git-diff collector can reuse the same
//! primitives without going through [`crate::agent::PlainUi`].

use std::io::IsTerminal;

/// Terminal capabilities used by the plain renderer.
///
/// `interactive` means stdout **and** stderr are terminals. A piped stdout must
/// never receive escape codes or a spinner, even if stderr is a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayCaps {
    pub color: bool,
    pub unicode: bool,
    pub interactive: bool,
}

impl Default for DisplayCaps {
    fn default() -> Self {
        Self::detect()
    }
}

impl DisplayCaps {
    pub fn detect() -> Self {
        Self::detect_with(
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal(),
        )
    }

    pub fn detect_with(stdout_tty: bool, stderr_tty: bool) -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        let term = std::env::var("TERM").ok();
        Self::resolve(stdout_tty, stderr_tty, no_color, term.as_deref())
    }

    /// Pure capability resolution (kept separate so tests need no env races).
    pub fn resolve(stdout_tty: bool, stderr_tty: bool, no_color: bool, term: Option<&str>) -> Self {
        let dumb = term
            .map(|t| t.eq_ignore_ascii_case("dumb"))
            .unwrap_or(false);
        Self {
            color: stdout_tty && !no_color && !dumb,
            unicode: !dumb,
            // TERM=dumb must never receive carriage-return spinner frames.
            interactive: stdout_tty && stderr_tty && !dumb,
        }
    }

    /// No colour, no spinner, ASCII glyphs. Used by tests and non-TTY logs.
    pub fn plain() -> Self {
        Self {
            color: false,
            unicode: false,
            interactive: false,
        }
    }

    /// ANSI colour + Unicode glyphs, but no transient spinner.
    pub fn ansi() -> Self {
        Self {
            color: true,
            unicode: true,
            interactive: false,
        }
    }
}

/// Semantic colour tokens for conversation presentation (research P0-6).
/// Prefer ANSI-16 so terminal themes remap them; muted stays grey 243 (#115).
const ACCENT: &str = "35"; // magenta — paths / emphasis
const COMMAND: &str = "1";
const GREEN: &str = "32";
const GREEN_BOLD: &str = "1;32";
const CYAN: &str = "36";
const RED: &str = "31";
const YELLOW: &str = "33";
/// Yellow without ANSI dim — dim+colour is often unreadable on light themes.
const YELLOW_SOFT: &str = "33";
/// Secondary / muted labels only. xterm grey 243 stays legible on light
/// backgrounds; ANSI dim (`2`) often becomes faint grey-on-cream.
pub const SECONDARY: &str = "38;5;243";
pub const SUCCESS: &str = "32";
pub const ERROR: &str = "31";
pub const WARNING: &str = "33";
/// Legacy plain-frontend prompt accent (kept for non-conversation `$` prompts).
const PROMPT_LEGACY: &str = "1;38;5;208";

/// Wrap `text` in an SGR style unless colour is disabled.
pub fn paint(caps: DisplayCaps, code: &str, text: &str) -> String {
    if caps.color && !text.is_empty() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Paint a small secondary label (hints, status). Honours [`DisplayCaps::color`]
/// / `NO_COLOR`. Body text must not use this — use the default foreground.
pub fn secondary(caps: DisplayCaps, text: &str) -> String {
    paint(caps, SECONDARY, text)
}

pub fn format_clock(elapsed_secs: u64) -> String {
    format!("{:02}:{:02}", elapsed_secs / 60, elapsed_secs % 60)
}

pub fn format_duration(duration_ms: u64) -> String {
    if duration_ms < 1000 {
        format!("{duration_ms} ms")
    } else {
        format!("{:.1} s", duration_ms as f64 / 1000.0)
    }
}

/// Best-effort terminal width. `COLUMNS` is honoured even when stdout is piped,
/// which keeps snapshots and non-TTY capture deterministic.
pub fn terminal_width() -> usize {
    std::io::stdout()
        .is_terminal()
        .then(crossterm::terminal::size)
        .and_then(Result::ok)
        .map(|(w, _)| w as usize)
        .filter(|w| *w >= 20)
        .or_else(|| {
            std::env::var("COLUMNS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(80)
        .max(20)
}

fn dash(caps: DisplayCaps) -> &'static str {
    if caps.unicode {
        "─"
    } else {
        "-"
    }
}

/// Format a dollar cost with enough precision to show sub-cent changes.
pub fn format_cost(cost: f64) -> String {
    if cost != 0.0 && cost.abs() < 1e-8 {
        return format!("${cost:.3e}");
    }
    let mut text = format!("${cost:.8}");
    // Keep four decimals for round costs, more for small metered replies.
    for _ in 0..4 {
        if !text.ends_with('0') {
            break;
        }
        text.pop();
    }
    text
}

/// One full-width step header: `── step 1 · $0.0000 · 00:04 ──`.
/// Callers print one blank line before it and nothing between it and the thought.
pub fn step_header(
    step: u64,
    cost: f64,
    elapsed_secs: u64,
    width: usize,
    caps: DisplayCaps,
) -> String {
    let dash = dash(caps);
    let label = format!(
        " step {step} · {} · {} ",
        format_cost(cost),
        format_clock(elapsed_secs)
    );
    let prefix = format!("{dash}{dash}");
    let used = prefix.chars().count() + label.chars().count();
    let mut plain = format!("{prefix}{label}");
    if width > used {
        plain.push_str(&dash.repeat(width - used));
    }
    // Plain step rules keep the legacy orange accent so coloured diffs' file
    // sanitization checks (no injected SGR 35 from worktree contents) stay valid.
    paint(caps, PROMPT_LEGACY, &plain)
}

/// Remove fenced code blocks from assistant prose. Commands are rendered once
/// by [`command_lines`] from the structured action list, never from the fence.
pub fn assistant_text(content: &str, actions: &[crate::model::Action]) -> String {
    let mut out = String::new();
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("```") {
            let mut body = Vec::new();
            let close = lines.by_ref().find(|next| {
                if next.trim() == "```" {
                    true
                } else {
                    body.push(*next);
                    false
                }
            });
            let body = body.join("\n");
            if close.is_some() && actions.iter().any(|a| a.command.trim() == body.trim()) {
                continue;
            }
            out.push_str(line);
            out.push('\n');
            out.push_str(&body);
            out.push('\n');
            if let Some(end) = close {
                out.push_str(end);
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim()
        .trim_start_matches("THOUGHT:")
        .trim_start_matches("Thought:")
        .trim()
        .to_string()
}

/// Remove terminal escape sequences and unsafe control characters from text
/// that may have come from a model or command output. Printable text is kept.
pub fn sanitize_terminal_text(input: &str) -> String {
    crate::agent::change_diff::sanitize_terminal_text(input)
}

/// Command display keeps tabs (the terminal can render them) but removes ESC
/// and other terminal controls. The executable command string is never changed;
/// this is applied only to the copy sent to a terminal/UI.
pub fn sanitize_command_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '\x1b' => out.push_str("\\x1b"),
            '\n' => out.push('\n'),
            '\t' => out.push('\t'),
            character if character.is_control() || is_bidi_control(character) => {
                out.extend(character.escape_unicode())
            }
            character => out.push(character),
        }
    }
    out
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// Simple shell token classes. Spans always borrow the original line, so
/// rendering them with SGR codes cannot change the visible command text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellStyle {
    Plain,
    Command,
    Flag,
    String,
    Variable,
    Operator,
    Comment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellSpan<'a> {
    pub text: &'a str,
    pub style: ShellStyle,
}

fn is_operator_byte(byte: u8) -> bool {
    matches!(byte, b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')')
}

/// Tokenize one (already sanitized) shell line for lightweight highlighting.
/// Whitespace is preserved in spans so joining the text reproduces the input.
pub fn shell_spans(line: &str) -> Vec<ShellSpan<'_>> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut expect_command = true;

    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b' ' | b'\t' => {
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                spans.push(ShellSpan {
                    text: &line[start..i],
                    style: ShellStyle::Plain,
                });
            }
            b'#' => {
                // A comment starts only at a token boundary, not inside a word.
                i = bytes.len();
                spans.push(ShellSpan {
                    text: &line[start..i],
                    style: ShellStyle::Comment,
                });
            }
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if quote == b'"' && bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                spans.push(ShellSpan {
                    text: &line[start..i],
                    style: ShellStyle::String,
                });
                expect_command = false;
            }
            b'$' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'{' {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'}' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                } else {
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                }
                spans.push(ShellSpan {
                    text: &line[start..i],
                    style: ShellStyle::Variable,
                });
                expect_command = false;
            }
            byte if is_operator_byte(byte) => {
                i += 1;
                while i < bytes.len() && is_operator_byte(bytes[i]) {
                    i += 1;
                }
                let operator = &line[start..i];
                spans.push(ShellSpan {
                    text: operator,
                    style: ShellStyle::Operator,
                });
                expect_command = matches!(operator, "|" | "||" | ";" | "&" | "&&" | "(");
            }
            _ => {
                i += 1;
                while i < bytes.len()
                    && !matches!(bytes[i], b' ' | b'\t' | b'\'' | b'"' | b'$')
                    && !is_operator_byte(bytes[i])
                {
                    i += 1;
                }
                let word = &line[start..i];
                let style = if word.starts_with('-') && word.len() > 1 {
                    ShellStyle::Flag
                } else if expect_command {
                    ShellStyle::Command
                } else {
                    ShellStyle::Plain
                };
                spans.push(ShellSpan { text: word, style });
                if !word.starts_with('-') {
                    expect_command = false;
                }
            }
        }
    }
    spans
}

fn highlight_shell_line(line: &str, caps: DisplayCaps) -> String {
    let mut out = String::new();
    for span in shell_spans(line) {
        let code = match span.style {
            ShellStyle::Plain => None,
            ShellStyle::Command => Some(COMMAND),
            ShellStyle::Flag => Some("36"),
            ShellStyle::String => Some("32"),
            ShellStyle::Variable => Some("35"),
            ShellStyle::Operator => Some("1;33"),
            ShellStyle::Comment => Some(SECONDARY),
        };
        match code {
            Some(code) => out.push_str(&paint(caps, code, span.text)),
            None => out.push_str(span.text),
        }
    }
    out
}

/// Agent thought text in the default foreground (no code fence, no JSON).
///
/// `caps` is kept so callers share one rendering entry point; body prose never
/// forces dim/grey — that belongs only on secondary labels via [`secondary`].
pub fn thought_lines(thought: &str, caps: DisplayCaps) -> Vec<String> {
    let _ = caps;
    sanitize_terminal_text(thought)
        .lines()
        .map(|line| line.to_string())
        .collect()
}

/// Render Markdown prose for terminal display (headings, bullets, bold, inline
/// code, and fenced code blocks), preserving visible text when colour is off.
pub fn markdown_lines(text: &str, caps: DisplayCaps) -> Vec<String> {
    let clean = sanitize_terminal_text(text);
    let mut out = Vec::new();
    let mut in_fence = false;
    for line in clean.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            out.push(secondary(caps, line));
            continue;
        }
        if in_fence {
            out.push(paint(caps, CYAN, line));
            continue;
        }
        if trimmed.starts_with('#') && trimmed.trim_start_matches('#').starts_with(' ') {
            out.push(paint(caps, "1", line));
            continue;
        }
        let indent_len = line.len() - trimmed.len();
        let indent = &line[..indent_len];
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let marker = if caps.unicode { "•" } else { "-" };
            out.push(format!(
                "{indent}{} {}",
                paint(caps, CYAN, marker),
                render_inline_markdown(rest, caps)
            ));
        } else {
            out.push(render_inline_markdown(line, caps));
        }
    }
    out
}

fn render_inline_markdown(line: &str, caps: DisplayCaps) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**") {
            if let Some(end) = after.find("**") {
                out.push_str(&paint(caps, "1", &after[..end]));
                rest = &after[end + 2..];
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix('`') {
            if let Some(end) = after.find('`') {
                out.push_str(&paint(caps, CYAN, &after[..end]));
                rest = &after[end + 1..];
                continue;
            }
        }
        let next_special = rest.find(['*', '`']).unwrap_or(rest.len());
        if next_special == 0 {
            let mut chars = rest.chars();
            if let Some(ch) = chars.next() {
                out.push(ch);
            }
            rest = chars.as_str();
        } else {
            out.push_str(&rest[..next_special]);
            rest = &rest[next_special..];
        }
    }
    out
}

/// A command is shown exactly once, before any approval prompt, with a gutter
/// for continuation lines. Colours add shell highlight spans; the visible text
/// is the sanitized command exactly as submitted.
pub fn command_lines(command: &str, caps: DisplayCaps) -> Vec<String> {
    let gutter = if caps.unicode { "│" } else { "|" };
    let mut out = Vec::new();
    for (i, line) in command.lines().enumerate() {
        let line = sanitize_command_text(line);
        let highlighted = highlight_shell_line(&line, caps);
        if i == 0 {
            out.push(format!(
                "{} {}",
                paint(caps, PROMPT_LEGACY, "$"),
                highlighted
            ));
        } else {
            out.push(format!("{} {}", secondary(caps, gutter), highlighted));
        }
    }
    if out.is_empty() {
        out.push(paint(caps, PROMPT_LEGACY, "$"));
    }
    out
}

pub fn risk_line(summary: &str, caps: DisplayCaps) -> String {
    let summary = sanitize_terminal_text(summary).replace(['\n', '\r'], " ");
    format!(
        "  {}",
        paint(caps, YELLOW_SOFT, &format!("risk: {summary}"))
    )
}

#[derive(Debug, Clone, Copy)]
pub struct OutputMeta {
    pub returncode: i32,
    pub duration_ms: u64,
    pub timed_out: bool,
    pub lines: usize,
}

/// `✓ 0 · 15 ms · 12 lines`, or `✗ 2 · 1.2 s · 340 lines`.
pub fn output_header(meta: OutputMeta, caps: DisplayCaps) -> String {
    let (glyph, code) = if meta.timed_out {
        (
            if caps.unicode {
                "⏱ timeout"
            } else {
                "timeout"
            },
            YELLOW,
        )
    } else if meta.returncode == 0 {
        (if caps.unicode { "✓ 0" } else { "OK" }, GREEN)
    } else {
        (if caps.unicode { "✗" } else { "X" }, RED)
    };
    let status = if meta.timed_out || meta.returncode == 0 {
        glyph.to_string()
    } else {
        format!("{glyph} {}", meta.returncode)
    };
    let status = paint(caps, code, &status);
    let rest = secondary(
        caps,
        &format!(
            " · {} · {} line{}",
            format_duration(meta.duration_ms),
            meta.lines,
            if meta.lines == 1 { "" } else { "s" }
        ),
    );
    format!("{status}{rest}")
}

pub const PREVIEW_HEAD: usize = 5;
pub const PREVIEW_TAIL: usize = 5;
/// Shared body-line budget for unified diff previews in plain and `--tui` output.
pub const DIFF_PREVIEW_LINES: usize = 30;
/// When expanded, keep the last N output lines in the in-memory buffer path.
/// Collapsed conversation mode shows a one-line summary only (pi-style).
pub const CONVERSATION_OUTPUT_TAIL: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    FileHeader,
    HunkHeader,
    Added,
    Removed,
    Context,
}

fn is_hunk_header(line: &str) -> bool {
    line.starts_with("@@ -") && line.contains(" +") && line[4..].contains(" @@")
}

/// Return true when `output` looks like a unified diff (`---`/`+++` + `@@`).
pub fn is_unified_diff(output: &str) -> bool {
    let mut prev_old = false;
    let mut has_file_pair = false;
    for line in output.lines() {
        if prev_old && line.starts_with("+++ ") {
            has_file_pair = true;
        }
        prev_old = line.starts_with("--- ");
        if is_hunk_header(line) && has_file_pair {
            return true;
        }
    }
    false
}

/// Classify a unified diff line for colour-coding.
pub fn classify_diff_line(line: &str) -> DiffLineKind {
    if line.starts_with("diff --git ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("index ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
    {
        DiffLineKind::FileHeader
    } else if is_hunk_header(line) {
        DiffLineKind::HunkHeader
    } else if line.starts_with('+') {
        DiffLineKind::Added
    } else if line.starts_with('-') {
        DiffLineKind::Removed
    } else {
        DiffLineKind::Context
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputPreview {
    /// Kept lines of the output (without indentation).
    pub lines: Vec<String>,
    /// Number of lines in `lines` that belong before any omission marker.
    pub head_len: usize,
    /// Number of omitted lines, if any.
    pub omitted: Option<usize>,
    /// Later files completely hidden by the diff preview budget, in order.
    pub hidden_files: Vec<String>,
}

fn diff_header_filename(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("diff --git ") {
        let token = rest.split_whitespace().last()?;
        return Some(token.strip_prefix("b/").unwrap_or(token).to_string());
    }
    if let Some(rest) = line.strip_prefix("+++ ") {
        let path = rest.split('\t').next().unwrap_or(rest).trim();
        if path != "/dev/null" {
            return Some(path.strip_prefix("b/").unwrap_or(path).to_string());
        }
    }
    if let Some(rest) = line.strip_prefix("--- ") {
        let path = rest.split('\t').next().unwrap_or(rest).trim();
        if path != "/dev/null" {
            return Some(path.strip_prefix("a/").unwrap_or(path).to_string());
        }
    }
    None
}

fn push_hidden_file(hidden_files: &mut Vec<String>, name: String) {
    if !hidden_files.contains(&name) {
        hidden_files.push(name);
    }
}

/// Format the truncation marker shared by plain mode and `--tui`.
pub fn format_omission_note(omitted: usize, hidden_files: &[String]) -> String {
    let mut note = format!(
        "… {omitted} more line{}",
        if omitted == 1 { "" } else { "s" }
    );
    if !hidden_files.is_empty() {
        let listed = hidden_files
            .iter()
            .map(|f| sanitize_terminal_text(f))
            .collect::<Vec<_>>()
            .join(", ");
        note.push_str(&format!(" (hidden files: {listed})"));
    }
    note
}

fn diff_preview(output: &str) -> OutputPreview {
    let all: Vec<&str> = output.lines().collect();
    let mut kept = Vec::new();
    let mut pending_headers: Vec<&str> = Vec::new();
    let mut hidden_files: Vec<String> = Vec::new();
    let mut body_shown = 0usize;
    let mut body_omitted = false;
    let mut i = 0usize;
    while i < all.len() {
        let line = all[i];
        if line.starts_with("diff --git ") {
            if body_shown >= DIFF_PREVIEW_LINES {
                if let Some(name) = diff_header_filename(line) {
                    push_hidden_file(&mut hidden_files, name);
                }
            } else {
                pending_headers.clear();
                pending_headers.push(line);
            }
            i += 1;
            continue;
        }
        let is_file_pair =
            line.starts_with("--- ") && all.get(i + 1).is_some_and(|next| next.starts_with("+++ "));
        if is_file_pair {
            let next = all[i + 1];
            if body_shown >= DIFF_PREVIEW_LINES {
                if let Some(name) =
                    diff_header_filename(next).or_else(|| diff_header_filename(line))
                {
                    push_hidden_file(&mut hidden_files, name);
                }
            } else {
                if !pending_headers.iter().any(|h| h.starts_with("diff --git ")) {
                    pending_headers.clear();
                }
                pending_headers.push(line);
                pending_headers.push(next);
            }
            i += 2;
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
        {
            if body_shown < DIFF_PREVIEW_LINES {
                pending_headers.push(line);
            }
            i += 1;
            continue;
        }
        if is_hunk_header(line) {
            if body_shown < DIFF_PREVIEW_LINES {
                if pending_headers.last().is_some_and(|h| is_hunk_header(h)) {
                    pending_headers.pop();
                }
                pending_headers.push(line);
            }
            i += 1;
            continue;
        }
        if body_shown < DIFF_PREVIEW_LINES {
            for h in pending_headers.drain(..) {
                kept.push(h.to_string());
            }
            kept.push(line.to_string());
            body_shown += 1;
        } else {
            body_omitted = true;
        }
        i += 1;
    }
    if body_omitted {
        for h in &pending_headers {
            if let Some(name) = diff_header_filename(h) {
                push_hidden_file(&mut hidden_files, name);
            }
        }
    }
    let head_len = kept.len();
    let omitted = if body_omitted {
        Some(all.len().saturating_sub(kept.len()))
    } else {
        None
    };
    OutputPreview {
        lines: kept,
        head_len,
        omitted,
        hidden_files,
    }
}

pub fn output_preview(output: &str) -> OutputPreview {
    if is_unified_diff(output) {
        return diff_preview(output);
    }
    let all: Vec<&str> = output.lines().collect();
    if all.len() <= PREVIEW_HEAD + PREVIEW_TAIL {
        let head_len = all.len();
        return OutputPreview {
            lines: all.into_iter().map(str::to_string).collect(),
            head_len,
            omitted: None,
            hidden_files: Vec::new(),
        };
    }
    let omitted = all.len() - PREVIEW_HEAD - PREVIEW_TAIL;
    let mut lines: Vec<String> = all[..PREVIEW_HEAD]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    lines.extend(
        all[all.len() - PREVIEW_TAIL..]
            .iter()
            .map(|s| (*s).to_string()),
    );
    OutputPreview {
        lines,
        head_len: PREVIEW_HEAD,
        omitted: Some(omitted),
        hidden_files: Vec::new(),
    }
}

fn format_output_line(line: &str, is_diff: bool, caps: DisplayCaps) -> String {
    let clean = sanitize_terminal_text(line);
    if !is_diff {
        return format!("  {clean}");
    }
    let styled = match classify_diff_line(line) {
        DiffLineKind::FileHeader => paint(caps, "1", &clean),
        DiffLineKind::HunkHeader => paint(caps, CYAN, &clean),
        DiffLineKind::Added => paint(caps, GREEN, &clean),
        DiffLineKind::Removed => paint(caps, RED, &clean),
        DiffLineKind::Context => clean,
    };
    format!("  {styled}")
}

/// Render a bounded output preview. The full observation stays in the
/// trajectory; the screen only sees head + tail + one marker line.
pub fn output_lines(meta: OutputMeta, output: &str, caps: DisplayCaps) -> Vec<String> {
    output_lines_with_location(meta, output, caps, None)
}

/// Like [`output_lines`], but the truncation marker names a real location that
/// still contains the full output. The path is display-only and never enters a
/// message or trajectory.
pub fn output_lines_with_location(
    meta: OutputMeta,
    output: &str,
    caps: DisplayCaps,
    full_output_location: Option<&str>,
) -> Vec<String> {
    let mut out = vec![output_header(meta, caps)];
    let is_diff = is_unified_diff(output);
    let preview = output_preview(output);
    let head_len = preview.head_len.min(preview.lines.len());
    for line in &preview.lines[..head_len] {
        out.push(format_output_line(line, is_diff, caps));
    }
    if let Some(omitted) = preview.omitted {
        let mut marker = format_omission_note(omitted, &preview.hidden_files);
        if let Some(location) = full_output_location {
            let location = sanitize_terminal_text(location).replace(['\n', '\r'], " ");
            marker.push_str(&format!(" · full output: {location}"));
        }
        out.push(format!("  {}", secondary(caps, &marker)));
        for line in &preview.lines[head_len..] {
            out.push(format_output_line(line, is_diff, caps));
        }
    } else {
        for line in &preview.lines[head_len..] {
            out.push(format_output_line(line, is_diff, caps));
        }
    }
    out
}

/// Bounded, sanitized state for the transient live output line. It never
/// retains the full command output; collection remains the environment's job.
#[derive(Debug, Default)]
pub struct LastLinePreview {
    current: String,
}

impl LastLinePreview {
    const MAX_CURRENT_CHARS: usize = 1024;

    /// Feed raw bytes. Returns the latest non-empty line when it changed.
    pub fn push(&mut self, bytes: &[u8]) -> Option<String> {
        let chunk = String::from_utf8_lossy(bytes);
        let mut latest = None;
        for character in chunk.chars() {
            match character {
                '\n' | '\r' => {
                    if let Some(line) = self.take_current() {
                        latest = Some(line);
                    }
                }
                _ => {
                    if self.current.len() < Self::MAX_CURRENT_CHARS {
                        self.current.push(character);
                    }
                }
            }
        }
        if let Some(line) = self.current_preview() {
            latest = Some(line);
        }
        latest
    }

    fn take_current(&mut self) -> Option<String> {
        let current = std::mem::take(&mut self.current);
        preview_one_line(&current)
    }

    fn current_preview(&self) -> Option<String> {
        preview_one_line(&self.current)
    }
}

pub const LIVE_PREVIEW_MAX_CHARS: usize = 120;

fn preview_one_line(input: &str) -> Option<String> {
    let text = sanitize_terminal_text(input).replace(['\n', '\r'], " ");
    let text = text.trim_end();
    if text.is_empty() {
        return None;
    }
    let truncated: String = text.chars().take(LIVE_PREVIEW_MAX_CHARS).collect();
    if text.chars().count() > LIVE_PREVIEW_MAX_CHARS {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

/// Readable role label (`System:`, `User:`, `Exit:`), matching mini's labels.
pub fn role_label(role: &str, caps: DisplayCaps) -> String {
    let mut chars = role.chars();
    let cap = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    };
    paint(caps, GREEN_BOLD, &format!("{cap}:"))
}

pub fn warning_line(message: &str, caps: DisplayCaps) -> String {
    format!(
        "{} {}",
        paint(caps, YELLOW, if caps.unicode { "⚠" } else { "!" }),
        message
    )
}

/// One-line end summary: `✓ Submitted · 2 steps · $0.0000 · 00:12 · trajectory: path`.
pub fn summary_line(
    exit_status: &str,
    steps: u64,
    cost: f64,
    elapsed_secs: u64,
    trajectory: Option<&str>,
    caps: DisplayCaps,
) -> String {
    let ok = exit_status == "Submitted";
    let glyph = if caps.unicode {
        if ok {
            "✓"
        } else {
            "✗"
        }
    } else if ok {
        "OK"
    } else {
        "X"
    };
    let status = paint(
        caps,
        if ok { GREEN_BOLD } else { RED },
        &format!("{glyph} {exit_status}"),
    );
    let rest = secondary(
        caps,
        &format!(
            " · {steps} step{} · {} · {}",
            if steps == 1 { "" } else { "s" },
            format_cost(cost),
            format_clock(elapsed_secs)
        ),
    );
    match trajectory {
        Some(path) => format!(
            "{status}{rest}{}",
            secondary(caps, &format!(" · trajectory: {path}"))
        ),
        None => format!("{status}{rest}"),
    }
}

/// Status glyph for a finished (or running) conversation step.
pub fn conversation_glyph(returncode: Option<i32>, timed_out: bool, caps: DisplayCaps) -> String {
    let (glyph, code) = if timed_out {
        (if caps.unicode { "⏱" } else { "T" }, WARNING)
    } else {
        match returncode {
            None => (if caps.unicode { "•" } else { "*" }, ACCENT),
            Some(0) => (if caps.unicode { "✓" } else { "OK" }, SUCCESS),
            Some(_) => (if caps.unicode { "✗" } else { "X" }, ERROR),
        }
    };
    paint(caps, code, glyph)
}

/// Intent header: `✓ Read  src/main.rs:1-60` (raw `$ cmd` only on expand/approval).
pub fn conversation_intent_line(command: &str, caps: DisplayCaps) -> String {
    conversation_intent_header(command, Some(0), false, None, caps)
}

/// Full header with exit meta / test summary when known.
pub fn conversation_intent_header(
    command: &str,
    returncode: Option<i32>,
    timed_out: bool,
    output: Option<&str>,
    caps: DisplayCaps,
) -> String {
    let intent = crate::agent::intent::classify_command(command);
    let glyph = conversation_glyph(returncode, timed_out, caps);
    let label = paint_intent_label(&intent.label(), caps);
    let mut meta = String::new();
    if let Some(code) = returncode {
        if timed_out {
            meta.push_str(&format!("  {}", secondary(caps, "timeout")));
        } else if code != 0 {
            meta.push_str(&format!(
                "  {}",
                paint(caps, ERROR, &format!("exit {code}"))
            ));
        }
        if let Some(out) = output {
            if intent.primary_kind() == crate::agent::intent::IntentKind::Test {
                if let Some(summary) = crate::agent::intent::parse_test_summary(out) {
                    meta.push_str(&format!("  {}", secondary(caps, &summary)));
                }
            } else if intent.primary_kind().is_exploring() {
                let n = out.lines().count();
                if n > 0 {
                    meta.push_str(&format!(
                        "  {}",
                        secondary(caps, &format!("{n} line{}", if n == 1 { "" } else { "s" }))
                    ));
                }
            }
        }
    }
    format!("{glyph} {label}{meta}")
}

fn paint_intent_label(label: &str, caps: DisplayCaps) -> String {
    // Bold verb, accent target: "Read  path" / "Run  … · List  …"
    let mut parts = Vec::new();
    for piece in label.split(" · ") {
        if let Some((verb, rest)) = piece.split_once("  ") {
            parts.push(format!(
                "{}  {}",
                paint(caps, "1", verb),
                paint(caps, ACCENT, rest)
            ));
        } else {
            parts.push(paint(caps, "1", piece));
        }
    }
    parts.join(&format!(" {} ", secondary(caps, "·")))
}

/// How many trailing output lines to show for a collapsed conversation step.
pub fn conversation_preview_tail(
    kind: crate::agent::intent::IntentKind,
    returncode: i32,
    timed_out: bool,
) -> usize {
    if timed_out || returncode != 0 {
        return 12;
    }
    use crate::agent::intent::IntentKind::*;
    match kind {
        Read | List | Search | Edit => 0,
        Test | Run | Build | Git => CONVERSATION_OUTPUT_TAIL,
    }
}

/// Collapsed step body under the intent header (research P0-4).
pub fn conversation_collapsed_output(
    command: &str,
    output: &str,
    returncode: i32,
    duration_ms: u64,
    timed_out: bool,
    caps: DisplayCaps,
) -> Vec<String> {
    let intent = crate::agent::intent::classify_command(command);
    let mut lines = vec![conversation_intent_header(
        command,
        Some(returncode),
        timed_out,
        Some(output),
        caps,
    )];
    let kind = intent.primary_kind();
    // Edit: diff comes from DiffAvailable, not command stdout.
    if kind == crate::agent::intent::IntentKind::Edit && returncode == 0 && !timed_out {
        lines.push(secondary(
            caps,
            &format!("  {} · ctrl+o raw command", format_duration(duration_ms)),
        ));
        return lines;
    }
    let tail = conversation_preview_tail(kind, returncode, timed_out);
    if tail == 0 {
        lines.push(secondary(
            caps,
            &format!(
                "  {} · ctrl+o raw command + output",
                format_duration(duration_ms)
            ),
        ));
        return lines;
    }
    let all: Vec<&str> = output.lines().collect();
    let shown = tail.min(all.len());
    let omitted = all.len().saturating_sub(shown);
    if omitted > 0 {
        lines.push(secondary(
            caps,
            &format!(
                "  … {omitted} earlier line{} · {} · ctrl+o to expand",
                if omitted == 1 { "" } else { "s" },
                format_duration(duration_ms)
            ),
        ));
    } else {
        lines.push(secondary(
            caps,
            &format!("  {} · ctrl+o to expand", format_duration(duration_ms)),
        ));
    }
    for line in &all[all.len().saturating_sub(shown)..] {
        lines.push(format!("  {}", sanitize_terminal_text(line)));
    }
    lines
}

/// One line inside an Explored tree (`└ Search …` / `  Read …`).
pub fn conversation_explored_child(
    command: &str,
    output: &str,
    first: bool,
    caps: DisplayCaps,
) -> String {
    let intent = crate::agent::intent::classify_command(command);
    let branch = if first {
        if caps.unicode {
            "└"
        } else {
            "+"
        }
    } else {
        " "
    };
    let mut label = intent.label();
    if let Some(summary) = match intent.primary_kind() {
        crate::agent::intent::IntentKind::Search => {
            let n = output.lines().filter(|l| !l.is_empty()).count();
            Some(format!("{n} match{}", if n == 1 { "" } else { "es" }))
        }
        crate::agent::intent::IntentKind::List => {
            let n = output.lines().filter(|l| !l.is_empty()).count();
            Some(format!("{n} entr{}", if n == 1 { "y" } else { "ies" }))
        }
        crate::agent::intent::IntentKind::Read => {
            let n = output.lines().count();
            if n > 0 {
                Some(format!("{n} lines"))
            } else {
                None
            }
        }
        _ => None,
    } {
        label = format!("{label} · {summary}");
    }
    format!(
        "  {} {}",
        secondary(caps, branch),
        paint_intent_label(&label, caps)
    )
}

/// Flush a coalesced Explored group (Codex `is_exploring_cell`).
pub fn conversation_explored_block(
    items: &[(String, String, i32, bool)],
    caps: DisplayCaps,
) -> Vec<String> {
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 {
        let (cmd, out, code, timed_out) = &items[0];
        let mut lines = vec![String::new()];
        lines.extend(conversation_collapsed_output(
            cmd, out, *code, 0, *timed_out, caps,
        ));
        return lines;
    }
    let failed = items.iter().any(|(_, _, code, timed)| *timed || *code != 0);
    let glyph = conversation_glyph(Some(if failed { 1 } else { 0 }), false, caps);
    let title = paint(caps, "1", "Explored");
    let mut lines = vec![String::new(), format!("{glyph} {title}")];
    for (i, (cmd, out, _, _)) in items.iter().enumerate() {
        lines.push(conversation_explored_child(cmd, out, i == 0, caps));
    }
    lines.push(secondary(caps, "  ctrl+o lists every command"));
    lines
}

/// Expanded conversation view: full `$ command`, then output, then collapse hint.
pub fn conversation_expanded_output(command: &str, output: &str, caps: DisplayCaps) -> Vec<String> {
    let mut lines = vec![String::new()];
    lines.extend(command_lines(command, caps));
    if output.is_empty() {
        lines.push(secondary(caps, "  (no output)"));
    } else {
        lines.extend(
            output
                .lines()
                .map(|line| format!("  {}", sanitize_terminal_text(line))),
        );
    }
    lines.push(secondary(caps, "  (ctrl+o to collapse)"));
    lines
}

/// Expand an Explored group: every raw command, then each output.
pub fn conversation_expanded_explored(
    items: &[(String, String)],
    caps: DisplayCaps,
) -> Vec<String> {
    let mut lines = vec![String::new()];
    for (i, (command, output)) in items.iter().enumerate() {
        if i > 0 {
            lines.push(String::new());
        }
        lines.extend(command_lines(command, caps));
        if output.is_empty() {
            lines.push(secondary(caps, "  (no output)"));
        } else {
            lines.extend(
                output
                    .lines()
                    .map(|line| format!("  {}", sanitize_terminal_text(line))),
            );
        }
    }
    lines.push(secondary(caps, "  (ctrl+o to collapse)"));
    lines
}

/// Conversation Edit block from a worktree DiffReport (UI-only; not trajectory).
///
/// Uses the existing snapshot/diff collector (`git ls-files` + content), not a
/// shell `git status`/`git diff` re-run into the environment — same contract,
/// no trajectory pollution (research Avoid list).
pub fn conversation_edit_diff_lines(
    report: &crate::agent::change_diff::DiffReport,
    caps: DisplayCaps,
) -> Vec<String> {
    let max_files = 3usize;
    let mut out = vec![String::new()];
    for (i, file) in report.files.iter().enumerate() {
        if i >= max_files {
            let more = report.files.len() - max_files;
            out.push(secondary(
                caps,
                &format!("  +{more} file{}", if more == 1 { "" } else { "s" }),
            ));
            break;
        }
        out.push(format!(
            "{} {}  {}  +{} −{}",
            conversation_glyph(Some(0), false, caps),
            paint(caps, "1", "Edit"),
            paint(caps, ACCENT, &file.path),
            file.added_lines,
            file.removed_lines,
        ));
    }
    let mut clipped = report.clone();
    if clipped.files.len() > max_files {
        clipped.files.truncate(max_files);
    }
    let body = clipped.render(&crate::agent::change_diff::RenderOptions {
        color: caps.color,
        ascii: !caps.unicode,
        max_lines_per_file: 12,
    });
    if !body.trim().is_empty() {
        // Skip duplicate path headers from FileDiff::render_into — keep hunks.
        for line in body.lines() {
            let trimmed = line.trim_start();
            let is_path_header = report.files.iter().any(|f| {
                trimmed.starts_with(&f.path)
                    && (trimmed.contains(" +")
                        || trimmed.contains("(new)")
                        || trimmed.contains("(deleted)"))
            });
            if is_path_header {
                continue;
            }
            out.push(line.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use insta::assert_snapshot;

    fn plain_width() -> usize {
        80
    }

    #[test]
    fn caps_resolution_and_fallbacks() {
        let ansi = DisplayCaps::resolve(true, true, false, Some("xterm"));
        assert!(ansi.color && ansi.unicode && ansi.interactive);
        let no_color = DisplayCaps::resolve(true, true, true, Some("xterm"));
        assert!(!no_color.color && no_color.unicode && no_color.interactive);
        let dumb = DisplayCaps::resolve(true, true, false, Some("dumb"));
        assert!(!dumb.color && !dumb.unicode && !dumb.interactive);
        let piped = DisplayCaps::resolve(false, true, false, Some("xterm"));
        assert!(!piped.color && !piped.interactive);
    }

    #[test]
    fn secondary_uses_portable_grey_not_ansi_dim() {
        let painted = secondary(DisplayCaps::ansi(), "hint");
        assert!(
            painted.contains("\x1b[38;5;243m"),
            "secondary must use xterm grey 243, got {painted:?}"
        );
        assert!(
            !painted.contains("\x1b[2m"),
            "ANSI dim fails on light themes: {painted:?}"
        );
        assert_eq!(secondary(DisplayCaps::plain(), "hint"), "hint");
    }

    #[test]
    fn thought_and_conversation_output_use_default_foreground() {
        let thought = thought_lines("plan the fix", DisplayCaps::ansi()).join("\n");
        assert_eq!(thought, "plan the fix");
        assert!(!thought.contains('\x1b'));

        let intent = conversation_intent_line("cat src/lib.rs", DisplayCaps::plain());
        assert!(intent.contains("Read"));
        assert!(intent.contains("lib.rs"));
        assert!(!intent.contains("\x1b[2m"));

        let output: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let preview = conversation_collapsed_output(
            "cat src/lib.rs",
            &output,
            0,
            10,
            false,
            DisplayCaps::ansi(),
        )
        .join("\n");
        assert!(preview.contains("ctrl+o"));
        assert!(preview.contains("20 line"));
        assert!(
            !preview.contains("line 13"),
            "read body stays tucked away: {preview}"
        );
        assert!(!preview.contains("\x1b[2m"));

        let run_out: String = (1..=20).map(|n| format!("run-{n}\n")).collect();
        let run = conversation_collapsed_output(
            "python3 -c 'print(1)'",
            &run_out,
            0,
            10,
            false,
            DisplayCaps::plain(),
        )
        .join("\n");
        assert!(run.contains("Run"));
        assert!(run.contains("run-20"), "run shows last 8 lines: {run}");
        assert!(
            !run.lines().any(|l| l.trim() == "run-1"),
            "run hides earlier lines: {run}"
        );
        assert!(run.contains("… 12 earlier"), "{run}");

        let fail =
            conversation_collapsed_output("false", &run_out, 1, 10, false, DisplayCaps::plain())
                .join("\n");
        assert!(fail.contains("exit 1"));
        assert!(
            fail.lines().any(|l| l.trim() == "run-9"),
            "non-zero shows last 12: {fail}"
        );
        assert!(
            !fail.lines().any(|l| l.trim() == "run-8"),
            "non-zero hides line 8 when showing 12 of 20: {fail}"
        );

        let expanded = conversation_expanded_output("echo hi", "a\nb", DisplayCaps::ansi());
        assert!(expanded.iter().any(|l| l.contains("$")));
        assert!(expanded.iter().any(|l| l == "  a"));
        assert!(expanded.iter().any(|l| l == "  b"));
        assert!(expanded
            .last()
            .is_some_and(|l| l.contains("(ctrl+o to collapse)")));

        let explored = conversation_explored_block(
            &[
                ("rg foo src".into(), "a\nb\nc\n".into(), 0, false),
                ("cat src/a.rs".into(), "fn main() {}\n".into(), 0, false),
            ],
            DisplayCaps::plain(),
        )
        .join("\n");
        assert!(explored.contains("Explored"));
        assert!(explored.contains("Search"));
        assert!(explored.contains("Read"));
    }

    #[test]
    fn format_cost_shows_sub_cent_precision() {
        assert_eq!(format_cost(0.0), "$0.0000");
        assert_eq!(format_cost(0.12), "$0.1200");
        assert_eq!(format_cost(0.000012), "$0.000012");
        assert_eq!(format_cost(5e-9), "$5.000e-9");
    }

    #[test]
    fn step_header_color_snapshot() {
        let header = step_header(3, 0.12, 41, plain_width(), DisplayCaps::ansi());
        assert_snapshot!("step_header_ansi", header);
    }

    #[test]
    fn step_header_no_color_snapshot() {
        let header = step_header(3, 0.12, 41, plain_width(), DisplayCaps::plain());
        assert_snapshot!("step_header_no_color", header);
    }

    #[test]
    fn command_and_risk_snapshot() {
        let command = "printf 'a\\nb\\n' > calc.py && python3 -c 'print(42)'";
        let mut text = command_lines(command, DisplayCaps::ansi()).join("\n");
        text.push('\n');
        text.push_str(&risk_line("writes files", DisplayCaps::ansi()));
        assert_snapshot!("command_ansi", text);
    }

    #[test]
    fn multiline_command_has_gutter() {
        let lines = command_lines("cat > f <<'EOF'\nhello\nEOF", DisplayCaps::ansi());
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("$"));
        assert!(lines[1].contains("│"));
        assert!(lines[1].contains("hello"));
    }

    #[test]
    fn command_no_color_snapshot() {
        let command = "printf 'a\\nb\\n' > calc.py && python3 -c 'print(42)'";
        let mut text = command_lines(command, DisplayCaps::plain()).join("\n");
        text.push('\n');
        text.push_str(&risk_line("writes files", DisplayCaps::plain()));
        assert_snapshot!("command_no_color", text);
    }

    #[test]
    fn short_output_snapshot() {
        let meta = OutputMeta {
            returncode: 0,
            duration_ms: 15,
            timed_out: false,
            lines: 1,
        };
        assert_snapshot!(
            "output_short_ansi",
            output_lines(meta, "5\n", DisplayCaps::ansi()).join("\n")
        );
    }

    #[test]
    fn long_output_is_bounded_snapshot() {
        let output: String = (1..=500).map(|n| format!("line {n}\n")).collect();
        let meta = OutputMeta {
            returncode: 0,
            duration_ms: 1200,
            timed_out: false,
            lines: 500,
        };
        let preview = output_preview(&output);
        assert_eq!(
            preview.lines,
            (1..=5)
                .chain(496..=500)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(preview.omitted, Some(490));
        let rendered = output_lines(meta, &output, DisplayCaps::plain()).join("\n");
        assert_eq!(rendered.lines().count(), 12);
        assert!(rendered.contains("line 1\n") && rendered.contains("line 500"));
        assert!(rendered.contains("… 490 more lines"));
        assert_snapshot!("output_long_no_color", rendered);
    }

    #[test]
    fn truncation_marker_can_name_full_output_location() {
        let output: String = (1..=500).map(|n| format!("line {n}\n")).collect();
        let meta = OutputMeta {
            returncode: 0,
            duration_ms: 1200,
            timed_out: false,
            lines: 500,
        };
        let rendered = output_lines_with_location(
            meta,
            &output,
            DisplayCaps::plain(),
            Some("/tmp/full output.txt"),
        )
        .join("\n");
        assert!(rendered.contains("… 490 more lines · full output: /tmp/full output.txt"));
        assert_eq!(rendered.matches("line 500").count(), 1);
    }

    fn strip_sgr(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' && chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn shell_highlight_never_changes_visible_command_text() {
        let command = "printf '%s\\n' \"a b\" | sed -n '1p' > out.txt # keep";
        let rendered = command_lines(command, DisplayCaps::ansi()).join("\n");
        assert_eq!(strip_sgr(&rendered), format!("$ {command}"));
        assert!(rendered.contains("\x1b[36m"));
        assert!(rendered.contains("\x1b[32m"));
        assert!(rendered.contains("\x1b[1;33m"));
    }

    #[test]
    fn command_approval_sanitizes_terminal_escapes_without_breaking_text() {
        let command = "echo safe\x1b[2J\x1b]0;pwned\x07 rm -rf /tmp/x";
        let rendered = command_lines(command, DisplayCaps::plain()).join("\n");
        assert!(!rendered.contains('\x1b'));
        assert!(!rendered.contains('\x07'));
        assert!(
            rendered.contains("[2J") && rendered.contains("]0;pwned"),
            "an approval must not hide any printable command text: {rendered:?}"
        );
        assert!(rendered.ends_with("rm -rf /tmp/x"));
    }

    #[test]
    fn live_last_line_is_sanitized_and_bounded() {
        let mut preview = LastLinePreview::default();
        assert_eq!(
            preview.push(b"first\nsecond\x1b[31m"),
            Some("second".into())
        );
        assert_eq!(
            preview.push(b"-still-open"),
            Some("second-still-open".into())
        );
        assert_eq!(preview.push(b"\r"), Some("second-still-open".into()));
        assert_eq!(preview.push(b"third\n"), Some("third".into()));
        let long = "x".repeat(LIVE_PREVIEW_MAX_CHARS + 10);
        let line = preview.push(long.as_bytes()).unwrap();
        assert_eq!(line.chars().count(), LIVE_PREVIEW_MAX_CHARS + 1);
        assert!(line.ends_with('…'));
    }

    #[test]
    fn failing_output_is_red_and_has_code() {
        let meta = OutputMeta {
            returncode: 2,
            duration_ms: 34,
            timed_out: false,
            lines: 1,
        };
        let rendered = output_lines(meta, "boom\n", DisplayCaps::ansi()).join("\n");
        assert!(rendered.contains("\x1b[31m✗ 2\x1b[0m"));
        assert!(!rendered.contains("Tool:"));
        assert_snapshot!("output_failing_ansi", rendered);
    }

    #[test]
    fn timeout_is_yellow() {
        let meta = OutputMeta {
            returncode: 124,
            duration_ms: 5000,
            timed_out: true,
            lines: 0,
        };
        let rendered = output_lines(meta, "", DisplayCaps::ansi()).join("\n");
        assert!(rendered.contains("\x1b[33m⏱ timeout\x1b[0m"));
    }

    #[test]
    fn assistant_text_strips_command_fence_but_keeps_answer() {
        let content = "This repo adds numbers.\n\n```mswea_bash_command\necho hi\n```\n";
        let actions = [crate::model::Action {
            command: "echo hi".into(),
            tool_call_id: None,
            timeout: None,
        }];
        assert_eq!(assistant_text(content, &actions), "This repo adds numbers.");
        let answer = "Example:\n```rust\nfn main() {}\n```";
        assert!(assistant_text(answer, &actions).contains("fn main() {}"));
    }

    #[test]
    fn markdown_lines_formats_headings_bullets_bold_and_code() {
        let md = "# Summary\n\n- Fixed **bug** in `main.rs`\n```rs\nlet x = 1;\n```";
        let ansi = markdown_lines(md, DisplayCaps::ansi()).join("\n");
        assert!(ansi.contains("\x1b[1m# Summary\x1b[0m"));
        assert!(ansi.contains("\x1b[1mbug\x1b[0m"));
        assert!(ansi.contains("\x1b[36mmain.rs\x1b[0m"));
        assert!(ansi.contains("\x1b[36mlet x = 1;\x1b[0m"));
        let plain = markdown_lines(md, DisplayCaps::plain()).join("\n");
        assert!(!plain.contains("\x1b["));
        assert!(plain.contains("Fixed bug in main.rs"));
    }

    #[test]
    fn unified_diff_preview_keeps_30_body_lines_headers_and_colors() {
        let mut diff = String::from(
            "diff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,40 +1,40 @@\n",
        );
        for i in 1..=40 {
            diff.push_str(&format!("+{i}\n"));
        }
        diff.push_str(
            "diff --git a/src/other.rs b/src/other.rs\n--- a/src/other.rs\n+++ b/src/other.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n",
        );
        let preview = output_preview(&diff);
        assert_eq!(preview.lines.len(), 5 + DIFF_PREVIEW_LINES);
        assert_eq!(preview.head_len, 5 + DIFF_PREVIEW_LINES);
        assert_eq!(preview.omitted, Some(16));
        assert_eq!(preview.hidden_files, vec!["src/other.rs".to_string()]);
        assert_eq!(preview.lines[0], "diff --git a/src/lib.rs b/src/lib.rs");
        assert!(preview.lines.contains(&"+1".to_string()));
        assert!(preview.lines.contains(&"+30".to_string()));
        assert!(!preview.lines.contains(&"+31".to_string()));

        let rendered = output_lines(
            OutputMeta {
                returncode: 0,
                duration_ms: 10,
                timed_out: false,
                lines: 51,
            },
            &diff,
            DisplayCaps::ansi(),
        )
        .join("\n");
        assert!(rendered.contains("\x1b[1mdiff --git a/src/lib.rs b/src/lib.rs\x1b[0m"));
        assert!(rendered.contains("\x1b[1m--- a/src/lib.rs\x1b[0m"));
        assert!(rendered.contains("\x1b[36m@@ -1,40 +1,40 @@\x1b[0m"));
        assert!(rendered.contains("\x1b[32m+1\x1b[0m"));
        assert!(rendered.contains("… 16 more lines (hidden files: src/other.rs)"));
    }

    #[test]
    fn summary_color_snapshot() {
        assert_snapshot!(
            "summary_ansi",
            summary_line(
                "Submitted",
                2,
                0.0,
                12,
                Some("/tmp/run.traj.json"),
                DisplayCaps::ansi()
            )
        );
    }

    #[test]
    fn summary_no_color_snapshot() {
        assert_snapshot!(
            "summary_no_color",
            summary_line(
                "Submitted",
                2,
                0.0,
                12,
                Some("/tmp/run.traj.json"),
                DisplayCaps::plain()
            )
        );
    }
}
