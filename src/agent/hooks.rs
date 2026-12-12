//! UI-agnostic hooks so the agent core never depends on ratatui / stdin details.

use crate::agent::risk::RiskAssessment;
use crate::agent::slash::{
    finalize_interrupt_note, handle_slash_line, help_text, interpret_confirm_line,
    ConfirmLineDecision, SlashOutcome,
};
use crate::agent::InteractiveMode;
use async_trait::async_trait;
use std::io::{self, Write};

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

/// Plain line-oriented UI for `bashcrab run` and `--no-tui`.
pub struct PlainUi {
    pub mode: InteractiveMode,
    pub yolo: bool,
    stdin_is_tty: bool,
    n_calls: u64,
    cost: f64,
    input_error: Option<&'static str>,
}

impl PlainUi {
    pub fn yolo() -> Self {
        Self {
            mode: InteractiveMode::Yolo,
            yolo: true,
            stdin_is_tty: atty_stdin(),
            n_calls: 0,
            cost: 0.0,
            input_error: None,
        }
    }

    pub fn confirm() -> Self {
        Self {
            mode: InteractiveMode::Confirm,
            yolo: false,
            stdin_is_tty: atty_stdin(),
            n_calls: 0,
            cost: 0.0,
            input_error: None,
        }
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

    fn steps_so_far(&self) -> u64 {
        self.n_calls
    }

    fn cost_so_far(&self) -> f64 {
        self.cost
    }
}

fn atty_stdin() -> bool {
    std::io::IsTerminal::is_terminal(&io::stdin())
}

#[async_trait]
impl UiSink for PlainUi {
    fn on_step(&mut self, _: u64, _: f64) {
        eprintln!("{STEP_RULE}");
    }
    fn input_error(&self) -> Option<&str> {
        self.input_error
    }

    fn on_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { task } => {
                println!("task: {task}");
            }
            AgentEvent::QueryStarted { step, cost } => {
                self.n_calls = step;
                self.cost = cost;
                // Spinner-equivalent status line (D051).
                eprintln!("Waiting for the LM to respond...");
            }
            AgentEvent::MessageAdded { role, content } => {
                if role == "assistant" {
                    // D325: match mini InteractiveAgent header branding.
                    println!(
                        "\nmini-swe-agent (step {}, ${:.2}):\n{}",
                        self.steps_so_far(),
                        self.cost_so_far(),
                        content
                    );
                } else if role == "exit" {
                    println!("exit: {content}");
                } else {
                    // D326
                    let cap = {
                        let mut c = role.chars();
                        match c.next() {
                            None => String::new(),
                            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                        }
                    };
                    println!("\n{cap}:\n{content}");
                }
            }
            AgentEvent::CommandExecuting { command, risk } => {
                println!("$ {command}");
                if !risk.kinds.is_empty() {
                    println!("  risk: {}", risk.summary);
                }
            }
            AgentEvent::CommandFinished {
                returncode,
                output,
                duration_ms,
                timed_out,
                ..
            } => {
                let badge = if timed_out {
                    "⏱ timeout".to_string()
                } else if returncode == 0 {
                    "✓".to_string()
                } else {
                    format!("✗ {returncode}")
                };
                println!("{badge} ({duration_ms}ms)");
                if !output.is_empty() {
                    let lines: Vec<&str> = output.lines().collect();
                    for line in lines.iter().take(20) {
                        println!("  {line}");
                    }
                    if lines.len() > 20 {
                        println!("  … ({} more lines)", lines.len() - 20);
                    }
                }
            }
            AgentEvent::RunFinished {
                exit_status,
                steps,
                cost,
                ..
            } => {
                println!("\nfinished: {exit_status} — {steps} steps, ${cost:.4}");
            }
        }
    }

    async fn confirm_command(
        &mut self,
        _thought: &str,
        command: &str,
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        // Yolo (or `-y`): execute without prompting. Non-TTY still prompts when
        // mode is confirm so piped stdin tests work; EOF → Quit.
        if self.yolo || self.mode == InteractiveMode::Yolo {
            // Destructive gate still applies in Ledger; PlainUi yolo skips typed-y
            // (batch/CI). Ledger keeps typed-y on top for TUI.
            return ConfirmDecision::Run;
        }

        loop {
            if risk.requires_typed_confirm {
                // bashcrab extra on top of mini: typed `y` for destructive.
                print!(
                    "Execute `{command}` [destructive: {} — type y to confirm] ",
                    risk.summary
                );
            } else {
                // D064/D065 — mini InteractiveAgent confirm wording.
                print!(
                    "Execute 1 action(s)? Enter to confirm, type comment to reject, or /h to show available commands\n> "
                );
                let _ = command; // command shown via prior CommandExecuting event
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
        let _ = submission;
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
