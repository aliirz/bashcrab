//! Ledger TUI application state.

use crate::agent::{AgentEvent, ConfirmDecision, InteractiveMode, RiskAssessment};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

/// Planned Cockpit seam — not built yet; Ledger is the only view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Ledger,
    /// Future: step-list + detail pane. Toggle reserved for `v`.
    #[allow(dead_code)]
    Cockpit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Confirm,
    Limits,
    Finish,
    Summary {
        traj_path: Option<PathBuf>,
    },
    Help,
    InputNote {
        kind: NoteKind,
    },
    EditCommand,
    /// User types a bash command (human mode).
    HumanCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Reject,
    Instruct,
    LimitsRaise,
}

#[derive(Debug, Clone)]
pub struct TranscriptStep {
    pub thought: String,
    pub command: String,
    pub returncode: Option<i32>,
    pub output: String,
    pub duration_ms: u64,
    pub timed_out: bool,
    pub output_expanded: bool,
    pub edited: bool,
}

#[derive(Debug, Clone)]
pub struct PendingConfirm {
    pub thought: String,
    pub command: String,
    pub risk: RiskAssessment,
    /// For destructive: waiting for typed `y`.
    pub awaiting_typed_y: bool,
}

pub struct LedgerState {
    pub model_name: String,
    pub cwd: PathBuf,
    pub git_branch: Option<String>,
    pub step_limit: u32,
    pub cost_limit: f64,
    pub steps: u64,
    pub cost: f64,
    pub mode: InteractiveMode,
    pub confirm_exit: bool,
    pub view: ViewMode,
    pub phase: Phase,
    pub steps_log: Vec<TranscriptStep>,
    pub selected: usize,
    pub pending: Option<PendingConfirm>,
    pub input_buf: String,
    pub queued_instructions: VecDeque<String>,
    pub status_flash: Option<String>,
    pub paused: bool,
    pub started: Instant,
    pub elapsed_secs: u64,
    pub last_exit_status: String,
    pub last_submission: String,
    pub help_visible: bool,
    decision: Option<ConfirmDecision>,
    pub limits_snapshot: Option<(u64, u32, f64, f64)>,
    /// Completed human-mode command waiting to be taken by the UI loop.
    human_line: Option<String>,
}

pub struct LedgerUi {
    pub state: LedgerState,
}

impl LedgerUi {
    pub fn new(
        model_name: String,
        cwd: PathBuf,
        step_limit: u32,
        cost_limit: f64,
        mode: InteractiveMode,
        confirm_exit: bool,
    ) -> Self {
        let git_branch = detect_git_branch(&cwd);
        Self {
            state: LedgerState {
                model_name,
                cwd,
                git_branch,
                step_limit,
                cost_limit,
                steps: 0,
                cost: 0.0,
                mode,
                confirm_exit,
                view: ViewMode::Ledger,
                phase: Phase::Idle,
                steps_log: Vec::new(),
                selected: 0,
                pending: None,
                input_buf: String::new(),
                queued_instructions: VecDeque::new(),
                status_flash: None,
                paused: false,
                started: Instant::now(),
                elapsed_secs: 0,
                last_exit_status: String::new(),
                last_submission: String::new(),
                help_visible: false,
                decision: None,
                limits_snapshot: None,
                human_line: None,
            },
        }
    }
}

impl LedgerState {
    pub fn tick_elapsed(&mut self) {
        self.elapsed_secs = self.started.elapsed().as_secs();
    }

    pub fn handle_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { .. } => {
                self.started = Instant::now();
            }
            AgentEvent::QueryStarted { step, cost } => {
                self.steps = step;
                self.cost = cost;
            }
            AgentEvent::MessageAdded { .. } => {}
            AgentEvent::CommandExecuting { command, risk } => {
                // If we already have a pending matching this, skip duplicate log entry until finish.
                let _ = (command, risk);
            }
            AgentEvent::CommandFinished {
                command,
                returncode,
                output,
                duration_ms,
                timed_out,
            } => {
                // Update last step or push
                if let Some(last) = self.steps_log.last_mut() {
                    if last.command == command && last.returncode.is_none() {
                        last.returncode = Some(returncode);
                        last.output = output;
                        last.duration_ms = duration_ms;
                        last.timed_out = timed_out;
                        return;
                    }
                }
                self.steps_log.push(TranscriptStep {
                    thought: String::new(),
                    command,
                    returncode: Some(returncode),
                    output,
                    duration_ms,
                    timed_out,
                    output_expanded: false,
                    edited: false,
                });
                self.selected = self.steps_log.len().saturating_sub(1);
            }
            AgentEvent::RunFinished {
                exit_status,
                submission,
                steps,
                cost,
            } => {
                self.last_exit_status = exit_status;
                self.last_submission = submission;
                self.steps = steps;
                self.cost = cost;
            }
        }
    }

    pub fn note_autorun(&mut self, thought: &str, command: &str, _risk: &RiskAssessment) {
        self.steps_log.push(TranscriptStep {
            thought: thought.to_string(),
            command: command.to_string(),
            returncode: None,
            output: String::new(),
            duration_ms: 0,
            timed_out: false,
            output_expanded: false,
            edited: false,
        });
        self.selected = self.steps_log.len().saturating_sub(1);
    }

    pub fn begin_confirm(&mut self, thought: String, command: String, risk: RiskAssessment) {
        self.steps_log.push(TranscriptStep {
            thought: thought.clone(),
            command: command.clone(),
            returncode: None,
            output: String::new(),
            duration_ms: 0,
            timed_out: false,
            output_expanded: false,
            edited: false,
        });
        self.selected = self.steps_log.len().saturating_sub(1);
        let awaiting = risk.requires_typed_confirm;
        self.pending = Some(PendingConfirm {
            thought,
            command,
            risk,
            awaiting_typed_y: awaiting,
        });
        self.phase = Phase::Confirm;
        self.decision = None;
        self.input_buf.clear();
    }

    pub fn begin_limits_prompt(&mut self, steps: u64, step_limit: u32, cost: f64, cost_limit: f64) {
        self.limits_snapshot = Some((steps, step_limit, cost, cost_limit));
        self.phase = Phase::Limits;
        self.decision = None;
        self.input_buf.clear();
    }

    pub fn begin_finish_prompt(&mut self, submission: String) {
        self.last_submission = submission;
        self.phase = Phase::Finish;
        self.decision = None;
        self.input_buf.clear();
    }

    pub fn begin_human_prompt(&mut self) {
        self.phase = Phase::HumanCommand;
        self.decision = None;
        self.human_line = None;
        self.input_buf.clear();
        self.status_flash = Some("HUMAN mode — type bash, Enter to run (/y /c to leave)".into());
    }

    pub fn clear_prompt(&mut self) {
        self.pending = None;
        self.phase = Phase::Idle;
        self.input_buf.clear();
        self.limits_snapshot = None;
    }

    pub fn take_human_line(&mut self) -> Option<String> {
        self.human_line.take()
    }

    pub fn take_decision(&mut self) -> Option<ConfirmDecision> {
        self.decision.take()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        if self.help_visible {
            if matches!(
                key.code,
                KeyCode::Char('?') | KeyCode::Esc | KeyCode::Char('q')
            ) {
                self.help_visible = false;
            }
            return None;
        }

        // Input modes for notes / edit
        match &self.phase {
            Phase::InputNote { kind } => {
                return self.handle_note_input(key, *kind);
            }
            Phase::EditCommand => {
                return self.handle_edit_input(key);
            }
            Phase::Limits => {
                match key.code {
                    KeyCode::Char('r') | KeyCode::Char('R') | KeyCode::Enter => {
                        // Raise — signal via Run
                        self.decision = Some(ConfirmDecision::Run);
                        return self.decision.take();
                    }
                    KeyCode::Char('q') | KeyCode::Esc => {
                        self.decision = Some(ConfirmDecision::Quit);
                        return self.decision.take();
                    }
                    _ => {}
                }
                return None;
            }
            Phase::Finish => {
                match key.code {
                    KeyCode::Enter | KeyCode::Char('q') => {
                        return Some(ConfirmDecision::Quit);
                    }
                    KeyCode::Char('i') => {
                        self.phase = Phase::InputNote {
                            kind: NoteKind::Instruct,
                        };
                        self.input_buf.clear();
                        return None;
                    }
                    _ => {}
                }
                return None;
            }
            Phase::HumanCommand => {
                return self.handle_human_input(key);
            }
            Phase::Summary { .. } => return None,
            _ => {}
        }

        // Global keys
        match key.code {
            KeyCode::Char('?') => {
                self.help_visible = true;
                return None;
            }
            KeyCode::Char('v') => {
                // Cockpit seam — not implemented; flash note.
                self.status_flash =
                    Some("Cockpit view (v) coming later — Ledger only for now".into());
                return None;
            }
            KeyCode::Char('m') => {
                self.mode = self.mode.cycle();
                self.status_flash = Some(format!("mode → {}", self.mode.as_str()));
                return None;
            }
            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                self.status_flash = Some(if self.paused {
                    "paused".into()
                } else {
                    "resumed".into()
                });
                return None;
            }
            KeyCode::Char('o') => {
                if let Some(step) = self.steps_log.get_mut(self.selected) {
                    step.output_expanded = !step.output_expanded;
                }
                return None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if self.selected + 1 < self.steps_log.len() {
                    self.selected += 1;
                }
                return None;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                return None;
            }
            KeyCode::Char('y')
                if !key.modifiers.contains(KeyModifiers::SHIFT) && self.phase != Phase::Confirm =>
            {
                if let Some(step) = self.steps_log.get(self.selected) {
                    self.status_flash = Some(format!("copied: {}", truncate(&step.command, 60)));
                    // Best-effort: print OSC 52 or just flash (no clipboard crate required)
                }
                return None;
            }
            KeyCode::Char('i') => {
                self.phase = Phase::InputNote {
                    kind: NoteKind::Instruct,
                };
                self.input_buf.clear();
                return None;
            }
            _ => {}
        }

        // Confirm card keys
        if self.phase == Phase::Confirm {
            if let Some(pending) = &self.pending {
                if pending.awaiting_typed_y {
                    match key.code {
                        KeyCode::Char('y') => {
                            self.finalize_run(false);
                            return Some(ConfirmDecision::Run);
                        }
                        KeyCode::Char('Y') => {
                            self.mode = InteractiveMode::Yolo;
                            self.finalize_run(false);
                            return Some(ConfirmDecision::RunAndYolo);
                        }
                        KeyCode::Char('r') => {
                            self.phase = Phase::InputNote {
                                kind: NoteKind::Reject,
                            };
                            self.input_buf.clear();
                            return None;
                        }
                        KeyCode::Char('e') => {
                            self.input_buf = pending.command.clone();
                            self.phase = Phase::EditCommand;
                            return None;
                        }
                        KeyCode::Char('i') => {
                            self.phase = Phase::InputNote {
                                kind: NoteKind::Instruct,
                            };
                            self.input_buf.clear();
                            return None;
                        }
                        KeyCode::Enter => {
                            self.status_flash = Some("destructive — type y to confirm".into());
                            return None;
                        }
                        _ => return None,
                    }
                }
            }

            match key.code {
                KeyCode::Enter => {
                    self.finalize_run(false);
                    return Some(ConfirmDecision::Run);
                }
                KeyCode::Char('Y') => {
                    self.mode = InteractiveMode::Yolo;
                    self.finalize_run(false);
                    return Some(ConfirmDecision::RunAndYolo);
                }
                KeyCode::Char('e') => {
                    if let Some(p) = &self.pending {
                        self.input_buf = p.command.clone();
                    }
                    // Ctrl-E opens $EDITOR — plain `e` edits inline
                    if key.modifiers.contains(KeyModifiers::CONTROL) {
                        if let Some(edited) = open_in_editor(&self.input_buf) {
                            self.input_buf = edited;
                        }
                    }
                    self.phase = Phase::EditCommand;
                    return None;
                }
                KeyCode::Char('r') => {
                    self.phase = Phase::InputNote {
                        kind: NoteKind::Reject,
                    };
                    self.input_buf.clear();
                    return None;
                }
                KeyCode::Char('i') => {
                    self.phase = Phase::InputNote {
                        kind: NoteKind::Instruct,
                    };
                    self.input_buf.clear();
                    return None;
                }
                KeyCode::Char('y') => {
                    // copy pending command
                    if let Some(p) = &self.pending {
                        self.status_flash = Some(format!("copied: {}", truncate(&p.command, 60)));
                    }
                    return None;
                }
                _ => {}
            }
        }

        None
    }

    fn finalize_run(&mut self, edited: bool) {
        if let Some(p) = self.pending.take() {
            if let Some(last) = self.steps_log.last_mut() {
                last.command = p.command;
                last.thought = p.thought;
                last.edited = edited;
            }
        }
        self.phase = Phase::Idle;
    }

    fn handle_note_input(&mut self, key: KeyEvent, kind: NoteKind) -> Option<ConfirmDecision> {
        match key.code {
            KeyCode::Esc => {
                self.phase = if self.pending.is_some() {
                    Phase::Confirm
                } else {
                    Phase::Idle
                };
                self.input_buf.clear();
                None
            }
            KeyCode::Enter => {
                let text = self.input_buf.trim().to_string();
                self.input_buf.clear();
                match kind {
                    NoteKind::Reject => {
                        self.pending = None;
                        self.phase = Phase::Idle;
                        // drop the pending step from log
                        if self
                            .steps_log
                            .last()
                            .map(|s| s.returncode.is_none())
                            .unwrap_or(false)
                        {
                            self.steps_log.pop();
                        }
                        Some(ConfirmDecision::Reject(if text.is_empty() {
                            "rejected".into()
                        } else {
                            text
                        }))
                    }
                    NoteKind::Instruct => {
                        if self.pending.is_some() {
                            self.pending = None;
                            self.phase = Phase::Idle;
                            Some(ConfirmDecision::Instruct(text))
                        } else {
                            // queue for next step
                            if !text.is_empty() {
                                self.queued_instructions.push_back(text);
                                self.status_flash =
                                    Some(format!("✎ {} queued", self.queued_instructions.len()));
                            }
                            self.phase = Phase::Idle;
                            None
                        }
                    }
                    NoteKind::LimitsRaise => Some(ConfirmDecision::Run),
                }
            }
            KeyCode::Backspace => {
                self.input_buf.pop();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input_buf.push(c);
                None
            }
            _ => None,
        }
    }

    fn handle_edit_input(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        match key.code {
            KeyCode::Esc => {
                self.phase = Phase::Confirm;
                None
            }
            KeyCode::Enter => {
                let edited = self.input_buf.clone();
                if let Some(last) = self.steps_log.last_mut() {
                    last.command = edited.clone();
                    last.edited = true;
                }
                if let Some(p) = &mut self.pending {
                    p.command = edited.clone();
                    p.risk = crate::agent::assess_risk(&edited);
                    p.awaiting_typed_y = p.risk.requires_typed_confirm;
                }
                self.phase = Phase::Idle;
                self.pending = None;
                Some(ConfirmDecision::Edit(edited))
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(edited) = open_in_editor(&self.input_buf) {
                    self.input_buf = edited;
                }
                None
            }
            KeyCode::Backspace => {
                self.input_buf.pop();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input_buf.push(c);
                None
            }
            _ => None,
        }
    }

    /// Human-mode input. Sets `human_line` / mode and returns `Some(Quit)` only to quit.
    fn handle_human_input(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') if self.input_buf.is_empty() => {
                Some(ConfirmDecision::Quit)
            }
            KeyCode::Enter => {
                let text = self.input_buf.trim().to_string();
                self.input_buf.clear();
                match text.as_str() {
                    "" => None,
                    "/y" => {
                        self.mode = InteractiveMode::Yolo;
                        self.human_line = Some("__switch_yolo__".into());
                        self.phase = Phase::Idle;
                        // Use Run as "done" sentinel for the human event loop.
                        Some(ConfirmDecision::Run)
                    }
                    "/c" => {
                        self.mode = InteractiveMode::Confirm;
                        self.human_line = Some("__switch_confirm__".into());
                        self.phase = Phase::Idle;
                        Some(ConfirmDecision::Run)
                    }
                    "/u" => {
                        self.status_flash = Some("already in human mode".into());
                        None
                    }
                    "/h" | "?" => {
                        self.status_flash =
                            Some("/y yolo · /c confirm · type bash + Enter · q quit".into());
                        None
                    }
                    other => {
                        self.human_line = Some(other.to_string());
                        self.phase = Phase::Idle;
                        Some(ConfirmDecision::Run)
                    }
                }
            }
            KeyCode::Backspace => {
                self.input_buf.pop();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input_buf.push(c);
                None
            }
            _ => None,
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

fn detect_git_branch(cwd: &std::path::Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if output.status.success() {
        let b = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if b.is_empty() {
            None
        } else {
            Some(b)
        }
    } else {
        None
    }
}

fn open_in_editor(initial: &str) -> Option<String> {
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
    let path = std::env::temp_dir().join(format!("bashcrab-edit-{}.sh", std::process::id()));
    std::fs::write(&path, initial).ok()?;
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} {}", path.display()))
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    std::fs::read_to_string(&path).ok()
}
