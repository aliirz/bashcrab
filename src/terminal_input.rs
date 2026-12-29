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
mod external;
mod layout;
mod picker;
pub(crate) mod screen;
pub use screen::LogWriter;

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Submit(String),
    Exit,
    Interrupt,
    Expand,
    RecallQueued,
    Cancel,
}

#[derive(Clone, Copy)]
enum Approval {
    Run,
    Edit,
    Reject,
}

impl Approval {
    fn label(self) -> &'static str {
        match self {
            Self::Run => "Run once",
            Self::Edit => "Edit command",
            Self::Reject => "Reject with feedback",
        }
    }
    fn input(self) -> Input {
        match self {
            Self::Run => Input::Submit(String::new()),
            Self::Edit => Input::Submit("e".into()),
            Self::Reject => Input::Cancel,
        }
    }
}

pub struct Editor {
    pub text: String,
    cursor: usize,
    screen: screen::ScreenHandle,
    /// Keep the activity row while idle so the height does not change.
    pub reserve_activity: bool,
    parked: bool,
    width: usize,
    height: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    scratch: String,
    search: Option<String>,
    search_original: String,
    selection: usize,
    navigated: bool,
    dismissed: bool,
    paths: std::cell::OnceCell<Vec<String>>,
    fold: Option<std::ops::Range<usize>>,
    notice: Option<String>,
    pub overlay: Vec<String>,
    pub commands: Vec<(&'static str, &'static str)>,
    pub activity: String,
    pub pending: Vec<String>,
    pub yolo: bool,
    pub allow_edit: bool,
    /// Raw shell commands must stay visible even on multiline paste.
    pub editing_command: bool,
    pub(crate) restoring: bool,
    pub follow_up: bool,
    images: Vec<(String, String)>,
    pub status: String,
    pub approval: bool,
    pub approval_shortcuts: bool,
    caps: DisplayCaps,
    active: bool,
}

impl Editor {
    pub fn new(text: String, status: String) -> io::Result<Self> {
        let mut editor = Self::open(text, status)?;
        editor.draw()?;
        Ok(editor)
    }

    /// Take the terminal without drawing, so the caller can set the state
    /// of the first frame.
    pub fn open(text: String, status: String) -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(error) = execute!(io::stderr(), EnableBracketedPaste) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        let mut editor = Self::state(text, status);
        editor.active = true;
        let sync =
            editor.caps.interactive && screen::supports_sync(std::env::var("TERM").ok().as_deref());
        editor.screen = screen::ScreenHandle::new(sync, true);
        if editor.caps.interactive {
            editor.screen.activate();
        }
        Ok(editor)
    }

    fn state(text: String, status: String) -> Self {
        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        let mut editor = Self {
            cursor: 0,
            text: String::new(),
            screen: Default::default(),
            reserve_activity: false,
            parked: false,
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
            selection: 0,
            navigated: false,
            dismissed: false,
            paths: Default::default(),
            fold: None,
            notice: None,
            overlay: Vec::new(),
            commands: picker::COMMANDS.to_vec(),
            activity: String::new(),
            pending: Vec::new(),
            yolo: status.contains("YOLO"),
            allow_edit: true,
            editing_command: false,
            restoring: false,
            follow_up: false,
            images: Vec::new(),
            status,
            approval: false,
            approval_shortcuts: false,
            caps: DisplayCaps::detect(),
            active: false,
        };
        editor.replace(text);
        editor
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.screen.clear()
    }

    fn sync_size(&mut self) -> Option<(usize, usize)> {
        if !self.active {
            return None;
        }
        let size = screen::terminal_size();
        if let Some((w, h)) = size {
            if self.screen.size_changed(size) {
                self.width = w.max(8);
                self.height = h.max(3);
            }
        }
        size
    }

    pub fn draw(&mut self) -> io::Result<()> {
        let size = self.sync_size();
        let (rows, cursor) = self.layout();
        self.screen.draw(rows, cursor, size)
    }

    /// Overwrite every row in place at a phase boundary.
    pub(crate) fn redraw(&mut self) -> io::Result<()> {
        self.mark_repaint();
        self.draw()
    }

    pub(crate) fn mark_repaint(&self) {
        self.screen.get().mark_repaint();
    }

    pub(crate) fn screen(&self) -> Option<screen::ScreenHandle> {
        (self.active && self.caps.interactive).then(|| self.screen.clone())
    }

    /// Between phases the region stays drawn, but Ctrl+C is a signal again,
    /// as it was when each phase had its own editor.
    pub(crate) fn park(&mut self, parked: bool) {
        if self.active && self.parked != parked && set_signals(parked) {
            self.parked = parked;
        }
    }

    /// Prepare a live editor for the next prompt or phase.
    pub(crate) fn reuse(&mut self, draft: String, status: String) {
        self.park(false);
        self.search = None;
        if draft != self.draft() {
            self.replace(draft);
        } else {
            self.selection = 0;
            self.navigated = false;
            self.dismissed = false;
        }
        self.history =
            crate::prompt_user::load_file_history(&crate::prompt_user::interactive_history_path());
        self.history_index = None;
        self.scratch.clear();
        self.search_original.clear();
        self.paths = Default::default();
        self.notice = None;
        self.overlay.clear();
        self.activity.clear();
        self.pending.clear();
        self.allow_edit = true;
        self.editing_command = false;
        self.restoring = false;
        self.follow_up = false;
        self.approval = false;
        self.approval_shortcuts = false;
        self.yolo = status.contains("YOLO");
        self.status = status;
    }

    pub fn replace(&mut self, text: String) {
        self.selection = 0;
        self.navigated = false;
        self.dismissed = false;
        self.fold = None;
        self.text = self.fold_images(text);
        self.cursor = self.text.len();
        self.images.retain(|(marker, _)| self.text.contains(marker));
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
            self.scratch = self.draft();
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
            Event::Paste(text) => {
                self.selection = 0;
                self.dismissed = true;
                if let Some(query) = &mut self.search {
                    query.push_str(&sanitize_terminal_text(&text));
                    self.preview_history();
                } else {
                    let start = self.cursor;
                    self.insert(&text);
                    if !self.approval
                        && !self.editing_command
                        && !self.text.trim_start().starts_with(['!', '/'])
                        && (text.lines().count() > 6 || text.len() > 1024)
                    {
                        self.fold = Some(start..self.cursor);
                    }
                }
            }
            Event::Resize(width, height) => {
                self.screen.get().mark_resized();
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
        self.notice = None;
        self.follow_up = false;
        if self.search.is_some() {
            self.search_key(key);
            return None;
        }
        if matches!(key.code, KeyCode::Up | KeyCode::Down) && !alt {
            let count = if self.approving() {
                self.approvals().len()
            } else {
                self.choices().len()
            };
            if count > 0 {
                self.navigated = true;
                self.step_selection(key.code == KeyCode::Up, count);
                return None;
            }
        }
        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            if self.approving() {
                let choice = self.approvals().get(self.selection).copied()?;
                self.selection = 0;
                return Some(choice.input());
            }
            // A highlighted prefix is a local completion. Never accidentally
            // send it as a question or turn a prefix into an approval switch.
            if !self.approval
                && !self.editing_command
                && !self.dismissed
                && self.text.starts_with('/')
                && !self.text.contains(char::is_whitespace)
                && !matches!(
                    self.text.as_str(),
                    "/h" | "/m" | "/c" | "/y" | "/u" | "/exit"
                )
                && !self.commands.iter().any(|(cmd, _)| *cmd == self.text)
                && self.choose()
            {
                return None;
            }
            if !self.dismissed && (self.navigated || self.text == "/") && self.choose() {
                return None;
            }
        }
        if key.code != KeyCode::Tab {
            self.navigated = false;
            self.selection = 0;
            self.dismissed = false;
        }
        if !matches!(key.code, KeyCode::Char(_) if !ctrl) {
            self.fold = None;
        }
        match key.code {
            KeyCode::Char(c @ ('a' | 'e'))
                if self.approval_shortcuts
                    && (c != 'e' || self.allow_edit)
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
            KeyCode::Char('f') if ctrl && working && !self.approval => {
                self.follow_up = true;
                return self.submit();
            }
            KeyCode::Char('v')
                if ctrl
                    && !self.approval
                    && !self.editing_command
                    && !self.text.trim_start().starts_with(['!', '/'])
                    && std::env::var("BASHCRAB_IMAGE_PASTE").as_deref() == Ok("1") =>
            {
                self.paste_image();
            }
            KeyCode::Char('o') if ctrl => return Some(Input::Expand),
            KeyCode::Char('r') if ctrl => {
                self.search_original = self.text.clone();
                self.search = Some(String::new());
                self.preview_history();
            }
            KeyCode::Up if alt => return Some(Input::RecallQueued),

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
                return self.submit();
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
                    .rmatch_indices(char::is_whitespace)
                    .next()
                    .map(|(i, c)| i + c.len())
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

    fn submit(&mut self) -> Option<Input> {
        if (self.editing_command || self.text.trim_start().starts_with(['!', '/']))
            && self
                .images
                .iter()
                .any(|(marker, _)| self.text.contains(marker))
        {
            self.notice = Some("Remove PNG attachments before running a command".into());
            return None;
        }
        let text = self.draft();
        self.replace(String::new());
        Some(Input::Submit(text))
    }

    fn approving(&self) -> bool {
        self.approval && self.approval_shortcuts && self.text.is_empty() && self.search.is_none()
    }

    fn approvals(&self) -> &'static [Approval] {
        use Approval::*;
        if self.allow_edit {
            &[Run, Edit, Reject]
        } else {
            &[Run, Reject]
        }
    }

    fn preview_history(&mut self) {
        self.text = self
            .choices()
            .get(self.selection)
            .map(|choice| choice.value.clone())
            .unwrap_or_else(|| self.search_original.clone());
        self.cursor = self.text.len();
    }

    fn search_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let count = self.choices().len();
        let query = self.search.as_mut().unwrap();
        match key.code {
            KeyCode::Esc | KeyCode::Char('c') if ctrl || key.code == KeyCode::Esc => {
                self.search = None;
                self.replace(self.search_original.clone());
                return;
            }
            KeyCode::Enter | KeyCode::Tab => {
                self.search = None;
                self.selection = 0;
                return;
            }
            KeyCode::Backspace => {
                query.pop();
                self.selection = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                query.push(c);
                self.selection = 0;
            }
            KeyCode::Up => self.step_selection(true, count),
            KeyCode::Down => self.step_selection(false, count),
            KeyCode::Char('r') if ctrl => self.step_selection(false, count),
            _ => {}
        }
        self.preview_history();
    }

    fn complete(&mut self) {
        if !self.text.starts_with('!') {
            self.dismissed = false;
            self.choose();
        } else {
            let start = self
                .text
                .rmatch_indices(char::is_whitespace)
                .next()
                .map(|(i, c)| i + c.len())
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
                    let value = format!("{}{suffix}", path.display());
                    if sanitize_terminal_text(&value) != value || value.contains('\n') {
                        return;
                    }
                    self.text.replace_range(start.., &value);
                    self.cursor = self.text.len();
                }
            }
        }
    }

    pub fn poll(&mut self, working: bool) -> io::Result<Option<Input>> {
        if !event::poll(Duration::ZERO)? {
            return Ok(None);
        }
        let ev = event::read()?;
        if !working
            && !self.approval
            && self.search.is_none()
            && matches!(ev,Event::Key(key) if key.kind!=KeyEventKind::Release && key.code==KeyCode::Char('g') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            self.open_external()?;
            self.draw()?;
            return Ok(None);
        }
        let result = self.handle(ev, working);
        if let Some(Input::Submit(text)) = &result {
            if !self.approval
                && !self.editing_command
                && !text.trim_start().starts_with("!!")
                && !text.contains("<MSWEA_MULTIMODAL_CONTENT>")
            {
                crate::prompt_user::record_history(text);
            }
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

fn set_signals(on: bool) -> bool {
    use nix::sys::termios::{tcgetattr, tcsetattr, LocalFlags, SetArg};
    let stdin = io::stdin();
    let Ok(mut mode) = tcgetattr(&stdin) else {
        return false;
    };
    mode.local_flags.set(LocalFlags::ISIG, on);
    tcsetattr(&stdin, SetArg::TCSANOW, &mode).is_ok()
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
mod tests;
