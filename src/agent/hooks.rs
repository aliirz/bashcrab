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

/// Keys that are likely leftover from a prior confirm prompt — ignore as new-task text.
fn is_confirm_debounce_token(s: &str) -> bool {
    matches!(s, "y" | "Y" | "Yolo" | "YOLO" | "r" | "q")
}

/// `r` / `r note` / `reject note` → reject note without the key prefix.
fn strip_reject_prefix(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "r" || lower == "reject" {
        return Some(String::new());
    }
    if let Some(rest) = lower
        .strip_prefix("r ")
        .or_else(|| lower.strip_prefix("reject "))
    {
        // Map back to original casing slice by length of matched prefix on lower.
        let prefix_len = trimmed.len() - rest.len();
        return Some(trimmed[prefix_len..].trim().to_string());
    }
    None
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
                    if content.is_empty() {
                        println!("assistant: (empty content)");
                    } else {
                        println!("assistant:\n{content}");
                    }
                } else if role == "user" {
                    let is_format = content.contains("Format error")
                        || content.contains("Tool call error")
                        || content.contains("exactly 1 action")
                        || content.contains("No tool calls found")
                        || content.contains("output token limit");
                    if is_format {
                        println!("format-error:\n{content}");
                    } else if content.starts_with('<') {
                        let preview: String = content.chars().take(500).collect();
                        println!("observation:\n{preview}");
                    } else if !content.is_empty() {
                        println!("user:\n{content}");
                    }
                } else if role == "exit" {
                    // Avoid printing a blank `exit:` line when content is empty.
                    if !content.is_empty() {
                        println!("exit: {content}");
                    }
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
        // G04: never silently YOLO in confirm mode without a TTY.
        if !self.stdout_is_tty {
            eprintln!(
                "error: refusing to run unconfirmed commands without a TTY; pass --yolo (-y)"
            );
            return ConfirmDecision::Quit;
        }

        print!("Execute `{command}`");
        if risk.requires_typed_confirm {
            print!(
                " [destructive: {} — type y to confirm; Enter rejects]",
                risk.summary
            );
        } else {
            print!("? [Enter/y=run, Yolo, e <cmd>=edit, r [note]=reject, q=quit] ");
        }
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            return ConfirmDecision::Quit;
        }
        let line = line.trim();
        if risk.requires_typed_confirm {
            return if line == "y" || line == "Y" {
                ConfirmDecision::Run
            } else if line == "Yolo" || line == "YOLO" {
                ConfirmDecision::RunAndYolo
            } else if line.is_empty() {
                ConfirmDecision::Reject(
                    "destructive command not confirmed (Enter rejects; type y to run)".into(),
                )
            } else if let Some(note) = strip_reject_prefix(line) {
                ConfirmDecision::Reject(note)
            } else {
                ConfirmDecision::Reject(line.into())
            };
        }
        match line {
            "" | "y" | "Y" => ConfirmDecision::Run,
            "Yolo" | "YOLO" | "shift-y" => ConfirmDecision::RunAndYolo,
            "q" => ConfirmDecision::Quit,
            other if other.starts_with("e ") => {
                ConfirmDecision::Edit(other[2..].trim().to_string())
            }
            other if strip_reject_prefix(other).is_some() => {
                ConfirmDecision::Reject(strip_reject_prefix(other).unwrap())
            }
            other if !other.is_empty() => ConfirmDecision::Reject(other.into()),
            _ => ConfirmDecision::Run,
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
        print!("New task (Enter to quit; leftover y/r/q ignored): ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            return ConfirmDecision::Quit;
        }
        let line = line.trim();
        // Debounce: a lone confirm-key leftover must not restart the agent as task "y".
        if line.is_empty() || is_confirm_debounce_token(line) {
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
}
