//! Local conversation controls. No model actions, commands or trajectory mutations.
use super::{
    change_diff::DiffReport,
    display::{self, sanitize_terminal_text as clean},
    intent::{classify_command, IntentKind},
};
use crate::terminal_input::Editor;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

static COMPACT: AtomicBool = AtomicBool::new(false);

pub fn configure(editor: &mut Editor, active: bool) {
    editor.commands.extend([
        ("/resume", "Search saved conversations"),
        ("/settings", "Session appearance and footer"),
        ("/theme", "Preview a palette"),
    ]);
    if active {
        editor.commands.extend([
            ("/revert", "List reversible file edits"),
            ("/review", "Inspect observed edits and checks"),
            ("/commands", "Search recent Bash calls"),
            ("/tree", "List conversation turns"),
            ("/fork", "Branch from a turn"),
            ("/compact", "Shorten model context"),
            ("/context", "Inspect model context"),
            ("/export", "Save a readable conversation"),
            ("/copy", "Copy the last answer"),
        ]);
    }
}

pub const HELP: &str = "/model · /yolo · /confirm · /resume · /settings · /theme · /quit
/review · /revert · /commands · /output · /context · /tree · /fork · /compact · /export · /copy
Enter send or steer · Ctrl+F follow-up · Alt+↑ recall · Esc interrupt · Ctrl+O output
@ files · Ctrl+R history · Ctrl+G editor · Ctrl+J newline · !bash · !!private bash";

pub fn settings(input: &str) -> Option<String> {
    let mut words = input.split_whitespace();
    match words.next()? {
        "/theme" => {
            let name = words.next().unwrap_or_else(|| {
                let i = display::THEMES
                    .iter()
                    .position(|&n| n == display::theme())
                    .unwrap_or(0);
                display::THEMES[(i + 1) % display::THEMES.len()]
            });
            Some(if display::set_theme(name) {
                format!(
                    "Theme · {name}   /theme cycles · {}",
                    display::THEMES.join(" / ")
                )
            } else {
                format!("Choose /theme {}", display::THEMES.join(" | "))
            })
        }
        "/settings" => {
            match words.next() {
                Some("compact") => COMPACT.store(true, Ordering::Relaxed),
                Some("full") => COMPACT.store(false, Ordering::Relaxed),
                _ => {}
            }
            Some(format!("Session · {} theme · {} footer\n/settings compact · /settings full · /theme {}\n/confirm · /yolo · /model",display::theme(),if compact(){"compact"}else{"full"},display::THEMES.join(" | ")))
        }
        _ => None,
    }
}
pub fn compact() -> bool {
    COMPACT.load(Ordering::Relaxed)
}

pub fn location() -> String {
    let Ok(cwd) = std::env::current_dir() else {
        return String::new();
    };
    let path = dirs::home_dir()
        .and_then(|home| cwd.strip_prefix(home).ok().map(|p| Path::new("~").join(p)))
        .unwrap_or_else(|| cwd.clone());
    let mut label = path.display().to_string();
    for root in cwd.ancestors() {
        let mut git = root.join(".git");
        if git.is_file() {
            if let Some(p) = small_file(&git)
                .and_then(|s| s.strip_prefix("gitdir: ").map(|p| root.join(p.trim())))
            {
                git = p
            }
        }
        if !git.is_dir() {
            continue;
        }
        if let Some(head) = small_file(&git.join("HEAD")) {
            let branch = match head.trim().strip_prefix("ref: refs/heads/") {
                Some(name) => name,
                None if matches!(head.trim().len(), 40 | 64)
                    && head.trim().bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    &head.trim()[..8]
                }
                None => break,
            };
            label.push_str(&format!("  ({branch})"));
        }
        break;
    }
    one_line(&label)
}
fn small_file(path: &Path) -> Option<String> {
    let m = path.symlink_metadata().ok()?;
    if m.is_file() && m.len() < 4096 {
        std::fs::read_to_string(path).ok()
    } else {
        None
    }
}
pub fn one_line(text: &str) -> String {
    clean(text).replace('\n', " ")
}
pub fn visible_text(text: &str) -> String {
    if !text.contains("<MSWEA_MULTIMODAL_CONTENT>") {
        return text.into();
    }
    let mut rest = text;
    let mut body = String::new();
    while let Some((before, after)) = rest.split_once("<MSWEA_MULTIMODAL_CONTENT>") {
        body.push_str(before);
        body.push_str("[attachment]");
        rest = after
            .split_once("</MSWEA_MULTIMODAL_CONTENT>")
            .map_or("", |(_, tail)| tail);
    }
    body + rest
}

#[derive(Default)]
pub(super) struct Review {
    pub undo: super::revert::Undo,
    history: VecDeque<(String, String)>,
    files: BTreeMap<String, (usize, usize)>,
    diffs: VecDeque<String>,
    checks: VecDeque<(String, usize)>,
    revision: usize,
    clipped: bool,
}
fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1
    }
    format!("… earlier text omitted\n{}", &text[start..])
}
impl Review {
    pub fn record(&mut self, cmd: &str, out: &str, code: i32, timeout: bool, ms: u64) {
        let status = if timeout {
            "timeout".into()
        } else {
            format!("exit {code}")
        };
        let title = format!("[{status} · {ms}ms] {}", bounded(&one_line(cmd), 2048));
        if matches!(
            classify_command(cmd).primary_kind(),
            IntentKind::Test | IntentKind::Build
        ) {
            if self.checks.len() >= 32 {
                self.checks.pop_front();
            }
            self.checks.push_back((title.clone(), self.revision));
        }
        if self.history.len() >= 64 {
            self.history.pop_front();
        }
        self.history
            .push_back((title, bounded(&clean(&format!("$ {cmd}\n{out}")), 65536)));
    }
    pub fn change(&mut self, cmd: &str, report: &DiffReport) {
        self.revision += 1;
        self.clipped |= report.truncated;
        for file in &report.files {
            if self.files.len() >= 1000 && !self.files.contains_key(&file.path) {
                self.clipped = true;
                continue;
            }
            let n = self.files.entry(file.path.clone()).or_default();
            n.0 += file.added_lines;
            n.1 += file.removed_lines;
            self.clipped |= file.truncated;
        }
        if self.diffs.len() >= 32 {
            self.diffs.pop_front();
            self.clipped = true
        }
        let body = report.render_plain();
        self.clipped |= body.len() > 65536;
        self.diffs.push_back(format!(
            "$ {}\n{}",
            bounded(&one_line(cmd), 2048),
            bounded(&body, 65536)
        ));
    }
    pub fn restore(&mut self, id: usize) -> Result<String, String> {
        let note = self.undo.restore(id)?;
        self.revision += 1;
        if self.diffs.len() >= 32 {
            self.diffs.pop_front();
            self.clipped = true;
        }
        self.diffs.push_back(note.clone());
        Ok(note)
    }
    pub fn summary(&self) -> String {
        let (mut a, mut d) = (0, 0);
        for (add, del) in self.files.values() {
            a += add;
            d += del
        }
        if self.files.is_empty() {
            return String::new();
        }
        let n = self.files.len();
        format!(" · {n} file{} +{a} −{d}", if n == 1 { "" } else { "s" })
    }
    pub fn view(&self, commands: bool) -> Viewer {
        if commands {
            return Viewer::new(
                "Recent Bash calls",
                self.history
                    .iter()
                    .rev()
                    .map(|(title, body)| format!("{title}\n{body}\n"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        let mut body = format!("Observed edits{} (cumulative, not net)\n", self.summary());
        if self.clipped {
            body.push_str("Some details omitted by capture limits.\n")
        }
        for (name, (a, d)) in &self.files {
            body.push_str(&format!("  +{a} −{d}  {name}\n"))
        }
        if self.files.is_empty() {
            body.push_str("No captured changes. Only eligible local snapshots appear here.\n")
        }
        body.push_str("\nRecent checks · process exit status\n");
        for (title, rev) in self.checks.iter().rev() {
            body.push_str(&format!(
                "{}{}\n",
                if *rev < self.revision {
                    "[before later edits] "
                } else {
                    ""
                },
                title
            ))
        }
        body.push_str(&format!(
            "\n/revert ID · eligible file edits\n{}\n",
            self.undo.list()
        ));
        if let Some(first) = self.files.keys().next() {
            let more = self.files.len() - 1;
            let suffix = match more {
                0 => String::new(),
                1 => " and one other file".into(),
                n => format!(" and {n} other files"),
            };
            body.push_str(&format!("\nSuggested subject · Update {first}{suffix}\n"))
        }
        for diff in self.diffs.iter().rev() {
            body.push_str(&format!("\n{diff}\n"))
        }
        Viewer::new("Session review", body)
    }
}

pub(super) struct Viewer {
    title: &'static str,
    lines: Vec<String>,
    offset: usize,
    query: String,
    searching: bool,
    width: usize,
    body: String,
}
impl Viewer {
    pub fn new(title: &'static str, text: String) -> Self {
        Self {
            title,
            body: clean(&text),
            lines: vec![],
            offset: 0,
            query: String::new(),
            searching: false,
            width: 0,
        }
    }
    fn wrap(&mut self, width: usize) {
        if self.width == width {
            return;
        }
        self.width = width;
        self.lines.clear();
        for line in self.body.lines() {
            let (mut start, mut used) = (0, 0);
            for (i, c) in line.char_indices() {
                let w = c.width().unwrap_or(0);
                if used + w > width {
                    self.lines.push(line[start..i].into());
                    start = i;
                    used = 0
                }
                used += w;
            }
            self.lines.push(line[start..].into());
        }
        if self.lines.is_empty() {
            self.lines.push("Nothing captured yet.".into())
        }
    }
    fn find(&mut self, start: usize) {
        let q = self.query.to_lowercase();
        if let Some(i) = (start..self.lines.len())
            .chain(0..start.min(self.lines.len()))
            .find(|&i| self.lines[i].to_lowercase().contains(&q))
        {
            self.offset = i
        }
    }
    pub fn draw(&mut self, e: &mut Editor) -> io::Result<()> {
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        self.wrap(usize::from(cols).saturating_sub(3).max(2));
        self.offset = self.offset.min(self.lines.len() - 1);
        let mut out = vec![format!(
            "{}  {}/{}  ·  / search  ↑↓ scroll  Esc close",
            self.title,
            self.offset + 1,
            self.lines.len()
        )];
        out.extend(
            self.lines
                .iter()
                .skip(self.offset)
                .take(usize::from(rows).saturating_sub(5).max(1))
                .map(|s| format!("  {s}")),
        );
        if self.searching || !self.query.is_empty() {
            out.push(format!("/{}  ·  Enter find · n next", self.query))
        }
        e.overlay = out;
        e.draw()
    }
    pub fn poll(&mut self, e: &mut Editor) -> io::Result<bool> {
        if !event::poll(Duration::ZERO)? {
            return Ok(true);
        }
        let ev = event::read()?;
        if let Event::Resize(..) = ev {
            e.handle(ev, false);
        } else if let Event::Key(k) = ev {
            if k.kind == KeyEventKind::Release {
                return Ok(true);
            }
            let page = e.overlay.len().saturating_sub(2).max(1);
            match k.code {
                KeyCode::Char('c' | 'o') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(false)
                }
                KeyCode::Esc if self.searching => self.searching = false,
                KeyCode::Esc => return Ok(false),
                KeyCode::Enter if self.searching => {
                    self.searching = false;
                    self.find(0)
                }
                KeyCode::Backspace if self.searching => {
                    self.query.pop();
                }
                KeyCode::Char(c) if self.searching => self.query.push(c),
                KeyCode::Char('/') => {
                    self.searching = true;
                    self.query.clear()
                }
                KeyCode::Char('n') => self.find(self.offset + 1),
                KeyCode::Char('q') => return Ok(false),
                KeyCode::Up | KeyCode::Char('k') => self.offset = self.offset.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => self.offset += 1,
                KeyCode::PageUp => self.offset = self.offset.saturating_sub(page),
                KeyCode::PageDown | KeyCode::Char(' ') => self.offset += page,
                KeyCode::Home => self.offset = 0,
                KeyCode::End => self.offset = self.lines.len().saturating_sub(page),
                _ => {}
            }
        }
        self.draw(e)?;
        Ok(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspect_unicode_and_hostile_output() {
        let mut v = Viewer::new("output", "a界b\n\x1b]0;hidden\x07DONE".into());
        v.wrap(3);
        assert_eq!(v.lines, ["a界", "b", "DON", "E"]);
        v.query = "don".into();
        v.find(0);
        assert_eq!(v.offset, 2);
        assert_eq!(
            visible_text("see <MSWEA_MULTIMODAL_CONTENT>secret</MSWEA_MULTIMODAL_CONTENT> ok"),
            "see [attachment] ok"
        );
    }
    #[test]
    fn review_marks_old_checks() {
        let mut r = Review::default();
        r.record("cargo test", "ok", 0, false, 100);
        r.revision += 1;
        assert!(r.view(false).body.contains("before later edits"));
        assert!(r.view(true).body.contains("$ cargo test"));
    }
}
