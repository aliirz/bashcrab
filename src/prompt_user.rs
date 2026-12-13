//! Interactive prompt helpers matching mini `agents/utils/prompt_user.py` (D073/D432).
//!
//! - History file: `{global_config_dir}/interactive_history.txt` (prompt_toolkit FileHistory format)
//! - Multiline toolbar: Esc then Enter / Arrow Up/Down / Ctrl+R
//! - Non-TTY: blank-line terminated fallback (tests / pipes)

use crate::global_config::{ensure_global_config_dir, global_config_dir};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Exact multiline bottom toolbar text from mini (HTML stripped to plain).
pub const MULTILINE_TOOLBAR: &str =
    "Submit message: Esc, then Enter | Navigate history: Arrow Up/Down | Search history: Ctrl+R";

/// History filename under the global config dir (exact mini name).
pub const INTERACTIVE_HISTORY_NAME: &str = "interactive_history.txt";

pub fn interactive_history_path() -> PathBuf {
    global_config_dir().join(INTERACTIVE_HISTORY_NAME)
}

/// Load history entries (oldest → newest) from a prompt_toolkit-compatible FileHistory file.
pub fn load_file_history(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            if !cur.is_empty() {
                entries.push(cur.join("\n"));
                cur.clear();
            }
        } else if let Some(rest) = line.strip_prefix('+') {
            cur.push(rest.to_string());
        } else if line.trim().is_empty() && !cur.is_empty() {
            entries.push(cur.join("\n"));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        entries.push(cur.join("\n"));
    }
    entries
}

/// Append one entry in prompt_toolkit FileHistory format.
pub fn append_file_history(path: &Path, entry: &str) -> io::Result<()> {
    if entry.trim().is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // prompt_toolkit FileHistory uses datetime.datetime.now(), including microseconds.
    writeln!(
        f,
        "\n# {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.6f")
    )?;
    for line in entry.lines() {
        writeln!(f, "+{line}")?;
    }
    Ok(())
}

/// Store submitted single-line prompts in the same FileHistory as multiline input.
pub fn record_history(text: &str) {
    if !text.is_empty() {
        let _ = ensure_global_config_dir();
        let _ = append_file_history(&interactive_history_path(), text);
    }
}

/// Direction of prompt_toolkit incremental search (`SearchDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchDirection {
    Forward,
    Backward,
}

/// prompt_toolkit emacs incremental history search (mini `PromptSession`).
///
/// Mini's multiline prompt is a `PromptSession(multiline=True)` with the default
/// emacs bindings (`prompt_toolkit.key_binding.bindings.emacs.load_emacs_search_bindings`
/// and `prompt_toolkit.buffer.Buffer._search`):
/// - Ctrl+R / Ctrl+S start or continue reverse / forward i-search
/// - typing updates a preview (`document_for_search`) without committing
/// - another Ctrl+R/Ctrl+S in the same direction commits the current hit
///   (`apply_search`, `include_current_position=False`) so the next preview
///   is the following match
/// - Enter and Esc accept the preview (`accept_search`) and do not submit
/// - Ctrl+G / Ctrl+C abort (`abort_search`) and keep the last commit
///
/// Search is case-sensitive (`SearchToolbar` `ignore_case=False`).
/// Toolbar text is prompt_toolkit's default, not GNU readline's
/// `(reverse-i-search)` prompt.
#[derive(Clone, Debug)]
pub struct IncrementalSearch {
    /// History (oldest → newest) plus the live draft as the last working line.
    lines: Vec<String>,
    index: usize,
    cursor: usize,
    query: String,
    direction: SearchDirection,
    active: bool,
}

impl IncrementalSearch {
    pub fn new(history_oldest_first: &[String], draft: &str, cursor: usize) -> Self {
        let mut lines: Vec<String> = history_oldest_first.to_vec();
        lines.push(draft.to_string());
        let index = lines.len() - 1;
        let cursor = cursor.min(draft.len());
        Self {
            lines,
            index,
            cursor,
            query: String::new(),
            direction: SearchDirection::Backward,
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Text of the committed working line (what abort keeps).
    pub fn committed_text(&self) -> &str {
        &self.lines[self.index]
    }

    pub fn prompt_line(&self) -> String {
        if !self.active {
            return String::new();
        }
        match self.direction {
            SearchDirection::Backward => format!("I-search backward: {}", self.query),
            SearchDirection::Forward => format!("I-search: {}", self.query),
        }
    }

    /// Ctrl+R. First press starts reverse search; a repeat commits the preview.
    pub fn ctrl_r(&mut self) {
        self.continue_search(SearchDirection::Backward);
    }

    /// Ctrl+S. First press starts forward search; a repeat commits the preview.
    pub fn ctrl_s(&mut self) {
        self.continue_search(SearchDirection::Forward);
    }

    pub fn push_char(&mut self, c: char) {
        if self.active {
            self.query.push(c);
        }
    }

    pub fn backspace(&mut self) {
        if self.active {
            self.query.pop();
        }
    }

    /// Enter / Esc: commit the preview and leave search mode.
    /// Returns `(text, byte cursor)`.
    pub fn accept(&mut self) -> (String, usize) {
        if self.active {
            if let Some((idx, cur)) = self.search_at(true) {
                self.index = idx;
                self.cursor = cur;
            }
        }
        self.active = false;
        self.query.clear();
        (self.lines[self.index].clone(), self.cursor)
    }

    /// Ctrl+G / Ctrl+C: drop the preview and keep the last commit.
    /// Returns `(text, byte cursor)`.
    pub fn abort(&mut self) -> (String, usize) {
        self.active = false;
        self.query.clear();
        (self.lines[self.index].clone(), self.cursor)
    }

    /// What the prompt shows while searching (`document_for_search`).
    pub fn preview(&self) -> (String, usize) {
        if !self.active {
            return (self.lines[self.index].clone(), self.cursor);
        }
        if let Some((idx, cur)) = self.search_at(true) {
            (self.lines[idx].clone(), cur)
        } else {
            (self.lines[self.index].clone(), self.cursor)
        }
    }

    fn continue_search(&mut self, direction: SearchDirection) {
        if !self.active {
            self.active = true;
            self.direction = direction;
            self.query.clear();
            return;
        }
        if self.direction != direction {
            // prompt_toolkit skips apply_search when the direction changes.
            self.direction = direction;
            return;
        }
        if let Some((idx, cur)) = self.search_at(false) {
            self.index = idx;
            self.cursor = cur;
        }
    }

    /// `Buffer._search`. `include_current_position` only affects forward search
    /// of the current working line, matching prompt_toolkit.
    fn search_at(&self, include_current_position: bool) -> Option<(usize, usize)> {
        let len = self.lines.len();
        if len == 0 {
            return None;
        }
        let query = self.query.as_str();
        match self.direction {
            SearchDirection::Forward => {
                let doc = &self.lines[self.index];
                if let Some(rel) = find_forward(doc, self.cursor, query, include_current_position) {
                    return Some((self.index, self.cursor + rel));
                }
                for i in walk_forward_indices(len, self.index) {
                    let doc = &self.lines[i];
                    if let Some(rel) = find_forward(doc, 0, query, true) {
                        return Some((i, rel));
                    }
                }
                None
            }
            SearchDirection::Backward => {
                let doc = &self.lines[self.index];
                if let Some(rel) = find_backwards(doc, self.cursor, query) {
                    return Some((self.index, offset_from_relative(self.cursor, rel)));
                }
                for i in walk_backward_indices(len, self.index) {
                    let doc = &self.lines[i];
                    let cursor = doc.len();
                    if let Some(rel) = find_backwards(doc, cursor, query) {
                        return Some((i, offset_from_relative(cursor, rel)));
                    }
                }
                None
            }
        }
    }
}

fn offset_from_relative(cursor: usize, relative: isize) -> usize {
    if relative >= 0 {
        cursor + relative as usize
    } else {
        cursor.saturating_sub(relative.unsigned_abs())
    }
}

/// `Document.find` — offset relative to `cursor`.
fn find_forward(text: &str, cursor: usize, sub: &str, include_current: bool) -> Option<usize> {
    let cursor = cursor.min(text.len());
    let after = &text[cursor..];
    if include_current {
        return after.find(sub);
    }
    // Python `text[cursor+1:]` skips one character, not one byte.
    let skip = after.chars().next()?.len_utf8();
    after[skip..].find(sub).map(|i| i + skip)
}

/// `Document.find_backwards` — offset relative to `cursor` (negative or zero).
fn find_backwards(text: &str, cursor: usize, sub: &str) -> Option<isize> {
    let cursor = cursor.min(text.len());
    let before = &text[..cursor];
    if sub.is_empty() {
        // `re.escape("")` matches at the start of the reversed prefix → relative 0.
        return Some(0);
    }
    before.rfind(sub).map(|abs| abs as isize - cursor as isize)
}

/// `range(working_index - 1, -2, -1)` with Python `%` (wraps through every line).
fn walk_backward_indices(len: usize, working_index: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = working_index as isize - 1;
    while i >= -1 {
        out.push(i.rem_euclid(len as isize) as usize);
        i -= 1;
    }
    out
}

/// `range(working_index + 1, len + 1)` — through the end, then index 0 only.
fn walk_forward_indices(len: usize, working_index: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = working_index + 1;
    while i <= len {
        out.push(i % len);
        i += 1;
    }
    out
}

fn offset_to_row_col(lines: &[String], offset: usize) -> (usize, usize) {
    let mut remaining = offset;
    for (i, line) in lines.iter().enumerate() {
        if remaining <= line.len() {
            return (i, remaining);
        }
        let step = line.len() + 1;
        if remaining < step {
            return (i, line.len());
        }
        remaining -= step;
    }
    let last = lines.len().saturating_sub(1);
    (last, lines.last().map(|l| l.len()).unwrap_or(0))
}

fn row_col_to_offset(lines: &[String], row: usize, col: usize) -> usize {
    let mut off = 0usize;
    for (i, line) in lines.iter().enumerate() {
        if i == row {
            return off + col.min(line.len());
        }
        off += line.len() + 1;
    }
    off
}

fn split_prompt_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    text.split('\n').map(|s| s.to_string()).collect()
}

/// Hint printed once when the terminal cannot host the inline raw editor.
const COOKED_FALLBACK_HINT: &str =
    "Interactive editor unavailable; enter text and finish with a blank line.";

/// Inline status shown after Esc at the task prompt.
const ESC_ARMED_HINT: &str = "[Esc armed — press Enter to submit]";

fn raw_editor_available() -> bool {
    raw_editor_available_with(
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal(),
        std::env::var("TERM").ok().as_deref(),
    )
}

fn raw_editor_available_with(
    stdin_tty: bool,
    stdout_tty: bool,
    stderr_tty: bool,
    term: Option<&str>,
) -> bool {
    let dumb = term
        .map(|value| value.eq_ignore_ascii_case("dumb"))
        .unwrap_or(false);
    stdin_tty && stdout_tty && stderr_tty && !dumb
}

fn sanitize_char(c: char) -> char {
    if c == '\n' || c == '\r' || c == '\t' {
        ' '
    } else if c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
    {
        '?'
    } else {
        c
    }
}

/// Make history/draft text safe to write to a terminal without changing its
/// character count (so byte cursors and search offsets remain valid).
fn sanitize_terminal_text(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' { '\n' } else { sanitize_char(c) })
        .collect()
}

fn sanitize_terminal_line(text: &str) -> String {
    text.chars().map(sanitize_char).collect()
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn prev_char_boundary(text: &str, index: usize) -> usize {
    let index = floor_char_boundary(text, index);
    text[..index]
        .char_indices()
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_char_boundary(text: &str, index: usize) -> usize {
    let index = floor_char_boundary(text, index);
    text[index..]
        .chars()
        .next()
        .map(|c| index + c.len_utf8())
        .unwrap_or(text.len())
}

fn char_index_for_byte(text: &str, index: usize) -> usize {
    text[..floor_char_boundary(text, index)].chars().count()
}

fn char_display_width(c: char) -> usize {
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

fn text_display_width(chars: &[char]) -> usize {
    chars.iter().copied().map(char_display_width).sum()
}

#[derive(Debug)]
struct LineViewport {
    text: String,
    cursor_col: usize,
    start_char: usize,
}

/// Render only the visible part of one logical line. A spare column is kept for
/// the real terminal cursor so even a full-width viewport cannot wrap.
fn line_viewport(line: &str, cursor_byte: usize, width: usize, hscroll: usize) -> LineViewport {
    let width = width.max(1);
    let chars: Vec<char> = line.chars().map(sanitize_char).collect();
    let cursor_char = char_index_for_byte(line, cursor_byte);
    let mut start = hscroll.min(cursor_char).min(chars.len());

    // Keep the cursor strictly inside the row. If it is at end-of-line this
    // leaves a real cursor cell instead of parking on the terminal's last
    // column with a pending wrap.
    let mut cursor_col = text_display_width(&chars[start..cursor_char]);
    while start < cursor_char && cursor_col >= width {
        cursor_col -= char_display_width(chars[start]);
        start += 1;
    }
    let mut end = start;
    let mut used = 0usize;
    while end < chars.len() {
        let cell = char_display_width(chars[end]);
        if used + cell > width {
            break;
        }
        used += cell;
        end += 1;
    }

    LineViewport {
        text: chars[start..end].iter().collect(),
        cursor_col,
        start_char: start,
    }
}

fn fit_status(text: &str, width: usize) -> String {
    let width = width.max(1);
    let safe = sanitize_terminal_line(text);
    let mut out = String::new();
    let mut used = 0usize;
    for c in safe.chars() {
        let cell = char_display_width(c);
        if used + cell > width {
            break;
        }
        out.push(c);
        used += cell;
    }
    out
}

fn editor_terminal_width() -> usize {
    crossterm::terminal::size()
        .ok()
        .map(|(w, _)| w as usize)
        .filter(|w| *w >= 4)
        .or_else(|| {
            std::env::var("COLUMNS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(80)
        .max(4)
}

fn editor_prefix(lines: &[String], row: usize, width: usize) -> String {
    if lines.len() > 1 {
        fit_status(
            &format!("{}/{} > ", row + 1, lines.len()),
            width.saturating_sub(1),
        )
    } else {
        "> ".to_string()
    }
}

#[derive(Debug)]
struct RawUi {
    width: usize,
    status: Option<String>,
}

impl RawUi {
    fn new() -> Self {
        Self {
            width: editor_terminal_width(),
            status: None,
        }
    }

    fn print_toolbar(&mut self) -> io::Result<()> {
        let mut err = io::stderr();
        writeln!(err, "{MULTILINE_TOOLBAR}")?;
        err.flush()
    }

    fn render(
        &mut self,
        lines: &[String],
        row: usize,
        col: usize,
        hint: Option<&str>,
        hscroll: &mut usize,
    ) -> io::Result<()> {
        self.width = editor_terminal_width();
        let prefix = editor_prefix(lines, row, self.width);
        let prefix_width = prefix.chars().map(char_display_width).sum::<usize>();
        let view_width = self.width.saturating_sub(prefix_width).max(1);
        let view = line_viewport(&lines[row], col, view_width, *hscroll);
        *hscroll = view.start_char;
        let cursor_col = (prefix_width + view.cursor_col).min(self.width.saturating_sub(1));
        let status = hint
            .filter(|text| !text.is_empty())
            .map(|text| fit_status(text, self.width));

        let mut err = io::stderr();
        write!(err, "\r\x1b[2K{prefix}{}", view.text)?;

        match (status, self.status.take()) {
            (Some(text), _) => {
                write!(err, "\r\n\r\x1b[2K{text}\x1b[1A")?;
                self.status = Some(text);
            }
            (None, Some(_)) => {
                write!(err, "\r\n\r\x1b[2K\x1b[1A")?;
            }
            (None, None) => {}
        }

        write!(err, "\r")?;
        if cursor_col > 0 {
            write!(err, "\x1b[{cursor_col}C")?;
        }
        err.flush()
    }

    /// Fast path for ordinary typing at end-of-line whose new cell still fits in
    /// the existing viewport. No row clear, cursor move, or newline is needed.
    fn append_char_in_place(
        &mut self,
        lines: &[String],
        row: usize,
        col: usize,
        hscroll: usize,
        c: char,
    ) -> io::Result<bool> {
        if self.status.is_some()
            || row >= lines.len()
            || col != lines[row].len()
            || sanitize_char(c) != c
        {
            return Ok(false);
        }
        let prefix = editor_prefix(lines, row, self.width);
        let prefix_width = prefix.chars().map(char_display_width).sum::<usize>();
        let view_width = self.width.saturating_sub(prefix_width).max(1);
        let view = line_viewport(&lines[row], col, view_width, hscroll);
        if view.cursor_col + char_display_width(c) < view_width {
            let mut err = io::stderr();
            write!(err, "{c}")?;
            err.flush()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn finish_submission(&mut self, text: &str) -> io::Result<()> {
        let mut err = io::stderr();
        if self.status.take().is_some() {
            write!(err, "\r\n\r\x1b[2K\x1b[1A")?;
        }
        write!(err, "\r\x1b[2K")?;
        let safe = sanitize_terminal_text(text);
        for (i, line) in safe.split('\n').enumerate() {
            if i > 0 {
                write!(err, "\r\n")?;
            }
            write!(err, "{line}")?;
        }
        write!(err, "\r\n")?;
        err.flush()
    }

    fn finish_cancel(&mut self) -> io::Result<()> {
        let mut err = io::stderr();
        if self.status.take().is_some() {
            write!(err, "\r\n\r\x1b[2K\x1b[1A")?;
        }
        write!(err, "\r\x1b[2K\r\n")?;
        err.flush()
    }
}

/// Multiline prompt with Esc→Enter submit, history arrows, Ctrl+R search (TTY).
///
/// Non-TTY / raw-mode failure: blank-line (or EOF) terminated join — used by tests/pipes.
pub fn multiline_prompt() -> io::Result<String> {
    task_prompt(false)
}

/// At the interactive task prompt only, Enter on `/model` opens the picker.
/// Other input retains multiline editing and Esc+Enter submission.
pub fn task_prompt(model_shortcut: bool) -> io::Result<String> {
    let _ = ensure_global_config_dir();
    let hist_path = interactive_history_path();
    let history = load_file_history(&hist_path);

    if !raw_editor_available() {
        eprintln!("{COOKED_FALLBACK_HINT}");
        let text = multiline_prompt_piped()?;
        let _ = append_file_history(&hist_path, &text);
        return Ok(text);
    }

    match multiline_prompt_raw(&history, model_shortcut) {
        Ok(text) => {
            let _ = append_file_history(&hist_path, &text);
            Ok(text)
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
        Err(_) => {
            // Fall back if raw mode unavailable or the terminal disappeared.
            eprintln!("{COOKED_FALLBACK_HINT}");
            let text = multiline_prompt_piped()?;
            let _ = append_file_history(&hist_path, &text);
            Ok(text)
        }
    }
}

fn multiline_prompt_piped() -> io::Result<String> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = io::stdin().read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        if trimmed_end.is_empty() && !lines.is_empty() {
            break;
        }
        if trimmed_end.is_empty() && lines.is_empty() {
            continue;
        }
        lines.push(trimmed_end.to_string());
        if !io::stdin().is_terminal() {
            // Keep reading to EOF for pipes.
            continue;
        }
    }
    Ok(lines.join("\n"))
}

fn multiline_prompt_raw(history: &[String], model_shortcut: bool) -> io::Result<String> {
    enable_raw_mode()?;
    let result = (|| -> io::Result<String> {
        let mut ui = RawUi::new();
        // The owner PTY probes use this toolbar as the raw-mode readiness
        // signal, so it is emitted once, after raw mode is active, and never
        // redrawn with the editor.
        ui.print_toolbar()?;

        let mut lines: Vec<String> = vec![String::new()];
        let mut row = 0usize;
        let mut col = 0usize;
        let mut hscroll = 0usize;
        let mut esc_armed = false;
        let mut hist_idx: Option<usize> = None;
        let mut search: Option<IncrementalSearch> = None;
        let mut scratch_before_hist: Option<Vec<String>> = None;

        ui.render(&lines, row, col, None, &mut hscroll)?;

        loop {
            if !event::poll(Duration::from_millis(500))? {
                continue;
            }
            let event = event::read()?;
            if let Event::Resize(width, _) = event {
                ui.width = (width as usize).max(4);
                let prompt = search
                    .as_ref()
                    .filter(|engine| engine.is_active())
                    .map(IncrementalSearch::prompt_line);
                ui.render(
                    &lines,
                    row,
                    col,
                    prompt.as_deref().or(esc_armed.then_some(ESC_ARMED_HINT)),
                    &mut hscroll,
                )?;
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }

            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            if ctrl && key.code == KeyCode::Char('r') {
                let engine = search.get_or_insert_with(|| {
                    let draft = lines.join("\n");
                    let cursor = row_col_to_offset(&lines, row, col);
                    IncrementalSearch::new(history, &draft, cursor)
                });
                engine.ctrl_r();
                hscroll = 0;
                redraw_search(
                    &mut ui,
                    &mut lines,
                    &mut row,
                    &mut col,
                    &mut hscroll,
                    engine,
                )?;
                continue;
            }
            if ctrl && key.code == KeyCode::Char('s') {
                let engine = search.get_or_insert_with(|| {
                    let draft = lines.join("\n");
                    let cursor = row_col_to_offset(&lines, row, col);
                    IncrementalSearch::new(history, &draft, cursor)
                });
                engine.ctrl_s();
                hscroll = 0;
                redraw_search(
                    &mut ui,
                    &mut lines,
                    &mut row,
                    &mut col,
                    &mut hscroll,
                    engine,
                )?;
                continue;
            }

            if search.as_ref().is_some_and(IncrementalSearch::is_active) {
                let mut engine = search.take().expect("active search");
                let mut done = false;
                match key.code {
                    KeyCode::Char('g') | KeyCode::Char('c') if ctrl => {
                        let (text, cursor) = engine.abort();
                        esc_armed = false;
                        hist_idx = None;
                        apply_editor_text(&text, cursor, &mut lines, &mut row, &mut col);
                        hscroll = 0;
                        done = true;
                    }
                    KeyCode::Esc | KeyCode::Enter => {
                        // prompt_toolkit accept_search: keep the preview, do not submit.
                        let (text, cursor) = engine.accept();
                        esc_armed = false;
                        hist_idx = None;
                        apply_editor_text(&text, cursor, &mut lines, &mut row, &mut col);
                        hscroll = 0;
                        done = true;
                    }
                    KeyCode::Backspace => engine.backspace(),
                    KeyCode::Up => engine.ctrl_r(),
                    KeyCode::Down => engine.ctrl_s(),
                    KeyCode::Char(c) if !ctrl => engine.push_char(c),
                    _ => {}
                }
                if done {
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                } else {
                    hscroll = 0;
                    redraw_search(
                        &mut ui,
                        &mut lines,
                        &mut row,
                        &mut col,
                        &mut hscroll,
                        &engine,
                    )?;
                    search = Some(engine);
                }
                continue;
            }

            if ctrl && key.code == KeyCode::Char('c') {
                crate::agent::record_ctrl_c();
                let _ = ui.finish_cancel();
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            match key.code {
                KeyCode::Esc => {
                    esc_armed = true;
                    ui.render(&lines, row, col, Some(ESC_ARMED_HINT), &mut hscroll)?;
                }
                KeyCode::Enter
                    if esc_armed
                        || key.modifiers.contains(KeyModifiers::ALT)
                        || (model_shortcut && lines.len() == 1 && lines[0].trim() == "/model") =>
                {
                    // Esc, then Enter → submit (D432).
                    let text = lines.join("\n");
                    ui.finish_submission(&text)?;
                    return Ok(text);
                }
                KeyCode::Enter => {
                    esc_armed = false;
                    let rest = lines[row].split_off(col);
                    lines.insert(row + 1, rest);
                    row += 1;
                    col = 0;
                    hscroll = 0;
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                KeyCode::Up => {
                    if hist_idx.is_none() {
                        scratch_before_hist = Some(lines.clone());
                    }
                    let next = match hist_idx {
                        None if !history.is_empty() => Some(history.len() - 1),
                        Some(i) if i > 0 => Some(i - 1),
                        other => other,
                    };
                    if let Some(i) = next {
                        hist_idx = Some(i);
                        lines = history[i].lines().map(str::to_string).collect();
                        if lines.is_empty() {
                            lines.push(String::new());
                        }
                        row = lines.len() - 1;
                        col = lines[row].len();
                        esc_armed = false;
                        hscroll = 0;
                        ui.render(&lines, row, col, None, &mut hscroll)?;
                    }
                }
                KeyCode::Down => {
                    if let Some(i) = hist_idx {
                        if i + 1 < history.len() {
                            hist_idx = Some(i + 1);
                            lines = history[i + 1].lines().map(str::to_string).collect();
                        } else {
                            hist_idx = None;
                            lines = scratch_before_hist
                                .take()
                                .unwrap_or_else(|| vec![String::new()]);
                        }
                        if lines.is_empty() {
                            lines.push(String::new());
                        }
                        row = lines.len() - 1;
                        col = lines[row].len();
                        esc_armed = false;
                        hscroll = 0;
                        ui.render(&lines, row, col, None, &mut hscroll)?;
                    }
                }
                KeyCode::Left => {
                    esc_armed = false;
                    let old_row = row;
                    if col > 0 {
                        col = prev_char_boundary(&lines[row], col);
                    } else if row > 0 {
                        row -= 1;
                        col = lines[row].len();
                    }
                    if row != old_row {
                        hscroll = 0;
                    }
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                KeyCode::Right => {
                    esc_armed = false;
                    let old_row = row;
                    if col < lines[row].len() {
                        col = next_char_boundary(&lines[row], col);
                    } else if row + 1 < lines.len() {
                        row += 1;
                        col = 0;
                    }
                    if row != old_row {
                        hscroll = 0;
                    }
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                KeyCode::Backspace => {
                    esc_armed = false;
                    hist_idx = None;
                    let old_row = row;
                    if col > 0 {
                        let start = prev_char_boundary(&lines[row], col);
                        lines[row].drain(start..col);
                        col = start;
                    } else if row > 0 {
                        let cur = lines.remove(row);
                        row -= 1;
                        col = lines[row].len();
                        lines[row].push_str(&cur);
                    }
                    if row != old_row {
                        hscroll = 0;
                    }
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                KeyCode::Delete => {
                    esc_armed = false;
                    hist_idx = None;
                    let old_row = row;
                    if col < lines[row].len() {
                        let end = next_char_boundary(&lines[row], col);
                        lines[row].drain(col..end);
                    } else if row + 1 < lines.len() {
                        let next = lines.remove(row + 1);
                        lines[row].push_str(&next);
                    }
                    if row != old_row {
                        hscroll = 0;
                    }
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                KeyCode::Char(c) if !ctrl => {
                    esc_armed = false;
                    hist_idx = None;
                    if ui.append_char_in_place(&lines, row, col, hscroll, c)? {
                        lines[row].insert(col, c);
                        col += c.len_utf8();
                        continue;
                    }
                    lines[row].insert(col, c);
                    col += c.len_utf8();
                    ui.render(&lines, row, col, None, &mut hscroll)?;
                }
                _ => {}
            }
        }
    })();
    let _ = disable_raw_mode();
    result
}

fn apply_editor_text(
    text: &str,
    cursor: usize,
    lines: &mut Vec<String>,
    row: &mut usize,
    col: &mut usize,
) {
    *lines = split_prompt_lines(text);
    let (r, c) = offset_to_row_col(lines, cursor.min(text.len()));
    *row = r;
    *col = c;
}

fn redraw_search(
    ui: &mut RawUi,
    lines: &mut Vec<String>,
    row: &mut usize,
    col: &mut usize,
    hscroll: &mut usize,
    engine: &IncrementalSearch,
) -> io::Result<()> {
    let (preview, cursor) = engine.preview();
    apply_editor_text(&preview, cursor, lines, row, col);
    let prompt = engine.prompt_line();
    ui.render(lines, *row, *col, Some(&prompt), hscroll)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn toolbar_text_matches_mini() {
        assert!(MULTILINE_TOOLBAR.contains("Esc, then Enter"));
        assert!(MULTILINE_TOOLBAR.contains("Arrow Up/Down"));
        assert!(MULTILINE_TOOLBAR.contains("Ctrl+R"));
    }

    #[test]
    fn history_roundtrip_filehistory_format() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(INTERACTIVE_HISTORY_NAME);
        append_file_history(&path, "first").unwrap();
        append_file_history(&path, "line a\nline b").unwrap();
        let entries = load_file_history(&path);
        assert_eq!(
            entries,
            vec!["first".to_string(), "line a\nline b".to_string()]
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("+first"));
        assert!(raw.contains("+line a"));
        assert!(raw.contains("+line b"));
        assert!(raw.contains('#'));
    }

    #[test]
    fn d030_ctrl_r_previews_newest_then_older_on_repeat() {
        // prompt_toolkit: typing previews without committing; Ctrl+R commits
        // that hit so the next preview is the previous match. Enter accepts
        // the preview the user is looking at.
        let history = [
            "alpha one".to_string(),
            "beta".to_string(),
            "alpha three".to_string(),
        ];
        let mut search = IncrementalSearch::new(&history, "", 0);
        search.ctrl_r();
        for ch in ['a', 'l', 'p', 'h', 'a'] {
            search.push_char(ch);
        }
        assert_eq!(search.prompt_line(), "I-search backward: alpha");
        assert_eq!(search.preview().0, "alpha three");
        assert_eq!(search.committed_text(), "");

        // Repeat commits the preview, so the next preview is the older hit.
        search.ctrl_r();
        assert_eq!(search.committed_text(), "alpha three");
        assert_eq!(search.preview().0, "alpha one");

        let (accepted, _) = search.accept();
        assert_eq!(accepted, "alpha one");
        assert!(!search.is_active());
    }

    #[test]
    fn d030_abort_restores_uncommitted_draft() {
        let history = ["find me".to_string()];
        let mut search = IncrementalSearch::new(&history, "stay", 4);
        search.ctrl_r();
        search.push_char('f');
        assert_eq!(search.preview().0, "find me");
        let (text, cursor) = search.abort();
        assert_eq!(text, "stay");
        assert_eq!(cursor, 4);
    }

    #[test]
    fn d030_search_is_case_sensitive_like_prompt_toolkit() {
        let history = ["BETA".to_string()];
        let mut search = IncrementalSearch::new(&history, "", 0);
        search.ctrl_r();
        search.push_char('b');
        assert_eq!(search.preview().0, "");
        search.backspace();
        search.push_char('B');
        assert_eq!(search.preview().0, "BETA");
    }

    #[test]
    fn d030_forward_prompt_and_wrap_to_oldest_only() {
        // From the draft (last working line), prompt_toolkit forward search
        // visits `range(index+1, len+1)`, which wraps only to index 0.
        let history = ["zz target".to_string(), "middle target".to_string()];
        let mut search = IncrementalSearch::new(&history, "", 0);
        search.ctrl_s();
        search.push_char('t');
        assert_eq!(search.prompt_line(), "I-search: t");
        assert_eq!(search.preview().0, "zz target");
    }

    #[test]
    fn history_path_under_global_config_dir() {
        let dir = tempdir().unwrap();
        std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
        let p = interactive_history_path();
        assert_eq!(p, dir.path().join("interactive_history.txt"));
        std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
    }
    #[test]
    fn raw_editor_requires_all_ttys_and_a_non_dumb_terminal() {
        assert!(raw_editor_available_with(
            true,
            true,
            true,
            Some("xterm-256color")
        ));
        assert!(!raw_editor_available_with(false, true, true, Some("xterm")));
        assert!(!raw_editor_available_with(true, false, true, Some("xterm")));
        assert!(!raw_editor_available_with(true, true, false, Some("xterm")));
        assert!(!raw_editor_available_with(true, true, true, Some("dumb")));
        assert!(!raw_editor_available_with(true, true, true, Some("DUMB")));
    }

    #[test]
    fn history_text_is_sanitized_before_terminal_rendering() {
        let hostile = "safe\x1b[31mred\x1b[0m\tend\u{7}";
        let clean = sanitize_terminal_text(hostile);
        assert!(!clean.contains('\u{1b}'));
        assert!(!clean.contains('\u{7}'));
        assert!(clean.contains("safe"));
        assert!(clean.contains("red"));
        assert_eq!(clean.chars().count(), hostile.chars().count());
    }

    #[test]
    fn utf8_cursor_helpers_never_split_characters() {
        let text = "aé中🙂b";
        let mut cursor = 0usize;
        for expected in ["a", "aé", "aé中", "aé中🙂", "aé中🙂b"] {
            cursor = next_char_boundary(text, cursor);
            assert_eq!(&text[..cursor], expected);
        }
        assert_eq!(cursor, text.len());

        let mut cursor = text.len();
        for expected in ["aé中🙂", "aé中", "aé", "a", ""] {
            cursor = prev_char_boundary(text, cursor);
            assert_eq!(&text[..cursor], expected);
        }

        let mut line = "xé中y".to_string();
        let end = next_char_boundary(&line, 1);
        line.drain(1..end);
        assert_eq!(line, "x中y");
    }

    #[test]
    fn combining_mark_does_not_advance_the_terminal_cursor() {
        let text = "e\u{301}猫";
        assert_eq!(line_viewport(text, text.len(), 12, 0).cursor_col, 3);
    }

    #[test]
    fn single_row_viewport_stays_bounded_and_shows_the_real_cursor() {
        let text = "alpha beta gamma delta";
        let cursor = text.find("gamma").unwrap();
        let view = line_viewport(text, cursor, 16, 0);
        assert!(view.text.chars().count() <= 16);
        assert!(view.cursor_col < 16);
        assert!(view.text.contains("gamma"));

        let end = line_viewport(text, text.len(), 9, 0);
        assert!(end.text.chars().count() <= 9);
        assert!(
            end.cursor_col < 9,
            "leave a real cursor cell without wrapping"
        );
        assert!(end.start_char > 0);
        assert!(end.text.ends_with("delta"));
    }
}
