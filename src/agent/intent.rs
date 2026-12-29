//! Codex-style command classifier for conversation presentation.
//!
//! Display-only: never enters the trajectory or the model observation.
//! Approach mirrors openai/codex `parse_command.rs`: split the script, drop
//! separators and pipe helpers, classify each remaining segment, and never
//! present a write as a read.

use std::path::Path;
use std::sync::LazyLock;

/// Intent of one shell segment after helpers are dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentKind {
    Read,
    List,
    Search,
    Edit,
    Test,
    Build,
    Git,
    Run,
}

impl IntentKind {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::List => "List",
            Self::Search => "Search",
            Self::Edit => "Edit",
            Self::Test => "Test",
            Self::Build => "Build",
            Self::Git => "Git",
            Self::Run => "Run",
        }
    }

    /// Read / List / Search may coalesce into an Explored tree (Codex rule).
    pub fn is_exploring(self) -> bool {
        matches!(self, Self::Read | Self::List | Self::Search)
    }
}

/// One classified segment (`Read src/main.rs:1-60`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentIntent {
    pub kind: IntentKind,
    pub target: String,
}

impl SegmentIntent {
    pub fn label(&self) -> String {
        if self.target.is_empty() {
            self.kind.verb().to_string()
        } else {
            format!("{}  {}", self.kind.verb(), self.target)
        }
    }
}

/// Full-command classification used by the conversation UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandIntent {
    pub segments: Vec<SegmentIntent>,
    /// True when any write marker is present; such steps never join Explored.
    pub is_write: bool,
    pub command_preview: String,
}

impl CommandIntent {
    pub fn primary_kind(&self) -> IntentKind {
        if self.is_write {
            if self
                .segments
                .iter()
                .any(|s| matches!(s.kind, IntentKind::Edit))
            {
                return IntentKind::Edit;
            }
            // Redirect/heredoc without a clearer verb still must not read as Read.
            if self.segments.iter().all(|s| s.kind.is_exploring()) || self.segments.is_empty() {
                return IntentKind::Edit;
            }
        }
        self.segments
            .first()
            .map(|s| s.kind)
            .unwrap_or(IntentKind::Run)
    }

    /// Join up to three segment labels with ` · `.
    pub fn label(&self) -> String {
        let parts: Vec<String> = self.segments.iter().take(3).map(|s| s.label()).collect();
        if parts.is_empty() {
            return format!("Run  {}", self.command_preview);
        }
        let mut out = parts.join(" · ");
        if self.segments.len() > 3 {
            out.push_str(" · …");
        }
        out
    }

    /// Codex `is_exploring_call`: every segment is read/list/search and no write.
    pub fn is_exploring(&self) -> bool {
        !self.is_write
            && !self.segments.is_empty()
            && self.segments.iter().all(|s| s.kind.is_exploring())
    }
}

const PREVIEW_CHARS: usize = 60;

/// Classify `command` for conversation headers. Heuristics only; prefer a
/// useful label over perfect shell parsing (no tree-sitter dependency).
pub fn classify_command(command: &str) -> CommandIntent {
    let trimmed = command.trim();
    // Heredoc bodies are data, not commands.
    let shell = without_heredoc_bodies(trimmed);
    let trimmed = shell.trim();
    let preview = truncate_chars(trimmed, PREVIEW_CHARS);
    let is_write = has_write_marker(trimmed);

    // Single-body for-loop: classify the body; use the list as the target.
    if let Some(intent) = classify_for_loop(trimmed, is_write, &preview) {
        return intent;
    }

    let mut cwd_hint: Option<String> = None;
    let mut segments = Vec::new();
    for raw in split_shell_segments(trimmed) {
        let flat = flatten_ws(&strip_here_strings(&raw));
        let flat = flat
            .strip_suffix(" 2>/dev/null")
            .unwrap_or(&flat)
            .to_owned();
        if flat.is_empty() {
            continue;
        }
        if let Some(target) = cd_target(&flat) {
            cwd_hint = Some(short_path(target));
            continue;
        }
        if is_separator_echo(&flat) || is_small_formatting_command(&flat) {
            continue;
        }
        if let Some(seg) = classify_segment(&flat, cwd_hint.as_deref(), is_write) {
            segments.push(seg);
        }
    }

    if segments.is_empty() {
        segments.push(SegmentIntent {
            kind: if is_write {
                IntentKind::Edit
            } else {
                IntentKind::Run
            },
            target: preview.clone(),
        });
    } else if is_write {
        // Writes never classify as reads — promote exploring segments to Edit
        // when the script mutates the tree.
        for seg in &mut segments {
            if seg.kind.is_exploring() {
                seg.kind = IntentKind::Edit;
            }
        }
        if !segments.iter().any(|s| s.kind == IntentKind::Edit) {
            segments.insert(
                0,
                SegmentIntent {
                    kind: IntentKind::Edit,
                    target: String::new(),
                },
            );
        }
    }

    CommandIntent {
        segments,
        is_write,
        command_preview: preview,
    }
}

fn classify_for_loop(command: &str, is_write: bool, preview: &str) -> Option<CommandIntent> {
    let flat = flatten_ws(command);
    let lower = flat.to_ascii_lowercase();
    if !lower.starts_with("for ") || !lower.contains(" do ") || !lower.contains(" done") {
        // Also allow `for …; do` after a leading cd absorbed elsewhere — only
        // pure for-loop scripts use this fast path.
        if !(lower.contains(" for ") && lower.contains(" do ") && lower.contains(" done")) {
            return None;
        }
        // Multi-statement with a for-loop: fall through to segment split so
        // `ls && for …` still classifies both parts.
        return None;
    }
    if !flat.to_ascii_lowercase().starts_with("for ") {
        return None;
    }

    let list = for_loop_list(&flat)?;
    let body = for_loop_body(&flat)?;
    let body_flat = flatten_ws(body);
    // Drop pipe helpers inside the body (`sed … | head`).
    let body_core = strip_trailing_helpers(&body_flat);
    let mut seg = classify_segment(&body_core, None, is_write).unwrap_or(SegmentIntent {
        kind: IntentKind::Run,
        target: truncate_chars(&body_core, PREVIEW_CHARS),
    });
    if seg.target.is_empty() || seg.target.contains('$') {
        seg.target = list;
    } else if !list.is_empty() && !seg.target.contains(&list) {
        // Prefer the loop list when the body uses `"$f"`.
        if body_core.contains("$") {
            match seg.kind {
                IntentKind::Read => {
                    if let Some(range) = line_range_from_sed(&body_core) {
                        seg.target = format!("{list}:{range}");
                    } else {
                        seg.target = list;
                    }
                }
                _ => seg.target = list,
            }
        }
    }
    if is_write && seg.kind.is_exploring() {
        seg.kind = IntentKind::Edit;
    }
    Some(CommandIntent {
        segments: vec![seg],
        is_write,
        command_preview: preview.to_string(),
    })
}

fn for_loop_list(flat: &str) -> Option<String> {
    // for f in LIST; do …
    let after_in = flat.split_once(" in ")?.1;
    let list = after_in.split(';').next()?.trim();
    if list.is_empty() {
        return None;
    }
    Some(short_path(list))
}

fn for_loop_body(flat: &str) -> Option<&str> {
    let lower = flat.to_ascii_lowercase();
    let do_at = lower.find(" do ")?;
    let done_at = lower.rfind(" done")?;
    if done_at <= do_at + 4 {
        return None;
    }
    Some(flat[do_at + 4..done_at].trim().trim_end_matches(';').trim())
}

fn strip_trailing_helpers(flat: &str) -> String {
    let parts: Vec<&str> = split_on_pipes(flat);
    let mut kept = Vec::new();
    for part in parts {
        let p = flatten_ws(part);
        if is_small_formatting_command(&p) {
            continue;
        }
        kept.push(p);
    }
    if kept.is_empty() {
        flatten_ws(flat)
    } else {
        kept.join(" | ")
    }
}

fn split_on_pipes(flat: &str) -> Vec<&str> {
    // Pipe split ignoring quotes — reuse segment splitter with only `|`.
    split_by_operators(flat, true)
}

/// Split on `&&`, `||`, `;`, `|` and newlines outside quotes.
fn split_shell_segments(command: &str) -> Vec<String> {
    split_by_operators(command, false)
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn split_by_operators(command: &str, pipes_only: bool) -> Vec<&str> {
    split_shell(command, pipes_only, &mut Vec::new())
}

/// The command text with every heredoc body and terminator line removed.
fn without_heredoc_bodies(command: &str) -> String {
    if !command.contains("<<") {
        return command.to_owned();
    }
    let mut bodies = Vec::new();
    split_shell(command, false, &mut bodies);
    let mut out = String::with_capacity(command.len());
    let mut from = 0;
    for (start, end) in bodies {
        out.push_str(&command[from..start]);
        from = end;
    }
    out.push_str(&command[from..]);
    out
}

struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
}

fn is_word_end(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')')
}

/// Parse the delimiter after `<<` at `at`. Returns the heredoc and the index
/// after its delimiter word.
fn parse_heredoc(command: &str, at: usize) -> Option<(Heredoc, usize)> {
    let bytes = command.as_bytes();
    let mut i = at + 2;
    let strip_tabs = bytes.get(i) == Some(&b'-');
    if strip_tabs {
        i += 1;
    }
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let start = i;
    let mut delimiter = Vec::new();
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            break;
        }
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => delimiter.push(b),
            None if is_word_end(b) => break,
            None if b == b'\'' || b == b'"' => quote = Some(b),
            None if b == b'\\' => {
                if let Some(&next) = bytes.get(i + 1).filter(|n| **n != b'\n') {
                    delimiter.push(next);
                    i += 1;
                }
            }
            None => delimiter.push(b),
        }
        i += 1;
    }
    if i == start || delimiter.is_empty() || quote.is_some() {
        return None;
    }
    let delimiter = String::from_utf8(delimiter).ok()?;
    Some((
        Heredoc {
            delimiter,
            strip_tabs,
        },
        i,
    ))
}

/// Index after the terminator line of the body that starts at `from`.
fn heredoc_end(command: &str, from: usize, doc: &Heredoc) -> Option<usize> {
    let mut at = from;
    for line in command[from..].split_inclusive('\n') {
        at += line.len();
        let mut text = line.trim_end_matches('\n').trim_end_matches('\r');
        if doc.strip_tabs {
            text = text.trim_start_matches('\t');
        }
        if text == doc.delimiter {
            return Some(at);
        }
    }
    None
}

/// Drop `<<< word` here-strings so the operand is not read as a path.
fn strip_here_strings(segment: &str) -> String {
    if !segment.contains("<<<") {
        return segment.to_owned();
    }
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut from = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
        } else if b == b'\\' {
            i += 1;
        } else if bytes[i..].starts_with(b"<<<") {
            out.push_str(&segment[from..i]);
            out.push(' ');
            i += 3;
            while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            let mut inner: Option<u8> = None;
            while i < bytes.len() {
                let c = bytes[i];
                match inner {
                    Some(q) if c == q => inner = None,
                    Some(_) => {}
                    None if is_word_end(c) => break,
                    None if c == b'\'' || c == b'"' => inner = Some(c),
                    None if c == b'\\' => i += 1,
                    None => {}
                }
                i += 1;
            }
            i = i.min(bytes.len());
            from = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&segment[from..]);
    out
}

fn split_shell<'a>(
    command: &'a str,
    pipes_only: bool,
    bodies: &mut Vec<(usize, usize)>,
) -> Vec<&'a str> {
    let bytes = command.as_bytes();
    let mut pending: Vec<Heredoc> = Vec::new();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if pipes_only {
            if b == b'|' {
                out.push(&command[start..i]);
                start = i + 1;
            }
            i += 1;
            continue;
        }
        if b == b'<' && bytes[i..].starts_with(b"<<") {
            if bytes.get(i + 2) == Some(&b'<') {
                i += 3;
                continue;
            }
            match parse_heredoc(command, i) {
                Some((doc, next)) => {
                    pending.push(doc);
                    i = next;
                }
                None => i += 2,
            }
            continue;
        }
        if b == b'\n' && !pending.is_empty() {
            out.push(&command[start..i]);
            let body = i + 1;
            let mut end = body;
            for doc in pending.drain(..) {
                // Without a terminator this is more likely a shift operator.
                match heredoc_end(command, end, &doc) {
                    Some(next) => end = next,
                    None => break,
                }
            }
            if end > body {
                bodies.push((body, end));
            }
            start = end;
            i = end;
            continue;
        }
        if b == b'\n' || b == b';' {
            out.push(&command[start..i]);
            start = i + 1;
            i += 1;
            continue;
        }
        if b == b'&' && i + 1 < bytes.len() && bytes[i + 1] == b'&' {
            out.push(&command[start..i]);
            start = i + 2;
            i += 2;
            continue;
        }
        if b == b'|' && i + 1 < bytes.len() && bytes[i + 1] == b'|' {
            out.push(&command[start..i]);
            start = i + 2;
            i += 2;
            continue;
        }
        if b == b'|' {
            out.push(&command[start..i]);
            start = i + 1;
            i += 1;
            continue;
        }
        i += 1;
    }
    if start <= command.len() {
        out.push(&command[start..]);
    }
    out
}

fn has_write_marker(command: &str) -> bool {
    let flat = flatten_ws(command);
    if flat.contains("sed -i")
        || flat.contains("perl -i")
        || flat.contains("perl -pi")
        || flat.contains("ruby -i")
        || flat.contains("git apply")
        || token_in(&flat, "patch")
        || token_in(&flat, "tee")
        || token_in(&flat, "mv")
        || token_in(&flat, "cp")
        || token_in(&flat, "rm")
        || token_in(&flat, "mkdir")
        || token_in(&flat, "truncate")
        || token_in(&flat, "install")
    {
        return true;
    }
    // Redirects into a file, also with a heredoc (not `2>&1` alone).
    has_file_redirect(&flat)
}

fn has_file_redirect(flat: &str) -> bool {
    let bytes = flat.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'>' {
            if flat[..i].ends_with(" 2")
                && flat[i + 1..]
                    .strip_prefix("/dev/null")
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '|', ';', '&']))
            {
                i += 1;
                continue;
            }
            // Skip `2>&1` / `>&2`.
            let prev = if i > 0 { bytes[i - 1] } else { b' ' };
            let next = bytes.get(i + 1).copied().unwrap_or(b' ');
            if prev.is_ascii_digit() && next == b'&' {
                i += 1;
                continue;
            }
            if next == b'&' {
                i += 1;
                continue;
            }
            return true;
        }
        i += 1;
    }
    false
}

fn token_in(flat: &str, token: &str) -> bool {
    flat.split_whitespace().any(|t| {
        let t = t.trim_matches(|c| c == '"' || c == '\'');
        t == token || t.ends_with(&format!("/{token}"))
    })
}

fn is_separator_echo(flat: &str) -> bool {
    matches!(first_token(flat), Some("echo") | Some("printf"))
}

fn is_small_formatting_command(flat: &str) -> bool {
    let Some(head) = first_token(flat) else {
        return false;
    };
    // Codex: wc/tr/cut/sort/uniq/column, and head/tail without a file path.
    match head {
        "wc" | "tr" | "cut" | "sort" | "uniq" | "column" | "xargs" => true,
        "head" | "tail" => !flat.split_whitespace().skip(1).any(looks_like_path),
        _ => false,
    }
}

fn cd_target(flat: &str) -> Option<&str> {
    let mut parts = flat.split_whitespace();
    if parts.next()? != "cd" {
        return None;
    }
    parts.next()
}

fn classify_segment(flat: &str, cwd: Option<&str>, is_write: bool) -> Option<SegmentIntent> {
    let head = first_token(flat)?;

    if is_write && matches!(head, "sed" | "perl" | "ruby") && flat.contains(" -i") {
        let path = flat
            .split_whitespace()
            .rev()
            .find(|t| looks_like_path(t))
            .map(short_path)
            .unwrap_or_default();
        return Some(SegmentIntent {
            kind: IntentKind::Edit,
            target: join_cwd(cwd, &path),
        });
    }

    // Edit via redirect target on this segment.
    if has_file_redirect(flat) || token_in(flat, "tee") {
        let path = redirect_path(flat)
            .or_else(|| {
                flat.split_whitespace()
                    .skip(1)
                    .find(|t| looks_like_path(t))
                    .map(short_path)
            })
            .unwrap_or_default();
        return Some(SegmentIntent {
            kind: IntentKind::Edit,
            target: join_cwd(cwd, &path),
        });
    }

    if is_test_command(flat) {
        return Some(SegmentIntent {
            kind: IntentKind::Test,
            target: truncate_chars(flat, PREVIEW_CHARS),
        });
    }
    if is_build_command(flat) {
        return Some(SegmentIntent {
            kind: IntentKind::Build,
            target: build_target(flat),
        });
    }
    if head == "git" && !matches!(flat.split_whitespace().nth(1), Some("grep" | "ls-files")) {
        let sub = flat.strip_prefix("git ").unwrap_or("");
        return Some(SegmentIntent {
            kind: IntentKind::Git,
            target: truncate_chars(sub, PREVIEW_CHARS),
        });
    }

    // List
    if matches!(head, "ls" | "find" | "tree" | "fd" | "du")
        || (head == "rg" && token_in(flat, "--files"))
        || flat.starts_with("git ls-files")
    {
        if head == "find" && (flat.contains("-delete") || flat.contains("-exec")) {
            return Some(SegmentIntent {
                kind: IntentKind::Run,
                target: truncate_chars(flat, PREVIEW_CHARS),
            });
        }
        let dir = flat
            .split_whitespace()
            .skip(if head == "git" { 2 } else { 1 })
            .find(|t| looks_like_path(t) || (!t.starts_with('-') && *t != "-"))
            .map(short_path)
            .unwrap_or_else(|| cwd.unwrap_or(".").to_string());
        return Some(SegmentIntent {
            kind: IntentKind::List,
            target: join_cwd(cwd, &dir),
        });
    }

    // Search
    if matches!(head, "rg" | "grep" | "ag" | "ack") || flat.starts_with("git grep") {
        let target = search_target(flat, cwd);
        return Some(SegmentIntent {
            kind: IntentKind::Search,
            target,
        });
    }

    // Read
    let readers = [
        "cat", "head", "tail", "less", "more", "bat", "nl", "file", "stat", "wc",
    ];
    if readers.contains(&head) || (head == "sed" && !flat.contains("sed -i")) {
        let path = flat
            .split_whitespace()
            .rev()
            .find(|t| looks_like_path(t))
            .map(short_path)
            .unwrap_or_default();
        let mut target = join_cwd(cwd, &path);
        if let Some(range) = line_range_from_sed(flat) {
            if !target.is_empty() {
                target = format!("{target}:{range}");
            }
        }
        return Some(SegmentIntent {
            kind: IntentKind::Read,
            target,
        });
    }

    Some(SegmentIntent {
        kind: IntentKind::Run,
        target: truncate_chars(flat, PREVIEW_CHARS),
    })
}

fn redirect_path(flat: &str) -> Option<String> {
    let bytes = flat.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'>' {
            let next = bytes.get(i + 1).copied().unwrap_or(b' ');
            if next == b'&' {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            if next == b'>' {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let rest = &flat[j..];
            let path = rest.split_whitespace().next()?;
            if looks_like_path(path) {
                return Some(short_path(path));
            }
        }
        i += 1;
    }
    None
}

fn line_range_from_sed(flat: &str) -> Option<String> {
    // sed -n '1,60p' or sed -n 1,60p
    for tok in flat.split_whitespace() {
        let t = tok.trim_matches(|c| c == '\'' || c == '"');
        if let Some(rest) = t.strip_suffix('p') {
            if rest.contains(',') && rest.chars().all(|c| c.is_ascii_digit() || c == ',') {
                return Some(rest.replace(',', "-"));
            }
        }
    }
    None
}

/// Prefer the original arguments over an invented pattern when the command
/// uses filter options or several search roots. This is never used for approval.
fn search_target(flat: &str, cwd: Option<&str>) -> String {
    static ARG: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#""[^"]*"|'[^']*'|[^ ]+"#).unwrap());
    let args = flat
        .strip_prefix("git grep ")
        .or_else(|| flat.split_once(' ').map(|(_, args)| args))
        .unwrap_or("");
    let mut args_iter = ARG.find_iter(args).map(|m| m.as_str()).skip_while(|arg| {
        matches!(
            *arg,
            "-n" | "-i" | "-ni" | "-in" | "-F" | "-r" | "-l" | "--"
        )
    });
    if let Some(pattern) = args_iter.next() {
        let path = args_iter.next().or(cwd).unwrap_or(".");
        if !pattern.starts_with('-') && !path.starts_with('-') && args_iter.next().is_none() {
            let pattern = pattern.trim_matches(['\'', '"']);
            return format!(
                "\"{}\" in {}",
                truncate_chars(pattern, 32),
                short_path(path)
            );
        }
    }
    let args: Vec<&str> = args
        .split(' ')
        .map(|arg| {
            if crate::agent::long_output::is_saved_output(arg.trim_matches(['\'', '"'])) {
                SAVED_OUTPUT
            } else {
                arg
            }
        })
        .collect();
    truncate_chars(&args.join(" "), PREVIEW_CHARS)
}

/// True when a segment of `command` runs a linter, a type checker or another
/// check that the classifier labels Run.
pub fn has_check_segment(command: &str) -> bool {
    split_shell_segments(command.trim()).iter().any(|raw| {
        let flat = flatten_ws(raw);
        let head = first_token(&flat).unwrap_or("");
        let head = head.rsplit('/').next().unwrap_or(head);
        let tool = |t: &str| {
            matches!(
                t.rsplit('/').next().unwrap_or(t),
                "eslint"
                    | "tslint"
                    | "stylelint"
                    | "oxlint"
                    | "biome"
                    | "prettier"
                    | "ruff"
                    | "flake8"
                    | "pylint"
                    | "mypy"
                    | "pyright"
                    | "black"
                    | "shellcheck"
                    | "golangci-lint"
                    | "rubocop"
                    | "tsc"
                    | "vue-tsc"
                    | "vitest"
                    | "jest"
            )
        };
        if tool(head) {
            return true;
        }
        if !matches!(
            head,
            "npm"
                | "npx"
                | "pnpm"
                | "pnpx"
                | "yarn"
                | "bun"
                | "bunx"
                | "uv"
                | "uvx"
                | "poetry"
                | "python"
                | "python3"
                | "next"
                | "turbo"
                | "nx"
                | "cargo"
                | "go"
                | "deno"
        ) {
            return false;
        }
        flat.split_whitespace().skip(1).any(|t| {
            tool(t)
                || matches!(
                    t,
                    "lint" | "typecheck" | "type-check" | "check-types" | "vet" | "nextest"
                )
                || t.starts_with("lint:")
                || t.starts_with("typecheck:")
                || (matches!(head, "next" | "bun" | "npx" | "turbo" | "nx")
                    && matches!(t, "build" | "test" | "check"))
        })
    })
}

fn is_test_command(flat: &str) -> bool {
    let head = first_token(flat).unwrap_or("");
    if matches!(head, "python" | "python3")
        && (flat.contains(" -m pytest") || flat.contains(" -m unittest"))
    {
        return true;
    }
    matches!(
        head,
        "pytest" | "jest" | "vitest" | "cargo" | "npm" | "pnpm" | "yarn" | "go" | "make" | "tox"
    ) && (token_in(flat, "test")
        || flat.contains("pytest")
        || token_in(flat, "vitest")
        || token_in(flat, "jest")
        || head == "pytest"
        || head == "jest"
        || head == "vitest"
        || flat.contains("unittest"))
}

fn is_build_command(flat: &str) -> bool {
    let head = first_token(flat).unwrap_or("");
    matches!(
        head,
        "cargo" | "npm" | "pnpm" | "yarn" | "make" | "tsc" | "mvn" | "gradle"
    ) && (flat.contains(" build")
        || flat.contains(" check")
        || flat.contains(" clippy")
        || flat.contains("run build")
        || head == "tsc"
        || (head == "make" && !is_test_command(flat)))
}

fn build_target(flat: &str) -> String {
    truncate_chars(flat, PREVIEW_CHARS)
}

fn join_cwd(cwd: Option<&str>, path: &str) -> String {
    if path.is_empty() {
        return cwd.unwrap_or("").to_string();
    }
    if path.starts_with('/') || cwd.is_none() {
        return path.to_string();
    }
    path.to_string()
}

fn flatten_ws(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn first_token(flat: &str) -> Option<&str> {
    flat.split_whitespace().next()
}

const SAVED_OUTPUT: &str = "saved output";

fn short_path(path: &str) -> String {
    let clean = path.trim_matches(|c| c == '"' || c == '\'');
    if crate::agent::long_output::is_saved_output(clean) {
        return SAVED_OUTPUT.to_string();
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        if let Some(rest) = clean.strip_prefix(home.as_ref()) {
            return format!("~{rest}");
        }
    }
    // Keep useful relative paths; only basename when very deep.
    let components: Vec<_> = Path::new(clean).components().collect();
    if components.len() <= 3 {
        return clean.to_string();
    }
    Path::new(clean)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(clean)
        .to_string()
}

fn looks_like_path(token: &str) -> bool {
    let t = token.trim_matches(|c| c == '"' || c == '\'');
    if t.is_empty() || t.starts_with('-') {
        return false;
    }
    t.contains('/')
        || t.contains('.')
        || t.ends_with(".rs")
        || t.ends_with(".py")
        || t.ends_with(".md")
        || t.ends_with(".toml")
        || t.ends_with(".yaml")
        || t.ends_with(".yml")
        || t.ends_with(".json")
        || t == "."
        || t == ".."
        || t.starts_with("~/")
}

/// Sum all Cargo test binaries, including the last (often empty) doctest suite.
/// For other runners only trust recognizable final summaries.
pub fn parse_test_summary(output: &str) -> Option<String> {
    let mut suites = 0usize;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    for summary in output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("test result: "))
    {
        suites += 1;
        passed = passed.checked_add(capture_count(summary, "passed")?)?;
        failed = failed.checked_add(capture_count(summary, "failed")?)?;
        skipped = skipped.checked_add(capture_count(summary, "ignored").unwrap_or_default())?;
    }
    if suites > 0 {
        let mut text = format!("{passed} passed · {failed} failed");
        if skipped > 0 {
            text.push_str(&format!(" · {skipped} ignored"));
        }
        return Some(text);
    }

    for line in output.lines().rev().take(30) {
        let line = line.trim().trim_matches('=').trim();
        let pytest = line.starts_with(|c: char| c.is_ascii_digit()) && line.contains(" in ");
        let js = line.starts_with("Tests:") || line.starts_with("Tests ");
        if pytest || js {
            let mut counts = Vec::new();
            for word in [
                "passed", "failed", "error", "skipped", "xfailed", "xpassed", "todo",
            ] {
                if let Some(n) = capture_count(line, word) {
                    counts.push(format!(
                        "{n} {word}{}",
                        if word == "error" && n != 1 { "s" } else { "" }
                    ));
                }
            }
            if !counts.is_empty() {
                return Some(counts.join(" · "));
            }
        }
    }
    let last = output.lines().last()?.trim();
    if last.starts_with("ok  ") || last.starts_with("ok\t") {
        // Go prints one status per package. Never claim the whole run
        // passed merely because its final package did.
        let packages = output
            .lines()
            .filter(|s| s.starts_with("ok  ") || s.starts_with("ok\t"))
            .count();
        return Some(format!(
            "{packages} package{} passed",
            if packages == 1 { "" } else { "s" }
        ));
    }
    match last {
        "PASS" => Some("passed".into()),
        "FAIL" => Some("failed".into()),
        _ => None,
    }
}

fn capture_count(line: &str, word: &str) -> Option<usize> {
    // Match e.g. `318 passed;` and `1 error` / `2 errors`.
    let needle = format!(" {word}");
    if let Some(idx) = line.find(&needle) {
        let before = line[..idx].trim_end();
        let num = before
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()
            .filter(|s| !s.is_empty())?;
        return num.parse().ok();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_bash_intents() {
        let quiet = classify_command("cat README.md 2>/dev/null | head -60");
        assert!(quiet.is_exploring(), "{quiet:?}");
        assert!(classify_command("cat README.md 2>/dev/null > result").is_write);
        let read = classify_command("cat src/lib.rs");
        assert_eq!(read.primary_kind(), IntentKind::Read);
        assert!(read.label().contains("Read"));
        assert!(read.label().contains("lib.rs"));

        assert_eq!(
            classify_command("sed -n '1,20p' README.md").primary_kind(),
            IntentKind::Read
        );
        assert_eq!(
            classify_command("ls -la src").primary_kind(),
            IntentKind::List
        );
        assert_eq!(
            classify_command("find . -name '*.rs'").primary_kind(),
            IntentKind::List
        );
        assert_eq!(
            classify_command("rg trailing src").primary_kind(),
            IntentKind::Search
        );
        assert_eq!(
            classify_command("sed -i 's/foo/bar/' main.rs").primary_kind(),
            IntentKind::Edit
        );
        assert!(classify_command("sed -i 's/foo/bar/' main.rs").is_write);
        assert_eq!(
            classify_command("cat > out.txt <<'EOF'\nhi\nEOF").primary_kind(),
            IntentKind::Edit
        );
        assert_eq!(
            classify_command("pytest -q").primary_kind(),
            IntentKind::Test
        );
        assert_eq!(
            classify_command("cargo test --lib").primary_kind(),
            IntentKind::Test
        );
        assert_eq!(
            classify_command("cargo clippy").primary_kind(),
            IntentKind::Build
        );
        assert_eq!(
            classify_command("git status").primary_kind(),
            IntentKind::Git
        );
        assert_eq!(
            classify_command("echo hello").primary_kind(),
            IntentKind::Run
        );
    }

    #[test]
    fn writes_never_classify_as_reads() {
        let mixed = classify_command("cat src/a.rs && cat > out.txt <<EOF\nx\nEOF");
        assert!(mixed.is_write);
        assert!(!mixed.is_exploring());
        assert!(mixed.segments.iter().any(|s| s.kind == IntentKind::Edit));
        assert!(!mixed.segments.iter().any(|s| s.kind == IntentKind::Read));
    }

    #[test]
    fn heredoc_body_is_not_split_into_commands() {
        let body =
            "'use client'\nimport Link from 'next/link';\nexport function AppNav() { a && b | c }";
        for op in [
            "<<'EOF'",
            "<<\"EOF\"",
            "<<EOF",
            "<<\\EOF",
            "<< EOF",
            "<<E'O'F",
        ] {
            let cmd = format!("cat > components/nav/app-nav.tsx {op}\n{body}\nEOF");
            let intent = classify_command(&cmd);
            assert_eq!(intent.label(), "Edit  components/nav/app-nav.tsx", "{cmd}");
            assert_eq!(intent.segments.len(), 1, "{cmd}");
            assert!(intent.is_write);
        }
        assert_eq!(
            classify_command("cat <<'EOF' > out.txt\nx\ny\nEOF").label(),
            "Edit  out.txt"
        );
        assert_eq!(
            classify_command("cat > a.sh <<-'EOF'\n\techo hi\n\tls\n\tEOF\ngit status").label(),
            "Edit  a.sh · Git  status"
        );
    }

    #[test]
    fn python_heredoc_is_one_run() {
        let cmd = "python3 - <<'PY'\nfrom pathlib import Path\np = Path('a.txt')\nif len(p.parts) > 1:\n    print(p.read_text())\nPY";
        let intent = classify_command(cmd);
        assert_eq!(intent.label(), "Run  python3 - <<'PY'");
        assert_eq!(intent.segments.len(), 1);
        assert!(!intent.is_write);
        assert_eq!(
            classify_command("cat > a.txt <<EOF\nline one\nEOF\ngit status").label(),
            "Edit  a.txt · Git  status"
        );
        assert_eq!(
            classify_command("python3 - <<A && node - <<B\nx\nA\ny\nB\ncat a.rs").label(),
            "Run  python3 - <<A · Run  node - <<B · Read  a.rs"
        );
        // No terminator: not a heredoc, so later commands stay visible.
        assert_eq!(
            classify_command("echo $((1<<3))\ncat a.rs").label(),
            "Read  a.rs"
        );
    }

    #[test]
    fn here_string_is_not_a_heredoc() {
        let intent = classify_command("grep x <<<\"$var\"\nls");
        assert_eq!(intent.label(), "Search  \"x\" in . · List  .");
        assert!(intent.is_exploring());
        assert_eq!(
            classify_command("grep x <<< 'a b.txt'\ncat b.rs").label(),
            "Search  \"x\" in . · Read  b.rs"
        );
        assert_eq!(
            classify_command("rg '<<<' src").label(),
            "Search  \"<<<\" in src"
        );
    }

    #[test]
    fn saved_output_reads_are_named() {
        let path = "/tmp/bashcrab-output-Ab12Cd/output.txt";
        assert_eq!(
            classify_command(&format!("sed -n '109,184p' '{path}'")).label(),
            "Read  saved output:109-184"
        );
        assert_eq!(
            classify_command(&format!("cat /private{path}")).label(),
            "Read  saved output"
        );
        assert_eq!(
            classify_command(&format!("rg foo {path}")).label(),
            "Search  \"foo\" in saved output"
        );
        assert_eq!(
            classify_command(&format!("rg -A2 foo '{path}'")).label(),
            "Search  -A2 foo saved output"
        );
        assert_eq!(
            classify_command("sed -n '1,9p' /tmp/other/output.txt").label(),
            "Read  output.txt:1-9"
        );
    }

    #[test]
    fn drops_echo_separators_and_joins_segments() {
        let cmd = "python3 -c 'print(1)' ; echo '--- workflows ---'; ls .github/workflows";
        let intent = classify_command(cmd);
        assert!(intent.segments.len() >= 2);
        assert_eq!(intent.segments[0].kind, IntentKind::Run);
        assert!(intent.segments.iter().any(|s| s.kind == IntentKind::List));
        assert!(intent.label().contains('·'));
    }

    #[test]
    fn for_loop_read_uses_list_as_target() {
        let cmd = "for f in .github/workflows/*; do sed -n '1,60p' \"$f\" | head -60; done";
        let intent = classify_command(cmd);
        assert_eq!(intent.primary_kind(), IntentKind::Read);
        assert!(
            intent.label().contains("workflows") || intent.label().contains("1-60"),
            "{}",
            intent.label()
        );
        assert!(!intent.is_write);
    }

    #[test]
    fn exploring_requires_only_read_list_search() {
        assert!(classify_command("cat a.rs").is_exploring());
        assert!(classify_command("ls && rg foo src").is_exploring());
        assert!(!classify_command("cat a.rs && cargo test").is_exploring());
        assert!(!classify_command("sed -i s/a/b/ f").is_exploring());
    }

    #[test]
    fn preview_truncates_long_commands() {
        let long = format!("echo {}", "x".repeat(200));
        let intent = classify_command(&long);
        assert!(intent.command_preview.chars().count() <= PREVIEW_CHARS);
        assert!(intent.command_preview.ends_with('…'));
    }

    #[test]
    fn command_labels_preserve_quoted_patterns_and_scope() {
        assert_eq!(
            classify_command("rg -n 'a.b c' src").label(),
            "Search  \"a.b c\" in src"
        );
        assert_eq!(
            classify_command("git grep 'abc'").primary_kind(),
            IntentKind::Search
        );
        assert_eq!(classify_command("git ls-files src").label(), "List  src");
        assert_eq!(
            classify_command("sed -n '5,10p' src/main.rs").label(),
            "Read  src/main.rs:5-10"
        );
        assert_eq!(
            classify_command("cargo test --lib").label(),
            "Test  cargo test --lib"
        );
    }

    #[test]
    fn summary_counts_do_not_overflow_or_invent_a_pass() {
        let hostile = format!(
            "test result: ok. {} passed; 0 failed\ntest result: ok. 1 passed; 0 failed",
            usize::MAX
        );
        assert_eq!(parse_test_summary(&hostile), None);
        assert_eq!(
            parse_test_summary("1 failed, 2 errors in 0.1s").as_deref(),
            Some("1 failed · 2 errors")
        );
        assert_eq!(parse_test_summary("Tests: unknown"), None);
    }

    #[test]
    fn parses_cargo_and_pytest_summaries() {
        let cargo =
            "running 3 tests\ntest result: ok. 318 passed; 0 failed; 0 ignored; 0 measured\n";
        assert_eq!(
            parse_test_summary(cargo).as_deref(),
            Some("318 passed · 0 failed")
        );
        let pytest = "===== 12 passed, 1 failed in 0.4s =====\n";
        assert_eq!(
            parse_test_summary(pytest).as_deref(),
            Some("12 passed · 1 failed")
        );
    }
}
