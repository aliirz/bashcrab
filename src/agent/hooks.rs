//! UI-agnostic hooks so the agent core never depends on ratatui / stdin details.

use crate::agent::risk::RiskAssessment;
use crate::agent::InteractiveMode;
use async_trait::async_trait;
use std::io::{self, Write};

/// Decision from the UI when a command is pending confirmation.
#[derive(Debug, Clone)]
pub enum ConfirmDecision {
    Run,
    /// Run this command and switch to YOLO for the rest of the run (Shift-Y).
    RunAndYolo,
    Edit(String),
    Reject(String),
    Instruct(String),
    Quit,
}

/// Decision when step/cost limits are hit.
#[derive(Debug, Clone)]
pub enum LimitDecision {
    Raise { step_limit: u32, cost_limit: f64 },
    Stop,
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

    fn take_queued_instruction(&mut self) -> Option<String> {
        None
    }

    fn set_mode(&mut self, _mode: InteractiveMode) {}

    fn mode(&self) -> InteractiveMode {
        InteractiveMode::Yolo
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
    stdout_is_tty: bool,
}

impl PlainUi {
    pub fn yolo() -> Self {
        Self {
            mode: InteractiveMode::Yolo,
            yolo: true,
            stdout_is_tty: false,
        }
    }

    pub fn confirm() -> Self {
        Self {
            mode: InteractiveMode::Confirm,
            yolo: false,
            stdout_is_tty: atty_stdin(),
        }
    }
}

fn atty_stdin() -> bool {
    std::io::IsTerminal::is_terminal(&io::stdin())
}

#[async_trait]
impl UiSink for PlainUi {
    fn on_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { task } => {
                println!("task: {task}");
            }
            AgentEvent::QueryStarted { step, cost } => {
                println!("\n── step {step} (${cost:.4}) ──");
            }
            AgentEvent::MessageAdded { role, content } => {
                if role == "assistant" {
                    println!("assistant:\n{content}");
                } else if role == "user" && content.starts_with('<') {
                    // observation — print compact
                    let preview: String = content.chars().take(500).collect();
                    println!("observation:\n{preview}");
                } else if role == "exit" {
                    println!("exit: {content}");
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
        if self.yolo || self.mode == InteractiveMode::Yolo {
            return ConfirmDecision::Run;
        }
        if !self.stdout_is_tty {
            return ConfirmDecision::Run;
        }

        loop {
            print!("Execute `{command}`");
            if risk.requires_typed_confirm {
                print!(" [destructive: {} — type y to confirm]", risk.summary);
            } else {
                print!("? [Enter/y/Yolo/edit/reject /h] ");
            }
            let _ = io::stdout().flush();
            let Some(line) = read_user_line_maybe_multiline() else {
                return ConfirmDecision::Quit;
            };
            let line = line.trim();
            if risk.requires_typed_confirm {
                return if line == "y" || line == "Y" {
                    ConfirmDecision::Run
                } else if line == "Yolo" || line == "YOLO" {
                    ConfirmDecision::RunAndYolo
                } else if line.is_empty() {
                    ConfirmDecision::Reject("destructive command not confirmed".into())
                } else {
                    ConfirmDecision::Reject(line.into())
                };
            }
            match line {
                "" | "y" | "Y" | "/y" => return ConfirmDecision::Run,
                "Yolo" | "YOLO" | "shift-y" => return ConfirmDecision::RunAndYolo,
                "/u" => {
                    self.set_mode(InteractiveMode::Human);
                    return ConfirmDecision::Reject(
                        "Commands not executed. Switching to human mode".into(),
                    );
                }
                "/c" => {
                    self.set_mode(InteractiveMode::Confirm);
                    return ConfirmDecision::Run;
                }
                "/h" => {
                    println!(
                        "Current mode: {}\n/y confirm · /c confirm · /u human · /m multiline",
                        self.mode.as_str().to_lowercase()
                    );
                    continue;
                }
                "q" => return ConfirmDecision::Quit,
                other if other.starts_with("e ") => {
                    return ConfirmDecision::Edit(other[2..].to_string());
                }
                other if !other.is_empty() => return ConfirmDecision::Reject(other.into()),
                _ => return ConfirmDecision::Run,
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
        if !self.stdout_is_tty || self.yolo {
            return LimitDecision::Stop;
        }
        println!(
            "Limits exceeded. Limits: {step_limit} steps, ${cost_limit}. Current: {steps} steps, ${cost:.2}."
        );
        print!("New step limit (or empty to stop): ");
        let _ = io::stdout().flush();
        let mut step_line = String::new();
        if io::stdin().read_line(&mut step_line).is_err() {
            return LimitDecision::Stop;
        }
        let step_line = step_line.trim();
        if step_line.is_empty() || step_line == "q" {
            return LimitDecision::Stop;
        }
        print!("New cost limit: ");
        let _ = io::stdout().flush();
        let mut cost_line = String::new();
        if io::stdin().read_line(&mut cost_line).is_err() {
            return LimitDecision::Stop;
        }
        let new_steps: u32 = step_line.parse().unwrap_or(step_limit);
        let new_cost: f64 = cost_line.trim().parse().unwrap_or(cost_limit);
        LimitDecision::Raise {
            step_limit: new_steps,
            cost_limit: new_cost,
        }
    }

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision {
        if self.yolo || !self.stdout_is_tty {
            return ConfirmDecision::Run;
        }
        println!("Agent wants to finish.\n{submission}");
        print!("New task (Enter to quit): ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            return ConfirmDecision::Quit;
        }
        let line = line.trim();
        if line.is_empty() {
            ConfirmDecision::Quit
        } else {
            ConfirmDecision::Instruct(line.into())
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
        if !self.stdout_is_tty {
            return HumanCommandResult::Quit;
        }
        loop {
            print!("human> ");
            let _ = io::stdout().flush();
            let line = match read_user_line_maybe_multiline() {
                None => return HumanCommandResult::Quit,
                Some(l) => l,
            };
            let line = line.trim();
            match line {
                "" => continue,
                "/q" | "q" => return HumanCommandResult::Quit,
                "/y" => {
                    println!("Switched to yolo mode.");
                    self.set_mode(InteractiveMode::Yolo);
                    return HumanCommandResult::SwitchMode(InteractiveMode::Yolo);
                }
                "/c" => {
                    println!("Switched to confirm mode.");
                    self.set_mode(InteractiveMode::Confirm);
                    return HumanCommandResult::SwitchMode(InteractiveMode::Confirm);
                }
                "/u" => {
                    println!("Already in human mode.");
                    continue;
                }
                "/h" => {
                    println!(
                        "Current mode: human\n\
                         /y yolo · /c confirm · /u human · /m multiline · /q quit"
                    );
                    continue;
                }
                other => return HumanCommandResult::Command(other.to_string()),
            }
        }
    }

    async fn prompt_interrupt_comment(&mut self) -> String {
        if !self.stdout_is_tty {
            return String::new();
        }
        println!("Interrupted. Type a comment/command (/h for commands, /m multiline)");
        print!("> ");
        let _ = io::stdout().flush();
        read_user_line_maybe_multiline().unwrap_or_default()
    }
}

fn read_user_line_maybe_multiline() -> Option<String> {
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return None;
    }
    let trimmed = line.trim();
    if trimmed == "/m" {
        println!("multiline (empty line to finish):");
        let mut lines = Vec::new();
        loop {
            let mut l = String::new();
            if io::stdin().read_line(&mut l).is_err() {
                break;
            }
            if l.trim().is_empty() {
                break;
            }
            lines.push(l.trim_end_matches(['\r', '\n']).to_string());
        }
        return Some(lines.join("\n"));
    }
    Some(trimmed.to_string())
}
