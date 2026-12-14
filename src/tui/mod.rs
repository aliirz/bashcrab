//! Ledger TUI — scrolling transcript + pinned confirm card.
//!
//! Opt-in terminal frontend, separate from the agent core and default PlainUi.

mod app;
mod render;
mod risk_view;

pub use app::{LedgerUi, ViewMode};
pub use render::draw_ledger;

use crate::agent::{
    AgentEvent, ConfirmDecision, HumanCommandResult, InteractiveMode, LimitDecision, ModelPicker,
    RiskAssessment, UiSink,
};
use async_trait::async_trait;
use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn ledger_fallback_notice(reason: &str) {
    let caps = crate::agent::display::DisplayCaps::detect();
    eprintln!("{}", crate::agent::display::paint(caps, "2", reason));
}

/// RAII terminal restore.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    _restore: TerminalRestore,
}

struct TerminalRestore;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        // Install restoration before any subsequent fallible initialization.
        let restore = TerminalRestore;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self {
            terminal,
            _restore: restore,
        })
    }

    fn draw(&mut self, state: &mut app::LedgerState) -> io::Result<()> {
        let width = self.terminal.size()?.width;
        state.command_page_size = render::command_page_size(state, width);
        state.command_scroll = state
            .command_scroll
            .min(render::max_command_scroll(state, width));
        self.terminal
            .draw(|frame| render::draw_ledger(frame, state))?;
        Ok(())
    }
}

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
    }
}

#[async_trait]
impl UiSink for LedgerUi {
    fn set_conversation(&mut self, enabled: bool) {
        self.live_progress.set_conversation(enabled);
    }

    fn on_step(&mut self, next_call: u64, cost: f64) {
        self.state.cost = cost;
        if self.state.pending.is_none() {
            self.live_progress.on_step(next_call, cost);
        }
    }

    fn on_event(&mut self, event: AgentEvent) {
        // Do not depend on PlainUi's optional transcript configuration: Ledger
        // owns its startup boundary, including when the plain renderer changes.
        if matches!(event, AgentEvent::RunStarted { .. }) {
            self.run_started = true;
        } else if !self.run_started && matches!(event, AgentEvent::MessageAdded { .. }) {
            return;
        }

        // Ledger cards replace the screen. Between cards (YOLO, whitelisted
        // commands, model waits), leave permanent plain progress in scrollback.
        if self.state.pending.is_none() {
            self.live_progress.on_event(event.clone());
        }
        self.state.handle_event(event);
    }

    fn on_format_error(&mut self, count: u32, limit: u32) {
        self.live_progress.on_format_error(count, limit);
    }

    fn on_repeated_command(&mut self, note: &str) {
        self.live_progress.on_repeated_command(note);
    }

    fn supports_change_snapshots(&self) -> bool {
        true
    }

    fn wants_live_output(&self) -> bool {
        self.live_progress.wants_live_output()
    }

    async fn confirm_command(
        &mut self,
        thought: &str,
        command: &str,
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        // A transient plain-progress spinner must never survive into the
        // alternate screen or a user prompt.
        self.live_progress.stop_status();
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

        self.prompt_error = None;
        self.event_loop_until_decision().await
    }

    async fn confirm_commands(
        &mut self,
        thought: &str,
        commands: &[String],
        risk: &RiskAssessment,
    ) -> ConfirmDecision {
        if let [command] = commands {
            if self.state.mode == InteractiveMode::Yolo && !risk.requires_typed_confirm {
                return self.confirm_command(thought, command, risk).await;
            }
            let (width, height) = match crossterm::terminal::size() {
                Ok(size) => size,
                Err(error) => return self.approval_failed(error),
            };
            if width >= 32 && height >= 13 {
                return self.confirm_command(thought, command, risk).await;
            }
            ledger_fallback_notice(
                "terminal too small for Ledger (need 32 columns x 13 rows); using the line prompt",
            );
        } else {
            ledger_fallback_notice(
                "multiple commands need a full approval preview; using the line prompt",
            );
        }
        let mut prompt = self.line_prompt();
        if risk.requires_typed_confirm && prompt.mode() == InteractiveMode::Yolo {
            prompt.set_mode(InteractiveMode::Confirm);
        }
        let rendered = prompt.mode() != InteractiveMode::Yolo;
        let decision = prompt.confirm_commands(thought, commands, risk).await;
        let keep_yolo = self.state.mode == InteractiveMode::Yolo && risk.requires_typed_confirm;
        self.finish_line_prompt(&prompt);
        if keep_yolo {
            self.state.mode = InteractiveMode::Yolo;
        }
        if rendered {
            self.live_progress.remember_approval_preview(commands);
        }
        decision
    }

    async fn on_limits_exceeded(
        &mut self,
        steps: u64,
        step_limit: u32,
        cost: f64,
        cost_limit: f64,
    ) -> LimitDecision {
        let mut prompt = self.line_prompt();
        let result = prompt
            .on_limits_exceeded(steps, step_limit, cost, cost_limit)
            .await;
        self.finish_line_prompt(&prompt);
        result
    }

    async fn on_agent_wants_to_finish(&mut self, submission: &str) -> ConfirmDecision {
        // The submit command is reported as Submitted before CommandFinished,
        // so show its captured output here for the permanent scrollback. The
        // final PlainUi summary must not print it a second time.
        self.live_progress.show_pending_submission(submission);
        let mut prompt = self.line_prompt();
        let result = prompt.on_agent_wants_to_finish("").await;
        self.finish_line_prompt(&prompt);
        result
    }

    fn input_error(&self) -> Option<&str> {
        self.prompt_error.as_deref()
    }

    fn set_mode(&mut self, mode: InteractiveMode) {
        self.state.mode = mode;
    }

    fn mode(&self) -> InteractiveMode {
        self.state.mode
    }

    fn set_model_picker(&mut self, picker: Option<Arc<dyn ModelPicker>>) {
        self.state.set_model_picker_enabled(picker.is_some());
        self.model_picker = picker;
    }

    fn take_model_selection(&mut self) -> Option<String> {
        self.state.selected_model.take()
    }

    fn set_model_name(&mut self, name: &str) {
        self.state.set_model_name(name);
    }

    async fn prompt_human_command(&mut self) -> HumanCommandResult {
        let mut prompt = self.line_prompt();
        let result = prompt.prompt_human_command().await;
        self.finish_line_prompt(&prompt);
        result
    }

    async fn prompt_interrupt_comment(&mut self) -> String {
        let mut prompt = self.line_prompt();
        let result = prompt.prompt_interrupt_comment().await;
        self.finish_line_prompt(&prompt);
        result
    }
}

impl LedgerUi {
    /// The permanent RunFinished line (shown while no card is open) includes
    /// the trajectory path, and the summary overlay reuses the same metadata.
    pub fn set_trajectory_path(&mut self, path: PathBuf) {
        self.live_progress.set_trajectory_path(path);
    }

    // Leave the alternate screen before text prompts so slash commands, history,
    // EOF and signals have one implementation in both frontends.
    fn line_prompt(&mut self) -> crate::agent::PlainUi {
        self.prompt_error = None;
        self.live_progress.stop_status();
        self.state.clear_prompt();
        let mut prompt = crate::agent::PlainUi::confirm();
        prompt.set_mode(self.state.mode);
        prompt.set_model_name(&self.state.model_name);
        prompt.set_model_picker(self.model_picker.clone());
        prompt
    }

    fn finish_line_prompt(&mut self, prompt: &crate::agent::PlainUi) {
        self.prompt_error = prompt.input_error().map(str::to_string);
        self.state.mode = prompt.mode();
        if let Some(name) = prompt.selected_model_name() {
            self.state.selected_model = Some(name.to_string());
            self.state.model_name = name.to_string();
        }
    }

    /// `/model` on a card: leave the alt screen, run the shared picker, then
    /// redraw the same pending card. The picker never becomes a confirmation.
    async fn pick_model_from_card(&mut self) {
        self.live_progress.stop_status();
        let Some(picker) = self.model_picker.clone() else {
            self.state.status_flash =
                Some("Model switching is only available in the interactive CLI.".into());
            return;
        };
        match picker.pick_and_save().await {
            Ok(Some(name)) if !name.trim().is_empty() => {
                self.state.selected_model = Some(name.clone());
                self.state.model_name = name.clone();
                self.state.status_flash =
                    Some(format!("Model → {name} (applies to the next request)"));
            }
            Ok(_) => self.state.status_flash = Some("Model unchanged.".into()),
            Err(error) => self.state.status_flash = Some(format!("Model switch failed: {error}")),
        }
    }

    /// Drive the TUI until the user makes a confirm-card decision.
    async fn event_loop_until_decision(&mut self) -> ConfirmDecision {
        self.live_progress.stop_status();
        let mut guard = match TerminalGuard::enter() {
            Ok(g) => g,
            Err(error) => return self.approval_failed(error),
        };

        let deadline_tick = Duration::from_millis(100);

        loop {
            self.state.tick_elapsed();
            if let Err(error) = guard.draw(&mut self.state) {
                return self.approval_failed(error);
            }

            let ready = match event::poll(deadline_tick) {
                Ok(ready) => ready,
                Err(error) => return self.approval_failed(error),
            };
            if ready {
                match event::read() {
                    Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                        // Ctrl-C: once interrupt, twice quit
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('c')
                        {
                            crate::agent::record_ctrl_c();
                            self.state.pending = None;
                            return ConfirmDecision::Quit;
                        }

                        if let Some(decision) = self.state.handle_key(key) {
                            // Make slash/mode messages visible before leaving the card.
                            if self.state.status_flash.is_some() {
                                let _ = guard.draw(&mut self.state);
                            }
                            return decision;
                        }
                    }
                    Ok(Event::Paste(text)) => self.state.handle_paste(&text),
                    Ok(Event::Resize(_, _)) => {}
                    Err(error) => return self.approval_failed(error),
                    _ => {}
                }
            }

            if self.state.take_model_picker_request() {
                // The picker owns its own alternate screen/raw mode; restore this
                // card's terminal first, then redraw the unchanged pending action.
                drop(guard);
                self.pick_model_from_card().await;
                guard = match TerminalGuard::enter() {
                    Ok(g) => g,
                    Err(error) => return self.approval_failed(error),
                };
                continue;
            }

            // Also check if decision was set by state machine
            if let Some(d) = self.state.take_decision() {
                return d;
            }
        }
    }

    fn approval_failed(&mut self, error: io::Error) -> ConfirmDecision {
        let message = format!("Ledger approval failed: {error}");
        eprintln!("{message}");
        self.prompt_error = Some(message);
        self.state.clear_prompt();
        ConfirmDecision::Quit
    }

    /// Show the finished summary screen until the user dismisses it.
    pub async fn show_summary_and_wait(&mut self, traj_path: Option<PathBuf>) {
        self.live_progress.stop_status();
        self.state.phase = app::Phase::Summary {
            traj_path: traj_path.clone(),
        };
        let mut guard = match TerminalGuard::enter() {
            Ok(g) => g,
            Err(_) => return,
        };
        loop {
            let _ = guard.draw(&mut self.state);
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
