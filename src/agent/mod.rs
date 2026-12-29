//! Agent loop — compact, UI-agnostic core (mini-swe-agent DefaultAgent spirit).

pub mod change_diff;
pub mod display;
mod hooks;
pub mod intent;
mod interactive;
mod interrupt;
pub mod long_output;
pub mod model_switch;
mod revert;
mod risk;
mod screen_output;
mod sessions;
pub mod slash;
pub mod workspace;

pub use change_diff::{
    ChangeDiff, ChangeSnapshot, DiffOptions, DiffReport, RenderOptions as DiffRenderOptions,
    SnapshotOptions,
};
pub use display::{
    command_lines, output_lines, output_preview, summary_line, DisplayCaps, OutputMeta,
    OutputPreview,
};
pub use hooks::{
    AgentEvent, ConfirmDecision, HumanCommandResult, LimitDecision, ModelPicker, PlainUi, UiHandle,
    UiSink, STEP_RULE,
};
pub use interactive::{InteractiveAgent, InteractiveMode};
pub use interrupt::{
    ctrl_c_count, install_ctrl_c_handler, record_ctrl_c, take_ctrl_c_delta, wait_for_ctrl_c,
};
pub use model_switch::build_selected_model;
pub use risk::{assess_risk, RiskAssessment, RiskKind};
pub use slash::{
    handle_slash_line, help_text, human_command_content, interpret_confirm_line,
    interrupted_by_user, rejection_message, ConfirmLineDecision, SlashOutcome, LAST_RUN_TRAJ_NAME,
    SWITCH_HUMAN_MESSAGE, TEMPORARY_INTERRUPTION,
};

use crate::config::AgentSection;
use crate::env::Environment;
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra, Model};
use crate::template::strict_env;
use crate::trajectory::Trajectory;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tracing::debug;

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Agent runtime configuration (subset mirrored from YAML).
#[derive(Debug, Clone, Serialize)]
pub struct AgentConfig {
    pub system_template: String,
    pub instance_template: String,
    pub step_limit: u32,
    pub cost_limit: f64,
    pub wall_time_limit_seconds: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub time_budget_seconds: u64,
    pub max_consecutive_format_errors: u32,
    pub max_command_timeout: u64,
    pub output_path: Option<PathBuf>,
    /// Interaction mode (confirm / step / yolo / human).
    pub mode: InteractiveMode,
    /// Regex patterns; matching commands skip confirmation in confirm mode.
    pub whitelist_actions: Vec<String>,
    pub confirm_exit: bool,
}

impl From<&AgentSection> for AgentConfig {
    fn from(s: &AgentSection) -> Self {
        Self {
            system_template: s.system_template.clone(),
            instance_template: s.instance_template.clone(),
            step_limit: s.step_limit,
            cost_limit: s.cost_limit,
            wall_time_limit_seconds: s.wall_time_limit_seconds,
            time_budget_seconds: s.time_budget_seconds,
            max_consecutive_format_errors: s.max_consecutive_format_errors,
            max_command_timeout: s.max_command_timeout,
            output_path: s.output_path.clone(),
            mode: InteractiveMode::parse(&s.mode),
            whitelist_actions: s.whitelist_actions.clone(),
            confirm_exit: s.confirm_exit,
        }
    }
}

/// The ~100-line agent core: query → execute → observe, until exit.
pub struct DefaultAgent {
    pub config: AgentConfig,
    pub messages: Vec<Message>,
    pub model: Arc<dyn Model>,
    pub env: Arc<dyn Environment>,
    pub cost: f64,
    pub n_calls: u64,
    pub n_consecutive_format_errors: u32,
    start: Instant,
    half_time_nudge_sent: bool,
    low_time_nudge_sent: bool,
    repeat_tracker: RepeatCommandTracker,
    extra_template_vars: Map<String, Value>,
    ui: Box<dyn UiSink>,
    ctrl_c_seen: u32,
    interactive: bool,
    conversation: bool,
    sessions: sessions::Sessions,
    project_context: String,
    config_provider: Option<Arc<dyn crate::ConfigProvider<AgentConfig>>>,
    explicit_dollar_limit: bool,
    model_picker_enabled: bool,
    journal: Option<crate::trajectory::TrajectoryJournal>,
    model_builder: fn(&str) -> Result<Arc<dyn Model>>,
}

impl DefaultAgent {
    pub fn new(
        model: Arc<dyn Model>,
        env: Arc<dyn Environment>,
        config: AgentConfig,
        ui: Box<dyn UiSink>,
    ) -> Self {
        Self {
            config,
            messages: Vec::new(),
            model,
            env,
            cost: 0.0,
            n_calls: 0,
            n_consecutive_format_errors: 0,
            start: Instant::now(),
            half_time_nudge_sent: false,
            low_time_nudge_sent: false,
            repeat_tracker: RepeatCommandTracker::default(),
            extra_template_vars: Map::new(),
            ui,
            ctrl_c_seen: 0,
            interactive: false,
            conversation: false,
            sessions: sessions::Sessions::default(),
            project_context: String::new(),
            config_provider: None,
            explicit_dollar_limit: false,
            model_picker_enabled: false,
            journal: None,
            model_builder: build_selected_model,
        }
    }

    /// Construct with runtime-selected defaults, validation and dump/template hooks.
    pub fn with_config_provider(
        model: Arc<dyn Model>,
        env: Arc<dyn Environment>,
        provider: Arc<dyn crate::ConfigProvider<AgentConfig>>,
        input: Value,
        ui: Box<dyn UiSink>,
    ) -> Result<Self> {
        let config = provider.configure(input)?;
        provider.validate(&config)?;
        let mut agent = Self::new(model, env, config, ui);
        agent.config_provider = Some(provider);
        Ok(agent)
    }

    /// Identify the CLI InteractiveAgent separately from the library/batch DefaultAgent.
    pub fn set_interactive(&mut self, interactive: bool) {
        self.interactive = interactive;
    }

    /// Enable plain-text turns without changing batch/benchmark semantics.
    pub fn enable_conversation(&mut self) {
        self.conversation = true;
        self.ui.set_conversation(true);
    }

    /// Load local project instructions once, without treating their content as a template.
    pub fn load_project_context(&mut self) {
        let cwd = self
            .env
            .serialize_info()
            .pointer("/environment/cwd")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let context =
            crate::project_context::ProjectContext::load(&crate::global_config_dir(), &cwd);
        let caps = display::DisplayCaps::detect();
        for warning in &context.warnings {
            eprintln!("warning: {}", display::sanitize_terminal_text(warning));
        }
        if let Some(summary) = context.summary() {
            eprintln!(
                "{}",
                display::secondary(caps, &display::sanitize_terminal_text(&summary))
            );
        }
        self.project_context = context.render();
    }

    pub fn set_explicit_dollar_limit(&mut self, explicit: bool) {
        self.explicit_dollar_limit = explicit;
    }

    /// Enable the in-session `/model` picker.
    ///
    /// The local interactive CLI calls this explicitly; library, benchmark and
    /// piped runs leave it disabled and therefore never prompt for or fetch a
    /// catalog.
    pub fn enable_model_picker(&mut self) {
        self.enable_model_picker_with(Arc::new(crate::agent::model_switch::SharedModelPicker));
    }

    /// Inject a picker implementation (tests/embeddings) with the same semantics.
    pub fn enable_model_picker_with(&mut self, picker: Arc<dyn ModelPicker>) {
        self.model_picker_enabled = true;
        self.ui.set_model_picker(Some(picker));
        let name = self.current_model_name();
        self.ui.set_model_name(&name);
    }

    fn current_model_name(&self) -> String {
        self.model
            .get_template_vars()
            .get("model_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("model")
            .to_string()
    }

    /// Apply a picker choice before the next model request. Building can fail;
    /// in that case the existing client and displayed name remain unchanged.
    fn apply_selected_model(&mut self) {
        if !self.model_picker_enabled {
            return;
        }
        let Some(selection) = self.ui.take_model_selection() else {
            return;
        };
        let previous = self.current_model_name();
        match (self.model_builder)(&selection) {
            Ok(model) => {
                self.model = model;
                let name = self.current_model_name();
                self.ui.set_model_name(&name);
            }
            Err(_) => {
                // Never replace the working client on a failed construction.
                self.ui.set_model_name(&previous);
            }
        }
    }

    fn available_command_seconds(&self) -> u64 {
        let cap = self.config.max_command_timeout.max(1);
        let limit = self.effective_wall_limit_seconds();
        if limit == 0 {
            cap
        } else {
            hard_stop_seconds(limit)
                .saturating_sub(self.elapsed_secs())
                .min(cap)
        }
    }

    fn command_timeout(&self, requested: Option<u64>) -> Option<u64> {
        // A positive timeout is required by the runner. Once the budget is
        // exhausted even a one-second allowance would start a late command.
        let available = self.available_command_seconds();
        if available == 0 {
            return None;
        }
        // Read the environment default without rebuilding template variables.
        let seconds = requested.unwrap_or_else(|| {
            self.env
                .serialize_info()
                .pointer("/environment/timeout")
                .and_then(Value::as_u64)
                .unwrap_or(120)
        });
        Some(seconds.clamp(1, available))
    }

    fn timeout_hint(&self, used: u64) -> &'static str {
        // Recheck the budget after waiting. The last command may have used
        // more time than is now available for another attempt.
        if used >= self.available_command_seconds() {
            ". A longer run would exceed the current limit. Check partial results and resume from saved work or try a smaller approach."
        } else {
            ". Check partial results first. Request more time with the bash timeout argument (seconds) if needed."
        }
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.start.elapsed().as_secs()
    }

    fn effective_time_budget_seconds(&self) -> u64 {
        if self.config.time_budget_seconds > 0 {
            self.config.time_budget_seconds
        } else if let Some(env_budget) = budget_seconds_from_env() {
            env_budget
        } else {
            self.config.wall_time_limit_seconds
        }
    }

    fn effective_wall_limit_seconds(&self) -> u64 {
        if self.config.wall_time_limit_seconds > 0 {
            self.config.wall_time_limit_seconds
        } else {
            self.effective_time_budget_seconds()
        }
    }

    fn should_send_half_time_nudge(&self, elapsed: u64, budget: u64) -> bool {
        budget > 0 && !self.half_time_nudge_sent && elapsed.saturating_mul(2) >= budget
    }

    fn should_send_low_time_nudge(&self, elapsed: u64, budget: u64) -> bool {
        if budget == 0 || self.low_time_nudge_sent {
            return false;
        }
        let remaining = budget.saturating_sub(elapsed);
        remaining.saturating_mul(5) <= budget
    }

    fn take_time_budget_note(&mut self) -> Option<String> {
        let budget = self.effective_time_budget_seconds();
        if budget == 0 {
            return None;
        }
        let elapsed = self.elapsed_secs();
        let low = self.should_send_low_time_nudge(elapsed, budget);
        let half = !low && self.should_send_half_time_nudge(elapsed, budget);
        if low {
            self.low_time_nudge_sent = true;
            self.half_time_nudge_sent = true;
        } else if half {
            self.half_time_nudge_sent = true;
        }
        Some(format_time_budget_milestone_note(
            elapsed, budget, half, low,
        ))
    }

    /// Merge extra Jinja template variables (e.g. ProgramBench `instance`).
    pub fn set_extra_template_vars(&mut self, vars: Map<String, Value>) {
        self.extra_template_vars.extend(vars);
    }

    pub fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map: HashMap<String, Value> = if let Some(provider) = &self.config_provider {
            provider.template_vars(&self.config).into_iter().collect()
        } else {
            self.serialized_config()
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .collect()
        };
        for (k, v) in self.env.get_template_vars() {
            map.insert(k, v);
        }
        for (k, v) in self.model.get_template_vars() {
            map.insert(k, v);
        }
        let elapsed = self.elapsed_secs();
        let budget = self.effective_time_budget_seconds();
        let remaining = budget.saturating_sub(elapsed);
        map.insert("n_model_calls".into(), json!(self.n_calls));
        map.insert("model_cost".into(), json!(self.cost));
        map.insert("elapsed_seconds".into(), json!(elapsed));
        map.insert("time_budget_seconds".into(), json!(budget));
        map.insert("remaining_seconds".into(), json!(remaining));
        for (k, v) in &self.extra_template_vars {
            map.insert(k.clone(), v.clone());
        }
        map
    }

    fn render_template(&self, template: &str) -> Result<String> {
        let mut env = strict_env();
        env.add_template("t", template)?;
        let tmpl = env.get_template("t")?;
        let vars = self.get_template_vars();
        let ctx = Value::Object(vars.into_iter().collect());
        Ok(tmpl.render(ctx)?)
    }

    fn add_messages(&mut self, msgs: Vec<Message>) {
        for m in &msgs {
            // Tool observations are rendered once from CommandFinished. Emitting
            // the formatted observation as a second User message is what used to
            // duplicate every output as raw `<returncode>` / JSON text.
            if m.extra.raw_output.is_some() || m.extra.returncode.is_some() {
                continue;
            }
            self.ui.on_event(AgentEvent::MessageAdded {
                role: m.role.clone(),
                content: if m.role == "assistant" {
                    display::assistant_text(
                        &m.get_content_string(),
                        m.extra.actions.as_deref().unwrap_or_default(),
                    )
                } else {
                    m.get_content_string()
                },
            });
        }
        self.messages.extend(msgs);
    }

    /// Run until an exit message appears. Returns exit_status / submission extras.
    pub async fn run(&mut self, task: &str) -> Result<HashMap<String, String>> {
        let result = self.run_session(task).await;
        self.ui.release_terminal();
        result
    }

    async fn run_session(&mut self, task: &str) -> Result<HashMap<String, String>> {
        install_ctrl_c_handler();
        self.ctrl_c_seen = ctrl_c_count();
        self.extra_template_vars
            .insert("task".into(), Value::String(task.into()));
        self.messages.clear();
        self.journal = None;
        self.start = Instant::now();

        let system = match self.render_template(&self.config.system_template) {
            Ok(s) => s + &self.project_context,
            Err(e) => return self.fail_uncaught(e),
        };
        let instance = match self.render_template(&self.config.instance_template) {
            Ok(s) => s,
            Err(e) => return self.fail_uncaught(e),
        };
        self.add_messages(vec![self.model.format_message("system", &system)]);
        let local_input =
            self.conversation && (task.starts_with('!') || sessions::recognizes(task));
        if self.conversation {
            self.sessions = sessions::Sessions::new(self.env.cwd());
            if !local_input {
                self.sessions.request(task, 2);
            }
        }
        if !local_input {
            self.add_messages(vec![self.model.format_message("user", &instance)]);
        }

        self.ui.on_event(AgentEvent::RunStarted {
            task: task.to_string(),
        });

        let mut initial_input = local_input.then(|| task.to_string());
        let termination = wait_for_termination();
        tokio::pin!(termination);
        loop {
            let outcome = tokio::select! {
                biased;
                _ = &mut termination => Err(AgentFlowError::fatal("SystemExit", "Terminated", "")),
                result = async {
                    if let Some(text)=initial_input.take() { self.accept_input(text,true).await }
                    else { self.step().await }
                } => result,
            };
            let outcome = self.resume_interrupt(outcome).await;
            match outcome {
                Ok(()) => {
                    self.n_consecutive_format_errors = 0;
                }
                Err(AgentFlowError::Format { messages }) => {
                    if let Some(c) = messages.first().and_then(|m| m.extra.cost) {
                        self.cost += c;
                    }
                    self.ui.on_step(self.n_calls, self.cost);
                    self.n_consecutive_format_errors += 1;
                    let max = self.config.max_consecutive_format_errors;
                    self.ui
                        .on_format_error(self.n_consecutive_format_errors, max);
                    // Preserve model guidance verbatim; it is not user-authored
                    // transcript content. Only the UI notice is abbreviated.
                    self.messages.extend(messages);
                    if max > 0 && self.n_consecutive_format_errors >= max {
                        self.add_messages(vec![Message::exit(
                            "RepeatedFormatError",
                            "",
                            "RepeatedFormatError",
                        )]);
                    }
                }
                Err(AgentFlowError::Fatal { messages }) => {
                    let detail = messages
                        .first()
                        .map(|m| m.content_str().to_string())
                        .unwrap_or_default();
                    let name = messages
                        .first()
                        .and_then(|m| m.extra.exit_status.clone())
                        .unwrap_or_else(|| "RuntimeError".into());
                    if name == "KeyboardInterrupt" {
                        self.save_final_trajectory()?;
                        return Err(BashcrabError::Uncaught {
                            name,
                            message: String::new(),
                        });
                    }
                    self.add_messages(messages);
                    self.save_final_trajectory()?;
                    return Err(BashcrabError::Uncaught {
                        name,
                        message: detail,
                    });
                }
                Err(e) => {
                    self.add_messages(e.into_messages());
                }
            }

            self.save_checkpoint()?;

            if self
                .messages
                .last()
                .map(|m| m.role == "exit")
                .unwrap_or(false)
            {
                break;
            }
        }

        self.save_final_trajectory()?;
        let extra = self.messages.last().map(|m| &m.extra);
        let mut result = HashMap::new();
        if let Some(e) = extra {
            if let Some(s) = &e.exit_status {
                result.insert("exit_status".into(), s.clone());
            }
            if let Some(s) = &e.submission {
                result.insert("submission".into(), s.clone());
            }
        }

        self.ui.on_event(AgentEvent::RunFinished {
            exit_status: result.get("exit_status").cloned().unwrap_or_default(),
            submission: result.get("submission").cloned().unwrap_or_default(),
            steps: self.n_calls,
            cost: self.cost,
        });

        Ok(result)
    }

    async fn step(&mut self) -> std::result::Result<(), AgentFlowError> {
        let result = if take_ctrl_c_delta(&mut self.ctrl_c_seen) > 0 {
            Err(AgentFlowError::fatal("KeyboardInterrupt", "", ""))
        } else {
            match self.query().await {
                Ok(message)
                    if self.conversation
                        && message.extra.actions.as_ref().is_none_or(Vec::is_empty)
                        && !message.content_str().trim().is_empty() =>
                {
                    self.finish_turn(&message.content_str()).await
                }
                Ok(message) => self.execute_actions(message).await,
                Err(e) => Err(e),
            }
        };
        result
    }

    async fn resume_interrupt(
        &mut self,
        result: std::result::Result<(), AgentFlowError>,
    ) -> std::result::Result<(), AgentFlowError> {
        if self.interactive
            && result.as_ref().err().is_some_and(|e| {
                e.messages()
                    .iter()
                    .any(|m| m.extra.exit_status.as_deref() == Some("KeyboardInterrupt"))
            })
        {
            self.ctrl_c_seen = ctrl_c_count();
            let note = self.ui.prompt_interrupt_comment().await;
            if ctrl_c_count() != self.ctrl_c_seen {
                self.ctrl_c_seen = ctrl_c_count();
                return Err(AgentFlowError::fatal(
                    "KeyboardInterrupt",
                    "",
                    "KeyboardInterrupt",
                ));
            }
            if let Some(error) = self.ui.input_error() {
                if error == "InteractiveExit" {
                    return Err(self.input_failure());
                }
                return Err(AgentFlowError::fatal(error, "", error));
            }
            self.config.mode = self.ui.mode();
            let note = slash::finalize_interrupt_note(&note);
            return Err(AgentFlowError::user_interruption(
                interrupted_by_user(&note),
                "UserInterruption",
            ));
        }
        result
    }

    async fn apply_steering(&mut self) -> std::result::Result<bool, AgentFlowError> {
        let queued = self.ui.take_steering();
        let mut had_input = false;
        for text in queued {
            if self.conversation && sessions::recognizes(&text) {
                self.ui
                    .session_notice("Use session commands at the idle prompt.");
            } else {
                had_input = true;
                self.accept_input(text, false).await?;
            }
        }
        Ok(had_input)
    }

    async fn accept_input(
        &mut self,
        mut text: String,
        prompt_after_command: bool,
    ) -> std::result::Result<(), AgentFlowError> {
        loop {
            if self.conversation && sessions::recognizes(&text) {
                let notice = self
                    .session_command(&text)
                    .unwrap_or_else(|e| format!("Session · {e}"));
                self.ui.session_notice(&notice);
                match self.ui.on_agent_wants_to_finish("").await {
                    ConfirmDecision::Instruct(next) => {
                        text = next;
                        continue;
                    }
                    _ if self.ui.input_error().is_some() => return Err(self.input_failure()),
                    _ => {
                        return Err(AgentFlowError::submitted(Message::exit(
                            "",
                            "",
                            "Submitted",
                        )))
                    }
                }
            }
            let hidden = text.starts_with("!!");
            let Some(command) = text.strip_prefix(if hidden { "!!" } else { "!" }) else {
                self.ui.on_event(AgentEvent::MessageAdded {
                    role: "input".into(),
                    content: text.clone(),
                });
                self.add_messages(vec![self.model.format_message("user", &text)]);
                if self.conversation {
                    self.sessions.request(&text, self.messages.len());
                }
                return Ok(());
            };
            let command = command.to_string();
            let risk = assess_risk(&command);
            if risk.requires_typed_confirm {
                let decision = self.ui.confirm_command("", &command, &risk).await;
                if !matches!(decision, ConfirmDecision::Run) {
                    return Err(AgentFlowError::user_interruption(
                        "User command rejected",
                        "UserRejection",
                    ));
                }
            }
            let timeout = self
                .command_timeout(None)
                .ok_or_else(AgentFlowError::time_exceeded)?;
            self.ui.on_event(AgentEvent::CommandExecuting {
                command: command.clone(),
                risk,
            });
            let start = Instant::now();
            self.ui.begin_work();
            let result = {
                let action = crate::model::Action {
                    command: command.clone(),
                    tool_call_id: None,
                    timeout: None,
                };
                let execution = self.env.execute(&action, None, Some(timeout));
                tokio::pin!(execution);
                loop {
                    tokio::select! {
                        result=&mut execution=>break result,
                        _=self.ui.working_input()=>{},
                    }
                }
            };
            self.ui.end_work();
            let output = result?;
            if output.extra.get("exception_type").and_then(Value::as_str)
                == Some("KeyboardInterrupt")
            {
                return Err(AgentFlowError::fatal("KeyboardInterrupt", "", ""));
            }
            self.ui.on_event(AgentEvent::CommandFinished {
                command: command.clone(),
                returncode: output.returncode,
                output: output.output.clone(),
                duration_ms: start.elapsed().as_millis() as u64,
                timed_out: false,
            });
            if !hidden {
                self.add_messages(vec![self.model.format_message(
                    "user",
                    &format!(
                        "User ran: {command}\nExit code: {}\n{}",
                        output.returncode, output.output
                    ),
                )]);
            }
            self.save_checkpoint()
                .map_err(|e| AgentFlowError::fatal(e.exception_name(), e.to_string(), ""))?;
            if !prompt_after_command {
                return Ok(());
            }
            match self.ui.on_agent_wants_to_finish("").await {
                ConfirmDecision::Instruct(next) => text = next,
                _ => {
                    return Err(AgentFlowError::submitted(Message::exit(
                        "",
                        "",
                        "Submitted",
                    )))
                }
            }
        }
    }

    async fn finish_turn(&mut self, answer: &str) -> std::result::Result<(), AgentFlowError> {
        self.record_answer(answer);
        if self.apply_steering().await? {
            self.ui.show_answer(answer);
            return Ok(());
        }
        self.save_checkpoint()
            .map_err(|e| AgentFlowError::fatal(e.exception_name(), e.to_string(), ""))?;
        if !self.config.confirm_exit {
            return Err(AgentFlowError::submitted(Message::exit(
                "",
                answer,
                "Submitted",
            )));
        }
        let decision = self.ui.on_agent_wants_to_finish(answer).await;
        if self.ui.input_error().is_some() || ctrl_c_count() != self.ctrl_c_seen {
            return Err(self.input_failure());
        }
        match decision {
            ConfirmDecision::Instruct(task)
            | ConfirmDecision::Reject(task)
            | ConfirmDecision::Edit(task) => self.accept_input(task, true).await,
            ConfirmDecision::SwitchToHuman => {
                self.config.mode = InteractiveMode::Human;
                self.ui.set_mode(InteractiveMode::Human);
                Ok(())
            }
            _ => Err(AgentFlowError::submitted(Message::exit(
                "",
                answer,
                "Submitted",
            ))),
        }
    }

    fn input_failure(&self) -> AgentFlowError {
        if self.ui.input_error() == Some("InteractiveExit") {
            return AgentFlowError::submitted(Message::exit("", "", "Submitted"));
        }
        let kind = if ctrl_c_count() != self.ctrl_c_seen {
            "KeyboardInterrupt"
        } else {
            "EOFError"
        };
        AgentFlowError::fatal(kind, "", kind)
    }

    async fn query(&mut self) -> std::result::Result<Message, AgentFlowError> {
        self.apply_steering().await?;
        // Human mode: user types bash; model is skipped until mode switches.
        if self.config.mode == InteractiveMode::Human || self.ui.mode() == InteractiveMode::Human {
            let human = self.ui.prompt_human_command().await;
            match human {
                HumanCommandResult::Command(command) => {
                    // Exact mini interactive human-mode format (space after colon).
                    let content = human_command_content(&command);
                    let message = Message {
                        role: "user".into(),
                        content: Some(content.into()),
                        extra: MessageExtra {
                            actions: Some(vec![Action {
                                command,
                                tool_call_id: None,
                                timeout: None,
                            }]),
                            ..MessageExtra::default()
                        },
                        rest: HashMap::new(),
                    };
                    self.add_messages(vec![message.clone()]);
                    return Ok(message);
                }
                HumanCommandResult::SwitchMode(mode) => {
                    self.config.mode = mode;
                    self.ui.set_mode(mode);
                    // Fall through to model query after leaving human mode.
                }
                HumanCommandResult::Quit => {
                    return Err(self.input_failure());
                }
            }
        }

        // Switch only after the old client has formatted its own observations.
        self.apply_selected_model();
        let plan = self.model.is_chatgpt_plan();
        if plan
            && (self.explicit_dollar_limit
                || ["MSWEA_GLOBAL_COST_LIMIT", "BASHCRAB_GLOBAL_COST_LIMIT"]
                    .iter()
                    .any(|k| {
                        std::env::var(k)
                            .ok()
                            .and_then(|v| v.parse::<f64>().ok())
                            .is_some_and(|v| v > 0.0)
                    }))
        {
            return Err(AgentFlowError::fatal(
                "ConfigError",
                "ChatGPT plan usage cannot enforce a dollar cap. Use a step limit.",
                "",
            ));
        }
        if plan {
            self.ui.set_model_name(&self.current_model_name());
        }
        if plan
            && self.n_calls
                >= u64::from(if self.config.step_limit == 0 {
                    30
                } else {
                    self.config.step_limit
                })
        {
            return Err(AgentFlowError::limits_exceeded());
        }
        // Limits
        loop {
            let steps_hit =
                self.config.step_limit > 0 && self.n_calls >= self.config.step_limit as u64;
            let cost_hit =
                !plan && self.config.cost_limit > 0.0 && self.cost >= self.config.cost_limit;
            if steps_hit || cost_hit {
                match self
                    .ui
                    .on_limits_exceeded(
                        self.n_calls,
                        self.config.step_limit,
                        self.cost,
                        self.config.cost_limit,
                    )
                    .await
                {
                    LimitDecision::Raise {
                        step_limit,
                        cost_limit,
                    } => {
                        self.config.step_limit = step_limit;
                        self.config.cost_limit = cost_limit;
                        continue;
                    }
                    LimitDecision::Stop => return Err(AgentFlowError::limits_exceeded()),
                    LimitDecision::Error { kind, message } => {
                        return Err(AgentFlowError::fatal(kind, &message, &message))
                    }
                }
            }
            break;
        }

        let limit = self.effective_wall_limit_seconds();
        let hard_stop = std::time::Duration::from_secs(hard_stop_seconds(limit));
        if limit > 0 && self.start.elapsed() >= hard_stop {
            return Err(AgentFlowError::time_exceeded());
        }

        self.n_calls += 1;
        self.ui.on_event(AgentEvent::QueryStarted {
            step: self.n_calls,
            cost: self.cost,
        });

        self.ui.begin_work();
        let result = {
            let model = &self.model;
            let messages = &self.messages;
            let conversation = self.conversation;
            let query = async {
                if conversation {
                    model.query_conversation(messages).await
                } else {
                    model.query(messages).await
                }
            };
            tokio::pin!(query);
            tokio::select! {
                biased;
                _ = wait_for_ctrl_c(self.ctrl_c_seen) => Err(AgentFlowError::fatal("KeyboardInterrupt", "", "")),
                _ = self.ui.working_input() => Err(AgentFlowError::fatal("KeyboardInterrupt", "", "")),
                // A slow response or retry backoff must leave time for the final save.
                _ = tokio::time::sleep(hard_stop.saturating_sub(self.start.elapsed())), if limit > 0 => Err(AgentFlowError::time_exceeded()),
                result = &mut query => result,
            }
        };
        self.ui.end_work();
        // A model's Tokio SIGINT subscriber can wake before our counter listener.
        // Consume that same signal before opening the interruption prompt; otherwise
        // it can be mistaken for a second Ctrl+C inside the prompt.
        if result.as_ref().err().is_some_and(|e| {
            e.messages()
                .iter()
                .any(|m| m.extra.exit_status.as_deref() == Some("KeyboardInterrupt"))
        }) {
            tokio::select! {
                _ = wait_for_ctrl_c(self.ctrl_c_seen) => {},
                _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {},
            }
        }
        let message = result?;
        if self.conversation || plan {
            self.ui
                .usage(message.extra.response.as_ref(), message.extra.cost);
        }
        if let Some(c) = message.extra.cost {
            self.cost += c;
        }
        self.ui.on_step(self.n_calls, self.cost);
        self.add_messages(vec![message.clone()]);
        Ok(message)
    }

    /// Exact mini `_should_ask_confirmation`: confirm mode and not whitelisted.
    fn should_ask_confirmation(&self, command: &str) -> bool {
        let mode = self.ui.mode();
        match mode {
            InteractiveMode::Confirm => !self
                .config
                .whitelist_actions
                .iter()
                .any(|pat| whitelist_matches(pat, command)),
            // bashcrab Ledger "STEP" always confirms (beyond mini's three modes).
            InteractiveMode::Step => true,
            // mini yolo/human: never confirm. Typed-`y` for destructive is a
            // bashcrab UI extra applied separately in [`Self::needs_typed_y_gate`].
            InteractiveMode::Yolo | InteractiveMode::Human => false,
        }
    }

    /// bashcrab extra ON TOP of mini: typed-`y` for destructive commands.
    fn needs_typed_y_gate(&self, command: &str) -> bool {
        if self.ui.mode() == InteractiveMode::Human {
            return false;
        }
        assess_risk(command).requires_typed_confirm
    }

    async fn apply_confirm_decision(
        &mut self,
        decision: ConfirmDecision,
        _original_command: &str,
        command: &mut String,
    ) -> std::result::Result<(), AgentFlowError> {
        match decision {
            ConfirmDecision::Run => Ok(()),
            ConfirmDecision::RunAndYolo => {
                self.config.mode = InteractiveMode::Yolo;
                self.ui.set_mode(InteractiveMode::Yolo);
                Ok(())
            }
            ConfirmDecision::Edit(edited) => {
                *command = edited;
                Ok(())
            }
            ConfirmDecision::SwitchToHuman => {
                self.config.mode = InteractiveMode::Human;
                self.ui.set_mode(InteractiveMode::Human);
                Err(AgentFlowError::user_interruption(
                    SWITCH_HUMAN_MESSAGE.to_string(),
                    "UserRejection",
                ))
            }
            ConfirmDecision::Reject(note) => Err(AgentFlowError::user_interruption(
                rejection_message(&note),
                "UserRejection",
            )),
            ConfirmDecision::Instruct(note) => Err(AgentFlowError::user_interruption(
                format!("The user added a new task: {note}"),
                "UserNewTask",
            )),
            ConfirmDecision::Quit => Err(self.input_failure()),
        }
    }

    async fn execute_actions(
        &mut self,
        message: Message,
    ) -> std::result::Result<(), AgentFlowError> {
        let mut actions = message.extra.actions.clone().unwrap_or_default();
        if actions.is_empty() {
            return Ok(());
        }

        let thought = extract_thought(message.content_str().as_ref());

        // mini `_ask_confirmation_or_interrupt`: one prompt for the whole batch
        // when any command needs confirm-mode confirmation.
        let mini_confirm = actions
            .iter()
            .any(|a| self.should_ask_confirmation(&a.command));
        if mini_confirm {
            // Prefer a non-whitelisted command for the prompt; fall back to first.
            let (prompt_cmd, risk) = actions
                .iter()
                .find(|a| self.should_ask_confirmation(&a.command))
                .map(|a| {
                    let mut r = assess_risk(&a.command);
                    // If any sibling is destructive, surface typed-y on the batch prompt.
                    if actions
                        .iter()
                        .any(|x| assess_risk(&x.command).requires_typed_confirm)
                    {
                        r.requires_typed_confirm = true;
                        if r.summary.is_empty() {
                            r.summary = "destructive command in batch".into();
                        }
                    }
                    (a.command.clone(), r)
                })
                .unwrap_or_else(|| {
                    let c = actions[0].command.clone();
                    (c.clone(), assess_risk(&c))
                });
            let display = if actions.len() == 1 {
                prompt_cmd
            } else {
                format!(
                    "{} action(s): {}",
                    actions.len(),
                    actions
                        .iter()
                        .map(|a| a.command.as_str())
                        .collect::<Vec<_>>()
                        .join(" ; ")
                )
            };
            let action_commands: Vec<String> = actions.iter().map(|a| a.command.clone()).collect();
            let decision = self
                .ui
                .confirm_commands(&thought, &action_commands, &risk)
                .await;
            // An edit to a combined preview is not approval of the original actions.
            let decision = match decision {
                ConfirmDecision::Edit(_) if actions.len() > 1 => ConfirmDecision::Reject(
                    "Cannot edit multiple actions at once. Propose one action at a time.".into(),
                ),
                other => other,
            };
            let mut scratch = display.clone();
            if let Err(e) = self
                .apply_confirm_decision(decision, &display, &mut scratch)
                .await
            {
                // D059: still emit observation placeholders (mini try/finally).
                self.add_observation_messages(&actions, &[])?;
                return Err(e);
            }
            if actions.len() == 1 {
                self.record_edited_action(&actions[0], &scratch);
                actions[0].command = scratch;
            }
        }

        let mut next_input = None;
        let mut outputs = Vec::new();
        // D059 — mini `execute_actions` try/finally: always add observations for
        // whatever ran before Submitted / interruption / other error.
        let mut pending_err: Option<AgentFlowError> = None;

        for action in &actions {
            if ctrl_c_count() != self.ctrl_c_seen {
                pending_err = Some(AgentFlowError::fatal("KeyboardInterrupt", "", ""));
                break;
            }
            let mut command = action.command.clone();
            let risk = assess_risk(&command);

            // Typed-`y` gate ON TOP of mini (yolo + confirm already approved).
            // Skip if we already went through the batch confirm above for confirm mode
            // and that prompt included typed-y — still re-check per command when the
            // batch prompt was non-destructive but this command is destructive, or
            // when mode is yolo (mini never confirms; we still gate destructive).
            let need_typed =
                self.needs_typed_y_gate(&command) && (!mini_confirm || risk.requires_typed_confirm);
            // If mini_confirm already ran with typed-y on the batch, PlainUi/Ledger
            // already required `y`. Re-prompting every sibling is noisy; only gate
            // when we did not already mini-confirm, or when this is a yolo path.
            let decision = if need_typed && !mini_confirm {
                self.ui.confirm_command(&thought, &command, &risk).await
            } else if need_typed && mini_confirm && self.ui.mode() == InteractiveMode::Yolo {
                // Switched to yolo mid-batch via /y on confirm — still gate destructive.
                self.ui.confirm_command(&thought, &command, &risk).await
            } else {
                ConfirmDecision::Run
            };

            if let Err(e) = self
                .apply_confirm_decision(decision, &action.command, &mut command)
                .await
            {
                pending_err = Some(e);
                break;
            }

            self.record_edited_action(action, &command);
            // The pre-snapshot is taken after approval and immediately before
            // execution. It is UI-only and never enters messages/trajectory.
            let snapshot_root = self.change_snapshot_root();
            let snapshot_before = capture_change_snapshot(snapshot_root.clone()).await;
            // A previous command or its approval may have used the remaining
            // time. Keep completed outputs and mark the rest as unexecuted.
            let Some(timeout) = self.command_timeout(action.timeout) else {
                self.add_observation_messages(&actions, &outputs)?;
                return Err(AgentFlowError::time_exceeded());
            };
            self.ui.on_event(AgentEvent::CommandExecuting {
                command: command.clone(),
                risk: risk.clone(),
            });

            let started = Instant::now();
            let exec_action = crate::model::Action {
                command: command.clone(),
                tool_call_id: action.tool_call_id.clone(),
                timeout: action.timeout,
            };
            // The status line only needs the newest preview, even if a command
            // writes faster than the UI can draw. Never queue the full stream.
            let (output_tx, mut output_rx) = tokio::sync::watch::channel(String::new());
            let mut preview_open = self.ui.wants_live_output();
            let on_output: Option<crate::env::OutputLineCallback> = if preview_open {
                Some(Box::new(move |line| {
                    let _ = output_tx.send(line.to_string());
                }))
            } else {
                None
            };
            let environment = Arc::clone(&self.env);
            let execution =
                environment.execute_with_output(&exec_action, None, Some(timeout), on_output);
            tokio::pin!(execution);
            self.ui.begin_work();
            let result = loop {
                tokio::select! {
                    result = &mut execution => break result,
                    _ = self.ui.working_input() => {},
                    updated = output_rx.changed(), if preview_open => {
                        if updated.is_err() { preview_open = false; continue; }
                        let line = output_rx.borrow_and_update().clone();
                        self.ui.on_event(AgentEvent::CommandOutputLine {
                            command: command.clone(),
                            line,
                        });
                    }
                }
            };
            self.ui.end_work();
            let duration_ms = started.elapsed().as_millis() as u64;
            let snapshot_after = if snapshot_before.is_some() {
                capture_change_snapshot(snapshot_root).await
            } else {
                None
            };

            match result {
                Ok(mut output) => {
                    if output.extra.get("exception_type").and_then(Value::as_str)
                        == Some("TimeoutExpired")
                    {
                        output
                            .extra
                            .insert("timeout_seconds".into(), json!(timeout));
                        output.exception_info.push_str(self.timeout_hint(timeout));
                    }
                    self.ui.on_event(AgentEvent::CommandFinished {
                        command: command.clone(),
                        returncode: output.returncode,
                        output: output.output.clone(),
                        duration_ms,
                        timed_out: output.exception_info.contains("Timeout"),
                    });
                    self.emit_change_diff(&command, snapshot_before, snapshot_after);
                    let interrupted = output.extra.get("exception_type").and_then(Value::as_str)
                        == Some("KeyboardInterrupt");
                    if interrupted {
                        pending_err = Some(AgentFlowError::fatal("KeyboardInterrupt", "", ""));
                        break;
                    }
                    long_output::persist(self.env.as_ref(), &mut output).await;
                    outputs.push(output);
                }
                Err(AgentFlowError::Submitted { messages }) => {
                    self.emit_change_diff(&command, snapshot_before, snapshot_after);
                    // A submit queued in the same turn cannot have taken the
                    // installer timeout into account. Return the observations
                    // first, without running any privileged repair ourselves.
                    if actions
                        .iter()
                        .zip(&outputs)
                        .any(|(action, output)| interrupted_package_command(action, output))
                    {
                        outputs.push(CommandOutput {
                            returncode: -1,
                            output: "Submission deferred. Check the interrupted installation, then submit in a separate call.".into(),
                            ..Default::default()
                        });
                        break;
                    }
                    let submission = messages
                        .first()
                        .and_then(|m| m.extra.submission.clone())
                        .unwrap_or_default();
                    if !self.config.confirm_exit {
                        pending_err = Some(AgentFlowError::Submitted { messages });
                        break;
                    }
                    if self.conversation {
                        if submission.trim().is_empty() {
                            self.ui.session_notice("The model finished without an answer. You can ask it to summarize the results.");
                        }
                        self.record_answer(&submission);
                    }
                    let decision = self.ui.on_agent_wants_to_finish(&submission).await;
                    if self.ui.input_error().is_some() || ctrl_c_count() != self.ctrl_c_seen {
                        pending_err = Some(self.input_failure());
                        break;
                    }
                    if self.conversation {
                        if let ConfirmDecision::Instruct(task)
                        | ConfirmDecision::Reject(task)
                        | ConfirmDecision::Edit(task) = &decision
                        {
                            next_input = Some(task.clone());
                            break;
                        }
                    }
                    pending_err = Some(match decision {
                        ConfirmDecision::Instruct(task)
                        | ConfirmDecision::Reject(task)
                        | ConfirmDecision::Edit(task) => AgentFlowError::user_interruption(
                            format!("The user added a new task: {task}"),
                            "UserNewTask",
                        ),
                        ConfirmDecision::SwitchToHuman => {
                            self.config.mode = InteractiveMode::Human;
                            self.ui.set_mode(InteractiveMode::Human);
                            AgentFlowError::user_interruption(
                                "Switched to human mode.",
                                "UserInterruption",
                            )
                        }
                        ConfirmDecision::Quit
                        | ConfirmDecision::Run
                        | ConfirmDecision::RunAndYolo => AgentFlowError::Submitted { messages },
                    });
                    break;
                }
                Err(e) => {
                    self.emit_change_diff(&command, snapshot_before, snapshot_after);
                    pending_err = Some(e);
                    break;
                }
            }
        }

        if self.interactive || pending_err.is_none() {
            self.add_observation_messages(&actions, &outputs)?;
        }
        if let Some(e) = pending_err {
            return Err(e);
        }
        if let Some(text) = next_input {
            return self.accept_input(text, true).await;
        }
        Ok(())
    }

    /// Snapshot root for an interactive visible UI on a genuinely local
    /// environment. Benchmarks/library UIs and remote targets return None.
    fn change_snapshot_root(&self) -> Option<PathBuf> {
        if !self.interactive || !self.ui.supports_change_snapshots() {
            return None;
        }
        self.env.cwd()
    }

    /// Emit UI-only changes that happened between the two command snapshots.
    fn emit_change_diff(
        &mut self,
        command: &str,
        before: Option<ChangeSnapshot>,
        after: Option<ChangeSnapshot>,
    ) {
        let (Some(before), Some(after)) = (before, after) else {
            return;
        };
        let report = before.diff(&after, &DiffOptions::default());
        if report.is_empty() {
            return;
        }
        if self.conversation {
            self.ui.capture_edits(&before, &after);
        }
        self.ui.on_event(AgentEvent::DiffAvailable {
            command: command.to_string(),
            report,
        });
    }

    fn record_edited_action(&mut self, original: &Action, command: &str) {
        if original.command == command {
            return;
        }
        if let Some(message) = self
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.extra.actions.is_some())
        {
            if let Some(actions) = &mut message.extra.actions {
                if let Some(action) = actions.iter_mut().find(|a| {
                    a.command == original.command && a.tool_call_id == original.tool_call_id
                }) {
                    action.command = command.to_string();
                }
            }
            if let Some(crate::model::MessageContent::Text(text)) = &mut message.content {
                *text = text.replace(&original.command, command);
            }
            if let Some(crate::model::MessageContent::Blocks(blocks)) = &mut message.content {
                for block in blocks {
                    update_command_value(block, original, command);
                }
            }
            if let Some(response) = &mut message.extra.response {
                update_command_value(response, original, command);
            }
            if let Some(output) = message.extra.other.get_mut("chatgpt_output") {
                update_command_value(output, original, command);
            }
            if let Some(output) = message.rest.get_mut("output") {
                update_command_value(output, original, command);
            }
            if let Some(calls) = message
                .rest
                .get_mut("tool_calls")
                .and_then(Value::as_array_mut)
            {
                for call in calls {
                    if call["id"].as_str() == original.tool_call_id.as_deref() {
                        if let Some(args) = call["function"]["arguments"].as_str() {
                            if let Ok(mut args) = serde_json::from_str::<Value>(args) {
                                args["command"] = json!(command);
                                call["function"]["arguments"] = json!(args.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    /// Format + append observation messages (D059 finally path).
    fn add_observation_messages(
        &mut self,
        actions: &[crate::model::Action],
        outputs: &[CommandOutput],
    ) -> std::result::Result<(), AgentFlowError> {
        // Let each model formatter decide how to represent unexecuted actions:
        // tool-call models pad them; text models emit only completed outputs.
        let vars = self.get_template_vars();
        let views: Vec<_> = outputs.iter().map(long_output::view).collect();
        let mut obs = self
            .model
            .format_observation_messages(actions, &views, &vars)
            .map_err(|e| AgentFlowError::user_interruption(e.to_string(), "TemplateError"))?;
        if let Some(note) = self.take_time_budget_note() {
            if let Some(last) = obs.last_mut() {
                append_observation_note(last, &note);
            }
        }
        for ((message, output), action) in obs.iter_mut().zip(outputs).zip(actions) {
            if let Some(note) = long_output::notice(output) {
                append_observation_note(message, &note);
                message.extra.raw_output = Some(output.output.clone());
            }
            if interrupted_package_command(action, output) {
                append_observation_note(message, "Package-manager command was cut off. Wait for any running installer to release the lock. Never delete lock files. Check `dpkg --audit` before submitting. If interrupted, run `dpkg --configure -a` with a sufficient timeout, then verify the audit is clean.");
            }
        }
        let mut repeat_note = None;
        for (action, output) in actions.iter().zip(outputs.iter()) {
            if let Some(n) =
                self.repeat_tracker
                    .record(&action.command, output.returncode, &output.output)
            {
                repeat_note = Some(n);
            }
        }
        if let (Some(note), Some(last)) = (repeat_note, obs.last_mut()) {
            append_observation_note(last, &note);
            self.ui.on_repeated_command(&note);
        }
        self.add_messages(obs);
        Ok(())
    }

    /// D243: record exit message with exception_str/traceback, save, re-raise.
    fn fail_uncaught(&mut self, err: BashcrabError) -> Result<HashMap<String, String>> {
        let msg = err.to_string();
        let mut exit = Message::exit(msg.as_str(), "", err.exception_name());
        exit.extra.exception_str = Some(msg.clone());
        exit.extra.traceback = Some(format!("{err:?}"));
        self.add_messages(vec![exit]);
        let _ = self.save_final_trajectory();
        Err(err)
    }

    fn save_checkpoint(&mut self) -> Result<()> {
        let Some(path) = &self.config.output_path else {
            return Ok(());
        };
        if self.journal.is_none() {
            self.journal = Some(crate::trajectory::TrajectoryJournal::create(
                &path.with_extension("jsonl"),
            )?);
        }
        let metadata = self.trajectory_metadata();
        self.journal
            .as_mut()
            .unwrap()
            .checkpoint(&metadata, &self.messages)
    }

    pub fn save_trajectory(&self) -> Result<()> {
        if let Some(path) = &self.config.output_path {
            self.trajectory().save(path)?;
            debug!(path = %path.display(), "saved trajectory");
        }
        Ok(())
    }

    fn save_final_trajectory(&mut self) -> Result<()> {
        self.save_trajectory()?;
        self.journal = None;
        if let Some(path) = &self.config.output_path {
            let journal_path = path.with_extension("jsonl");
            if journal_path != *path {
                let _ = std::fs::remove_file(&journal_path);
            }
        }
        Ok(())
    }

    fn serialized_config(&self) -> Value {
        if let Some(provider) = &self.config_provider {
            return provider.serialize(&self.config);
        }
        let mut value = serde_json::to_value(&self.config).unwrap_or(json!({}));
        if self.model.is_chatgpt_plan() {
            value["cost_limit"] = Value::Null;
            if self.config.step_limit == 0 {
                value["step_limit"] = json!(30);
            }
        }
        if !self.interactive {
            if let Some(obj) = value.as_object_mut() {
                for key in ["mode", "whitelist_actions", "confirm_exit"] {
                    obj.remove(key);
                }
            }
        }
        value
    }

    pub fn trajectory(&self) -> Trajectory {
        let mut trajectory = self.trajectory_metadata();
        trajectory.messages = self.messages.clone();
        trajectory
    }

    fn trajectory_metadata(&self) -> Trajectory {
        let mut trajectory = Trajectory::new(
            Vec::new(),
            self.cost,
            self.n_calls,
            self.serialized_config(),
            self.model.serialize_info(),
            self.env.serialize_info(),
        );
        if let Some(extra) = self.messages.last().map(|m| &m.extra) {
            trajectory.info.exit_status = extra.exit_status.clone().unwrap_or_default();
            trajectory.info.submission = extra.submission.clone().unwrap_or_default();
        }
        if self.interactive {
            trajectory.info.config["agent_type"] =
                json!("minisweagent.agents.interactive.InteractiveAgent");
        }
        trajectory
    }
}

/// Bounded, safe worktree capture on the blocking pool. Any error means the UI
/// simply omits a diff; it never affects the command result or trajectory.
async fn capture_change_snapshot(root: Option<PathBuf>) -> Option<ChangeSnapshot> {
    let root = root?;
    let options = SnapshotOptions::default();
    tokio::task::spawn_blocking(move || ChangeSnapshot::capture(root, &options).ok())
        .await
        .ok()
        .flatten()
}

fn update_command_value(value: &mut Value, original: &Action, command: &str) {
    match value {
        Value::Array(items) => {
            for item in items {
                update_command_value(item, original, command);
            }
        }
        Value::Object(obj) => {
            for (key, value) in obj.iter_mut() {
                if let Value::String(text) = value {
                    if key == "command" && text == &original.command {
                        *text = command.to_string();
                    } else if key == "text" || key == "content" {
                        *text = text.replace(&original.command, command);
                    } else if key == "arguments" {
                        if let Ok(mut args) = serde_json::from_str::<Value>(text) {
                            update_command_value(&mut args, original, command);
                            *text = args.to_string();
                        }
                    }
                } else {
                    update_command_value(value, original, command);
                }
            }
        }
        _ => {}
    }
}

/// Emulate Python `re.match(pat, command)` — match only at the start of the string.
pub fn whitelist_matches(pat: &str, command: &str) -> bool {
    let Ok(re) = Regex::new(pat) else {
        return false;
    };
    match re.find(command) {
        Some(m) => m.start() == 0,
        None => false,
    }
}

/// Pull a short thought summary from the assistant message (text before the fence).
pub fn extract_thought(content: &str) -> String {
    let before = content.split("```").next().unwrap_or(content).trim();
    let cleaned = before
        .trim_start_matches("THOUGHT:")
        .trim_start_matches("Thought:")
        .trim();
    let one_line: String = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if one_line.chars().count() > 100 {
        let truncated: String = one_line.chars().take(97).collect();
        format!("{truncated}...")
    } else {
        one_line
    }
}

fn format_budget_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h{m:02}m{s:02}s")
    } else if m > 0 && s == 0 {
        format!("{m}m")
    } else if m > 0 {
        format!("{m}m{s:02}s")
    } else {
        format!("{s}s")
    }
}

fn budget_seconds_from_env() -> Option<u64> {
    const KEYS: &[&str] = &[
        "BASHCRAB_TIME_BUDGET_SECONDS",
        "HARBOR_AGENT_TIMEOUT_SEC",
        "HARBOR_AGENT_TIMEOUT",
        "BASHCRAB_WALL_TIME_LIMIT_SECONDS",
        "MSWEA_WALL_TIME_LIMIT_SECONDS",
    ];
    for key in KEYS {
        if let Some(secs) = std::env::var(key)
            .ok()
            .and_then(|raw| parse_timeout_seconds(&raw))
        {
            return Some(secs);
        }
    }
    None
}

fn parse_timeout_seconds(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_end_matches('s').trim();
    let parsed = trimmed.parse::<f64>().ok()?;
    if parsed.is_finite() && parsed > 0.0 {
        Some(parsed.ceil() as u64)
    } else {
        None
    }
}

fn hard_stop_seconds(limit: u64) -> u64 {
    if limit > 60 {
        limit.saturating_sub((limit / 20).clamp(5, 30))
    } else {
        limit
    }
}

#[cfg(test)]
fn format_time_budget_note(elapsed: u64, budget: u64, include_nudge: bool) -> String {
    format_time_budget_milestone_note(elapsed, budget, false, include_nudge)
}

fn format_time_budget_milestone_note(
    elapsed: u64,
    budget: u64,
    half_nudge: bool,
    low_nudge: bool,
) -> String {
    let remaining = budget.saturating_sub(elapsed);
    let mut note = format!(
        "[elapsed {} of {} budget, {} remaining]",
        format_budget_duration(elapsed),
        format_budget_duration(budget),
        format_budget_duration(remaining)
    );
    if low_nudge {
        note.push_str(
            "\nWith 80% of the time budget used, write a best-effort answer to the required path now. Use the remaining time to verify its contents against the task and fix errors, then submit.",
        );
    } else if half_nudge {
        note.push_str(
            "\nHalfway through your time budget; keep moving toward a working, verified deliverable.",
        );
    }
    note
}

fn interrupted_package_command(action: &Action, output: &CommandOutput) -> bool {
    if output.extra.get("exception_type").and_then(Value::as_str) != Some("TimeoutExpired") {
        return false;
    }
    static PACKAGE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PACKAGE
        .get_or_init(|| {
            regex::Regex::new(r"(?:^|[\s;&|])(?:/[\w./-]+/)?(?:apt-get|apt|dpkg)(?:\s|$)").unwrap()
        })
        .is_match(&action.command)
}

fn append_observation_note(msg: &mut Message, note: &str) {
    match &mut msg.content {
        Some(MessageContent::Text(text)) => {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(note);
        }
        Some(MessageContent::Blocks(blocks)) => {
            blocks.push(json!({"type": "text", "text": note}));
        }
        None => {
            if let Some(Value::String(output)) = msg.rest.get_mut("output") {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(note);
            } else {
                msg.content = Some(MessageContent::Text(note.to_string()));
            }
        }
    }
}

#[derive(Default)]
struct RepeatCommandTracker {
    last_command: Option<String>,
    last_returncode: i32,
    last_output: String,
    streak: usize,
    nudged_this_streak: bool,
}

impl RepeatCommandTracker {
    fn record(&mut self, command: &str, returncode: i32, output: &str) -> Option<String> {
        let normalized = normalize_command_whitespace(command);
        if self.last_command.as_deref() == Some(normalized.as_str())
            && self.last_returncode == returncode
            && self.last_output == output
        {
            self.streak += 1;
        } else {
            self.last_command = Some(normalized);
            self.last_returncode = returncode;
            self.last_output = output.to_string();
            self.streak = 1;
            self.nudged_this_streak = false;
        }

        if self.streak >= 3 && !self.nudged_this_streak {
            self.nudged_this_streak = true;
            Some(format!(
                "You've run this exact command {} times in a row with the same result; change approach",
                self.streak
            ))
        } else {
            None
        }
    }
}

fn normalize_command_whitespace(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn wait_for_termination() {
    #[cfg(unix)]
    if let Ok(mut signal) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        signal.recv().await;
        return;
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    #[test]
    fn thought_summary_truncates() {
        let long =
            "THOUGHT: ".to_string() + &"x".repeat(200) + "\n\n```mswea_bash_command\nls\n```";
        let t = extract_thought(&long);
        assert!(t.chars().count() <= 100);
        assert!(t.ends_with("..."));
    }

    struct NamedModel(String);

    #[async_trait]
    impl Model for NamedModel {
        async fn query(
            &self,
            _messages: &[Message],
        ) -> std::result::Result<Message, AgentFlowError> {
            Err(AgentFlowError::fatal("Unused", "", ""))
        }

        fn format_observation_messages(
            &self,
            _actions: &[Action],
            _outputs: &[crate::model::CommandOutput],
            _template_vars: &HashMap<String, Value>,
        ) -> Result<Vec<Message>> {
            Ok(Vec::new())
        }

        fn get_template_vars(&self) -> HashMap<String, Value> {
            HashMap::from([("model_name".into(), json!(self.0))])
        }

        fn serialize_info(&self) -> Value {
            json!({"model": {"model_name": self.0}})
        }
    }

    struct NoEnv;

    #[async_trait]
    impl Environment for NoEnv {
        async fn execute(
            &self,
            _action: &Action,
            _cwd: Option<&str>,
            _timeout: Option<u64>,
        ) -> std::result::Result<crate::model::CommandOutput, AgentFlowError> {
            Ok(crate::model::CommandOutput::default())
        }

        fn get_template_vars(&self) -> HashMap<String, Value> {
            HashMap::new()
        }

        fn serialize_info(&self) -> Value {
            json!({"env": "none"})
        }
    }

    #[test]
    fn session_navigation_preserves_parent_system_tools_and_checkpoints() {
        let temp = tempfile::tempdir().unwrap();
        let mut cfg = AgentConfig::from(&crate::config::AppConfig::builtin_mini().agent);
        cfg.output_path = Some(temp.path().join("run.json"));
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Default::default())),
        );
        agent.enable_conversation();
        agent.sessions.directory = Some(temp.path().join("sessions"));
        agent.messages = vec![
            Message::system("private system"),
            Message::user("first"),
            Message::assistant("tool"),
            Message::user("tool result"),
            Message::assistant("one"),
        ];
        agent.sessions.request("first", 2);
        agent.record_answer("one");
        agent
            .messages
            .extend([Message::user("second"), Message::assistant("two")]);
        agent.sessions.request("second", 6);
        agent.record_answer("two");
        agent.save_checkpoint().unwrap();
        let list = agent.session_command("/resume SeCond").unwrap();
        let id = list
            .split_whitespace()
            .find(|s| s.starts_with('#') && s.len() == 13)
            .unwrap();
        let export = temp.path().join("export.md");
        let command = format!("/export {}", export.display());
        agent.session_command(&command).unwrap();
        assert!(agent.session_command(&command).is_err());
        let text = std::fs::read_to_string(export).unwrap();
        assert!(text.contains("second"));
        assert!(!text.contains("private system") && !text.contains("tool result"));
        assert!(agent.session_command("/fork 0").is_err());
        assert_eq!(agent.messages.len(), 7);
        agent.session_command("/fork 1").unwrap();
        assert_eq!(agent.messages.len(), 5);
        assert_eq!(agent.messages[3].content_str(), "tool result");
        assert_eq!(
            Trajectory::recover_journal(&temp.path().join("run.jsonl"))
                .unwrap()
                .messages
                .len(),
            5
        );
        agent.session_command(&format!("/resume {id}")).unwrap();
        assert_eq!(agent.messages.len(), 5);
        assert_eq!(agent.messages[0].content_str(), "private system");
        assert_eq!(agent.messages[4].content_str(), "two");
        agent.session_command("/compact").unwrap();
        assert_eq!(agent.messages.len(), 4);
        assert!(agent.messages[1].content_str().contains("first"));
        assert_eq!(agent.messages[3].content_str(), "two");
        assert_eq!(agent.n_calls, 0);
    }

    struct NoopPicker;

    #[async_trait]
    impl ModelPicker for NoopPicker {
        async fn pick_and_save(&self) -> anyhow::Result<Option<String>> {
            Ok(None)
        }
    }

    #[derive(Default)]
    struct UiState {
        selected: Option<String>,
        model_name: String,
        repeated_commands: Vec<String>,
    }

    struct TestUi(Arc<std::sync::Mutex<UiState>>);

    #[async_trait]
    impl UiSink for TestUi {
        fn on_event(&mut self, _event: AgentEvent) {}

        fn on_repeated_command(&mut self, note: &str) {
            self.0
                .lock()
                .unwrap()
                .repeated_commands
                .push(note.to_string());
        }

        async fn confirm_command(
            &mut self,
            _thought: &str,
            _command: &str,
            _risk: &RiskAssessment,
        ) -> ConfirmDecision {
            ConfirmDecision::Run
        }

        async fn on_limits_exceeded(
            &mut self,
            _steps: u64,
            _step_limit: u32,
            _cost: f64,
            _cost_limit: f64,
        ) -> LimitDecision {
            LimitDecision::Stop
        }

        async fn on_agent_wants_to_finish(&mut self, _submission: &str) -> ConfirmDecision {
            ConfirmDecision::Quit
        }

        fn set_model_picker(&mut self, _picker: Option<Arc<dyn ModelPicker>>) {}

        fn take_model_selection(&mut self) -> Option<String> {
            self.0.lock().unwrap().selected.take()
        }

        fn set_model_name(&mut self, name: &str) {
            self.0.lock().unwrap().model_name = name.to_string();
        }
    }

    #[tokio::test]
    async fn model_selection_preserves_history_counters_and_prior_model_on_failure() {
        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Confirm,
            whitelist_actions: Vec::new(),
            confirm_exit: true,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/original".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        agent.enable_model_picker_with(Arc::new(NoopPicker));
        agent.model_builder = |name: &str| {
            if name == "bad" {
                Err(BashcrabError::Config("cannot build".into()))
            } else {
                Ok(Arc::new(NamedModel(name.to_string())) as Arc<dyn Model>)
            }
        };
        agent.messages = vec![Message::user("saved history")];
        agent.cost = 1.25;
        agent.n_calls = 7;

        ui_state.lock().unwrap().selected = Some("openrouter/next".into());
        agent.apply_selected_model();
        assert_eq!(agent.current_model_name(), "openrouter/next");
        assert_eq!(agent.messages.len(), 1);
        assert_eq!(agent.messages[0].get_content_string(), "saved history");
        assert_eq!(agent.cost, 1.25);
        assert_eq!(agent.n_calls, 7);
        assert_eq!(ui_state.lock().unwrap().model_name, "openrouter/next");

        // A failed build keeps the previous client and its displayed name.
        ui_state.lock().unwrap().selected = Some("bad".into());
        agent.apply_selected_model();
        assert_eq!(agent.current_model_name(), "openrouter/next");
        assert_eq!(ui_state.lock().unwrap().model_name, "openrouter/next");
        assert_eq!(agent.messages.len(), 1);
        assert_eq!(agent.cost, 1.25);
        assert_eq!(agent.n_calls, 7);
    }

    #[test]
    fn whitelist_skips_confirm_for_matching_commands() {
        // Build a minimal agent-shaped check via a stub config.
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Confirm,
            // Mini-style patterns without explicit ^ — re.match is start-anchored.
            whitelist_actions: vec![r"ls\b.*".into(), r"pwd$".into(), r"echo.*".into()],
            confirm_exit: true,
        };
        let ask = |cmd: &str| {
            !cfg.whitelist_actions
                .iter()
                .any(|pat| whitelist_matches(pat, cmd))
        };
        assert!(!ask("ls -la"));
        assert!(!ask("pwd"));
        assert!(!ask("echo hi"));
        assert!(ask("rm -rf /"));
        assert!(ask("prefix ls -la")); // not at start → still ask
        assert!(whitelist_matches(r"echo.*", "echo hi"));
        assert!(!whitelist_matches(r"echo.*", "xecho hi"));
    }

    #[test]
    fn command_timeout_defaults_caps_and_remaining_wall_budget() {
        let cfg = AgentConfig::from(&crate::config::AgentSection::default());
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("fixture".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::new(std::sync::Mutex::new(UiState::default())))),
        );
        assert_eq!(agent.command_timeout(None), Some(120));
        assert_eq!(agent.command_timeout(Some(0)), Some(1));
        assert_eq!(agent.command_timeout(Some(9000)), Some(1800));
        agent.config.wall_time_limit_seconds = 60;
        agent.start = Instant::now() - std::time::Duration::from_secs(20);
        assert_eq!(agent.command_timeout(Some(120)), Some(40));
        assert!(agent.timeout_hint(10).contains("Request more time"));
        assert!(!agent.timeout_hint(40).contains("Request more time"));
        agent.start = Instant::now() - std::time::Duration::from_secs(54);
        assert!(!agent.timeout_hint(10).contains("Request more time"));
        agent.start = Instant::now() - std::time::Duration::from_secs(60);
        assert_eq!(agent.command_timeout(Some(1)), None);
    }

    #[test]
    fn time_budget_template_vars_and_one_time_nudge() {
        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 900,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        let vars = agent.get_template_vars();
        assert_eq!(vars.get("time_budget_seconds"), Some(&json!(900)));
        assert!(vars.contains_key("remaining_seconds"));

        // Over 20% remaining: no nudge.
        assert!(!agent.should_send_low_time_nudge(700, 900));
        let normal = format_time_budget_note(700, 900, false);
        assert_eq!(normal, "[elapsed 11m40s of 15m budget, 3m20s remaining]");

        // Under 20% remaining (<180s): one-time nudge triggers once.
        assert!(agent.should_send_low_time_nudge(750, 900));
        let nudged = format_time_budget_note(750, 900, true);
        assert!(nudged.contains("[elapsed 12m30s of 15m budget, 2m30s remaining]"));
        assert!(nudged.contains("verify its contents"));
        assert!(nudged.contains("then submit"));
        agent.low_time_nudge_sent = true;
        assert!(!agent.should_send_low_time_nudge(760, 900));
    }

    #[test]
    fn time_budget_observation_note_is_no_op_when_unset() {
        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        assert!(agent.take_time_budget_note().is_none());

        agent.config.time_budget_seconds = 60;
        let mut msg = Message::user("obs output");
        let note = agent.take_time_budget_note().unwrap();
        append_observation_note(&mut msg, &note);
        assert!(msg
            .get_content_string()
            .starts_with("obs output\n[elapsed "));
    }

    #[test]
    fn repeated_command_tracker_nudges_once_per_streak_from_second_repeat() {
        let mut tracker = RepeatCommandTracker::default();
        assert_eq!(tracker.record("ls -la", 0, "a\nb\n"), None);
        // Whitespace-normalised identical command, 1st repeat: no note yet.
        assert_eq!(tracker.record("ls   -la", 0, "a\nb\n"), None);
        // 2nd repeat (3rd identical command with same result): emits note once.
        let note = tracker.record(" ls\t-la ", 0, "a\nb\n").unwrap();
        assert_eq!(
            note,
            "You've run this exact command 3 times in a row with the same result; change approach"
        );
        // 4th identical command in the same streak: does not repeat.
        assert_eq!(tracker.record("ls -la", 0, "a\nb\n"), None);

        // Different command resets the streak.
        assert_eq!(tracker.record("pwd", 0, "/tmp\n"), None);
        assert_eq!(tracker.record("ls -la", 0, "a\nb\n"), None);
        assert_eq!(tracker.record("ls -la", 0, "a\nb\n"), None);
        assert!(tracker.record("ls -la", 0, "a\nb\n").is_some());
    }

    #[test]
    fn repeated_command_agent_appends_note_on_third_identical_command() {
        struct ObsModel;
        #[async_trait]
        impl Model for ObsModel {
            async fn query(
                &self,
                _messages: &[Message],
            ) -> std::result::Result<Message, AgentFlowError> {
                Err(AgentFlowError::fatal("Unused", "", ""))
            }
            fn format_observation_messages(
                &self,
                _actions: &[Action],
                outputs: &[crate::model::CommandOutput],
                _template_vars: &HashMap<String, Value>,
            ) -> Result<Vec<Message>> {
                Ok(outputs
                    .iter()
                    .map(|o| Message::user(o.output.as_str()))
                    .collect())
            }
            fn get_template_vars(&self) -> HashMap<String, Value> {
                HashMap::new()
            }
            fn serialize_info(&self) -> Value {
                json!({})
            }
        }

        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(ObsModel),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        let actions = vec![Action {
            command: "echo hi".into(),
            tool_call_id: None,
            timeout: None,
        }];
        let outputs = vec![crate::model::CommandOutput {
            output: "hi\n".into(),
            returncode: 0,
            exception_info: String::new(),
            extra: HashMap::new(),
        }];
        agent.add_observation_messages(&actions, &outputs).unwrap();
        agent.add_observation_messages(&actions, &outputs).unwrap();
        assert!(agent
            .messages
            .iter()
            .all(|m| !m.get_content_string().contains("change approach")));

        agent.add_observation_messages(&actions, &outputs).unwrap();
        assert_eq!(
            agent
                .messages
                .iter()
                .filter(|m| m.get_content_string().contains("change approach"))
                .count(),
            1
        );
        assert_eq!(
            ui_state.lock().unwrap().repeated_commands,
            vec!["You've run this exact command 3 times in a row with the same result; change approach"]
        );

        agent.add_observation_messages(&actions, &outputs).unwrap();
        assert_eq!(
            agent
                .messages
                .iter()
                .filter(|m| m.get_content_string().contains("change approach"))
                .count(),
            1
        );
        assert_eq!(
            ui_state.lock().unwrap().repeated_commands,
            vec!["You've run this exact command 3 times in a row with the same result; change approach"]
        );
    }

    #[test]
    fn time_budget_falls_back_to_wall_time_limit_seconds() {
        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 300,
            time_budget_seconds: 0,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        assert_eq!(agent.effective_time_budget_seconds(), 300);
        let note = agent.take_time_budget_note().unwrap();
        assert!(note.contains("of 5m budget"), "{note}");

        // Explicit time_budget_seconds takes precedence over wall_time_limit_seconds.
        agent.config.time_budget_seconds = 900;
        assert_eq!(agent.effective_time_budget_seconds(), 900);
    }

    #[test]
    fn time_budget_50_and_80_milestones_and_hard_stop_margin() {
        assert_eq!(parse_timeout_seconds("900"), Some(900));
        assert_eq!(parse_timeout_seconds("900.5s"), Some(901));
        assert_eq!(parse_timeout_seconds("0"), None);
        assert_eq!(hard_stop_seconds(900), 870);
        assert_eq!(hard_stop_seconds(120), 114);
        assert_eq!(hard_stop_seconds(30), 30);

        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 100,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        // At 50% (50s elapsed of 100s), half-time nudge fires once.
        agent.start = Instant::now() - std::time::Duration::from_secs(50);
        let half_note = agent.take_time_budget_note().unwrap();
        assert!(
            half_note.contains("Halfway through your time budget"),
            "{half_note}"
        );
        let after_half = agent.take_time_budget_note().unwrap();
        assert!(!after_half.contains("Halfway"), "{after_half}");

        // At 80% (80s elapsed of 100s), 80% best-effort answer nudge fires once.
        agent.start = Instant::now() - std::time::Duration::from_secs(80);
        let eighty_note = agent.take_time_budget_note().unwrap();
        assert!(
            eighty_note.contains("write a best-effort answer to the required path now"),
            "{eighty_note}"
        );
        let after_eighty = agent.take_time_budget_note().unwrap();
        assert!(!after_eighty.contains("80%"), "{after_eighty}");
    }

    #[tokio::test]
    async fn time_budget_hard_stops_before_outer_timeout() {
        let ui_state = Arc::new(std::sync::Mutex::new(UiState::default()));
        let cfg = AgentConfig {
            system_template: String::new(),
            instance_template: String::new(),
            step_limit: 5,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 900,
            max_command_timeout: 1800,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: InteractiveMode::Yolo,
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        };
        let mut agent = DefaultAgent::new(
            Arc::new(NamedModel("openrouter/test".into())),
            Arc::new(NoEnv),
            cfg,
            Box::new(TestUi(Arc::clone(&ui_state))),
        );
        // Simulate 871s elapsed (hard_stop_seconds(900) == 870).
        agent.start = Instant::now() - std::time::Duration::from_secs(871);
        let err = agent.step().await.unwrap_err();
        assert!(
            matches!(err, AgentFlowError::TimeExceeded { .. }),
            "expected TimeExceeded, got {err:?}"
        );
    }
}
