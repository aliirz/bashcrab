//! Inline terminal editor shared by idle prompts and in-flight steering.
use crate::agent::display::{sanitize_terminal_text, DisplayCaps};
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode},
};
use std::{
    io::{self, Write},
    time::Duration,
};
use unicode_width::UnicodeWidthChar;
const COMMANDS: &[&str] = &["/model", "/yolo", "/confirm", "/help", "/output", "/quit"];

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Submit(String),
    Exit,
    Interrupt,
    Expand,
    RecallQueued,
    Cancel,
}

pub struct Editor {
    pub text: String,
    cursor: usize,
    rows: usize,
    cursor_row: usize,
    width: usize,
    height: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    scratch: String,
    search: Option<String>,
    search_original: String,
    completion_prefix: Option<String>,
    completion_index: usize,
    pub status: String,
    pub approval: bool,
    pub approval_shortcuts: bool,
    caps: DisplayCaps,
    active: bool,
}

impl Editor {
    pub fn new(text: String, status: String) -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(error) = execute!(io::stderr(), EnableBracketedPaste) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        let mut editor = Self::state(text, status);
        editor.active = true;
        editor.draw()?;
        Ok(editor)
    }

    fn state(text: String, status: String) -> Self {
        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        Self {
            cursor: text.len(),
            text,
            rows: 0,
            cursor_row: 0,
            width: if width == 0 {
                80
            } else {
                (width as usize).max(8)
            },
            height: if height == 0 {
                24
            } else {
                (height as usize).max(3)
            },
            history: crate::prompt_user::load_file_history(
                &crate::prompt_user::interactive_history_path(),
            ),
            history_index: None,
            scratch: String::new(),
            search: None,
            search_original: String::new(),
            completion_prefix: None,
            completion_index: 0,
            status,
            approval: false,
            approval_shortcuts: false,
            caps: DisplayCaps::detect(),
            active: false,
        }
    }

    pub fn clear(&mut self) -> io::Result<()> {
        if self.rows == 0 {
            return Ok(());
        }
        let mut out = io::stderr();
        write!(out, "\r")?;
        if self.cursor_row > 0 {
            write!(out, "\x1b[{}A", self.cursor_row)?;
        }
        for row in 0..self.rows {
            write!(out, "\x1b[2K")?;
            if row + 1 < self.rows {
                write!(out, "\r\n")?;
            }
        }
        if self.rows > 1 {
            write!(out, "\x1b[{}A", self.rows - 1)?;
        }
        write!(out, "\r")?;
        self.rows = 0;
        self.cursor_row = 0;
        out.flush()
    }

    pub fn draw(&mut self) -> io::Result<()> {
        self.clear()?;
        let safe = sanitize_terminal_text(&self.text);
        let mut rows = vec![String::from("> ")];
        let mut col = 2;
        let mut cursor = (0, 2);
        for (i, c) in safe.char_indices() {
            if i == self.cursor {
                cursor = (rows.len() - 1, col);
            }
            if c == '\n' {
                rows.push(String::from("· "));
                col = 2;
                continue;
            }
            let width = c.width().unwrap_or(0);
            if col + width >= self.width {
                rows.push(String::from("· "));
                col = 2;
            }
            rows.last_mut().unwrap().push(c);
            col += width;
        }
        if self.cursor >= safe.len() {
            cursor = (rows.len() - 1, col);
        }
        if self.text.is_empty() {
            // Placeholder uses secondary grey (not ANSI dim) so it stays
            // readable on light themes while still reading as a hint.
            rows[0].push_str(&crate::agent::display::secondary(
                self.caps,
                &fit_width(
                    "Ask bashcrab to do something…",
                    self.width.saturating_sub(3),
                ),
            ));
        }
        let visible = self.height.saturating_sub(2).max(1);
        if rows.len() > visible {
            let first = cursor.0.saturating_sub(visible - 1);
            rows = rows.into_iter().skip(first).take(visible).collect();
            cursor.0 -= first;
        }
        let status = if self.text.starts_with('/') && !self.text.contains(char::is_whitespace) {
            let prefix = self.completion_prefix.as_deref().unwrap_or(&self.text);
            COMMANDS
                .iter()
                .filter(|command| command.starts_with(prefix))
                .copied()
                .collect::<Vec<_>>()
                .join(" · ")
        } else if let Some(query) = &self.search {
            format!("history: {query}")
        } else {
            self.status.clone()
        };
        if !status.is_empty() {
            rows.push(crate::agent::display::secondary(
                self.caps,
                &fit_width(
                    &sanitize_terminal_text(&status),
                    self.width.saturating_sub(1),
                ),
            ));
        }
        let mut out = io::stderr();
        write!(out, "{}", rows.join("\r\n"))?;
        if rows.len() - 1 > cursor.0 {
            write!(out, "\x1b[{}A", rows.len() - 1 - cursor.0)?;
        }
        write!(out, "\r\x1b[{}C", cursor.1)?;
        self.rows = rows.len();
        self.cursor_row = cursor.0;
        out.flush()
    }

    pub fn replace(&mut self, text: String) {
        self.text = text;
        self.cursor = self.text.len();
    }

    fn insert(&mut self, text: &str) {
        let text = sanitize_terminal_text(text);
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(0)
    }

    fn history_move(&mut self, up: bool) {
        if self.history_index.is_none() {
            self.scratch = self.text.clone();
        }
        let next = if up {
            Some(
                self.history_index
                    .unwrap_or(self.history.len())
                    .saturating_sub(1),
            )
        } else {
            self.history_index
                .and_then(|i| (i + 1 < self.history.len()).then_some(i + 1))
        };
        if let Some(i) = next {
            if let Some(text) = self.history.get(i) {
                self.replace(text.clone());
                self.history_index = Some(i);
            }
        } else {
            self.replace(self.scratch.clone());
            self.history_index = None;
        }
    }

    pub fn handle(&mut self, event: Event, working: bool) -> Option<Input> {
        match event {
            Event::Paste(text) => self.insert(&text),
            Event::Resize(width, height) => {
                self.width = (width as usize).max(8);
                self.height = (height as usize).max(3);
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => return self.key(key, working),
            _ => {}
        }
        None
    }

    fn key(&mut self, key: KeyEvent, working: bool) -> Option<Input> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if let Some(query) = &mut self.search {
            match key.code {
                KeyCode::Esc => {
                    self.search = None;
                    self.replace(self.search_original.clone());
                    return None;
                }
                KeyCode::Enter => {
                    self.search = None;
                    return None;
                }
                KeyCode::Backspace => {
                    query.pop();
                }
                KeyCode::Char(c) if !ctrl => query.push(c),
                _ => {}
            }
            let query = self.search.as_ref().unwrap();
            if let Some(text) = self.history.iter().rev().find(|s| s.contains(query)) {
                self.text = text.clone();
                self.cursor = self.text.len();
            }
            return None;
        }
        if !matches!(key.code, KeyCode::Tab | KeyCode::Up | KeyCode::Down) {
            self.completion_prefix = None;
        }
        match key.code {
            KeyCode::Char(c @ ('a' | 'e'))
                if self.approval_shortcuts
                    && !working
                    && self.text.is_empty()
                    && key.modifiers.is_empty() =>
            {
                return Some(Input::Submit(c.to_string()));
            }
            KeyCode::Esc if working => return Some(Input::Interrupt),
            KeyCode::Esc if self.approval => return Some(Input::Cancel),
            KeyCode::Esc => self.replace(String::new()),
            KeyCode::Char('c') if ctrl => {
                if working {
                    return Some(Input::Interrupt);
                }
                if self.text.is_empty() {
                    return Some(Input::Exit);
                }
                self.replace(String::new());
            }
            KeyCode::Char('d') if ctrl && self.text.is_empty() => {
                return Some(if working {
                    Input::Interrupt
                } else {
                    Input::Exit
                })
            }
            KeyCode::Char('o') if ctrl => return Some(Input::Expand),
            KeyCode::Char('r') if ctrl => {
                self.search_original = self.text.clone();
                self.search = Some(String::new());
            }
            KeyCode::Up if alt => return Some(Input::RecallQueued),
            KeyCode::Up | KeyCode::Down if self.text.starts_with('/') => self.complete(),
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.insert("\n")
            }
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Enter if self.text[..self.cursor].ends_with('\\') => {
                let i = self.previous();
                self.text.replace_range(i..self.cursor, "");
                self.cursor = i;
                self.insert("\n");
            }
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.text);
                self.cursor = 0;
                return Some(Input::Submit(text));
            }
            KeyCode::Left => self.cursor = self.previous(),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home | KeyCode::Char('a') if key.code == KeyCode::Home || ctrl => {
                self.cursor = self.text[..self.cursor]
                    .rfind('\n')
                    .map(|i| i + 1)
                    .unwrap_or(0)
            }
            KeyCode::End | KeyCode::Char('e') if key.code == KeyCode::End || ctrl => {
                self.cursor += self.text[self.cursor..]
                    .find('\n')
                    .unwrap_or(self.text.len() - self.cursor)
            }
            KeyCode::Backspace => {
                let i = self.previous();
                self.text.replace_range(i..self.cursor, "");
                self.cursor = i;
            }
            KeyCode::Delete => {
                let i = self.next();
                self.text.replace_range(self.cursor..i, "");
            }
            KeyCode::Char('u') if ctrl => {
                let i = self.text[..self.cursor]
                    .rfind('\n')
                    .map(|i| i + 1)
                    .unwrap_or(0);
                self.text.replace_range(i..self.cursor, "");
                self.cursor = i;
            }
            KeyCode::Char('k') if ctrl => {
                let i = self.cursor
                    + self.text[self.cursor..]
                        .find('\n')
                        .unwrap_or(self.text.len() - self.cursor);
                self.text.replace_range(self.cursor..i, "");
            }
            KeyCode::Char('w') if ctrl => {
                let before = self.text[..self.cursor].trim_end();
                let i = before
                    .rfind(char::is_whitespace)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                self.text.replace_range(i..self.cursor, "");
                self.cursor = i;
            }
            KeyCode::Up if !self.text[..self.cursor].contains('\n') => self.history_move(true),
            KeyCode::Down if !self.text[self.cursor..].contains('\n') => self.history_move(false),
            KeyCode::Up => {
                let start = self.text[..self.cursor].rfind('\n').unwrap();
                self.cursor = start;
            }
            KeyCode::Down => {
                self.cursor += self.text[self.cursor..]
                    .find('\n')
                    .map(|i| i + 1)
                    .unwrap_or(0);
            }
            KeyCode::Tab => self.complete(),
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            _ => {}
        }
        None
    }

    fn complete(&mut self) {
        if self.text.starts_with('/') {
            if self.completion_prefix.is_none() {
                self.completion_prefix = Some(self.text.clone());
                self.completion_index = 0;
            }
            let matches: Vec<_> = COMMANDS
                .iter()
                .filter(|c| c.starts_with(self.completion_prefix.as_deref().unwrap()))
                .collect();
            if !matches.is_empty() {
                self.replace(matches[self.completion_index % matches.len()].to_string());
                self.completion_index += 1;
            }
        } else if self.text.starts_with('!') {
            let start = self
                .text
                .rfind(char::is_whitespace)
                .map(|i| i + 1)
                .unwrap_or(self.text.len());
            let word = &self.text[start..];
            let path = std::path::Path::new(word);
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let prefix = path.file_name().unwrap_or_default().to_string_lossy();
            if let Ok(entries) = std::fs::read_dir(dir) {
                let found: Vec<_> = entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(prefix.as_ref()))
                    .take(2)
                    .collect();
                if found.len() == 1 {
                    let name = found[0].file_name();
                    let path = if dir == std::path::Path::new(".") {
                        std::path::PathBuf::from(name)
                    } else {
                        dir.join(name)
                    };
                    let suffix = if found[0].path().is_dir() { "/" } else { "" };
                    self.text
                        .replace_range(start.., &format!("{}{suffix}", path.display()));
                    self.cursor = self.text.len();
                }
            }
        }
    }

    pub fn poll(&mut self, working: bool) -> io::Result<Option<Input>> {
        if !event::poll(Duration::ZERO)? {
            return Ok(None);
        }
        let result = self.handle(event::read()?, working);
        if let Some(Input::Submit(text)) = &result {
            crate::prompt_user::record_history(text);
        }
        self.draw()?;
        Ok(result)
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        if self.active {
            let _ = self.clear();
            let _ = execute!(io::stderr(), DisableBracketedPaste);
            let _ = disable_raw_mode();
        }
    }
}

pub fn prompt(draft: String, status: String) -> io::Result<Option<String>> {
    let mut editor = Editor::new(draft, status)?;
    loop {
        match editor.poll(false)? {
            Some(Input::Submit(text)) => return Ok(Some(text)),
            Some(Input::Exit) => return Ok(None),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn fit_width(text: &str, width: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= width
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: KeyCode, mods: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, mods))
    }
    #[test]
    fn approval_shortcuts_only_apply_to_empty_drafts() {
        let mut e = Editor::state(String::new(), String::new());
        e.approval_shortcuts = true;
        for c in ['a', 'e'] {
            assert_eq!(
                e.handle(key(KeyCode::Char(c), KeyModifiers::NONE), false),
                Some(Input::Submit(c.to_string()))
            );
        }
        e.handle(Event::Paste("add a test".into()), false);
        e.handle(key(KeyCode::Char('e'), KeyModifiers::NONE), false);
        assert_eq!(
            e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
            Some(Input::Submit("add a teste".into()))
        );
        e.approval_shortcuts = false;
        assert_eq!(
            e.handle(key(KeyCode::Char('y'), KeyModifiers::NONE), false),
            None
        );
        assert_eq!(
            e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
            Some(Input::Submit("y".into()))
        );
    }

    #[test]
    fn width_and_editing_preserve_utf8_and_terminal_controls_are_removed() {
        assert_eq!(fit_width("猫ab", 3), "猫a");
        let mut e = Editor::state("café猫".into(), String::new());
        e.handle(key(KeyCode::Backspace, KeyModifiers::NONE), false);
        assert_eq!(e.text, "café");
        e.handle(key(KeyCode::Char('a'), KeyModifiers::CONTROL), false);
        e.handle(Event::Paste("first\n".into()), false);
        assert_eq!(e.text, "first\ncafé");
        e.approval = true;
        assert_eq!(
            e.handle(key(KeyCode::Esc, KeyModifiers::NONE), false),
            Some(Input::Cancel)
        );
        e.history = vec!["old question".into()];
        e.replace(String::new());
        e.handle(key(KeyCode::Up, KeyModifiers::NONE), false);
        assert_eq!(e.text, "old question");
        e.replace("/conf".into());
        e.handle(key(KeyCode::Tab, KeyModifiers::NONE), false);
        assert_eq!(e.text, "/confirm");
        e.replace("draft".into());
        e.handle(key(KeyCode::Char('r'), KeyModifiers::CONTROL), false);
        e.handle(key(KeyCode::Char('o'), KeyModifiers::NONE), false);
        assert_eq!(e.text, "old question");
        e.handle(key(KeyCode::Esc, KeyModifiers::NONE), false);
        assert_eq!(e.text, "draft");
    }

    #[test]
    fn submit_newlines_paste_clear_and_exit() {
        let mut e = Editor::state(String::new(), String::new());
        e.handle(Event::Paste("first\nsecond\nthird".into()), false);
        assert_eq!(e.text, "first\nsecond\nthird");
        assert_eq!(
            e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
            Some(Input::Submit("first\nsecond\nthird".into()))
        );
        for (code, mods) in [
            (KeyCode::Enter, KeyModifiers::SHIFT),
            (KeyCode::Enter, KeyModifiers::ALT),
            (KeyCode::Char('j'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(e.handle(key(code, mods), false), None);
        }
        assert_eq!(e.text, "\n\n\n");
        e.replace("line\\".into());
        e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false);
        assert_eq!(e.text, "line\n");
        e.handle(key(KeyCode::Char('c'), KeyModifiers::CONTROL), false);
        assert!(e.text.is_empty());
        assert_eq!(
            e.handle(key(KeyCode::Char('d'), KeyModifiers::CONTROL), false),
            Some(Input::Exit)
        );
        assert_eq!(
            e.handle(key(KeyCode::Esc, KeyModifiers::NONE), true),
            Some(Input::Interrupt)
        );
    }
}
