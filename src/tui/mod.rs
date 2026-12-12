//! Ledger TUI — scrolling transcript + pinned confirm card.
//!
//! Cleanly separated from the agent core. Ledger is the only view
//! (mini v2 removed visual/`-v` UI).

mod app;
mod render;
mod risk_view;

pub use app::{LedgerUi, ViewMode};
pub use render::draw_ledger;

use crate::agent::{
    AgentEvent, ConfirmDecision, HumanCommandResult, InteractiveMode, LimitDecision,
    RiskAssessment, UiSink,
};
use async_trait::async_trait;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::time::Duration;

/// RAII terminal restore.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }

    fn draw(&mut self, state: &app::LedgerState) -> io::Result<()> {
        self.terminal
            .draw(|frame| render::draw_ledger(frame, state))?;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

#[async_trait]
impl UiSink for LedgerUi {
    fn on_event(&mut self, event: AgentEvent) {
        self.state.handle_event(event);
    }

    async fn confirm_command(
        &mut self,
        thought: &str,
        command: &str,
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        if self.state.mode == InteractiveMode::Yolo && !risk.requires_typed_confirm {
            // Still record in history as auto-run
            self.state.note_autorun(thought, command, risk);
            return ConfirmDecision::Run;
        }
        // YOLO still requires typed confirm for destructive.
        if self.state.mode == InteractiveMode::Yolo && risk.requires_typed_confirm {
            // fall through to card
        }

        self.state
            .begin_confirm(thought.to_string(), command.to_string(), risk.clone());

        self.event_loop_until_decision().await
    }

    async fn on_limits_exceeded(
        &mut self,
        steps: u64,
        step_limit: u32,
        cost: f64,
        cost_limit: f64,
    ) -> LimitDecision {
        self.state
            .begin_limits_prompt(steps, step_limit, cost, cost_limit);
        match self.event_loop_until_decision().await {
            ConfirmDecision::Run => {
                // interpret as raise: double limits
                let new_steps = if step_limit == 0 {
                    (steps as u32 + 20).max(20)
                } else {
                    step_limit.saturating_mul(2).max(step_limit + 10)
                };
                let new_cost = if cost_limit <= 0.0 {
                    (cost * 2.0).max(5.0)
                } else {
                    (cost_limit * 2.0).max(cost_limit + 1.0)
                };
                self.state.clear_prompt();
                LimitDecision::Raise {
                    step_limit: new_steps,
                    cost_limit: new_cost,
                }
            }
            _ => {
                self.state.clear_prompt();
                LimitDecision::Stop
            }
        }
    }

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision {
        if !self.state.confirm_exit {
            return ConfirmDecision::Quit;
        }
        self.state.begin_finish_prompt(submission.to_string());
        let d = self.event_loop_until_decision().await;
        self.state.clear_prompt();
        d
    }

    fn take_queued_instruction(&mut self) -> Option<String> {
        self.state.queued_instructions.pop_front()
    }

    fn set_mode(&mut self, mode: InteractiveMode) {
        self.state.mode = mode;
    }

    fn mode(&self) -> InteractiveMode {
        self.state.mode
    }

    async fn prompt_human_command(&mut self) -> HumanCommandResult {
        self.state.begin_human_prompt();
        match self.event_loop_until_decision().await {
            ConfirmDecision::Quit => HumanCommandResult::Quit,
            _ => match self.state.take_human_line() {
                Some(line) if line == "__switch_yolo__" => {
                    HumanCommandResult::SwitchMode(InteractiveMode::Yolo)
                }
                Some(line) if line == "__switch_confirm__" => {
                    HumanCommandResult::SwitchMode(InteractiveMode::Confirm)
                }
                Some(cmd) => HumanCommandResult::Command(cmd),
                None => HumanCommandResult::Quit,
            },
        }
    }

    async fn prompt_interrupt_comment(&mut self) -> String {
        self.state.phase = app::Phase::InputNote {
            kind: app::NoteKind::Instruct,
        };
        self.state.input_buf.clear();
        self.state.status_flash = Some("Interrupted — type comment, Enter".into());
        match self.event_loop_until_decision().await {
            ConfirmDecision::Instruct(s)
            | ConfirmDecision::Reject(s)
            | ConfirmDecision::Edit(s) => s,
            _ => String::new(),
        }
    }
}

impl LedgerUi {
    /// Drive the TUI until the user makes a confirm-card decision.
    async fn event_loop_until_decision(&mut self) -> ConfirmDecision {
        let mut guard = match TerminalGuard::enter() {
            Ok(g) => g,
            Err(_) => return ConfirmDecision::Run, // fallback
        };

        let mut ctrl_c_count = 0u8;
        let deadline_tick = Duration::from_millis(100);

        loop {
            self.state.tick_elapsed();
            let _ = guard.draw(&self.state);

            if event::poll(deadline_tick).unwrap_or(false) {
                match event::read() {
                    Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                        // Ctrl-C: once interrupt, twice quit
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('c')
                        {
                            ctrl_c_count += 1;
                            if ctrl_c_count >= 2 {
                                self.state.pending = None;
                                return ConfirmDecision::Quit;
                            }
                            self.state.status_flash = Some("Ctrl-C again to quit".into());
                            continue;
                        }
                        ctrl_c_count = 0;

                        if let Some(decision) = self.state.handle_key(key) {
                            return decision;
                        }
                    }
                    Ok(Event::Resize(_, _)) => {}
                    _ => {}
                }
            }

            // Also check if decision was set by state machine
            if let Some(d) = self.state.take_decision() {
                return d;
            }
        }
    }

    /// Show the finished summary screen until the user dismisses it.
    pub async fn show_summary_and_wait(&mut self, traj_path: Option<PathBuf>) {
        self.state.phase = app::Phase::Summary {
            traj_path: traj_path.clone(),
        };
        let mut guard = match TerminalGuard::enter() {
            Ok(g) => g,
            Err(_) => return,
        };
        loop {
            let _ = guard.draw(&self.state);
            if event::poll(Duration::from_millis(100)).unwrap_or(false) {
                if let Ok(Event::Key(key)) = event::read() {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    match key.code {
                        KeyCode::Char('q') | KeyCode::Enter | KeyCode::Esc => break,
                        KeyCode::Char('j') => {
                            if let Some(path) = &traj_path {
                                self.state.status_flash =
                                    Some(format!("trajectory: {}", path.display()));
                            } else {
                                self.state.status_flash =
                                    Some("no trajectory path configured (-o)".into());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        self.state.phase = app::Phase::Idle;
    }
}

/// Convenience: create a Ledger UI with model/cwd metadata for the status bar.
pub fn create_ledger_ui(
    model_name: String,
    cwd: PathBuf,
    step_limit: u32,
    cost_limit: f64,
    mode: InteractiveMode,
    confirm_exit: bool,
) -> LedgerUi {
    LedgerUi::new(model_name, cwd, step_limit, cost_limit, mode, confirm_exit)
}
