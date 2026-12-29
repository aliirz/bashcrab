//! UI-agnostic hooks so the agent core never depends on ratatui / stdin details.

use super::workspace::{self, Review, Viewer};
use crate::agent::change_diff::{DiffReport, RenderOptions as DiffRenderOptions};
use crate::agent::display::{self, DisplayCaps};
use crate::agent::risk::RiskAssessment;
use crate::agent::slash::{
    finalize_interrupt_note, handle_slash_line, help_text, interpret_confirm_line,
    ConfirmLineDecision, SlashOutcome,
};
use crate::agent::InteractiveMode;
use async_trait::async_trait;
use std::collections::{HashSet, VecDeque};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Horizontal rule printed before each step (mini `console.print(Rule())`, D330).
pub const STEP_RULE: &str =
    "────────────────────────────────────────────────────────────────────────────────";

/// Decision from the UI when a command is pending confirmation.
#[derive(Debug, Clone)]
pub enum ConfirmDecision {
    Run,
    /// Run this command and switch to YOLO for the rest of the run (Shift-Y / `/y`).
    RunAndYolo,
    Edit(String),
    /// User rejection text only — agent wraps once with mini's reject sentence.
    Reject(String),
    /// `/u` from confirm — agent interrupts with exact switch-human message (no wrap).
    SwitchToHuman,
    Instruct(String),
    Quit,
}

/// Decision when step/cost limits are hit.
#[derive(Debug, Clone)]
pub enum LimitDecision {
    Raise { step_limit: u32, cost_limit: f64 },
    Stop,
    Error { kind: &'static str, message: String },
}

/// Result of prompting the user for a bash command in human mode.
#[derive(Debug, Clone)]
pub enum HumanCommandResult {
    Command(String),
    SwitchMode(InteractiveMode),
    Quit,
}

/// Async in-session model picker used by interactive frontends.
///
/// The concrete CLI-backed implementation lives in [`crate::model_picker`]; tests
/// and embeddings can inject their own. Returning `None` means the user
/// cancelled and the previous model must remain active.
#[async_trait]
pub trait ModelPicker: Send + Sync {
    async fn pick_and_save(&self) -> anyhow::Result<Option<String>>;
    async fn pick_for(&self, _active: &str) -> anyhow::Result<Option<String>> {
        self.pick_and_save().await
    }
}

/// Events the agent emits for UIs to render.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    RunStarted {
        task: String,
    },
    QueryStarted {
        step: u64,
        cost: f64,
    },
    MessageAdded {
        role: String,
        content: String,
    },
    CommandExecuting {
        command: String,
        risk: RiskAssessment,
    },
    /// Transient only: latest sanitized line from a still-running command.
    /// Frontends may show it in a spinner; it must never become a second
    /// permanent transcript entry.
    CommandOutputLine {
        command: String,
        line: String,
    },
    CommandFinished {
        command: String,
        returncode: i32,
        output: String,
        duration_ms: u64,
        timed_out: bool,
    },
    /// Bounded file changes captured around one executed command. The report
    /// is the shared change-diff source; UIs only render it and must never
    /// mutate messages/trajectories from it.
    DiffAvailable {
        command: String,
        report: DiffReport,
    },
    RunFinished {
        exit_status: String,
        submission: String,
        steps: u64,
        cost: f64,
    },
}

/// Sink for agent ↔ UI interaction. Implementations: [`PlainUi`], TUI ledger, etc.
#[async_trait]
pub trait UiSink: Send {
    fn on_event(&mut self, event: AgentEvent);
    fn capture_edits(&mut self, _before: &super::ChangeSnapshot, _after: &super::ChangeSnapshot) {}

    /// Display-only notice; full retry guidance remains in model history.
    fn on_format_error(&mut self, _count: u32, _limit: u32) {}

    /// Display-only notice when a repeated identical command triggers a nudge.
    fn on_repeated_command(&mut self, _note: &str) {}

    /// True only for a visible TTY frontend that can render transient command
    /// progress. Library and non-TTY UIs keep the default and avoid the stream.
    fn wants_live_output(&self) -> bool {
        false
    }

    fn usage(&mut self, _response: Option<&serde_json::Value>, _cost: Option<f64>) {}
    fn on_step(&mut self, _next_call: u64, _cost: f64) {}

    async fn confirm_command(
        &mut self,
        thought: &str,
        command: &str,
        risk: &RiskAssessment,
    ) -> ConfirmDecision;

    /// Structural approval for one or more actions. The default keeps existing
    /// UIs working by joining commands, but frontends should override this so
    /// command text containing `" action(s): "` or `" ; "` cannot forge the
    /// preview. `commands` always contains the real executable action strings.
    async fn confirm_commands(
        &mut self,
        thought: &str,
        commands: &[String],
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        let display = if commands.len() == 1 {
            commands[0].clone()
        } else {
            format!("{} action(s): {}", commands.len(), commands.join(" ; "))
        };
        self.confirm_command(thought, &display, risk).await
    }

    /// Only interactive, visible frontends enable bounded worktree snapshots.
    /// Benchmark/library UIs and non-local environments keep this false.
    fn supports_change_snapshots(&self) -> bool {
        false
    }

    async fn on_limits_exceeded(
        &mut self,
        steps: u64,
        step_limit: u32,
        cost: f64,
        cost_limit: f64,
    ) -> LimitDecision;

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision;

    fn set_conversation(&mut self, _enabled: bool) {}
    fn show_answer(&mut self, _answer: &str) {}
    fn session_notice(&mut self, text: &str) {
        eprintln!("{}", display::sanitize_terminal_text(text));
    }
    fn begin_work(&mut self) {}
    fn end_work(&mut self) {}
    /// Release terminal state held across phases.
    fn release_terminal(&mut self) {}
    fn take_steering(&mut self) -> Vec<String> {
        Vec::new()
    }
    async fn working_input(&mut self) {
        std::future::pending::<()>().await
    }

    /// Input failures must escape after the agent saves its trajectory.
    fn input_error(&self) -> Option<&str> {
        None
    }

    fn set_mode(&mut self, _mode: InteractiveMode) {}

    fn mode(&self) -> InteractiveMode {
        InteractiveMode::Confirm
    }

    /// Prompt for a user-typed bash command (human mode).
    async fn prompt_human_command(&mut self) -> HumanCommandResult {
        HumanCommandResult::SwitchMode(InteractiveMode::Confirm)
    }

    /// After first Ctrl-C, ask for an optional comment (multiline with `/m`).
    async fn prompt_interrupt_comment(&mut self) -> String {
        String::new()
    }

    /// Enable `/model` only for the CLI's local interactive frontends.
    fn set_model_picker(&mut self, _picker: Option<Arc<dyn ModelPicker>>) {}

    /// A successfully picked model name, applied by the agent on its next query.
    fn take_model_selection(&mut self) -> Option<String> {
        None
    }

    /// Reflect the active model in frontend status/metadata.
    fn set_model_name(&mut self, _name: &str) {}
}

/// Shared handle type used by interactive agent wrappers.
pub type UiHandle = Box<dyn UiSink>;

/// A single transient status line on stderr. It is erased before any permanent
/// transcript output, so scrollback never accumulates "waiting" lines.
struct Spinner {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    preview: Arc<std::sync::Mutex<Option<String>>>,
}

impl Spinner {
    fn start(caps: DisplayCaps, label: &'static str) -> Option<Self> {
        if !caps.interactive {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let preview = Arc::new(std::sync::Mutex::new(None::<String>));
        let preview_thread = Arc::clone(&preview);
        let unicode = caps.unicode;
        let handle = std::thread::spawn(move || {
            let frames: &[&str] = if unicode {
                &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
            } else {
                &["|", "/", "-", "\\"]
            };
            let started = Instant::now();
            let mut frame = 0usize;
            while !flag.load(Ordering::Relaxed) {
                let preview = preview_thread
                    .lock()
                    .ok()
                    .and_then(|line| line.clone())
                    .filter(|line| !line.is_empty());
                let mut err = io::stderr().lock();
                // Erase the previous frame, then draw the current one.
                let mut line = format!(
                    "\r\x1b[2K{} {} · {:.1} s",
                    frames[frame % frames.len()],
                    label,
                    started.elapsed().as_secs_f64()
                );
                if let Some(preview) = preview {
                    let width = display::terminal_width();
                    let room = width.saturating_sub(label.chars().count() + 18).max(16);
                    let preview: String = preview.chars().take(room).collect();
                    line.push_str(" · ");
                    line.push_str(
                        &display::sanitize_terminal_text(&preview).replace(['\n', '\r'], " "),
                    );
                }
                let _ = write!(err, "{line}");
                let _ = err.flush();
                drop(err);
                frame += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Some(Self {
            stop,
            handle: Some(handle),
            preview,
        })
    }

    fn set_preview(&self, line: &str) {
        if let Ok(mut preview) = self.preview.lock() {
            *preview = Some(line.to_string());
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
            let mut err = io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Plain line-oriented UI for `bashcrab run` and `--no-tui`.
pub struct PlainUi {
    pub mode: InteractiveMode,
    pub yolo: bool,
    stdin_is_tty: bool,
    n_calls: u64,
    cost: f64,
    input_error: Option<&'static str>,
    caps: DisplayCaps,
    run_started: Instant,
    shown_commands: HashSet<String>,
    risk_shown: bool,
    trajectory_path: Option<PathBuf>,
    screen_outputs: super::screen_output::ScreenOutputStore,
    spinner: Option<Spinner>,
    change_snapshots: bool,
    show_submission: bool,
    answer_shown: bool,
    last_assistant_thought: Option<String>,
    pending_thought: Option<String>,
    model_name: String,
    model_picker: Option<Arc<dyn ModelPicker>>,
    selected_model: Option<String>,
    conversation: bool,
    editor: Option<crate::terminal_input::Editor>,
    working: bool,
    screen: Option<crate::terminal_input::screen::ScreenHandle>,
    draft: String,
    steering: VecDeque<String>,
    last_output: String,
    last_command: Option<String>,
    /// Coalesced Read/List/Search steps waiting to flush as an Explored tree.
    explore_group: Vec<(String, String, i32, bool)>,
    /// Last finished block for Ctrl+O: one command, or every command in an Explored group.
    expand_items: Vec<(String, String)>,
    viewer: Option<Viewer>,
    review: Review,
    follow: VecDeque<String>,
    activity: String,
    activity_started: Instant,
    preview: String,
    location: String,
    usage: Option<u64>,
    known_cost: bool,
    effort: Option<String>,
    allow_edit: bool,
    editing_command: bool,
    output_file: Option<PathBuf>,
    approval: bool,
    approval_shortcuts: bool,
    prompt_hint: String,

    status_updated: Instant,
}

impl PlainUi {
    pub fn yolo() -> Self {
        Self::with_caps(InteractiveMode::Yolo, DisplayCaps::detect())
    }

    pub fn confirm() -> Self {
        Self::with_caps(InteractiveMode::Confirm, DisplayCaps::detect())
    }

    /// Explicit capabilities for deterministic tests and embedding.
    pub fn with_caps(mode: InteractiveMode, caps: DisplayCaps) -> Self {
        Self {
            mode,
            yolo: mode == InteractiveMode::Yolo,
            stdin_is_tty: atty_stdin(),
            n_calls: 0,
            cost: 0.0,
            input_error: None,
            caps,
            run_started: Instant::now(),
            shown_commands: HashSet::new(),
            risk_shown: false,
            trajectory_path: None,
            screen_outputs: if caps.interactive {
                super::screen_output::ScreenOutputStore::new()
            } else {
                Default::default()
            },
            spinner: None,
            change_snapshots: false,
            show_submission: true,
            answer_shown: false,
            last_assistant_thought: None,
            pending_thought: None,
            model_name: String::new(),
            model_picker: None,
            selected_model: None,
            conversation: false,
            editor: None,
            working: false,
            screen: None,
            draft: String::new(),
            steering: VecDeque::new(),
            last_output: String::new(),
            last_command: None,
            explore_group: Vec::new(),
            expand_items: Vec::new(),
            viewer: None,
            review: Review::default(),
            follow: VecDeque::new(),
            activity: String::new(),
            activity_started: Instant::now(),
            preview: String::new(),
            location: String::new(),
            usage: None,
            known_cost: true,
            effort: None,
            allow_edit: true,
            editing_command: false,
            output_file: None,
            approval: false,
            approval_shortcuts: false,
            prompt_hint: String::new(),

            status_updated: Instant::now(),
        }
    }

    /// Current model label shown by frontends (empty until the agent sets it).
    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    /// A successful picker choice waiting for the agent to build/apply it.
    pub fn selected_model_name(&self) -> Option<&str> {
        self.selected_model.as_deref()
    }

    /// Run the shared picker without touching pending actions or messages.
    /// Errors/cancel are reported to the user and leave the old model intact.
    async fn request_model_change(&mut self) -> bool {
        let Some(picker) = self.model_picker.clone() else {
            self.print_lines(&["Model switching is only available in the interactive CLI.".into()]);
            return false;
        };
        self.release_editor();
        match picker.pick_for(&self.model_name).await {
            Ok(Some(name)) if !name.trim().is_empty() => {
                self.selected_model = Some(name.clone());
                self.model_name = name.clone();
                self.usage = None;
                self.set_effort(crate::model_picker::saved_effort(&name));
                self.print_lines(&[format!("Model → {name} (applies to the next request)")]);
                true
            }
            Ok(_) => {
                self.print_lines(&["Model unchanged.".into()]);
                false
            }
            Err(error) => {
                self.print_lines(&[format!("Model switch failed: {error}")]);
                false
            }
        }
    }

    /// Always point to a private text copy of the exact command output.
    fn full_output_location(&mut self, output: &str) -> Option<String> {
        self.screen_outputs
            .save(output)
            .ok()
            .map(|path| path.display().to_string())
    }

    /// Enable around-command worktree snapshots (only for interactive visible UIs).
    pub fn enable_change_snapshots(&mut self) {
        self.change_snapshots = true;
    }

    pub fn set_effort(&mut self, effort: Option<&str>) {
        self.effort = effort.map(workspace::one_line)
    }
    fn status_line(&self) -> String {
        let model = self.model_name.rsplit('/').next().unwrap_or_default();
        let mode = if self.yolo {
            "YOLO"
        } else {
            self.mode.as_str()
        };
        let mut primary = format!("{mode} · {model}");
        if let Some(provider) = crate::providers::Provider::from_model(&self.model_name) {
            primary.push_str(" · ");
            primary.push_str(provider.label());
        }
        if let Some(e) = &self.effort {
            primary.push_str(&format!(" · {e}"))
        }
        if let Some(n) = self.usage {
            let limit = std::env::var("BASHCRAB_CONTEXT_WINDOW")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0);
            let info = limit.map_or_else(
                || format!("{n} tokens"),
                |c| format!("{:.0}% ctx", n as f64 * 100. / c as f64),
            );
            primary.push_str(&format!(" · {info}"));
        }
        if self.known_cost && !self.model_name.starts_with("chatgpt/") && self.n_calls > 0 {
            primary.push_str(&format!(" · {}", display::format_cost(self.cost)))
        }
        if workspace::compact() || display::terminal_width() < 45 {
            return primary;
        }
        format!(
            "{primary}\n{}{} · step {} · {}",
            self.location,
            self.review.summary(),
            self.n_calls,
            display::format_clock(self.run_started.elapsed().as_secs())
        )
    }

    fn refresh(&mut self) {
        let status = self.status_line();
        if let Some(e) = &mut self.editor {
            e.yolo = self.yolo;
            e.status = status;
            let elapsed = self.activity_started.elapsed();
            let frames = if self.caps.unicode {
                ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"]
            } else {
                ["|", "/", "-", "\\", "|", "/", "-", "\\"]
            };
            let frame = frames[(elapsed.as_millis() / 250 % 8) as usize];
            e.activity = format!("{frame} {}s · {}", elapsed.as_secs(), self.activity);
            if !self.preview.is_empty() {
                e.activity.push_str(&format!(" · {}", self.preview))
            }
            e.pending = self
                .steering
                .iter()
                .map(|s| format!("queued: {}", workspace::visible_text(s)))
                .chain(
                    self.follow
                        .iter()
                        .map(|s| format!("follow-up: {}", workspace::visible_text(s))),
                )
                .collect();
            let _ = e.draw();
        }
        self.status_updated = Instant::now();
    }

    fn flush_explore_group(&mut self) {
        if self.explore_group.is_empty() {
            return;
        }
        let items = std::mem::take(&mut self.explore_group);
        self.expand_items = items
            .iter()
            .map(|(c, o, _, _)| (c.clone(), o.clone()))
            .collect();
        if let Some((_, output, _, _)) = items.last() {
            self.last_output = output.clone();
        }
        if let Some((cmd, _, _, _)) = items.last() {
            self.last_command = Some(cmd.clone());
        }
        self.print_lines(&display::conversation_explored_block(&items, self.caps));
    }

    fn output_view(&self) -> Viewer {
        let text = if self.expand_items.len() > 1 {
            self.expand_items
                .iter()
                .map(|(c, o)| format!("$ {c}\n{o}"))
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            let full = self
                .output_file
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok());
            let cmd = self
                .expand_items
                .first()
                .map(|p| p.0.as_str())
                .unwrap_or_default();
            if cmd.is_empty() {
                String::new()
            } else {
                format!("$ {cmd}\n{}", full.as_deref().unwrap_or(&self.last_output))
            }
        };
        Viewer::new("Bash output", text)
    }
    fn inspect(&mut self, editor: &mut crate::terminal_input::Editor) -> bool {
        if let Some(v) = &mut self.viewer {
            if !v.poll(editor).unwrap_or(false) {
                self.viewer = None;
                editor.overlay.clear();
                let _ = editor.draw();
            }
            return true;
        }
        false
    }

    async fn read_conversation(&mut self) -> Option<String> {
        self.input_error = None;
        self.end_work();
        self.flush_explore_group();
        let mut editor = self.take_editor()?;
        let result = self.converse(&mut editor).await;
        if result.is_some() && editor.screen().is_some() {
            // Keep the region on screen until the next phase replaces it.
            self.editor = Some(editor);
        } else {
            self.screen = None;
        }
        result
    }

    /// The session's editor, created on first use and reused after that.
    fn take_editor(&mut self) -> Option<crate::terminal_input::Editor> {
        let draft = std::mem::take(&mut self.draft);
        let status = self.status_line();
        if let Some(mut editor) = self.editor.take() {
            editor.reuse(draft, status);
            return Some(editor);
        }
        let mut editor = crate::terminal_input::Editor::open(draft, status).ok()?;
        workspace::configure(&mut editor, true);
        editor.reserve_activity = true;
        self.screen = editor.screen();
        Some(editor)
    }

    /// Give the terminal back to the shell or to another prompt.
    fn release_editor(&mut self) {
        self.end_work();
        self.screen = None;
        self.editor = None;
    }

    async fn converse(&mut self, editor: &mut crate::terminal_input::Editor) -> Option<String> {
        editor.yolo = self.yolo;
        editor.allow_edit = self.allow_edit;
        editor.editing_command = self.editing_command;
        let mut confirm_restore: Option<usize> = None;
        let mut paused = false;
        editor.approval = self.approval;
        editor.approval_shortcuts = self.approval_shortcuts;
        if !self.prompt_hint.is_empty() {
            editor.status = self.prompt_hint.clone();
        }
        let _ = editor.redraw();
        loop {
            if self.inspect(editor) {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            match editor.poll(false) {
                Ok(Some(crate::terminal_input::Input::Submit(text))) => match text.trim() {
                    _ if self.editing_command => return Some(text),
                    _ if confirm_restore.is_some() => {
                        let id = confirm_restore.take().unwrap_or_default();
                        let msg = if text.trim() == format!("restore {id}") {
                            self.review.restore(id).unwrap_or_else(|err| err)
                        } else {
                            "Restore cancelled".into()
                        };
                        self.print_lines(&[workspace::one_line(&msg)]);
                        editor.status = self.status_line();
                        editor.approval = false;
                        editor.restoring = false;
                        let _ = editor.draw();
                    }
                    t if t.split_whitespace().next() == Some("/revert")
                        && !self.editing_command =>
                    {
                        if self.approval {
                            self.print_lines(&["Use /revert at the idle prompt.".into()]);
                        } else if let Some((id, name)) = t
                            .strip_prefix("/revert ")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                            .and_then(|id| self.review.undo.label(id).map(|n| (id, n)))
                        {
                            self.print_lines(&[format!("Restore {name} to its contents before edit {id}? This replaces the file.")]);
                            editor.status =
                                format!("Type restore {id} to confirm · anything else cancels");
                            editor.approval = true;
                            editor.approval_shortcuts = false;
                            editor.restoring = true;
                            confirm_restore = Some(id);
                        } else {
                            self.print_lines(&[format!(
                                "Use /revert ID to inspect and confirm an edit.\n{}",
                                self.review.undo.list()
                            )]);
                        }
                        let _ = editor.draw();
                    }
                    "/quit" | "/exit" => {
                        self.input_error = Some("InteractiveExit");
                        return None;
                    }
                    "/yolo" | "/y" => {
                        self.set_mode(InteractiveMode::Yolo);
                        editor.yolo = true;
                        editor.status = self.status_line();
                        let _ = editor.draw();
                    }
                    "/confirm" | "/c" => {
                        self.set_mode(InteractiveMode::Confirm);
                        editor.yolo = false;
                        editor.status = self.status_line();
                        let _ = editor.draw();
                    }
                    "/help" | "/h" => {
                        self.print_lines(&[workspace::HELP.into()]);
                        let _ = editor.draw();
                    }
                    "/review" | "/commands" => {
                        let mut v = self.review.view(text.trim() == "/commands");
                        let _ = v.draw(editor);
                        self.viewer = Some(v);
                    }
                    t if matches!(t.split_whitespace().next(), Some("/settings" | "/theme")) => {
                        if let Some(msg) = workspace::settings(t) {
                            self.print_lines(&[display::accent(self.caps, &msg)])
                        }
                        editor.status = self.status_line();
                        let _ = editor.draw();
                    }
                    "/model" if self.approval => return Some(text),
                    "/model" => {
                        editor.suspend().ok()?;
                        self.request_model_change().await;
                        editor.resume().ok()?;
                        editor.reuse(String::new(), self.status_line());
                        editor.yolo = self.yolo;
                        let _ = editor.draw();
                    }
                    text if text.starts_with("/model ") => {
                        let name = text.trim_start_matches("/model ").trim();
                        self.selected_model = Some(name.into());
                        self.model_name = name.into();
                        self.usage = None;
                        self.set_effort(crate::model_picker::saved_effort(name));
                        editor.status = self.status_line();
                        let _ = editor.draw();
                    }
                    "/output" => {
                        let mut v = self.output_view();
                        let _ = v.draw(editor);
                        self.viewer = Some(v);
                    }
                    "/m" => {
                        self.print_lines(&[display::secondary(
                            self.caps,
                            "Ctrl+J inserts a newline; Enter sends the message.",
                        )]);
                        let _ = editor.draw();
                    }
                    "/u" => {
                        self.print_lines(&["Use !command to run bash, or !!command to keep its output out of model context.".into()]);
                        let _ = editor.draw();
                    }
                    _ if paused => {
                        if !text.trim().is_empty() {
                            return Some(format!("Command rejected. {text}"));
                        }
                    }
                    _ => return Some(text),
                },
                Ok(Some(crate::terminal_input::Input::Cancel)) => {
                    if confirm_restore.take().is_some() {
                        editor.restoring = false;
                        editor.approval = false;
                        editor.status = self.status_line();
                        editor.replace(String::new());
                        let _ = editor.draw();
                        continue;
                    }
                    paused = true;
                    self.approval = false;
                    editor.status = self.status_line();
                    editor.approval = false;
                    editor.approval_shortcuts = false;
                    self.print_lines(&[display::secondary(
                        self.caps,
                        "  rejected; type the next instruction",
                    )]);
                    editor.replace(String::new());
                    let _ = editor.draw();
                }
                Ok(Some(crate::terminal_input::Input::Exit)) => {
                    self.input_error = Some("InteractiveExit");
                    return None;
                }
                Ok(Some(crate::terminal_input::Input::Expand)) => {
                    let mut v = self.output_view();
                    let _ = v.draw(editor);
                    self.viewer = Some(v);
                }
                Err(_) => return None,
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn pending_submission_lines(&self, submission: &str) -> Option<Vec<String>> {
        if !self.show_submission {
            return None;
        }
        if !submission.trim().is_empty() {
            let mut lines = vec![String::new(), display::paint(self.caps, "1", "Submission:")];
            lines.extend(
                submission
                    .trim_end()
                    .lines()
                    .map(display::sanitize_terminal_text),
            );
            Some(lines)
        } else if !self.answer_shown {
            if let Some(thought) = self
                .last_assistant_thought
                .as_deref()
                .filter(|t| !t.trim().is_empty() && !is_trivial_closing_reply(t))
            {
                let mut lines = vec![String::new(), display::paint(self.caps, "1;32", "Answer:")];
                lines.extend(display::markdown_lines(thought.trim_end(), self.caps));
                lines.push(String::new());
                Some(lines)
            } else {
                None
            }
        } else {
            None
        }
    }

    fn flush_pending_thought(&mut self) {
        if let Some(thought) = self.pending_thought.take().filter(|t| !t.is_empty()) {
            if self.conversation {
                self.flush_explore_group();
                let mut lines = vec![String::new()];
                lines.extend(display::markdown_lines(&thought, self.caps));
                self.print_lines(&lines);
            } else {
                self.print_lines(&display::thought_lines(&thought, self.caps));
            }
        }
    }

    /// Show an answer before the user chooses whether to continue. Do not print
    /// it a second time when the same step later emits RunFinished.
    pub fn show_pending_submission(&mut self, submission: &str) {
        self.stop_status();
        if self.conversation {
            self.flush_explore_group();
            self.pending_thought = None;
            if !self.answer_shown && !submission.trim().is_empty() {
                self.print_lines(&display::markdown_lines(submission, self.caps));
                self.answer_shown = true;
            }
            return;
        }
        if !submission.trim().is_empty() {
            self.flush_pending_thought();
        }
        if let Some(lines) = self.pending_submission_lines(submission) {
            self.pending_thought = None;
            self.print_lines(&lines);
            if !submission.trim().is_empty() {
                self.show_submission = false;
            } else {
                self.answer_shown = true;
            }
        }
    }

    pub fn set_trajectory_path(&mut self, path: impl Into<PathBuf>) {
        self.trajectory_path = Some(path.into());
    }

    pub fn display_caps(&self) -> DisplayCaps {
        self.caps
    }

    /// Erase the transient status line before permanent output, an alternate
    /// screen, or any user input prompt.
    pub fn stop_status(&mut self) {
        if let Some(mut spinner) = self.spinner.take() {
            spinner.stop();
        }
    }

    fn print_lines(&self, lines: &[String]) {
        if let Some(screen) = &self.screen {
            let lines: Vec<String> = lines.iter().map(|l| monochrome(l)).collect();
            if screen.commit(&lines) {
                return;
            }
        }
        let mut out = io::stdout().lock();
        let raw = crossterm::terminal::is_raw_mode_enabled().unwrap_or(false);
        for line in lines {
            let line = if self.conversation {
                monochrome(line)
            } else {
                line.clone()
            };
            let _ = write!(out, "{line}{}", if raw { "\r\n" } else { "\n" });
        }
        let _ = out.flush();
    }

    fn show_command(&mut self, command: &str, risk: Option<&RiskAssessment>) {
        self.stop_status();
        if !command.contains(crate::COMPLETION_SENTINEL) {
            self.flush_pending_thought();
        }
        if self.conversation {
            self.last_command = Some(command.to_string());
            let intent = crate::agent::intent::classify_command(command);
            if intent.is_exploring() {
                // Delay printing; CommandFinished coalesces into Explored.
                if !self.shown_commands.contains(command) {
                    self.shown_commands.insert(command.to_string());
                }
            } else {
                self.flush_explore_group();
                self.shown_commands.insert(command.to_string());
            }
        } else if !self.shown_commands.contains(command) {
            // Plain mode: do not insert here. Duplicate actions in one step each
            // print `$ cmd` (approval path is what fills shown_commands).
            self.print_lines(&display::command_lines(command, self.caps));
        }
        if let Some(risk) = risk {
            self.show_risk(risk);
        }
    }

    fn show_risk(&mut self, risk: &RiskAssessment) {
        if !risk.kinds.is_empty() && !self.risk_shown {
            self.risk_shown = true;
            if !self.conversation {
                self.print_lines(&[display::risk_line(&risk.summary, self.caps)]);
            }
        }
    }

    fn show_approval_commands(&mut self, commands: &[String], risk: &RiskAssessment) {
        if commands
            .iter()
            .any(|c| c.contains(crate::COMPLETION_SENTINEL))
        {
            self.show_pending_submission("");
        } else {
            self.flush_pending_thought();
        }
        if self.conversation {
            self.flush_explore_group();
        }
        for command in commands {
            if self.conversation {
                // P1 approval: intent header + full raw command (never truncated).
                self.print_lines(&[
                    String::new(),
                    display::conversation_intent_header(command, None, false, None, self.caps),
                ]);
            }
            self.print_lines(&display::command_lines(command, self.caps));
            if self.conversation && !risk.kinds.is_empty() {
                self.print_lines(&[display::risk_line(&risk.summary, self.caps)])
            }
            self.shown_commands.insert(command.clone());
            self.last_command = Some(command.clone());
        }
        self.show_risk(risk);
    }

    fn read_line(&mut self, history: bool) -> Option<String> {
        self.release_editor();
        self.input_error = None;
        let seen = crate::agent::ctrl_c_count();
        let line = read_user_line_raw();
        if line.is_none() {
            self.input_error = Some(if crate::agent::ctrl_c_count() != seen {
                "KeyboardInterrupt"
            } else {
                "EOFError"
            });
        } else if history {
            crate::prompt_user::record_history(line.as_deref().unwrap());
        }
        line
    }

    fn read_multiline(&mut self) -> Option<String> {
        self.release_editor();
        self.input_error = None;
        match crate::prompt_user::multiline_prompt() {
            Ok(text) => Some(text),
            Err(error) => {
                self.input_error = Some(if error.kind() == io::ErrorKind::Interrupted {
                    "KeyboardInterrupt"
                } else {
                    "EOFError"
                });
                None
            }
        }
    }
}

fn atty_stdin() -> bool {
    std::io::IsTerminal::is_terminal(&io::stdin())
}

#[async_trait]
impl UiSink for PlainUi {
    fn capture_edits(&mut self, before: &super::ChangeSnapshot, after: &super::ChangeSnapshot) {
        self.review.undo.capture(before, after);
    }

    fn wants_live_output(&self) -> bool {
        self.caps.interactive && (self.conversation || self.spinner.is_some())
    }

    fn usage(&mut self, response: Option<&serde_json::Value>, cost: Option<f64>) {
        // A switch back to a metered provider restores its dollar counter.
        if !self.model_name.starts_with("chatgpt/") {
            self.known_cost &= cost.is_some();
        }
        self.usage = response
            .and_then(|r| r.get("usage"))
            .and_then(|u| {
                u.get("total_tokens")
                    .or_else(|| u.get("prompt_tokens"))
                    .or_else(|| u.get("input_tokens"))
            })
            .and_then(|n| n.as_u64());
    }
    fn on_step(&mut self, next_call: u64, cost: f64) {
        self.stop_status();
        self.n_calls = next_call;
        self.cost = cost;
        self.show_submission = true;
        self.answer_shown = false;
        self.last_assistant_thought = None;
        self.pending_thought = None;
        self.shown_commands.clear();
        self.risk_shown = false;
        if self.conversation {
            return;
        }
        let elapsed = self.run_started.elapsed().as_secs();
        let width = display::terminal_width();
        self.print_lines(&[
            String::new(),
            if self.model_name.starts_with("chatgpt/") {
                format!(
                    "step {next_call} · ChatGPT plan · {}",
                    display::format_clock(elapsed)
                )
            } else {
                display::step_header(next_call, cost, elapsed, width, self.caps)
            },
        ]);
    }

    fn input_error(&self) -> Option<&str> {
        self.input_error
    }

    fn on_format_error(&mut self, count: u32, limit: u32) {
        self.stop_status();
        let counter = if limit == 0 {
            count.to_string()
        } else {
            format!("{count}/{limit}")
        };
        let next = if limit > 0 && count >= limit {
            "stopping"
        } else {
            "asking the model to retry"
        };
        self.print_lines(&[display::secondary(
            self.caps,
            &format!("model reply format error ({counter}); {next}"),
        )]);
    }

    fn on_repeated_command(&mut self, note: &str) {
        self.stop_status();
        self.print_lines(&[display::secondary(self.caps, note)]);
    }

    fn on_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { task } => {
                self.stop_status();
                self.run_started = Instant::now();
                self.n_calls = 0;
                self.cost = 0.0;
                self.last_assistant_thought = None;
                self.answer_shown = false;
                self.pending_thought = None;
                self.shown_commands.clear();
                self.risk_shown = false;
                if self.conversation {
                    self.print_lines(&display::user_lines(
                        &workspace::visible_text(&task),
                        self.caps,
                    ));
                } else {
                    self.print_lines(&[format!(
                        "{} {task}",
                        display::secondary(self.caps, "task:")
                    )]);
                }
            }
            AgentEvent::QueryStarted { step, cost } => {
                self.activity = format!("Waiting for model · step {step} · Esc interrupt");
                self.activity_started = Instant::now();
                self.preview.clear();
                self.stop_status();
                if self.conversation {
                    self.answer_shown = false;
                }
                self.n_calls = step;
                self.cost = cost;
                if !self.conversation {
                    self.spinner = Spinner::start(self.caps, "thinking");
                }
            }
            AgentEvent::MessageAdded { role, content } => {
                self.stop_status();
                match role.as_str() {
                    // The structured action list renders commands once; the
                    // fence would otherwise duplicate them inside the thought.
                    "assistant" => {
                        self.last_assistant_thought = Some(content.clone());
                        self.pending_thought = (!content.is_empty()).then_some(content);
                    }
                    // Observations are rendered once by CommandFinished, never
                    // as raw JSON here.
                    "tool" | "exit" => {}
                    "system" | "user" if self.conversation => {}
                    "input" if self.conversation => self.print_lines(&display::user_lines(
                        &workspace::visible_text(&content),
                        self.caps,
                    )),
                    _ => {
                        let text = content.trim_end();
                        if !text.is_empty() {
                            let mut lines =
                                vec![String::new(), display::role_label(&role, self.caps)];
                            // Body text uses the default foreground on every theme.
                            lines.extend(text.lines().map(str::to_string));
                            self.print_lines(&lines);
                        }
                    }
                }
            }
            AgentEvent::CommandExecuting { command, risk } => {
                self.activity =
                    workspace::one_line(&super::intent::classify_command(&command).label());
                self.activity_started = Instant::now();
                self.preview.clear();
                self.show_command(&command, Some(&risk));
                // Long-running commands get the same transient status line as a
                // model wait; CommandFinished erases it.
                if !self.conversation {
                    self.spinner = Spinner::start(self.caps, "running");
                }
            }
            AgentEvent::CommandOutputLine { line, .. } => {
                if self.conversation {
                    self.preview = workspace::one_line(&line);
                }
                if let Some(spinner) = &self.spinner {
                    let line = display::sanitize_terminal_text(&line).replace(['\n', '\r'], " ");
                    if !line.trim().is_empty() {
                        spinner.set_preview(line.trim_end());
                    }
                }
            }
            AgentEvent::CommandFinished {
                command,
                returncode,
                output,
                duration_ms,
                timed_out,
                ..
            } => {
                self.stop_status();
                if self.conversation {
                    self.review
                        .record(&command, &output, returncode, timed_out, duration_ms);
                    let intent = super::intent::classify_command(&command);
                    if !intent.is_exploring() {
                        self.flush_explore_group()
                    }
                    self.output_file = if output.lines().count() > 2000 {
                        self.screen_outputs.save(&output).ok()
                    } else {
                        None
                    };
                    self.last_output = output
                        .lines()
                        .rev()
                        .take(2000)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join("\n");

                    if intent.is_exploring() {
                        self.explore_group
                            .push((command, output.clone(), returncode, timed_out));
                        return;
                    }
                    self.expand_items = vec![(command.clone(), self.last_output.clone())];
                    self.print_lines(&display::conversation_collapsed_output(
                        &command,
                        &output,
                        returncode,
                        duration_ms,
                        timed_out,
                        self.caps,
                    ));
                    return;
                }
                let lines = output.lines().count();
                let meta = display::OutputMeta {
                    returncode,
                    duration_ms,
                    timed_out,
                    lines,
                };
                let location = if display::output_preview(&output).omitted.is_none() {
                    None
                } else if self.caps.interactive {
                    self.full_output_location(&output)
                } else {
                    // No duplicate output files for pipes, CI or library users.
                    None
                };
                self.print_lines(&display::output_lines_with_location(
                    meta,
                    &output,
                    self.caps,
                    location.as_deref(),
                ));
            }
            AgentEvent::DiffAvailable { command, report } => {
                self.stop_status();
                if !report.is_empty() {
                    if self.conversation {
                        self.flush_explore_group();
                        self.review.change(&command, &report);
                        // UI-only worktree diff; never enters the trajectory.
                        self.print_lines(&display::conversation_edit_diff_lines(
                            &report, self.caps,
                        ));
                    } else {
                        let options = DiffRenderOptions {
                            color: self.caps.color,
                            ascii: !self.caps.unicode,
                            max_lines_per_file: 40,
                        };
                        let rendered = report.render(&options);
                        if !rendered.trim().is_empty() {
                            self.print_lines(
                                &rendered.lines().map(str::to_string).collect::<Vec<_>>(),
                            );
                        }
                    }
                }
            }
            AgentEvent::RunFinished {
                exit_status,
                submission,
                steps,
                cost,
            } => {
                self.stop_status();
                if self.conversation {
                    self.flush_explore_group();
                }
                let elapsed = self.run_started.elapsed().as_secs();
                let path = self
                    .trajectory_path
                    .as_ref()
                    .map(|p| p.display().to_string());
                let mut lines = Vec::new();
                self.show_pending_submission(&submission);
                self.flush_pending_thought();
                self.release_editor();
                lines.push(String::new());
                if self.model_name.starts_with("chatgpt/") {
                    self.print_lines(&[display::secondary(
                        self.caps,
                        &format!(
                            "{exit_status} · {steps} steps · ChatGPT plan · {} · trajectory: {}",
                            display::format_clock(elapsed),
                            path.as_deref().unwrap_or("not saved")
                        ),
                    )]);
                    return;
                }
                if self.conversation {
                    self.print_lines(&[display::secondary(
                        self.caps,
                        &format!(
                            "done · {steps} steps · {} · {} · trajectory: {}",
                            display::format_cost(cost),
                            display::format_clock(elapsed),
                            path.as_deref().unwrap_or("not saved")
                        ),
                    )]);
                    return;
                }
                lines.push(display::summary_line(
                    &exit_status,
                    steps,
                    cost,
                    elapsed,
                    path.as_deref(),
                    self.caps,
                ));
                self.print_lines(&lines);
            }
        }
    }

    fn supports_change_snapshots(&self) -> bool {
        self.change_snapshots && self.caps.interactive
    }

    async fn confirm_command(
        &mut self,
        thought: &str,
        command: &str,
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        self.confirm_commands(thought, &[command.to_string()], risk)
            .await
    }

    async fn confirm_commands(
        &mut self,
        _thought: &str,
        commands: &[String],
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        if self.conversation {
            if self.yolo && !risk.requires_typed_confirm {
                return ConfirmDecision::Run;
            }
            self.show_approval_commands(commands, risk);
            loop {
                let hint = if risk.requires_typed_confirm {
                    format!(
                        "destructive: {} · y+enter run · enter or text rejects",
                        risk.summary
                    )
                } else {
                    "enter run · reply rejects · a run all · e edit · ?+enter keys".into()
                };
                self.allow_edit = commands.len() == 1;
                self.approval = true;
                self.approval_shortcuts = !risk.requires_typed_confirm;
                self.prompt_hint = hint;
                let raw = self.read_conversation().await;
                self.approval = false;
                self.approval_shortcuts = false;
                self.prompt_hint.clear();
                let Some(raw) = raw else {
                    self.input_error.get_or_insert("EOFError");
                    return ConfirmDecision::Quit;
                };
                let text = raw.trim();
                if text == "?" || text == "/help" || text == "/h" {
                    self.print_lines(&["Enter runs; a runs and enables yolo; e edits one command; text rejects. a/e act immediately only with an empty draft. Destructive commands require y then Enter.".into()]);
                    continue;
                }
                if text == "/model" {
                    self.request_model_change().await;
                    continue;
                }
                if risk.requires_typed_confirm {
                    return if text == "y" {
                        ConfirmDecision::Run
                    } else {
                        ConfirmDecision::Reject(if text.is_empty() {
                            "destructive command not confirmed".into()
                        } else {
                            text.into()
                        })
                    };
                }
                return match text {
                    "" => ConfirmDecision::Run,
                    "a" => ConfirmDecision::RunAndYolo,
                    "e" if commands.len() == 1 => {
                        self.draft = commands[0].clone();
                        self.editing_command = true;
                        let result = self.read_conversation().await;
                        self.editing_command = false;
                        let Some(edited) = result else {
                            return ConfirmDecision::Quit;
                        };
                        let edited_risk = crate::agent::risk::assess_risk(&edited);
                        if edited_risk.requires_typed_confirm {
                            self.print_lines(&[format!(
                                "destructive: {} · type y to run",
                                edited_risk.summary
                            )]);
                            if self.read_conversation().await.as_deref() != Some("y") {
                                return ConfirmDecision::Reject(
                                    "edited destructive command not confirmed".into(),
                                );
                            }
                        }
                        ConfirmDecision::Edit(edited)
                    }
                    _ => ConfirmDecision::Reject(text.into()),
                };
            }
        }
        // Yolo (or `-y`): execute without prompting. Non-TTY still prompts when
        // mode is confirm so piped stdin tests work; EOF → Quit.
        if self.yolo || self.mode == InteractiveMode::Yolo {
            // Batch/CI yolo preserves the non-interactive behavior.
            return ConfirmDecision::Run;
        }

        // Approval cards must still see every real command before they choose.
        self.show_approval_commands(commands, risk);

        loop {
            if risk.requires_typed_confirm {
                // bashcrab extra on top of mini: typed `y` for destructive.
                // The command was already rendered once above.
                print!(
                    "{} {}\n{} ",
                    display::paint(self.caps, "1;33", "Execute destructive action?"),
                    display::paint(
                        self.caps,
                        "2;33",
                        &format!("[destructive: {} — type y to confirm]", risk.summary)
                    ),
                    display::paint(self.caps, "1;33", ">")
                );
            } else {
                // D064/D065 — mini InteractiveAgent confirm wording, coloured.
                print!(
                    "{} {} {} or {} to show available commands\n{} ",
                    display::paint(
                        self.caps,
                        "1;33",
                        &format!("Execute {} action(s)?", commands.len())
                    ),
                    display::paint(self.caps, "32", "Enter to confirm,"),
                    display::paint(self.caps, "31", "type comment to reject,"),
                    display::paint(self.caps, "34", "/h"),
                    display::paint(self.caps, "1;33", ">")
                );
            }
            let _ = io::stdout().flush();
            let Some(raw) = self.read_line(true) else {
                return ConfirmDecision::Quit;
            };

            // Destructive gate sits ON TOP of mini confirm semantics.
            if risk.requires_typed_confirm {
                let line = raw.trim();
                // Allow mode slash commands even on destructive prompts.
                match handle_slash_line(self.mode, line) {
                    SlashOutcome::Help => {
                        println!("{}", help_text(self.mode));
                        continue;
                    }
                    SlashOutcome::Multiline => {
                        if let Some(body) = self.read_multiline() {
                            // treat multiline body as reject comment
                            return ConfirmDecision::Reject(body);
                        } else {
                            return ConfirmDecision::Quit;
                        }
                    }
                    SlashOutcome::ModelPicker if self.model_picker.is_some() => {
                        self.request_model_change().await;
                        continue;
                    }
                    // Disabled (library/bench): `/model` remains ordinary text.
                    SlashOutcome::ModelPicker => {}
                    SlashOutcome::AlreadyInMode { message } => {
                        println!("{message}");
                        continue;
                    }
                    SlashOutcome::Switched {
                        mode,
                        line: tok,
                        message,
                    } => {
                        println!("{message}");
                        self.set_mode(mode);
                        match tok.as_str() {
                            "/y" => {
                                // Still require typed y for destructive even after /y?
                                // Mini would approve; we keep typed-y on top → re-prompt.
                                continue;
                            }
                            "/u" => return ConfirmDecision::SwitchToHuman,
                            _ => continue,
                        }
                    }
                    SlashOutcome::Passthrough(_) => {}
                }
                return if line == "y" || line == "Y" {
                    ConfirmDecision::Run
                } else if line == "Yolo" || line == "YOLO" {
                    ConfirmDecision::RunAndYolo
                } else if line.is_empty() {
                    // Enter alone does NOT approve destructive.
                    ConfirmDecision::Reject("destructive command not confirmed".into())
                } else {
                    ConfirmDecision::Reject(line.into())
                };
            }

            // `/model` is not a confirmation decision: open the picker and keep
            // this exact pending action visible for another answer. When the
            // picker is disabled it remains ordinary rejection text.
            if raw.trim() == "/model" {
                if self.model_picker.is_some() {
                    self.request_model_change().await;
                    continue;
                }
                return ConfirmDecision::Reject(raw.trim().to_string());
            }

            let (mode, decision, msg) = interpret_confirm_line(self.mode, &raw);
            if let Some(m) = &msg {
                if m != "/m" {
                    println!("{m}");
                }
            }
            if mode != self.mode {
                self.set_mode(mode);
            }
            match decision {
                ConfirmLineDecision::Reprompt => {
                    if msg.as_deref() == Some("/m") {
                        if let Some(body) = self.read_multiline() {
                            let (mode, decision, msg) = interpret_confirm_line(self.mode, &body);
                            if let Some(m) = msg {
                                println!("{m}");
                            }
                            if mode != self.mode {
                                self.set_mode(mode);
                            }
                            match decision {
                                ConfirmLineDecision::Approve { switch_to_yolo } => {
                                    return if switch_to_yolo {
                                        ConfirmDecision::RunAndYolo
                                    } else {
                                        ConfirmDecision::Run
                                    };
                                }
                                ConfirmLineDecision::SwitchHuman => {
                                    return ConfirmDecision::SwitchToHuman;
                                }
                                ConfirmLineDecision::Reject(text) => {
                                    return ConfirmDecision::Reject(text);
                                }
                                ConfirmLineDecision::Reprompt => continue,
                            }
                        } else {
                            return ConfirmDecision::Quit;
                        }
                    }
                    continue;
                }
                ConfirmLineDecision::Approve { switch_to_yolo } => {
                    return if switch_to_yolo {
                        ConfirmDecision::RunAndYolo
                    } else {
                        ConfirmDecision::Run
                    };
                }
                ConfirmLineDecision::SwitchHuman => {
                    return ConfirmDecision::SwitchToHuman;
                }
                ConfirmLineDecision::Reject(text) => {
                    // Plain reject text only — agent wraps once.
                    return ConfirmDecision::Reject(text);
                }
            }
        }
    }

    async fn on_limits_exceeded(
        &mut self,
        steps: u64,
        step_limit: u32,
        cost: f64,
        cost_limit: f64,
    ) -> LimitDecision {
        // mini: non-interactive → raise LimitsExceeded (Stop) without prompting.
        if !self.stdin_is_tty {
            return LimitDecision::Stop;
        }
        // Exact mini InteractiveAgent.query LimitsExceeded prompt.
        let exceeded = format!(
            "Limits exceeded. Limits: {step_limit} steps, ${cost_limit:?}.\n\
             Current spend: {steps} steps, ${cost:.2}."
        );
        if self.conversation {
            self.print_lines(&[exceeded, "New step limit: ".into()]);
        } else {
            println!("{exceeded}");
            print!("New step limit: ");
            let _ = io::stdout().flush();
        }
        let line = if self.conversation {
            self.read_conversation().await
        } else {
            self.read_line(false)
        };
        let Some(step_line) = line else {
            return LimitDecision::Error {
                kind: self.input_error.unwrap_or("EOFError"),
                message: String::new(),
            };
        };
        let new_steps: u32 = match step_line.trim().parse() {
            Ok(n) => n,
            Err(_) => {
                return LimitDecision::Error {
                    kind: "ValueError",
                    message: format!(
                        "invalid literal for int() with base 10: {}",
                        crate::utils::python_repr(&step_line)
                    ),
                }
            }
        };
        if self.conversation {
            self.print_lines(&["New cost limit: ".into()]);
        } else {
            print!("New cost limit: ");
            let _ = io::stdout().flush();
        }
        let line = if self.conversation {
            self.read_conversation().await
        } else {
            self.read_line(false)
        };
        let Some(cost_line) = line else {
            return LimitDecision::Error {
                kind: self.input_error.unwrap_or("EOFError"),
                message: String::new(),
            };
        };
        let new_cost: f64 = match cost_line.trim().parse() {
            Ok(n) => n,
            Err(_) => {
                return LimitDecision::Error {
                    kind: "ValueError",
                    message: format!(
                        "could not convert string to float: {}",
                        crate::utils::python_repr(&cost_line)
                    ),
                }
            }
        };
        LimitDecision::Raise {
            step_limit: new_steps,
            cost_limit: new_cost,
        }
    }

    fn show_answer(&mut self, answer: &str) {
        self.show_pending_submission(answer);
    }

    fn session_notice(&mut self, text: &str) {
        let text = display::sanitize_terminal_text(text);
        if !self
            .screen
            .as_ref()
            .is_some_and(|screen| screen.commit(std::slice::from_ref(&text)))
        {
            eprintln!("{text}");
        }
    }

    fn begin_work(&mut self) {
        if self.conversation && !self.working {
            self.editor = self.take_editor();
            if let Some(e) = &mut self.editor {
                e.mark_repaint();
                self.working = true;
            }
            self.refresh();
        }
    }

    /// The region stays on screen between phases; the next phase reuses it.
    fn end_work(&mut self) {
        self.viewer = None;
        if !std::mem::take(&mut self.working) {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if !editor.overlay.is_empty() {
                editor.overlay.clear();
                let _ = editor.draw();
            }
            self.draft = editor.draft();
            if editor.screen().is_none() {
                self.editor = None;
            } else {
                editor.park(true);
            }
        }
    }

    fn release_terminal(&mut self) {
        self.release_editor();
    }

    fn take_steering(&mut self) -> Vec<String> {
        self.steering.drain(..).collect()
    }

    async fn working_input(&mut self) {
        loop {
            if self.viewer.is_some() {
                if let Some(mut e) = self.editor.take() {
                    self.inspect(&mut e);
                    self.editor = Some(e);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            if self.status_updated.elapsed() >= Duration::from_millis(250) {
                self.refresh()
            }
            let input = match &mut self.editor {
                Some(editor) => editor.poll(true).ok().flatten(),
                None => std::future::pending().await,
            };
            match input {
                Some(
                    crate::terminal_input::Input::Interrupt | crate::terminal_input::Input::Exit,
                ) => {
                    crate::agent::record_ctrl_c();
                    return;
                }
                Some(crate::terminal_input::Input::Submit(text)) if !text.trim().is_empty() => {
                    if self.editor.as_ref().is_some_and(|e| e.follow_up) {
                        self.follow.push_back(text)
                    } else {
                        self.steering.push_back(text)
                    }
                    self.refresh();
                }
                Some(crate::terminal_input::Input::RecallQueued) => {
                    if let Some(text) = self.steering.pop_back().or_else(|| self.follow.pop_back())
                    {
                        if let Some(e) = &mut self.editor {
                            let draft = e.draft();
                            e.replace(if draft.is_empty() {
                                text
                            } else {
                                format!("{text}\n{draft}")
                            })
                        }
                        self.refresh();
                    }
                }
                Some(crate::terminal_input::Input::Expand) => {
                    let mut v = if self.explore_group.is_empty() {
                        self.output_view()
                    } else {
                        Viewer::new(
                            "Bash output",
                            self.explore_group
                                .iter()
                                .map(|(c, o, _, _)| format!("$ {c}\n{o}"))
                                .collect::<Vec<_>>()
                                .join("\n\n"),
                        )
                    };
                    if let Some(e) = &mut self.editor {
                        let _ = v.draw(e);
                        self.viewer = Some(v);
                    }
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn set_conversation(&mut self, enabled: bool) {
        self.conversation = enabled;
        if enabled {
            self.location = workspace::location()
        }
    }

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision {
        // mini `_check_for_new_task_or_submit` with slash handling.
        self.show_pending_submission(submission);
        if let Some(next) = self.follow.pop_front() {
            return ConfirmDecision::Instruct(next);
        }
        if self.conversation {
            self.location = workspace::location();
        }
        loop {
            // D060
            if !self.conversation {
                print!(
                    "Agent wants to finish. Type new task or Enter to quit (/h for commands)\n> "
                );
            }
            let _ = io::stdout().flush();
            let raw = if self.conversation {
                match self.read_conversation().await {
                    Some(text) => text,
                    None => return ConfirmDecision::Quit,
                }
            } else {
                let Some(raw) = self.read_line(true) else {
                    return ConfirmDecision::Quit;
                };
                raw
            };
            match handle_slash_line(self.mode, &raw) {
                SlashOutcome::Help => {
                    self.release_editor();
                    println!("{}", help_text(self.mode));
                    continue;
                }
                SlashOutcome::Multiline => {
                    if let Some(body) = self.read_multiline() {
                        let body = body.trim();
                        if body.is_empty() {
                            return ConfirmDecision::Quit;
                        }
                        return ConfirmDecision::Instruct(body.to_string());
                    } else {
                        return ConfirmDecision::Quit;
                    }
                }
                SlashOutcome::ModelPicker if self.model_picker.is_some() => {
                    self.request_model_change().await;
                    continue;
                }
                SlashOutcome::ModelPicker => {
                    return ConfirmDecision::Instruct(raw.trim().to_string())
                }
                SlashOutcome::AlreadyInMode { message } => {
                    println!("{message}");
                    continue;
                }
                SlashOutcome::Switched {
                    mode,
                    line: tok,
                    message,
                } => {
                    println!("{message}");
                    self.set_mode(mode);
                    // mini: `/u` → interrupt "Switched to human mode."; other mode
                    // switches re-ask the finish prompt.
                    if tok == "/u" {
                        return ConfirmDecision::SwitchToHuman;
                    }
                    continue;
                }
                SlashOutcome::Passthrough(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        if self.conversation {
                            continue;
                        }
                        return ConfirmDecision::Quit;
                    }
                    return ConfirmDecision::Instruct(text.to_string());
                }
            }
        }
    }

    fn set_mode(&mut self, mode: InteractiveMode) {
        self.mode = mode;
        self.yolo = mode == InteractiveMode::Yolo;
    }

    fn mode(&self) -> InteractiveMode {
        self.mode
    }

    async fn prompt_human_command(&mut self) -> HumanCommandResult {
        self.release_editor();
        loop {
            print!("> ");
            let _ = io::stdout().flush();
            let line = match self.read_line(true) {
                None => return HumanCommandResult::Quit,
                Some(l) => l,
            };
            match handle_slash_line(self.mode, &line) {
                SlashOutcome::Help => {
                    println!("{}", help_text(self.mode));
                    continue;
                }
                SlashOutcome::Multiline => {
                    if let Some(body) = self.read_multiline() {
                        if body.trim().is_empty() {
                            continue;
                        }
                        return HumanCommandResult::Command(body);
                    } else {
                        return HumanCommandResult::Quit;
                    }
                }
                SlashOutcome::ModelPicker if self.model_picker.is_some() => {
                    self.request_model_change().await;
                    continue;
                }
                SlashOutcome::ModelPicker => return HumanCommandResult::Command(line),
                SlashOutcome::AlreadyInMode { message } => {
                    println!("{message}");
                    continue;
                }
                SlashOutcome::Switched { mode, message, .. } => {
                    println!("{message}");
                    self.set_mode(mode);
                    return HumanCommandResult::SwitchMode(mode);
                }
                SlashOutcome::Passthrough(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    return HumanCommandResult::Command(text.to_string());
                }
            }
        }
    }

    async fn prompt_interrupt_comment(&mut self) -> String {
        if self.conversation {
            self.end_work();
            self.steering.append(&mut self.follow);
            if !self.steering.is_empty() {
                let queued = self.steering.drain(..).collect::<Vec<_>>().join("\n");
                self.draft = if self.draft.is_empty() {
                    queued
                } else {
                    format!("{queued}\n{}", self.draft)
                };
            }
            self.print_lines(&[display::secondary(self.caps, "  interrupted")]);
            return match self.read_conversation().await {
                Some(text) => text,
                None => {
                    self.input_error.get_or_insert("KeyboardInterrupt");
                    String::new()
                }
            };
        }
        println!("Interrupted. Type a comment/command (/h for available commands)");
        loop {
            print!("> ");
            let _ = io::stdout().flush();
            let line = match self.read_line(true) {
                None => {
                    return String::new();
                }
                Some(l) => l,
            };
            match handle_slash_line(self.mode, &line) {
                SlashOutcome::Help => {
                    println!("{}", help_text(self.mode));
                    continue;
                }
                SlashOutcome::Multiline => {
                    let body = self.read_multiline().unwrap_or_default();
                    return finalize_interrupt_note(&body);
                }
                SlashOutcome::ModelPicker if self.model_picker.is_some() => {
                    self.request_model_change().await;
                    continue;
                }
                SlashOutcome::ModelPicker => {
                    return finalize_interrupt_note(line.trim());
                }
                SlashOutcome::AlreadyInMode { message } => {
                    println!("{message}");
                    continue;
                }
                SlashOutcome::Switched {
                    mode,
                    line: tok,
                    message,
                } => {
                    println!("{message}");
                    self.set_mode(mode);
                    // Mode-only → Temporary interruption caught. (mini)
                    return finalize_interrupt_note(&tok);
                }
                SlashOutcome::Passthrough(text) => {
                    return finalize_interrupt_note(&text);
                }
            }
        }
    }

    fn set_model_picker(&mut self, picker: Option<Arc<dyn ModelPicker>>) {
        self.model_picker = picker;
    }

    fn take_model_selection(&mut self) -> Option<String> {
        self.selected_model.take()
    }

    fn set_model_name(&mut self, name: &str) {
        if !self.model_name.is_empty() && self.model_name != name {
            self.usage = None;
            self.set_effort(crate::model_picker::saved_effort(name));
        }
        self.model_name = name.to_string();
    }
}

fn read_user_line_raw() -> Option<String> {
    let seen = crate::agent::ctrl_c_count();
    let mut bytes = Vec::new();
    loop {
        if crate::agent::ctrl_c_count() != seen {
            return None;
        }
        let mut fd = nix::libc::pollfd {
            fd: 0,
            events: nix::libc::POLLIN,
            revents: 0,
        };
        // Read one byte without a buffered reader: polling fd 0 must not miss
        // bytes prefetched by a previous prompt. EOF and SIGINT both unblock.
        let ready = unsafe { nix::libc::poll(&mut fd, 1, 50) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        if ready == 0 {
            continue;
        }
        let mut byte = 0u8;
        let n = unsafe { nix::libc::read(0, (&mut byte as *mut u8).cast(), 1) };
        if n <= 0 {
            return if bytes.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(&bytes).into_owned())
            };
        }
        if byte == b'\n' {
            return Some(
                String::from_utf8_lossy(&bytes)
                    .trim_end_matches('\r')
                    .to_string(),
            );
        }
        bytes.push(byte);
    }
}

fn is_trivial_closing_reply(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.len() > 32 {
        return false;
    }
    let has_markdown = trimmed.starts_with(['#', '-', '*', '>'])
        || trimmed.contains(['`', '*', '_', '[', ']'])
        || trimmed
            .split_once(". ")
            .is_some_and(|(head, _)| !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()));
    !has_markdown
}

/// Quiet conversation palette: keep hierarchy colours, drop noisy shell spans.
///
/// Preserves bold, accent, secondary grey, and semantic green/red/yellow/cyan
/// used by markdown and diffs. Never emits ANSI dim (fails on light themes).
fn monochrome(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("\x1b[") {
        output.push_str(&rest[..start]);
        let tail = &rest[start + 2..];
        if let Some(end) = tail
            .find('m')
            .filter(|end| tail[..*end].chars().all(|c| c.is_ascii_digit() || c == ';'))
        {
            let code = &tail[..end];
            match code {
                "" | "0" => output.push_str("\x1b[0m"),
                "1" => output.push_str("\x1b[1m"),
                // Legacy `$` prompt accent (plain frontend).
                value if value == "1;38;5;208" || value.starts_with("1;38;5;") => {
                    output.push_str("\x1b[1;38;5;208m");
                }
                value if value.starts_with("1;") => output.push_str("\x1b[1m"),
                "38;5;243" | "2" => output.push_str("\x1b[38;5;243m"),
                // Semantic ANSI-16: success/error/warning/accent + cyan markdown.
                "32" | "1;32" | "31" | "33" | "35" | "1;35" | "36" => {
                    output.push_str("\x1b[");
                    output.push_str(code);
                    output.push('m');
                }
                _ => {}
            }
            rest = &tail[end + 1..];
        } else {
            output.push_str("\x1b[");
            rest = tail;
        }
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monochrome_keeps_hierarchy_colours_without_ansi_dim() {
        let line = format!(
            "{} {} {} {} {} {}",
            display::paint(DisplayCaps::ansi(), "1;38;5;208", "$"),
            display::paint(DisplayCaps::ansi(), "32", "ok"),
            display::paint(DisplayCaps::ansi(), "35", "path"),
            display::paint(DisplayCaps::ansi(), "36", "code"),
            display::secondary(DisplayCaps::ansi(), "hint"),
            display::paint(DisplayCaps::ansi(), "2", "legacy-dim"),
        );
        let rendered = monochrome(&line);
        assert!(rendered.contains("\x1b[1;38;5;208m"), "{rendered:?}");
        assert!(rendered.contains("\x1b[32mok\x1b[0m"), "{rendered:?}");
        assert!(rendered.contains("\x1b[35mpath\x1b[0m"), "{rendered:?}");
        assert!(rendered.contains("\x1b[36mcode\x1b[0m"), "{rendered:?}");
        assert!(
            rendered.contains("\x1b[38;5;243mhint\x1b[0m"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("\x1b[38;5;243mlegacy-dim\x1b[0m"),
            "{rendered:?}"
        );
        assert!(!rendered.contains("\x1b[2m"), "{rendered:?}");
    }

    #[test]
    fn change_snapshots_are_opt_in_for_visible_interactive_uis() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        assert!(
            !ui.supports_change_snapshots(),
            "library/benchmark PlainUi must not snapshot by default"
        );
        ui.enable_change_snapshots();
        assert!(
            !ui.supports_change_snapshots(),
            "piped output is not a visible TTY"
        );
        ui.caps.interactive = true;
        assert!(ui.supports_change_snapshots());
    }

    #[test]
    fn truncated_output_without_trajectory_gets_a_private_full_copy() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        let output: String = (1..=500).map(|n| format!("line {n}\n")).collect();
        let location = ui.full_output_location(&output).expect("full copy");
        let location = std::path::Path::new(&location);
        assert_eq!(std::fs::read_to_string(location).unwrap(), output);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(location).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "full-output copy must be private");
        }
        std::fs::remove_file(location).unwrap();
    }

    struct FakePicker(Result<Option<String>, String>);

    #[async_trait]
    impl ModelPicker for FakePicker {
        async fn pick_and_save(&self) -> anyhow::Result<Option<String>> {
            match &self.0 {
                Ok(name) => Ok(name.clone()),
                Err(error) => Err(anyhow::anyhow!(error.clone())),
            }
        }
    }

    #[tokio::test]
    async fn model_picker_updates_only_on_success_and_keeps_old_on_cancel_or_error() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Confirm, DisplayCaps::plain());
        ui.set_model_name("openrouter/original");
        ui.set_model_picker(Some(Arc::new(FakePicker(Ok(Some(
            "openrouter/demo/second".into(),
        ))))));
        assert!(ui.request_model_change().await);
        assert_eq!(ui.model_name(), "openrouter/demo/second");
        assert_eq!(
            ui.take_model_selection().as_deref(),
            Some("openrouter/demo/second")
        );

        ui.set_model_name("openrouter/original");
        ui.set_model_picker(Some(Arc::new(FakePicker(Ok(None)))));
        assert!(!ui.request_model_change().await);
        assert_eq!(ui.model_name(), "openrouter/original");
        assert!(ui.take_model_selection().is_none());

        ui.set_model_picker(Some(Arc::new(FakePicker(Err("offline".into())))));
        assert!(!ui.request_model_change().await);
        assert_eq!(ui.model_name(), "openrouter/original");
        assert!(ui.take_model_selection().is_none());
    }

    #[test]
    fn full_output_is_exact_private_text_even_when_trajectory_contains_it() {
        let dir = tempfile::tempdir().unwrap();
        let trajectory = dir.path().join("run.traj.json");
        let output = "line 1\nline 2\n";
        std::fs::write(
            &trajectory,
            serde_json::to_vec(&serde_json::json!({
                "messages": [{"role": "user", "content": output}]
            }))
            .unwrap(),
        )
        .unwrap();
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        ui.set_trajectory_path(&trajectory);
        let location = ui.full_output_location(output).unwrap();
        assert_ne!(location, trajectory.display().to_string());
        assert_eq!(std::fs::read(&location).unwrap(), output.as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&location).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(location).unwrap();

        let other = "not saved anywhere\n";
        let location = ui.full_output_location(other).unwrap();
        assert_ne!(location, trajectory.display().to_string());
        assert!(std::path::Path::new(&location).exists());
        std::fs::remove_file(location).unwrap();
    }

    #[test]
    fn pending_submission_marks_closing_prose_as_answer_when_submission_is_empty() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Confirm, DisplayCaps::plain());
        ui.last_assistant_thought = Some("Implemented **SK-3401**:\n- Cancelled bookings".into());
        let lines = ui.pending_submission_lines("").unwrap();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], "Answer:");
        assert_eq!(lines[2], "Implemented SK-3401:");
        assert_eq!(lines[3], "- Cancelled bookings");
        assert_eq!(lines.last().unwrap(), "");

        let explicit = ui.pending_submission_lines("done\n").unwrap();
        assert_eq!(explicit[1], "Submission:");
        assert_eq!(explicit[2], "done");
    }

    #[test]
    fn closing_thought_is_held_until_answer_and_not_printed_twice() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        ui.on_event(AgentEvent::MessageAdded {
            role: "assistant".into(),
            content: "Implemented **SK-3401**.".into(),
        });
        assert_eq!(
            ui.pending_thought.as_deref(),
            Some("Implemented **SK-3401**.")
        );
        // Submit command must keep pending_thought held for Answer:.
        ui.show_command("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT", None);
        assert_eq!(
            ui.pending_thought.as_deref(),
            Some("Implemented **SK-3401**.")
        );
        ui.show_pending_submission("");
        assert!(ui.pending_thought.is_none());
        assert!(ui.answer_shown);

        // Non-submit command flushes pending_thought immediately.
        ui.on_step(2, 0.01);
        ui.on_event(AgentEvent::MessageAdded {
            role: "assistant".into(),
            content: "Checking files".into(),
        });
        ui.show_command("ls -la", None);
        assert!(ui.pending_thought.is_none());
    }

    #[test]
    fn trivial_closing_reply_suppresses_answer_block() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        ui.last_assistant_thought = Some("Done.".into());
        assert!(ui.pending_submission_lines("").is_none());

        ui.last_assistant_thought = Some("Done".into());
        assert!(ui.pending_submission_lines("").is_none());

        // Non-empty explicit submission is still shown even if short.
        let explicit = ui.pending_submission_lines("Done.\n").unwrap();
        assert_eq!(explicit[1], "Submission:");
        assert_eq!(explicit[2], "Done.");

        // Real summaries still render as Answer:.
        ui.last_assistant_thought = Some("- Fixed `src/main.rs`.".into());
        let summary = ui.pending_submission_lines("").unwrap();
        assert_eq!(summary[1], "Answer:");
    }
}
