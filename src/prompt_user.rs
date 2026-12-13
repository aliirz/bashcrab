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

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let text = multiline_prompt_piped()?;
        let _ = append_file_history(&hist_path, &text);
        return Ok(text);
    }

    eprintln!("{MULTILINE_TOOLBAR}");
    match multiline_prompt_raw(&history, model_shortcut) {
        Ok(text) => {
            let _ = append_file_history(&hist_path, &text);
            Ok(text)
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
        Err(_) => {
            // Fall back if raw mode unavailable.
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
        let mut lines: Vec<String> = vec![String::new()];
        let mut row = 0usize;
        let mut col = 0usize;
        let mut esc_armed = false;
        let mut hist_idx: Option<usize> = None;
        let mut search: Option<IncrementalSearch> = None;
        let mut scratch_before_hist: Option<Vec<String>> = None;

        eprint!("\r\n");
        redraw(&lines, row, col, esc_armed, None)?;

        loop {
            if !event::poll(Duration::from_millis(500))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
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
                redraw_search(&mut lines, &mut row, &mut col, esc_armed, engine)?;
                continue;
            }
            if ctrl && key.code == KeyCode::Char('s') {
                let engine = search.get_or_insert_with(|| {
                    let draft = lines.join("\n");
                    let cursor = row_col_to_offset(&lines, row, col);
                    IncrementalSearch::new(history, &draft, cursor)
                });
                engine.ctrl_s();
                redraw_search(&mut lines, &mut row, &mut col, esc_armed, engine)?;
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
                        done = true;
                    }
                    KeyCode::Esc | KeyCode::Enter => {
                        // prompt_toolkit accept_search: keep the preview, do not submit.
                        let (text, cursor) = engine.accept();
                        esc_armed = false;
                        hist_idx = None;
                        apply_editor_text(&text, cursor, &mut lines, &mut row, &mut col);
                        done = true;
                    }
                    KeyCode::Backspace => engine.backspace(),
                    KeyCode::Up => engine.ctrl_r(),
                    KeyCode::Down => engine.ctrl_s(),
                    KeyCode::Char(c) if !ctrl => engine.push_char(c),
                    _ => {}
                }
                if done {
                    redraw(&lines, row, col, esc_armed, None)?;
                } else {
                    redraw_search(&mut lines, &mut row, &mut col, esc_armed, &engine)?;
                    search = Some(engine);
                }
                continue;
            }

            if ctrl && key.code == KeyCode::Char('c') {
                crate::agent::record_ctrl_c();
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            match key.code {
                KeyCode::Esc => {
                    esc_armed = true;
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Enter
                    if esc_armed
                        || key.modifiers.contains(KeyModifiers::ALT)
                        || (model_shortcut && lines.len() == 1 && lines[0].trim() == "/model") =>
                {
                    // Esc, then Enter → submit (D432).
                    let text = lines.join("\n");
                    eprint!("\r\n");
                    let _ = io::stderr().flush();
                    return Ok(text);
                }
                KeyCode::Enter => {
                    esc_armed = false;
                    // Insert newline.
                    let rest = lines[row].split_off(col);
                    lines.insert(row + 1, rest);
                    row += 1;
                    col = 0;
                    redraw(&lines, row, col, esc_armed, None)?;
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
                        redraw(&lines, row, col, esc_armed, None)?;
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
                        redraw(&lines, row, col, esc_armed, None)?;
                    }
                }
                KeyCode::Left => {
                    esc_armed = false;
                    if col > 0 {
                        col -= 1;
                    } else if row > 0 {
                        row -= 1;
                        col = lines[row].len();
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Right => {
                    esc_armed = false;
                    if col < lines[row].len() {
                        col += 1;
                    } else if row + 1 < lines.len() {
                        row += 1;
                        col = 0;
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Backspace => {
                    esc_armed = false;
                    hist_idx = None;
                    if col > 0 {
                        lines[row].remove(col - 1);
                        col -= 1;
                    } else if row > 0 {
                        let cur = lines.remove(row);
                        row -= 1;
                        col = lines[row].len();
                        lines[row].push_str(&cur);
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Char(c) => {
                    esc_armed = false;
                    hist_idx = None;
                    lines[row].insert(col, c);
                    col += 1;
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                _ => {}
            }
        }
    })();
    disable_raw_mode()?;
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
    lines: &mut Vec<String>,
    row: &mut usize,
    col: &mut usize,
    esc_armed: bool,
    engine: &IncrementalSearch,
) -> io::Result<()> {
    let (preview, cursor) = engine.preview();
    apply_editor_text(&preview, cursor, lines, row, col);
    let prompt = engine.prompt_line();
    redraw(lines, *row, *col, esc_armed, Some(prompt.as_str()))
}

fn redraw(
    lines: &[String],
    row: usize,
    col: usize,
    esc_armed: bool,
    search_prompt: Option<&str>,
) -> io::Result<()> {
    // Clear a few lines and redraw buffer + toolbar (best-effort terminal UX).
    eprint!("\r\n───\r\n");
    for (i, line) in lines.iter().enumerate() {
        if i == row {
            let safe = col.min(line.len());
            let (a, b) = line.split_at(safe);
            eprint!("{a}|{b}\r\n");
        } else {
            eprint!("{line}\r\n");
        }
    }
    if let Some(prompt) = search_prompt.filter(|p| !p.is_empty()) {
        eprint!("{prompt}\r\n");
    } else if esc_armed {
        eprint!("[Esc armed — press Enter to submit]\r\n");
    }
    eprint!("{MULTILINE_TOOLBAR}\r\n");
    let _ = io::stderr().flush();
    Ok(())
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
}
