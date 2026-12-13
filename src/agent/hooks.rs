//! UI-agnostic hooks so the agent core never depends on ratatui / stdin details.

use crate::agent::change_diff::{DiffReport, RenderOptions as DiffRenderOptions};
use crate::agent::display::{self, DisplayCaps};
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
}

/// Shared handle type used by interactive agent wrappers.
pub type UiHandle = Box<dyn UiSink>;

/// A single transient status line on stderr. It is erased before any permanent
/// transcript output, so scrollback never accumulates "waiting" lines.
struct Spinner {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Spinner {
    fn start(caps: DisplayCaps, label: &'static str) -> Option<Self> {
        if !caps.interactive {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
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
                let mut err = io::stderr().lock();
                // Erase the previous frame, then draw the current one.
                let _ = write!(
                    err,
                    "\r\x1b[2K{} {} · {:.1} s",
                    frames[frame % frames.len()],
                    label,
                    started.elapsed().as_secs_f64()
                );
                let _ = err.flush();
                drop(err);
                frame += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Some(Self {
            stop,
            handle: Some(handle),
        })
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
    shown_outputs: HashSet<(String, String, i32, bool)>,
    risk_shown: bool,
    trajectory_path: Option<PathBuf>,
    spinner: Option<Spinner>,
    change_snapshots: bool,
    show_submission: bool,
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
            shown_outputs: HashSet::new(),
            risk_shown: false,
            trajectory_path: None,
            spinner: None,
            change_snapshots: false,
            show_submission: true,
        }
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
            let mut lines = vec![String::new(), display::paint(self.caps, "1", "Submission:")];
            lines.extend(submission.trim_end().lines().map(str::to_string));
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
        if self.shown_commands.insert(command.to_string()) {
            self.print_lines(&display::command_lines(command, self.caps));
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
    fn show_approval_commands(&mut self, commands: &[String], risk: &RiskAssessment) {
        for command in commands {
            self.show_command(command, None);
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
    fn on_step(&mut self, next_call: u64, cost: f64) {
        self.stop_status();
        self.n_calls = next_call;
        self.cost = cost;
        self.show_submission = true;
        self.shown_commands.clear();
        self.shown_outputs.clear();
        self.risk_shown = false;
        let elapsed = self.run_started.elapsed().as_secs();
        let width = display::terminal_width();
        self.print_lines(&[
            String::new(),
            display::step_header(next_call, cost, elapsed, width, self.caps),
        ]);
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
                self.shown_outputs.clear();
                self.risk_shown = false;
                self.print_lines(&[format!(
                    "{} {task}",
                    display::paint(self.caps, "2", "task:")
                )]);
            }
            AgentEvent::QueryStarted { step, cost } => {
                self.stop_status();
                self.n_calls = step;
                self.cost = cost;
                self.spinner = Spinner::start(self.caps, "thinking");
            }
            AgentEvent::MessageAdded { role, content } => {
                self.stop_status();
                match role.as_str() {
                    // The structured action list renders commands once; the
                    // fence would otherwise duplicate them inside the thought.
                    "assistant" => {
                        let thought = display::assistant_text(&content);
                        if !thought.is_empty() {
                            self.print_lines(&display::thought_lines(&thought, self.caps));
                        }
                    }
                    // Observations are rendered once by CommandFinished, never
                    // as raw JSON here.
                    "tool" | "exit" => {}
                    _ => {
                        let text = content.trim_end();
                        if !text.is_empty() {
                            let mut lines =
                                vec![String::new(), display::role_label(&role, self.caps)];
                            if role == "system" {
                                lines.extend(
                                    text.lines()
                                        .map(|line| display::paint(self.caps, "2", line)),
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
                self.spinner = Spinner::start(self.caps, "running");
            }
            AgentEvent::CommandFinished {
                command,
                returncode,
                output,
                duration_ms,
                timed_out,
            } => {
                self.stop_status();
                // Duplicate identical actions in one batch execute twice but
                // read as one transcript entry; the trajectory still has both.
                if !self
                    .shown_outputs
                    .insert((command, output.clone(), returncode, timed_out))
                {
                    return;
                }
                let lines = output.lines().count();
                let meta = display::OutputMeta {
                    returncode,
                    duration_ms,
                    timed_out,
                    lines,
                };
                self.print_lines(&display::output_lines(meta, &output, self.caps));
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
        self.change_snapshots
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
                    display::paint(self.caps, "1;33", "Execute 1 action(s)?"),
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

    #[test]
    fn change_snapshots_are_opt_in_for_visible_interactive_uis() {
        let mut ui = PlainUi::with_caps(InteractiveMode::Yolo, DisplayCaps::plain());
        assert!(
            !ui.supports_change_snapshots(),
            "library/benchmark PlainUi must not snapshot by default"
        );
        ui.enable_change_snapshots();
        assert!(ui.supports_change_snapshots());
    }
}
