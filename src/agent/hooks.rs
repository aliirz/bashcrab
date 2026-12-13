//! UI-agnostic hooks so the agent core never depends on ratatui / stdin details.

use crate::agent::change_diff::{DiffReport, RenderOptions as DiffRenderOptions};
use crate::agent::display::{self, DisplayCaps};
use crate::agent::plain_controls::{self, CommandMarker};
use crate::agent::plain_theme::THEME;
use crate::agent::risk::RiskAssessment;
use crate::agent::slash::{
    finalize_interrupt_note, handle_slash_line, help_text, interpret_confirm_line,
    ConfirmLineDecision, SlashOutcome,
};
use crate::agent::InteractiveMode;
use async_trait::async_trait;
use std::collections::HashSet;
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
}

/// Display-only token metadata from one model response. Missing counts stay
/// missing; a provider-reported zero is preserved. The frontend must never
/// estimate usage or change billing from this projection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResponseMetadata {
    pub model: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl ResponseMetadata {
    pub fn from_response(model: &str, response: Option<&serde_json::Value>) -> Self {
        let usage = response.and_then(|response| response.get("usage"));
        let token = |keys: &[&str]| {
            let usage = usage?;
            keys.iter()
                .find_map(|key| usage.get(*key).and_then(serde_json::Value::as_u64))
        };
        Self {
            model: (!model.trim().is_empty()).then(|| model.to_string()),
            input_tokens: token(&["input_tokens", "prompt_tokens"]),
            output_tokens: token(&["output_tokens", "completion_tokens"]),
            total_tokens: token(&["total_tokens"]),
        }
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

    /// True only for a visible TTY frontend that can render transient command
    /// progress. Library and non-TTY UIs keep the default and avoid the stream.
    fn wants_live_output(&self) -> bool {
        false
    }

    fn on_step(&mut self, _next_call: u64, _cost: f64) {}
    /// Display metadata only; never compute or adjust billing in the frontend.
    fn on_reply_usage(&mut self, _cost: Option<f64>, _response: Option<&serde_json::Value>) {}
    fn on_run_error(&mut self, _status: &str, _steps: u64, _cost: f64) {}
    /// Submission is consumed by the environment; its answer is printed at the
    /// finish prompt or summary, not as a second command observation.
    fn on_submit_command(&mut self, _duration_ms: u64, _answer: &str) {}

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
    plain: bool,
}

impl Spinner {
    /// `plain` opts the transcript renderer into synchronized frame/erase
    /// controls and width-aware preview truncation. The Ledger's existing
    /// progress line keeps the old presentation.
    fn start(caps: DisplayCaps, label: &'static str, plain: bool) -> Option<Self> {
        if !caps.interactive {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let preview = Arc::new(std::sync::Mutex::new(None::<String>));
        let preview_thread = Arc::clone(&preview);
        let unicode = caps.unicode;
        let plain_thread = plain;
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
                if plain_thread {
                    let line = plain_controls::spinner_frame(
                        caps,
                        frame,
                        started.elapsed().as_secs_f64(),
                        label,
                        preview.as_deref(),
                        // The step-layout width has a 20-column minimum. A
                        // transient redraw must fit even in a narrower pane.
                        crossterm::terminal::size()
                            .ok()
                            .map(|(w, _)| usize::from(w))
                            .filter(|w| *w > 0)
                            .unwrap_or_else(display::terminal_width)
                            .saturating_sub(1)
                            .max(1),
                    );
                    let _ = write!(err, "{line}");
                } else {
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
                }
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
            plain,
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
            if self.plain {
                let _ = write!(err, "{}", plain_controls::spinner_erase());
            } else {
                let _ = write!(err, "\r\x1b[2K");
            }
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
    spinner: Option<Spinner>,
    change_snapshots: bool,
    show_submission: bool,
    model_name: String,
    model_picker: Option<Arc<dyn ModelPicker>>,
    selected_model: Option<String>,
    transcript: Option<super::plain_transcript::PlainTranscript>,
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
            spinner: None,
            change_snapshots: false,
            show_submission: true,
            model_name: String::new(),
            model_picker: None,
            selected_model: None,
            transcript: None,
        }
    }

    /// Only the standalone plain CLI owns the session transcript. Ledger uses
    /// PlainUi separately for progress between cards and line prompts.
    pub fn configure_transcript(
        &mut self,
        model: &str,
        cwd: Option<&std::path::Path>,
        output_path: Option<&std::path::Path>,
    ) {
        self.model_name = model.to_owned();
        self.transcript = Some(super::plain_transcript::PlainTranscript::new(
            cwd,
            output_path,
        ));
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
        match picker.pick_and_save().await {
            Ok(Some(name)) if !name.trim().is_empty() => {
                self.selected_model = Some(name.clone());
                self.model_name = name.clone();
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

    /// Resolve a real full-output location when the screen preview omits lines.
    /// Prefer an existing trajectory that already contains the bytes; otherwise
    /// write a private 0600 full-output file.
    fn full_output_location(&mut self, output: &str) -> Option<String> {
        if let Some(path) = &self.trajectory_path {
            if trajectory_contains_output(path, output) {
                return Some(path.display().to_string());
            }
        }
        let mut file = tempfile::Builder::new()
            .prefix("bashcrab-output-")
            .tempfile()
            .ok()?;
        use std::io::Write as _;
        file.write_all(output.as_bytes()).ok()?;
        file.flush().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600)).ok()?;
        }
        // This file is the advertised full-output location, so it must remain
        // readable after the run. It is only created when the screen truncated
        // output and no trajectory already held the bytes.
        let path = file.into_temp_path().keep().ok()?;
        Some(path.display().to_string())
    }

    /// Enable around-command worktree snapshots (only for interactive visible UIs).
    pub fn enable_change_snapshots(&mut self) {
        self.change_snapshots = true;
    }

    /// Show an answer before the user chooses whether to continue. Do not print
    /// it a second time when the same step later emits RunFinished.
    pub fn show_pending_submission(&mut self, submission: &str) {
        self.stop_status();
        if self.show_submission && !submission.trim().is_empty() {
            let mut lines = vec![
                String::new(),
                display::paint(self.caps, THEME.bold, "Submission:"),
            ];
            lines.extend(
                submission
                    .trim_end()
                    .lines()
                    .map(display::sanitize_terminal_text),
            );
            self.print_lines(&lines);
            self.show_submission = false;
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
        let mut out = io::stdout().lock();
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
    }

    fn show_command(&mut self, command: &str, risk: Option<&RiskAssessment>) {
        self.stop_status();
        if !self.shown_commands.contains(command) {
            let lines = if self.transcript.is_some() {
                plain_controls::command_lines(command, self.caps, CommandMarker::Execution)
            } else {
                // Ledger/PlainUi without the plain transcript keeps its old line.
                display::command_lines(command, self.caps)
            };
            self.print_lines(&lines);
        }
        if let Some(risk) = risk {
            self.show_risk(risk);
        }
    }

    fn show_risk(&mut self, risk: &RiskAssessment) {
        if !risk.kinds.is_empty() && !self.risk_shown {
            self.risk_shown = true;
            self.print_lines(&[display::risk_line(&risk.summary, self.caps)]);
        }
    }

    /// Approval preview receives the real action strings, never a re-parsed
    /// delimiter-joined display. Each distinct command is rendered once.
    pub(crate) fn remember_approval_preview(&mut self, commands: &[String]) {
        self.shown_commands.extend(commands.iter().cloned());
    }

    fn show_approval_commands(&mut self, commands: &[String], risk: &RiskAssessment) {
        for command in commands {
            let lines = if self.transcript.is_some() {
                // The complete literal action is repeated immediately above the
                // approval wording, never hidden by a previous step.
                plain_controls::command_lines(command, self.caps, CommandMarker::Approval)
            } else {
                display::command_lines(command, self.caps)
            };
            self.print_lines(&lines);
            self.shown_commands.insert(command.clone());
        }
        self.show_risk(risk);
    }

    fn read_line(&mut self, history: bool) -> Option<String> {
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
    fn wants_live_output(&self) -> bool {
        self.caps.interactive && self.spinner.is_some()
    }

    fn on_step(&mut self, next_call: u64, cost: f64) {
        self.stop_status();
        self.n_calls = next_call;
        self.cost = cost;
        self.show_submission = true;
        self.shown_commands.clear();
        self.risk_shown = false;
        if let Some(transcript) = &mut self.transcript {
            transcript.reply_cost = None;
            transcript.reply_metadata = None;
            return; // The header is printed when the reply and its actual cost arrive.
        }
        let elapsed = self.run_started.elapsed().as_secs();
        let width = display::terminal_width();
        self.print_lines(&[
            String::new(),
            display::step_header(next_call, cost, elapsed, width, self.caps),
        ]);
    }

    fn on_submit_command(&mut self, duration_ms: u64, answer: &str) {
        if self.transcript.is_some() {
            self.stop_status();
            let meta = display::OutputMeta {
                returncode: 0,
                duration_ms,
                timed_out: false,
                lines: answer.lines().count(),
            };
            self.print_lines(&[format!(
                "{} {}",
                display::output_header(meta, self.caps),
                display::paint(self.caps, THEME.muted, "in submission")
            )]);
        }
    }

    fn on_reply_usage(&mut self, cost: Option<f64>, response: Option<&serde_json::Value>) {
        if let Some(t) = &mut self.transcript {
            t.reply_cost = cost;
            t.reply_metadata = Some(ResponseMetadata::from_response(&self.model_name, response));
        }
    }

    fn on_run_error(&mut self, status: &str, steps: u64, cost: f64) {
        self.stop_status();
        if let Some(t) = &self.transcript {
            self.print_lines(&t.finish(
                status,
                steps,
                cost,
                self.run_started.elapsed().as_secs(),
                self.trajectory_path.as_deref(),
                self.caps,
            ));
        }
    }

    fn input_error(&self) -> Option<&str> {
        self.input_error
    }

    fn on_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { task } => {
                self.stop_status();
                self.run_started = Instant::now();
                self.n_calls = 0;
                self.cost = 0.0;
                self.shown_commands.clear();
                self.risk_shown = false;
                if let Some(t) = &mut self.transcript {
                    let lines = t.begin(&self.model_name, self.mode.as_str(), &task, self.caps);
                    self.print_lines(&lines);
                    return;
                }
                self.print_lines(&[format!(
                    "{} {task}",
                    display::paint(self.caps, THEME.muted, "task:")
                )]);
            }
            AgentEvent::QueryStarted { step, cost } => {
                self.stop_status();
                self.n_calls = step;
                self.cost = cost;
                self.spinner = Spinner::start(self.caps, "thinking", self.transcript.is_some());
            }
            AgentEvent::MessageAdded { role, content } => {
                self.stop_status();
                if let Some(t) = &mut self.transcript {
                    // Initial system + templated instance are saved unchanged, but are
                    // not user-visible replies. RunStarted supplies the real task.
                    if !t.started {
                        return;
                    }
                    let lines = plain_message_lines(t, &role, &content, self.n_calls, self.caps);
                    if !lines.is_empty() {
                        self.print_lines(&lines);
                    }
                    return;
                }
                match role.as_str() {
                    // The structured action list renders commands once; the
                    // fence would otherwise duplicate them inside the thought.
                    "assistant" => {
                        let thought = content;
                        if !thought.is_empty() {
                            self.print_lines(&display::thought_lines(&thought, self.caps));
                        }
                    }
                    // Observations are rendered once by CommandFinished, never
                    // as raw JSON here.
                    "tool" | "exit" => {}
                    _ => {
                        let text = display::sanitize_terminal_text(&content);
                        let text = text.trim_end();
                        if !text.is_empty() {
                            let role = display::sanitize_terminal_text(&role).replace('\n', "?");
                            let mut lines =
                                vec![String::new(), display::role_label(&role, self.caps)];
                            if role == "system" {
                                lines.extend(
                                    text.lines()
                                        .map(|line| display::paint(self.caps, THEME.muted, line)),
                                );
                            } else {
                                lines.extend(text.lines().map(str::to_string));
                            }
                            self.print_lines(&lines);
                        }
                    }
                }
            }
            AgentEvent::CommandExecuting { command, risk } => {
                self.show_command(&command, Some(&risk));
                // Long-running commands get the same transient status line as a
                // model wait; CommandFinished erases it.
                self.spinner = Spinner::start(self.caps, "running", self.transcript.is_some());
            }
            AgentEvent::CommandOutputLine { line, .. } => {
                if let Some(spinner) = &self.spinner {
                    let line = display::sanitize_terminal_text(&line).replace(['\n', '\r'], " ");
                    if !line.trim().is_empty() {
                        spinner.set_preview(line.trim_end());
                    }
                }
            }
            AgentEvent::CommandFinished {
                returncode,
                output,
                duration_ms,
                timed_out,
                ..
            } => {
                self.stop_status();
                let lines = output.lines().count();
                let meta = display::OutputMeta {
                    returncode,
                    duration_ms,
                    timed_out,
                    lines,
                };
                if self.transcript.is_some() {
                    // Resolve the location only when the renderer actually
                    // omits lines. Restored diff headers can make every raw
                    // line visible even when the raw output exceeds the tail.
                    let caps = self.caps;
                    let interactive = caps.interactive;
                    let trajectory_path = self.trajectory_path.clone();
                    let mut location = |_omitted: usize| {
                        if interactive {
                            self.full_output_location(&output)
                                .map(super::plain_diff::OmissionLocation::FullOutput)
                        } else {
                            // A pipe has not saved this observation yet, so the
                            // trajectory is a future location, not a verified
                            // copy. Never create a duplicate temp file here.
                            trajectory_path.as_ref().map(|path| {
                                super::plain_diff::OmissionLocation::TrajectoryAfterStep(
                                    path.display().to_string(),
                                )
                            })
                        }
                    };
                    let lines = super::plain_diff::output(meta, &output, caps, &mut location)
                        .unwrap_or_else(|| {
                            super::plain_diff::output_lines(meta, &output, caps, &mut location)
                        });
                    self.print_lines(&lines);
                    return;
                }
                let location = if lines <= display::PREVIEW_HEAD + display::PREVIEW_TAIL {
                    None
                } else if self.caps.interactive {
                    self.full_output_location(&output)
                } else {
                    None
                };
                self.print_lines(&display::output_lines_with_location(
                    meta,
                    &output,
                    self.caps,
                    location.as_deref(),
                ));
            }
            AgentEvent::DiffAvailable { report, .. } => {
                self.stop_status();
                if !report.is_empty() {
                    let options = DiffRenderOptions {
                        color: self.caps.color,
                        ascii: !self.caps.unicode,
                        max_lines_per_file: 40,
                    };
                    let rendered = report.render(&options);
                    if !rendered.trim().is_empty() {
                        let lines: Vec<String> = rendered.lines().map(str::to_string).collect();
                        self.print_lines(&lines);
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
                let elapsed = self.run_started.elapsed().as_secs();
                let path = self
                    .trajectory_path
                    .as_ref()
                    .map(|p| p.display().to_string());
                let mut lines = Vec::new();
                self.show_pending_submission(&submission);
                if let Some(t) = &self.transcript {
                    self.print_lines(&t.finish(
                        &exit_status,
                        steps,
                        cost,
                        elapsed,
                        self.trajectory_path.as_deref(),
                        self.caps,
                    ));
                    return;
                }
                lines.push(String::new());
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
        // Yolo (or `-y`): execute without prompting. Non-TTY still prompts when
        // mode is confirm so piped stdin tests work; EOF → Quit.
        if self.yolo || self.mode == InteractiveMode::Yolo {
            // Destructive gate still applies in Ledger; PlainUi yolo skips typed-y
            // (batch/CI). Ledger keeps typed-y on top for TUI.
            return ConfirmDecision::Run;
        }

        let plain = self.transcript.is_some();
        // The plain transcript first shows the proposed batch, then repeats the
        // complete literal commands immediately above every approval prompt.
        // Legacy PlainUi/Ledger keeps its old once-before-the-loop preview.
        if plain {
            for command in commands {
                self.show_command(command, None);
            }
        } else {
            self.show_approval_commands(commands, risk);
        }

        loop {
            if plain {
                // Re-render the commands on every prompt so help or `/model`
                // redraws cannot leave an approval without its pending actions.
                self.show_approval_commands(commands, risk);
                print!(
                    "{}",
                    plain_controls::approval_prompt(self.caps, commands.len(), risk)
                );
            } else if risk.requires_typed_confirm {
                // bashcrab extra on top of mini: typed `y` for destructive.
                print!(
                    "{} {}\n{} ",
                    display::paint(
                        self.caps,
                        THEME.approval_warning,
                        "Execute destructive action?"
                    ),
                    display::paint(
                        self.caps,
                        THEME.risk,
                        &format!("[destructive: {} — type y to confirm]", risk.summary)
                    ),
                    display::paint(self.caps, THEME.approval_warning, ">")
                );
            } else {
                // D064/D065 — mini InteractiveAgent confirm wording, coloured.
                print!(
                    "{} {} {} or {} to show available commands\n{} ",
                    display::paint(
                        self.caps,
                        THEME.approval_warning,
                        &format!("Execute {} action(s)?", commands.len())
                    ),
                    display::paint(self.caps, THEME.green, "Enter to confirm,"),
                    display::paint(self.caps, THEME.red, "type comment to reject,"),
                    display::paint(self.caps, THEME.approval_help, "/h"),
                    display::paint(self.caps, THEME.approval_warning, ">")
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
        println!(
            "Limits exceeded. Limits: {step_limit} steps, ${cost_limit:?}.\n\
             Current spend: {steps} steps, ${cost:.2}."
        );
        print!("New step limit: ");
        let _ = io::stdout().flush();
        let Some(step_line) = self.read_line(false) else {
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
        print!("New cost limit: ");
        let _ = io::stdout().flush();
        let Some(cost_line) = self.read_line(false) else {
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

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision {
        // mini `_check_for_new_task_or_submit` with slash handling.
        self.show_pending_submission(submission);
        loop {
            // D060
            print!("Agent wants to finish. Type new task or Enter to quit (/h for commands)\n> ");
            let _ = io::stdout().flush();
            let Some(raw) = self.read_line(true) else {
                return ConfirmDecision::Quit;
            };
            match handle_slash_line(self.mode, &raw) {
                SlashOutcome::Help => {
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
        self.model_name = name.to_string();
    }
}

fn plain_message_lines(
    transcript: &mut super::plain_transcript::PlainTranscript,
    role: &str,
    content: &str,
    step: u64,
    caps: DisplayCaps,
) -> Vec<String> {
    if matches!(role, "tool" | "exit") {
        return Vec::new();
    }

    // A format error is a user-role message carrying the failed reply's usage.
    // Take it exactly once: the assistant path spends it on its own step, and
    // the non-assistant path prints the same metadata as a separate header.
    let reply_cost = transcript.reply_cost.take();
    let reply_metadata = transcript.reply_metadata.take();
    if role == "assistant" {
        return super::plain_transcript::step(
            step,
            reply_cost,
            reply_metadata.as_ref(),
            content,
            caps,
        );
    }

    let has_reply_metadata = reply_cost.is_some() || reply_metadata.is_some();
    let mut lines = if has_reply_metadata {
        super::plain_transcript::step(step, reply_cost, reply_metadata.as_ref(), "", caps)
    } else {
        Vec::new()
    };
    let text = display::sanitize_terminal_text(content);
    let text = text.trim_end();
    if !text.is_empty() {
        if lines.is_empty() {
            lines.push(String::new());
        }
        let role = display::sanitize_terminal_text(role).replace('\n', "?");
        lines.push(display::role_label(&role, caps));
        if role == "system" {
            lines.extend(
                text.lines()
                    .map(|line| display::paint(caps, THEME.muted, line)),
            );
        } else {
            lines.extend(text.lines().map(str::to_string));
        }
    }
    lines
}

fn trajectory_contains_output(path: &std::path::Path, output: &str) -> bool {
    // Never read a device, FIFO, or large previous run to locate a preview.
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 4 * 1024 * 1024) {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return text.contains(output);
    };
    fn walk(value: &serde_json::Value, needle: &str) -> bool {
        match value {
            serde_json::Value::String(text) => text.contains(needle),
            serde_json::Value::Array(items) => items.iter().any(|item| walk(item, needle)),
            serde_json::Value::Object(object) => object.values().any(|item| walk(item, needle)),
            _ => false,
        }
    }
    walk(&value, output)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn hostile_format_error_sample(caps: DisplayCaps) -> String {
        let mut transcript = super::super::plain_transcript::PlainTranscript::new(None, None);
        transcript.started = true;
        transcript.reply_cost = Some(0.0003);
        transcript.reply_metadata = Some(ResponseMetadata {
            model: Some("synthetic/plain".into()),
            input_tokens: Some(12),
            output_tokens: Some(34),
            total_tokens: Some(46),
        });
        plain_message_lines(
            &mut transcript,
            "us\x1b[31mer\nname",
            "**format** `feedback`\nsafe \x1b]0;title\x07 \u{202e}rtl",
            1,
            caps,
        )
        .join("\n")
    }

    #[test]
    fn non_assistant_format_error_color_snapshot() {
        insta::assert_snapshot!(
            "plain_non_assistant_format_error_ansi",
            hostile_format_error_sample(DisplayCaps::ansi())
        );
    }

    #[test]
    fn non_assistant_format_error_no_color_snapshot() {
        insta::assert_snapshot!(
            "plain_non_assistant_format_error_no_color",
            hostile_format_error_sample(DisplayCaps::plain())
        );
    }

    #[test]
    fn non_assistant_messages_sanitize_content_and_role_name() {
        let mut transcript = super::super::plain_transcript::PlainTranscript::new(None, None);
        transcript.started = true;
        let lines = plain_message_lines(
            &mut transcript,
            "us\x1b[31mer\nname",
            "safe \x1b[31mred\x1b[0m \u{202e}rtl \x07bell",
            1,
            DisplayCaps::plain(),
        );
        let text = lines.join("\n");
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(!text.contains('\u{202e}'), "{text:?}");
        assert!(!text.contains('\x07'), "{text:?}");
        assert!(text.contains("User?name:"), "{text:?}");
        assert!(text.contains("safe red ?rtl ?bell"), "{text:?}");
    }

    #[test]
    fn format_error_pending_usage_renders_once_without_assistant_markdown() {
        let mut transcript = super::super::plain_transcript::PlainTranscript::new(None, None);
        transcript.started = true;
        transcript.reply_cost = Some(0.0003);
        transcript.reply_metadata = Some(ResponseMetadata {
            model: Some("synthetic/plain".into()),
            input_tokens: Some(12),
            output_tokens: Some(34),
            total_tokens: Some(46),
        });
        let feedback = "**format** `feedback`";
        let first = plain_message_lines(&mut transcript, "user", feedback, 1, DisplayCaps::ansi());
        let rendered = first.join("\n");
        assert!(rendered.contains("step 1"), "{rendered:?}");
        assert!(rendered.contains("$0.0003"), "{rendered:?}");
        assert!(rendered.contains("synthetic/plain"), "{rendered:?}");
        assert!(rendered.contains("12 in · 34 out tokens"), "{rendered:?}");
        assert!(rendered.contains(feedback), "{rendered:?}");
        assert!(!rendered.contains("\x1b[1mformat"), "{rendered:?}");
        assert!(!rendered.contains("\x1b[36mfeedback"), "{rendered:?}");
        assert_eq!(transcript.reply_cost, None);
        assert_eq!(transcript.reply_metadata, None);

        let later = plain_message_lines(
            &mut transcript,
            "user",
            "later feedback",
            2,
            DisplayCaps::ansi(),
        );
        let later = later.join("\n");
        assert!(!later.contains("step 2"), "{later:?}");
        assert!(!later.contains("synthetic/plain"), "{later:?}");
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
    fn full_output_points_at_trajectory_only_when_the_bytes_are_there() {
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
        assert_eq!(
            ui.full_output_location(output.trim_end()),
            Some(trajectory.display().to_string())
        );

        let other = "not saved anywhere\n";
        let location = ui.full_output_location(other).unwrap();
        assert_ne!(location, trajectory.display().to_string());
        assert!(std::path::Path::new(&location).exists());
        std::fs::remove_file(location).unwrap();
    }
}

#[cfg(test)]
mod response_metadata_tests {
    use super::ResponseMetadata;
    use serde_json::json;

    #[test]
    fn response_metadata_accepts_chat_and_responses_usage_aliases() {
        let chat = json!({"usage": {
            "prompt_tokens": 12,
            "completion_tokens": 34,
            "total_tokens": 46
        }});
        let metadata = ResponseMetadata::from_response("synthetic/plain", Some(&chat));
        assert_eq!(metadata.model.as_deref(), Some("synthetic/plain"));
        assert_eq!(metadata.input_tokens, Some(12));
        assert_eq!(metadata.output_tokens, Some(34));
        assert_eq!(metadata.total_tokens, Some(46));

        let responses = json!({"usage": {
            "input_tokens": 1,
            "output_tokens": 2,
            "total_tokens": 3
        }});
        let metadata = ResponseMetadata::from_response("synthetic/plain", Some(&responses));
        assert_eq!(metadata.input_tokens, Some(1));
        assert_eq!(metadata.output_tokens, Some(2));
        assert_eq!(metadata.total_tokens, Some(3));
    }

    #[test]
    fn response_metadata_preserves_zero_and_missing_counts() {
        let zero = json!({"usage": {"input_tokens": 0, "output_tokens": 0}});
        let metadata = ResponseMetadata::from_response("model", Some(&zero));
        assert_eq!(metadata.input_tokens, Some(0));
        assert_eq!(metadata.output_tokens, Some(0));
        assert_eq!(metadata.total_tokens, None);

        let missing = json!({"usage": {"total_tokens": null}});
        let metadata = ResponseMetadata::from_response("model", Some(&missing));
        assert_eq!(metadata.input_tokens, None);
        assert_eq!(metadata.output_tokens, None);
        assert_eq!(metadata.total_tokens, None);
        assert_eq!(
            ResponseMetadata::from_response("model", None),
            ResponseMetadata {
                model: Some("model".into()),
                ..ResponseMetadata::default()
            }
        );
    }
}
