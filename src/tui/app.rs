//! Ledger TUI application state.

use crate::agent::{
    AgentEvent, ConfirmDecision, DiffReport, InteractiveMode, ModelPicker, RiskAssessment,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// View mode — Ledger only (mini v2 has no visual/`-v` UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Ledger,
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
    /// `/m` on the confirm card: collect a multiline reject note.
    ConfirmMultiline,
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
    /// UI-only changes captured around this command. Never serialized.
    pub diff: Option<DiffReport>,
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
    /// Offset from the selected step's first transcript row. Navigation
    /// (j/k, o) resets it so the selected step stays visible; PgUp/PgDn move
    /// through the selected output.
    pub transcript_scroll: usize,
    pub pending: Option<PendingConfirm>,
    pub input_buf: String,
    pub status_flash: Option<String>,
    pub paused: bool,
    pub started: Instant,
    pub elapsed_secs: u64,
    pub last_exit_status: String,
    pub last_submission: String,
    pub help_visible: bool,
    decision: Option<ConfirmDecision>,
    pub limits_snapshot: Option<(u64, u32, f64, f64)>,
    /// Confirm card: Tab on an empty text field opted into bare shortcuts.
    pub shortcut_mode: bool,
    multiline_esc_armed: bool,
    /// Edited command waiting for an extra destructive confirmation.
    edited_command: Option<String>,
    /// Completed human-mode command waiting to be taken by the UI loop.
    human_line: Option<String>,
    /// Picker choice waiting for the agent to build/apply it on the next query.
    pub selected_model: Option<String>,
    /// `/model` typed on a card; the async event loop leaves the alt screen and
    /// opens the shared picker while this card remains pending.
    model_picker_requested: bool,
    /// Only the CLI enables this; library/test Ledger instances keep old text semantics.
    model_picker_enabled: bool,
}

pub struct LedgerUi {
    pub(super) prompt_error: Option<String>,
    /// Permanent scrollback progress shown while no Ledger card is open.
    pub(super) live_progress: crate::agent::PlainUi,
    pub state: LedgerState,
    pub(super) model_picker: Option<Arc<dyn ModelPicker>>,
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
            prompt_error: None,
            live_progress: crate::agent::PlainUi::yolo(),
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
                transcript_scroll: 0,
                pending: None,
                input_buf: String::new(),
                status_flash: None,
                paused: false,
                started: Instant::now(),
                elapsed_secs: 0,
                last_exit_status: String::new(),
                last_submission: String::new(),
                help_visible: false,
                decision: None,
                limits_snapshot: None,
                shortcut_mode: false,
                multiline_esc_armed: false,
                edited_command: None,
                human_line: None,
                selected_model: None,
                model_picker_requested: false,
                model_picker_enabled: false,
            },
            model_picker: None,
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
            AgentEvent::CommandOutputLine { .. } => {}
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
                        if self.selected == self.steps_log.len().saturating_sub(1) {
                            self.transcript_scroll = 0;
                        }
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
                    diff: None,
                });
                self.selected = self.steps_log.len().saturating_sub(1);
                self.transcript_scroll = 0;
            }
            AgentEvent::DiffAvailable { command, report } => {
                if let Some(step) = self
                    .steps_log
                    .iter_mut()
                    .rev()
                    .find(|step| step.command == command)
                {
                    step.diff = Some(report);
                }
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
            diff: None,
        });
        self.selected = self.steps_log.len().saturating_sub(1);
        self.transcript_scroll = 0;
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
            diff: None,
        });
        self.selected = self.steps_log.len().saturating_sub(1);
        self.transcript_scroll = 0;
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
        self.shortcut_mode = false;
        self.multiline_esc_armed = false;
        self.edited_command = None;
        self.status_flash = None;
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
        self.shortcut_mode = false;
        self.multiline_esc_armed = false;
        self.edited_command = None;
        self.limits_snapshot = None;
    }

    /// Append terminal pasted text without treating embedded newlines as Enter.
    pub fn handle_paste(&mut self, text: &str) {
        match self.phase {
            Phase::Confirm => {
                // A paste is text entry, even if the user had opted into shortcuts.
                self.shortcut_mode = false;
                self.input_buf.push_str(text);
                self.status_flash =
                    Some("paste is text — Enter on text rejects; Enter on empty runs".into());
            }
            Phase::ConfirmMultiline
            | Phase::EditCommand
            | Phase::InputNote { .. }
            | Phase::HumanCommand => self.input_buf.push_str(text),
            _ => {}
        }
    }

    pub fn take_human_line(&mut self) -> Option<String> {
        self.human_line.take()
    }

    /// A `/model` request from the confirm card. The event loop performs the
    /// async picker call and then redraws the same pending action.
    pub fn take_model_picker_request(&mut self) -> bool {
        std::mem::take(&mut self.model_picker_requested)
    }

    pub fn set_model_name(&mut self, name: &str) {
        self.model_name = name.to_string();
    }

    pub fn set_model_picker_enabled(&mut self, enabled: bool) {
        self.model_picker_enabled = enabled;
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

        // Approval cards are text-entry first. Shortcuts require an explicit Tab.
        if matches!(self.phase, Phase::Confirm | Phase::ConfirmMultiline) {
            return self.handle_confirm_input(key);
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
                // mini v2 removed visual UI; Ledger is the only view (intentionally).
                self.status_flash = Some("Ledger only (no visual/-v UI)".into());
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
                self.toggle_selected_output();
                return None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_next();
                return None;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_previous();
                return None;
            }
            KeyCode::PageDown => {
                self.scroll_transcript_down();
                return None;
            }
            KeyCode::PageUp => {
                self.scroll_transcript_up();
                return None;
            }
            KeyCode::Home => {
                self.transcript_scroll = 0;
                return None;
            }
            KeyCode::End => {
                self.transcript_scroll = usize::MAX;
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

        None
    }

    fn select_next(&mut self) {
        if self.selected + 1 < self.steps_log.len() {
            self.selected += 1;
            self.transcript_scroll = 0;
        }
    }

    fn select_previous(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.transcript_scroll = 0;
        }
    }

    fn toggle_selected_output(&mut self) {
        if let Some(step) = self.steps_log.get_mut(self.selected) {
            step.output_expanded = !step.output_expanded;
            self.transcript_scroll = 0;
        }
    }

    fn scroll_transcript_down(&mut self) {
        self.transcript_scroll = self.transcript_scroll.saturating_add(10);
    }

    fn scroll_transcript_up(&mut self) {
        self.transcript_scroll = self.transcript_scroll.saturating_sub(10);
    }

    fn handle_confirm_input(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        match self.phase {
            Phase::ConfirmMultiline => return self.handle_confirm_multiline_input(key),
            Phase::Confirm => {}
            _ => return None,
        }

        // Ctrl-E is an explicit editor command; all other letters are text here.
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('e')) {
            if !self.input_buf.is_empty() {
                // Edit never discards a typed comment (#22).
                self.status_flash = Some("Ctrl-E edits only when the text field is empty".into());
                return None;
            }
            if let Some(p) = &self.pending {
                self.input_buf = p.command.clone();
            }
            if let Some(edited) = open_in_editor(&self.input_buf) {
                self.input_buf = edited;
                self.phase = Phase::EditCommand;
                self.shortcut_mode = false;
            }
            return None;
        }

        if key.code == KeyCode::Tab {
            if self.input_buf.is_empty() {
                self.shortcut_mode = !self.shortcut_mode;
                let destructive = self
                    .pending
                    .as_ref()
                    .map(|p| p.risk.requires_typed_confirm)
                    .unwrap_or(false);
                self.status_flash = Some(if self.shortcut_mode {
                    if destructive {
                        "shortcut mode: y then Enter confirm · e edit · r reject · i instruct · m mode · Tab text"
                            .into()
                    } else {
                        "shortcut mode: Enter run · e edit · r reject · i instruct · m mode · Tab text"
                            .into()
                    }
                } else {
                    "text entry: type to reject · Enter on empty runs · Tab on empty for shortcuts"
                        .into()
                });
            } else {
                self.status_flash =
                    Some("Tab enters shortcuts only when the text field is empty".into());
            }
            return None;
        }

        if self.shortcut_mode {
            return self.handle_confirm_shortcut(key);
        }

        match key.code {
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.input_buf);
                self.commit_confirm_text(text)
            }
            KeyCode::Esc => {
                self.input_buf.clear();
                self.status_flash = Some("cleared — Enter on empty runs".into());
                None
            }
            KeyCode::Backspace => {
                self.input_buf.pop();
                None
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.input_buf.push(c);
                self.status_flash = None;
                None
            }
            _ => None,
        }
    }

    fn handle_confirm_shortcut(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        let destructive = self
            .pending
            .as_ref()
            .map(|p| p.risk.requires_typed_confirm)
            .unwrap_or(false);

        match key.code {
            KeyCode::Enter => {
                if destructive {
                    self.status_flash = Some("destructive — type y, then Enter to confirm".into());
                    None
                } else {
                    Some(self.complete_run(false))
                }
            }
            KeyCode::Char('e') => {
                if let Some(p) = &self.pending {
                    self.input_buf = p.command.clone();
                }
                self.shortcut_mode = false;
                self.phase = Phase::EditCommand;
                None
            }
            KeyCode::Char('r') => {
                self.phase = Phase::InputNote {
                    kind: NoteKind::Reject,
                };
                self.input_buf.clear();
                self.shortcut_mode = false;
                None
            }
            KeyCode::Char('i') => {
                self.phase = Phase::InputNote {
                    kind: NoteKind::Instruct,
                };
                self.input_buf.clear();
                self.shortcut_mode = false;
                None
            }
            KeyCode::Char('Y') => {
                if destructive {
                    // Even shortcuts must make destructive confirmation deliberate.
                    self.input_buf = "Y".into();
                    self.shortcut_mode = false;
                    self.status_flash =
                        Some("destructive — press Enter to confirm the typed Y".into());
                    None
                } else {
                    self.mode = InteractiveMode::Yolo;
                    Some(self.complete_run(true))
                }
            }
            KeyCode::Char('y') => {
                if destructive {
                    self.input_buf = "y".into();
                    self.shortcut_mode = false;
                    self.status_flash =
                        Some("destructive — press Enter to confirm the typed y".into());
                    None
                } else if let Some(p) = &self.pending {
                    self.status_flash = Some(format!("copied: {}", truncate(&p.command, 60)));
                    None
                } else {
                    None
                }
            }
            KeyCode::Char('m') => {
                self.mode = self.mode.cycle();
                self.status_flash = Some(format!("mode → {}", self.mode.as_str()));
                None
            }
            KeyCode::Char('M') if self.model_picker_enabled => {
                self.model_picker_requested = true;
                self.status_flash = Some("opening model picker…".into());
                None
            }
            KeyCode::Char('?') => {
                self.help_visible = true;
                None
            }
            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                self.status_flash = Some(if self.paused {
                    "paused".into()
                } else {
                    "resumed".into()
                });
                None
            }
            KeyCode::Char('o') => {
                self.toggle_selected_output();
                None
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_next();
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_previous();
                None
            }
            KeyCode::PageDown => {
                self.scroll_transcript_down();
                None
            }
            KeyCode::PageUp => {
                self.scroll_transcript_up();
                None
            }
            KeyCode::Home => {
                self.transcript_scroll = 0;
                None
            }
            KeyCode::End => {
                self.transcript_scroll = usize::MAX;
                None
            }
            KeyCode::Esc => {
                self.shortcut_mode = false;
                self.status_flash = Some(
                    "text entry: type to reject · Enter on empty runs · Tab on empty for shortcuts"
                        .into(),
                );
                None
            }
            KeyCode::Backspace if self.input_buf.is_empty() => {
                self.shortcut_mode = false;
                self.status_flash = Some(
                    "text entry: type to reject · Enter on empty runs · Tab on empty for shortcuts"
                        .into(),
                );
                None
            }
            _ => None,
        }
    }

    fn handle_confirm_multiline_input(&mut self, key: KeyEvent) -> Option<ConfirmDecision> {
        match key.code {
            KeyCode::Esc => {
                self.multiline_esc_armed = !self.multiline_esc_armed;
                self.status_flash = Some(if self.multiline_esc_armed {
                    "[Esc armed — press Enter to submit]".into()
                } else {
                    crate::prompt_user::MULTILINE_TOOLBAR.into()
                });
                None
            }
            KeyCode::Enter if self.multiline_esc_armed => {
                let text = std::mem::take(&mut self.input_buf);
                self.multiline_esc_armed = false;
                // PlainUi's destructive branch treats any multiline body as a reject.
                let destructive = self
                    .pending
                    .as_ref()
                    .map(|p| p.risk.requires_typed_confirm)
                    .unwrap_or(false);
                if destructive {
                    self.reject_pending(text)
                } else {
                    self.commit_confirm_text(text)
                }
            }
            KeyCode::Enter => {
                self.input_buf.push('\n');
                self.multiline_esc_armed = false;
                self.status_flash = Some(crate::prompt_user::MULTILINE_TOOLBAR.into());
                None
            }
            KeyCode::Backspace => {
                self.input_buf.pop();
                None
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.input_buf.push(c);
                self.multiline_esc_armed = false;
                None
            }
            _ => None,
        }
    }

    fn begin_confirm_multiline(&mut self) {
        self.phase = Phase::ConfirmMultiline;
        self.input_buf.clear();
        self.multiline_esc_armed = false;
        self.shortcut_mode = false;
        self.status_flash = Some(crate::prompt_user::MULTILINE_TOOLBAR.into());
    }

    fn commit_confirm_text(&mut self, text: String) -> Option<ConfirmDecision> {
        use crate::agent::slash::{handle_slash_line, SlashOutcome};

        let destructive = self
            .pending
            .as_ref()
            .map(|p| p.risk.requires_typed_confirm)
            .unwrap_or(false);
        let trimmed = text.trim().to_string();
        crate::prompt_user::record_history(&text);

        // The picker is opt-in. Without it `/model` is just rejection text, as
        // before this command existed (library/embedded Ledger instances).
        if trimmed == "/model" && !self.model_picker_enabled {
            return self.reject_pending(text);
        }

        if destructive {
            match handle_slash_line(self.mode, &trimmed) {
                SlashOutcome::Help => {
                    self.status_flash = Some(crate::agent::slash::help_text(self.mode));
                    None
                }
                SlashOutcome::Multiline => {
                    self.begin_confirm_multiline();
                    None
                }
                SlashOutcome::ModelPicker => {
                    if self.model_picker_enabled {
                        self.model_picker_requested = true;
                        self.status_flash = Some("opening model picker…".into());
                    }
                    None
                }
                SlashOutcome::AlreadyInMode { message } => {
                    self.status_flash = Some(message);
                    None
                }
                SlashOutcome::Switched {
                    mode,
                    line,
                    message,
                } => {
                    self.mode = mode;
                    self.status_flash = Some(message);
                    if line == "/u" {
                        self.switch_to_human()
                    } else {
                        // `/y` still requires the explicit typed y for destructive.
                        None
                    }
                }
                SlashOutcome::Passthrough(_) => {
                    if text == "y" || text == "Y" {
                        Some(self.complete_run(false))
                    } else if text.is_empty() {
                        self.status_flash =
                            Some("destructive — type y, then Enter to confirm".into());
                        None
                    } else {
                        self.reject_pending(text)
                    }
                }
            }
        } else {
            match handle_slash_line(self.mode, &trimmed) {
                SlashOutcome::Help => {
                    self.status_flash = Some(crate::agent::slash::help_text(self.mode));
                    None
                }
                SlashOutcome::Multiline => {
                    self.begin_confirm_multiline();
                    None
                }
                SlashOutcome::ModelPicker => {
                    if self.model_picker_enabled {
                        self.model_picker_requested = true;
                        self.status_flash = Some("opening model picker…".into());
                    }
                    None
                }
                SlashOutcome::AlreadyInMode { message } => {
                    self.status_flash = Some(message);
                    None
                }
                SlashOutcome::Switched {
                    mode,
                    line,
                    message,
                } => {
                    self.mode = mode;
                    self.status_flash = Some(message);
                    match line.as_str() {
                        "/y" => Some(self.complete_run(true)),
                        "/u" => self.switch_to_human(),
                        "/c" => Some(self.complete_run(false)),
                        _ => None,
                    }
                }
                SlashOutcome::Passthrough(_) => {
                    if text.is_empty() {
                        Some(self.complete_run(false))
                    } else {
                        // Keep the user's text exactly as typed (including whitespace).
                        self.reject_pending(text)
                    }
                }
            }
        }
    }

    fn reject_pending(&mut self, text: String) -> Option<ConfirmDecision> {
        self.pending = None;
        self.phase = Phase::Idle;
        self.shortcut_mode = false;
        self.multiline_esc_armed = false;
        self.edited_command = None;
        self.remove_pending_step();
        Some(ConfirmDecision::Reject(text))
    }

    fn switch_to_human(&mut self) -> Option<ConfirmDecision> {
        self.pending = None;
        self.phase = Phase::Idle;
        self.shortcut_mode = false;
        self.multiline_esc_armed = false;
        self.edited_command = None;
        self.remove_pending_step();
        Some(ConfirmDecision::SwitchToHuman)
    }

    fn remove_pending_step(&mut self) {
        if self
            .steps_log
            .last()
            .map(|s| s.returncode.is_none())
            .unwrap_or(false)
        {
            self.steps_log.pop();
            self.selected = self.selected.min(self.steps_log.len().saturating_sub(1));
            self.transcript_scroll = 0;
        }
    }

    fn complete_run(&mut self, run_and_yolo: bool) -> ConfirmDecision {
        let edited_pending = self.edited_command.is_some();
        if let Some(p) = self.pending.take() {
            if let Some(last) = self.steps_log.last_mut() {
                last.command = p.command;
                last.thought = p.thought;
                last.edited = last.edited || edited_pending;
            }
        }
        self.phase = Phase::Idle;
        self.shortcut_mode = false;
        self.multiline_esc_armed = false;
        if let Some(edited) = self.edited_command.take() {
            ConfirmDecision::Edit(edited)
        } else if run_and_yolo {
            ConfirmDecision::RunAndYolo
        } else {
            ConfirmDecision::Run
        }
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
                crate::prompt_user::record_history(&text);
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
                        self.pending = None;
                        self.phase = Phase::Idle;
                        Some(ConfirmDecision::Instruct(text))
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
                self.input_buf.clear();
                self.shortcut_mode = false;
                None
            }
            KeyCode::Enter => {
                let edited = self.input_buf.clone();
                let risk = crate::agent::assess_risk(&edited);
                if let Some(last) = self.steps_log.last_mut() {
                    last.command = edited.clone();
                    last.edited = true;
                }
                if let Some(p) = &mut self.pending {
                    p.command = edited.clone();
                    p.risk = risk.clone();
                    p.awaiting_typed_y = risk.requires_typed_confirm;
                }
                if risk.requires_typed_confirm {
                    // Editing into a destructive command cannot bypass typed-y.
                    self.edited_command = Some(edited);
                    self.phase = Phase::Confirm;
                    self.input_buf.clear();
                    self.shortcut_mode = false;
                    self.status_flash = Some(
                        "edited command is destructive — type y, then Enter to confirm".into(),
                    );
                    None
                } else {
                    self.phase = Phase::Idle;
                    self.pending = None;
                    self.shortcut_mode = false;
                    self.edited_command = None;
                    Some(ConfirmDecision::Edit(edited))
                }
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
                crate::prompt_user::record_history(&text);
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

#[cfg(test)]
mod approval_text_entry_tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(state: &mut LedgerState, text: &str) {
        for c in text.chars() {
            assert!(state.handle_key(key(KeyCode::Char(c))).is_none());
        }
    }

    fn safe() -> LedgerState {
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("/tmp"),
            10,
            1.0,
            InteractiveMode::Confirm,
            false,
        );
        ui.state.begin_confirm(
            "Read something".into(),
            "echo safe".into(),
            crate::agent::assess_risk("echo safe"),
        );
        ui.state
    }

    fn destructive() -> LedgerState {
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("/tmp"),
            10,
            1.0,
            InteractiveMode::Confirm,
            false,
        );
        let command = "rm -rf /tmp/bashcrab-synthetic";
        ui.state.begin_confirm(
            "Destructive fixture".into(),
            command.into(),
            crate::agent::assess_risk(command),
        );
        ui.state
    }

    #[test]
    fn typed_shortcut_letters_are_text_not_actions() {
        for word in ["exit", "yolo", "mode", "run", "instruct", "edit", "jko"] {
            let mut state = safe();
            type_text(&mut state, word);
            assert_eq!(state.input_buf, word);
            assert_eq!(state.phase, Phase::Confirm);
            assert!(state.pending.is_some());
            assert_eq!(state.mode, InteractiveMode::Confirm);
            let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
            assert!(matches!(decision, ConfirmDecision::Reject(ref text) if text == word));
        }
    }

    /// #22: the two PTY sequences from the report, key by key.
    #[test]
    fn issue_22_typed_text_rejects_and_never_edits() {
        let mut state = safe();
        type_text(&mut state, "no thanks");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::Reject(ref text) if text == "no thanks"));

        let mut state = safe();
        type_text(&mut state, "/u");
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::SwitchToHuman)
        ));

        let mut state = safe();
        type_text(&mut state, "echo human1");
        assert_eq!(state.phase, Phase::Confirm);
        assert_eq!(state.pending.as_ref().unwrap().command, "echo safe");
        // Ctrl-E with text in the field must not open the editor or drop the text.
        assert!(state
            .handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL))
            .is_none());
        assert_eq!(state.phase, Phase::Confirm);
        assert_eq!(state.input_buf, "echo human1");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::Reject(ref text) if text == "echo human1"));
    }

    #[test]
    fn safe_empty_enter_confirms_and_nonempty_rejects_verbatim() {
        let mut state = safe();
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::Run)
        ));

        let mut state = safe();
        type_text(&mut state, "  do not run  ");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(
            decision,
            ConfirmDecision::Reject(ref text) if text == "  do not run  "
        ));
        assert!(state.pending.is_none());

        let mut state = safe();
        type_text(&mut state, "   ");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::Reject(ref text) if text == "   "));
    }

    #[test]
    fn tab_needs_empty_input_and_preserves_bare_m_and_e() {
        let mut state = safe();
        type_text(&mut state, "x");
        assert!(state.handle_key(key(KeyCode::Tab)).is_none());
        assert!(!state.shortcut_mode);
        state.handle_key(key(KeyCode::Backspace));
        assert!(state.handle_key(key(KeyCode::Tab)).is_none());
        assert!(state.shortcut_mode);
        assert!(state
            .status_flash
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
            .contains("shortcut"));

        assert!(state.handle_key(key(KeyCode::Char('m'))).is_none());
        assert_eq!(state.mode, InteractiveMode::Step);
        assert!(state.handle_key(key(KeyCode::Char('e'))).is_none());
        assert_eq!(state.phase, Phase::EditCommand);
        assert_eq!(state.input_buf, "echo safe");
    }

    #[test]
    fn shortcut_edit_returns_edit_and_retains_trajectory() {
        let mut state = safe();
        state.handle_key(key(KeyCode::Tab));
        state.handle_key(key(KeyCode::Char('e')));
        state.input_buf.clear();
        type_text(&mut state, "echo edited");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(
            decision,
            ConfirmDecision::Edit(ref text) if text == "echo edited"
        ));
        let last = state.steps_log.last().unwrap();
        assert_eq!(last.command, "echo edited");
        assert!(last.edited);
    }

    #[test]
    fn editing_into_destructive_command_requires_typed_confirmation() {
        let mut state = safe();
        state.handle_key(key(KeyCode::Tab));
        state.handle_key(key(KeyCode::Char('e')));
        state.input_buf.clear();
        let edited = "rm -rf /tmp/bashcrab-edited";
        type_text(&mut state, edited);
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.phase, Phase::Confirm);
        assert!(state.pending.as_ref().unwrap().risk.requires_typed_confirm);
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        type_text(&mut state, "y");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::Edit(ref text) if text == edited));
        assert_eq!(state.steps_log.last().unwrap().command, edited);
        assert!(state.steps_log.last().unwrap().edited);
    }

    #[test]
    fn slash_commands_match_plain_ui() {
        let mut state = safe();
        type_text(&mut state, "/h");
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.phase, Phase::Confirm);
        assert!(state
            .status_flash
            .as_deref()
            .unwrap_or_default()
            .contains("/y to switch to yolo mode"));

        let mut state = safe();
        type_text(&mut state, "/c");
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.phase, Phase::Confirm);
        assert_eq!(
            state.status_flash.as_deref(),
            Some("Already in confirm mode.")
        );

        let mut state = safe();
        type_text(&mut state, "/y");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::RunAndYolo));
        assert_eq!(state.mode, InteractiveMode::Yolo);
        assert_eq!(
            state.status_flash.as_deref(),
            Some("Switched to yolo mode.")
        );

        let mut state = safe();
        type_text(&mut state, "/u");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::SwitchToHuman));
        assert_eq!(state.mode, InteractiveMode::Human);
        assert_eq!(
            state.status_flash.as_deref(),
            Some("Switched to human mode.")
        );
    }

    #[test]
    fn slash_m_enters_multiline_and_rejects_with_body() {
        let mut state = safe();
        type_text(&mut state, "/m");
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.phase, Phase::ConfirmMultiline);
        type_text(&mut state, "look");
        state.handle_key(key(KeyCode::Enter));
        type_text(&mut state, "carefully");
        state.handle_key(key(KeyCode::Esc));
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(
            decision,
            ConfirmDecision::Reject(ref text) if text == "look\ncarefully"
        ));
    }

    #[test]
    fn destructive_requires_explicit_typed_confirmation() {
        let mut state = destructive();
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.phase, Phase::Confirm);
        assert!(state.pending.is_some());

        type_text(&mut state, "no");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(decision, ConfirmDecision::Reject(ref text) if text == "no"));

        let mut state = destructive();
        type_text(&mut state, "y");
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::Run)
        ));

        let mut state = destructive();
        type_text(&mut state, "/y");
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert_eq!(state.mode, InteractiveMode::Yolo);
        type_text(&mut state, "y");
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::Run)
        ));

        let mut state = destructive();
        state.handle_key(key(KeyCode::Tab));
        assert!(state.handle_key(key(KeyCode::Char('y'))).is_none());
        assert!(state.pending.is_some());
        assert_eq!(state.input_buf, "y");
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::Run)
        ));
    }

    #[test]
    fn shortcut_navigation_is_non_accepting_and_keeps_typed_y_gate() {
        let mut state = destructive();
        state.handle_key(key(KeyCode::Tab));
        assert!(state.shortcut_mode);
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('o'),
            KeyCode::PageDown,
            KeyCode::PageUp,
            KeyCode::Down,
            KeyCode::Up,
        ] {
            assert!(state.handle_key(key(code)).is_none());
            assert!(state.pending.is_some());
            assert_eq!(state.phase, Phase::Confirm);
            assert_eq!(state.input_buf, "");
        }
        // Destructive approval still needs the explicit typed y + Enter.
        assert!(state.handle_key(key(KeyCode::Enter)).is_none());
        assert!(state.pending.is_some());
        type_text(&mut state, "y");
        assert!(matches!(
            state.handle_key(key(KeyCode::Enter)),
            Some(ConfirmDecision::Run)
        ));
    }

    #[test]
    fn shortcut_hints_stay_truthful_for_text_and_destructive_cards() {
        let mut state = safe();
        state.handle_key(key(KeyCode::Tab));
        let shortcut = state.status_flash.clone().unwrap_or_default();
        assert!(shortcut.contains("shortcut mode"), "{shortcut}");
        assert!(shortcut.contains("Enter run"), "{shortcut}");
        state.handle_key(key(KeyCode::Tab));
        let text = state.status_flash.clone().unwrap_or_default();
        assert!(text.contains("text entry"), "{text}");
        assert!(text.contains("Tab on empty"), "{text}");

        let mut state = destructive();
        state.handle_key(key(KeyCode::Tab));
        let shortcut = state.status_flash.clone().unwrap_or_default();
        assert!(shortcut.contains("y then Enter"), "{shortcut}");
        assert!(!shortcut.contains("Enter run"), "{shortcut}");
    }

    #[test]
    fn model_slash_requests_picker_without_approving_or_executing() {
        for destructive_card in [false, true] {
            let mut state = if destructive_card {
                destructive()
            } else {
                safe()
            };
            state.set_model_picker_enabled(true);
            let before_steps = state.steps_log.len();
            type_text(&mut state, "/model");
            assert!(state.handle_key(key(KeyCode::Enter)).is_none());
            assert_eq!(state.phase, Phase::Confirm);
            assert!(state.pending.is_some());
            assert_eq!(state.steps_log.len(), before_steps);
            assert!(state.take_model_picker_request());
            assert!(!state.take_model_picker_request());
            assert!(state.decision.is_none());

            // A successful choice only changes the status metadata; it is still
            // not approval. Destructive cards keep the typed-y gate.
            state.selected_model = Some("openrouter/demo/second".into());
            state.model_name = "openrouter/demo/second".into();
            if destructive_card {
                assert!(state.handle_key(key(KeyCode::Enter)).is_none());
                type_text(&mut state, "y");
            }
            assert!(matches!(
                state.handle_key(key(KeyCode::Enter)),
                Some(ConfirmDecision::Run)
            ));
            assert_eq!(
                state.selected_model.as_deref(),
                Some("openrouter/demo/second")
            );
        }
    }

    #[test]
    fn disabled_model_picker_keeps_old_rejection_text_semantics() {
        let mut state = safe();
        type_text(&mut state, "/model");
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(
            decision,
            ConfirmDecision::Reject(ref text) if text == "/model"
        ));
        assert!(!state.take_model_picker_request());
        assert!(state.pending.is_none());
    }

    #[test]
    fn model_shortcut_also_keeps_the_pending_card() {
        let mut state = safe();
        state.set_model_picker_enabled(true);
        state.handle_key(key(KeyCode::Tab));
        assert!(state.handle_key(key(KeyCode::Char('M'))).is_none());
        assert!(state.pending.is_some());
        assert_eq!(state.phase, Phase::Confirm);
        assert!(state.take_model_picker_request());
    }

    #[test]
    fn paste_is_text_and_never_executes_immediately() {
        let mut state = safe();
        state.handle_paste("exit\nrm -rf /tmp/nope");
        assert_eq!(state.input_buf, "exit\nrm -rf /tmp/nope");
        assert_eq!(state.phase, Phase::Confirm);
        assert!(state.pending.is_some());
        let decision = state.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(
            decision,
            ConfirmDecision::Reject(ref text) if text == "exit\nrm -rf /tmp/nope"
        ));
    }
}
