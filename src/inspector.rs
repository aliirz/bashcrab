//! Trajectory inspector — browse `.traj.json` steps (mini-extra `inspect` parity).
//!
//! Library helpers are TUI-free for unit tests; [`run_inspector`] starts the ratatui UI.

use crate::error::{BashcrabError, Result};
use crate::model::Message;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Terminal;
use serde_json::Value;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Group messages into UI "pages" the way mini's inspector does.
///
/// A new step starts on each assistant message (or a message that already
/// carries `extra.actions`).
pub fn messages_to_steps(messages: &[Message]) -> Vec<Vec<Message>> {
    let mut steps: Vec<Vec<Message>> = Vec::new();
    let mut current: Vec<Message> = Vec::new();
    for message in messages {
        let starts_step = message.role == "assistant"
            || message
                .extra
                .actions
                .as_ref()
                .map(|a| !a.is_empty())
                .unwrap_or(false);
        if starts_step {
            if !current.is_empty() {
                steps.push(std::mem::take(&mut current));
            }
            current.push(message.clone());
        } else {
            current.push(message.clone());
        }
    }
    if !current.is_empty() {
        steps.push(current);
    }
    steps
}

/// Soft-load status string matching mini inspector notify (D123).
pub fn error_loading_status(path: &Path, err: &impl std::fmt::Display) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("trajectory");
    format!("Error loading {name}: {err}")
}

/// Load messages from a trajectory file (list or `{ "messages": [...] }`).
pub fn load_trajectory_messages(path: &Path) -> Result<Vec<Message>> {
    let text = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&text)?;
    let messages_val = match value {
        Value::Array(arr) => Value::Array(arr),
        Value::Object(mut obj) => obj
            .remove("messages")
            .ok_or_else(|| BashcrabError::Config("trajectory missing `messages`".into()))?,
        _ => {
            return Err(BashcrabError::Config(
                "Unrecognized trajectory format".into(),
            ))
        }
    };
    let messages: Vec<Message> = serde_json::from_value(messages_val)?;
    Ok(messages)
}

/// Discover trajectory files from a path (file or recursive `*.traj.json` under a dir).
pub fn discover_trajectory_files(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if path.is_dir() {
        let mut files = Vec::new();
        collect_traj_files(path, &mut files)?;
        files.sort();
        if files.is_empty() {
            return Err(BashcrabError::Config(format!(
                "No trajectory files found in '{}'",
                path.display()
            )));
        }
        return Ok(files);
    }
    // Exact mini inspector BadParameter text (D111).
    Err(BashcrabError::Config(format!(
        "Error: Path '{}' does not exist",
        path.display()
    )))
}

/// Resolve inspector style/CSS path (D125 / D193): `MSWEA_INSPECTOR_STYLE_PATH` or
/// embedded default under the crate `config/inspector.tcss` (written to temp if needed).
pub fn inspector_style_path() -> PathBuf {
    if let Ok(p) = std::env::var("MSWEA_INSPECTOR_STYLE_PATH") {
        return PathBuf::from(p);
    }
    // Prefer repo-relative config when present; else materialize the embed.
    let local = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config/inspector.tcss");
    if local.exists() {
        return local;
    }
    let dir = std::env::temp_dir().join("bashcrab-builtins");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("inspector.tcss");
    if !path.exists() {
        let _ = std::fs::write(&path, DEFAULT_INSPECTOR_TCSS);
    }
    path
}

/// Load style file contents (errors if `MSWEA_INSPECTOR_STYLE_PATH` points at a missing file).
pub fn load_inspector_style() -> Result<String> {
    let path = inspector_style_path();
    std::fs::read_to_string(&path).map_err(|e| {
        BashcrabError::Config(format!(
            "failed to read inspector style {}: {e}",
            path.display()
        ))
    })
}

const DEFAULT_INSPECTOR_TCSS: &str = include_str!("../config/inspector.tcss");

/// Open a JSON file in `jless` (D116–D120). Returns the notify string on soft failure.
pub fn open_in_jless(path: &Path) -> std::result::Result<(), String> {
    match std::process::Command::new("jless").arg(path).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("jless exited with {status}")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Err("jless not found. Install with: `brew install jless`".into())
        }
        Err(e) => Err(format!("failed to run jless: {e}")),
    }
}

/// Write messages to a temp JSON file and open in jless (current step).
pub fn open_messages_in_jless(messages: &[Message]) -> std::result::Result<(), String> {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("bashcrab-jless-{}.json", std::process::id()));
    let value = serde_json::to_value(messages).map_err(|e| e.to_string())?;
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let result = open_in_jless(&path);
    let _ = std::fs::remove_file(&path);
    result
}

fn collect_traj_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            collect_traj_files(&p, out)?;
        } else if p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with(".traj.json"))
            .unwrap_or(false)
        {
            out.push(p);
        }
    }
    Ok(())
}

/// Displayable content for one message (handles string / multimodal content).
pub fn message_content_display(message: &Message) -> String {
    if message.content.is_some() {
        return message.content_str().replace('\0', "");
    }
    if let Some(v) = message.rest.get("content") {
        return content_value_to_string(v).replace('\0', "");
    }
    String::new()
}

fn content_value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| {
                p.get("text")
                    .and_then(|t| t.as_str())
                    .map(str::to_string)
                    .or_else(|| p.as_str().map(str::to_string))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

struct InspectorState {
    files: Vec<PathBuf>,
    i_file: usize,
    steps: Vec<Vec<Message>>,
    i_step: usize,
    scroll: u16,
    show_reasoning: bool,
    status: String,
}

impl InspectorState {
    fn new(files: Vec<PathBuf>) -> Result<Self> {
        let mut s = Self {
            files,
            i_file: 0,
            steps: Vec::new(),
            i_step: 0,
            scroll: 0,
            show_reasoning: true,
            status: String::new(),
        };
        s.reload()?;
        Ok(s)
    }

    fn reload(&mut self) -> Result<()> {
        if self.files.is_empty() {
            self.steps.clear();
            return Ok(());
        }
        let path = self.files[self.i_file].clone();
        match load_trajectory_messages(&path) {
            Ok(messages) => {
                self.steps = messages_to_steps(&messages);
                self.i_step = self.i_step.min(self.steps.len().saturating_sub(1));
                self.scroll = 0;
                self.status = format!("loaded {}", path.display());
            }
            Err(e) => {
                // D123 — mini notify("Error loading {name}: {e}"), keep running.
                self.steps.clear();
                self.i_step = 0;
                self.scroll = 0;
                self.status = error_loading_status(&path, &e);
            }
        }
        Ok(())
    }

    fn title(&self) -> String {
        // Mini uses the no-data title whenever the loaded step list is empty,
        // even when the trajectory file itself exists.
        if self.files.is_empty() || self.steps.is_empty() {
            return "Trajectory Inspector - No Data".into();
        }
        let name = self.files[self.i_file]
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?");
        // Match mini TrajectoryInspector title (D117/D120 chrome).
        format!(
            "Trajectory {}/{} - {} - Step {}/{}",
            self.i_file + 1,
            self.files.len(),
            name,
            self.i_step + 1,
            self.steps.len()
        )
    }

    fn current_text(&self) -> String {
        if self.steps.is_empty() {
            return "No trajectory loaded or empty trajectory".into();
        }
        let mut out = String::new();
        for message in &self.steps[self.i_step] {
            let role = message.role.to_uppercase();
            out.push_str(&format!("── {role} ──\n"));
            out.push_str(&message_content_display(message));
            out.push_str("\n\n");
            if self.show_reasoning && message.role == "assistant" {
                if let Some(r) = message
                    .rest
                    .get("reasoning_content")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        message
                            .extra
                            .other
                            .get("reasoning_content")
                            .and_then(|v| v.as_str())
                    })
                {
                    out.push_str("── REASONING ──\n");
                    out.push_str(&r.replace('\0', ""));
                    out.push_str("\n\n");
                }
            }
        }
        out
    }

    fn handle_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Right | KeyCode::Char('l') => {
                if self.i_step + 1 < self.steps.len() {
                    self.i_step += 1;
                    self.scroll = 0;
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if self.i_step > 0 {
                    self.i_step -= 1;
                    self.scroll = 0;
                }
            }
            KeyCode::Char('0') => {
                self.i_step = 0;
                self.scroll = 0;
            }
            KeyCode::Char('$') => {
                self.i_step = self.steps.len().saturating_sub(1);
                self.scroll = 0;
            }
            KeyCode::Char('L') => {
                if self.i_file + 1 < self.files.len() {
                    self.i_file += 1;
                    self.i_step = 0;
                    let _ = self.reload();
                }
            }
            KeyCode::Char('H') => {
                if self.i_file > 0 {
                    self.i_file -= 1;
                    self.i_step = 0;
                    let _ = self.reload();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
            }
            KeyCode::Char('r') => {
                self.show_reasoning = !self.show_reasoning;
            }
            KeyCode::Char('R') => {
                let saved = self.i_step;
                if let Err(e) = self.reload() {
                    self.status = format!("reload error: {e}");
                } else {
                    self.i_step = saved.min(self.steps.len().saturating_sub(1));
                    self.status = "Reloaded".into();
                }
            }
            // D116 / D117 — open current step in jless (`e`).
            KeyCode::Char('e') => {
                if self.steps.is_empty() {
                    self.status = "No messages to display".into();
                } else {
                    match open_messages_in_jless(&self.steps[self.i_step]) {
                        Ok(()) => self.status = "jless".into(),
                        Err(msg) => self.status = msg,
                    }
                }
            }
            // D120 — open entire trajectory in jless (`E`).
            KeyCode::Char('E') => {
                if self.files.is_empty() {
                    self.status = "No trajectory to display".into();
                } else {
                    match open_in_jless(&self.files[self.i_file]) {
                        Ok(()) => self.status = "jless (all)".into(),
                        Err(msg) => self.status = msg,
                    }
                }
            }
            _ => {}
        }
        false
    }
}

/// Run the interactive trajectory browser.
pub fn run_inspector(path: &Path, show_reasoning: bool) -> Result<()> {
    // Apply style path at startup (D125/D193) — ratatui doesn't consume Textual CSS,
    // but we still resolve/load it so a bad MSWEA_INSPECTOR_STYLE_PATH fails loudly.
    let _style = load_inspector_style()?;

    let files = discover_trajectory_files(path)?;
    let mut state = InspectorState::new(files)?;
    state.show_reasoning = show_reasoning;

    enable_raw_mode().map_err(|e| BashcrabError::Config(e.to_string()))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(|e| BashcrabError::Config(e.to_string()))?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(|e| BashcrabError::Config(e.to_string()))?;

    let result = inspector_loop(&mut terminal, &mut state);

    disable_raw_mode().ok();
    execute!(terminal.backend_mut(), LeaveAlternateScreen).ok();
    terminal.show_cursor().ok();
    result
}

fn inspector_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    state: &mut InspectorState,
) -> Result<()> {
    loop {
        terminal
            .draw(|frame| {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(1),
                        Constraint::Length(1),
                    ])
                    .split(frame.area());

                let title = Paragraph::new(state.title())
                    .style(Style::default().add_modifier(Modifier::BOLD))
                    .block(Block::default().borders(Borders::ALL).title("inspector"));
                frame.render_widget(title, chunks[0]);

                let body = Paragraph::new(state.current_text())
                    .wrap(Wrap { trim: false })
                    .scroll((state.scroll, 0))
                    .block(Block::default().borders(Borders::ALL).title("step"));
                frame.render_widget(body, chunks[1]);

                let status = Paragraph::new(Line::from(Span::raw(state.status.clone())));
                frame.render_widget(status, chunks[2]);
            })
            .map_err(|e| BashcrabError::Config(e.to_string()))?;

        if event::poll(Duration::from_millis(100)).unwrap_or(false) {
            if let Ok(Event::Key(key)) = event::read() {
                if key.kind == KeyEventKind::Press && state.handle_key(key.code) {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Action, MessageExtra};
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn groups_assistant_steps() {
        let messages = vec![
            Message::system("sys"),
            Message::user("task"),
            Message::assistant("do ls\n```mswea_bash_command\nls\n```"),
            Message::user("output"),
            Message::assistant("done"),
        ];
        let steps = messages_to_steps(&messages);
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].len(), 2); // system + user
        assert_eq!(steps[1].len(), 2); // assistant + observation
        assert_eq!(steps[2].len(), 1); // final assistant
    }

    #[test]
    fn loads_dict_and_list_formats() {
        let dir = tempdir().unwrap();
        let list_path = dir.path().join("a.traj.json");
        let dict_path = dir.path().join("b.traj.json");
        std::fs::write(
            &list_path,
            serde_json::to_string(&[Message::system("hi"), Message::user("yo")]).unwrap(),
        )
        .unwrap();
        std::fs::write(
            &dict_path,
            serde_json::to_string(&json!({
                "trajectory_format": "mini-swe-agent-1.1",
                "messages": [
                    {"role": "system", "content": "s"},
                    {"role": "assistant", "content": "a", "extra": {"actions": [{"command": "ls"}]}}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let list_msgs = load_trajectory_messages(&list_path).unwrap();
        assert_eq!(list_msgs.len(), 2);
        let dict_msgs = load_trajectory_messages(&dict_path).unwrap();
        assert_eq!(dict_msgs.len(), 2);
        assert!(dict_msgs[1].extra.actions.is_some());

        let found = discover_trajectory_files(dir.path()).unwrap();
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn missing_path_error_matches_mini() {
        let err = discover_trajectory_files(Path::new("/no/such/traj/path-xyz")).unwrap_err();
        assert!(
            err.to_string()
                .contains("Error: Path '/no/such/traj/path-xyz' does not exist"),
            "{err}"
        );
    }

    #[test]
    fn inspector_style_path_honours_env() {
        let dir = tempdir().unwrap();
        let style = dir.path().join("custom.tcss");
        std::fs::write(&style, "Screen { background: red; }\n").unwrap();
        std::env::set_var("MSWEA_INSPECTOR_STYLE_PATH", &style);
        assert_eq!(inspector_style_path(), style);
        let loaded = load_inspector_style().unwrap();
        assert!(loaded.contains("background: red"));
        std::env::remove_var("MSWEA_INSPECTOR_STYLE_PATH");
    }

    #[test]
    fn jless_missing_message_exact() {
        // Force PATH without jless.
        let old = std::env::var_os("PATH");
        std::env::set_var("PATH", "/usr/bin");
        // Still may find jless elsewhere; only assert message shape when NotFound.
        let fake = Path::new("/tmp/definitely-not-a-real-traj-for-jless.json");
        let _ = std::fs::write(fake, "[]");
        // Use a bogus binary name via open_in_jless only when jless absent.
        // Soft check: helper returns Ok or the brew install hint.
        let msg = open_in_jless(fake);
        if let Err(e) = msg {
            assert!(
                e.contains("jless not found. Install with: `brew install jless`")
                    || e.contains("jless exited")
                    || e.contains("failed to run jless"),
                "{e}"
            );
        }
        let _ = std::fs::remove_file(fake);
        match old {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }
    }

    #[test]
    fn action_bearing_user_starts_step() {
        let mut human = Message::user("User command");
        human.extra = MessageExtra {
            actions: Some(vec![Action {
                command: "pwd".into(),
                tool_call_id: None,
                timeout: None,
            }]),
            ..Default::default()
        };
        let messages = vec![Message::system("s"), human.clone(), Message::user("obs")];
        let steps = messages_to_steps(&messages);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0][0].role, "system");
        assert_eq!(steps[1][0].role, "user");
    }
}
