//! Ali's December parity audit; oracle: mini-swe-agent 04d809c tests/agents/test_interactive.py.
mod common;

use async_trait::async_trait;
use bashcrab::agent::{
    AgentEvent, ConfirmDecision, DefaultAgent, HumanCommandResult, InteractiveMode, LimitDecision,
    RiskAssessment, UiSink,
};
use bashcrab::model::DeterministicModel;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Arc;

struct ScriptUi {
    mode: InteractiveMode,
    human: VecDeque<HumanCommandResult>,
    comments: VecDeque<String>,
    edit: Option<String>,
}
impl ScriptUi {
    fn new(mode: InteractiveMode) -> Self {
        Self {
            mode,
            human: VecDeque::new(),
            comments: VecDeque::new(),
            edit: None,
        }
    }
}
#[async_trait]
impl UiSink for ScriptUi {
    fn on_event(&mut self, _: AgentEvent) {}
    fn mode(&self) -> InteractiveMode {
        self.mode
    }
    fn set_mode(&mut self, mode: InteractiveMode) {
        self.mode = mode;
    }
    async fn confirm_command(&mut self, _: &str, _: &str, _: &RiskAssessment) -> ConfirmDecision {
        self.edit
            .take()
            .map(ConfirmDecision::Edit)
            .unwrap_or(ConfirmDecision::Run)
    }
    async fn on_limits_exceeded(&mut self, _: u64, _: u32, _: f64, _: f64) -> LimitDecision {
        LimitDecision::Stop
    }
    async fn on_agent_wants_to_finish(&mut self, _: &str) -> ConfirmDecision {
        ConfirmDecision::Run
    }
    async fn prompt_human_command(&mut self) -> HumanCommandResult {
        self.human.pop_front().unwrap()
    }
    async fn prompt_interrupt_comment(&mut self) -> String {
        self.comments.pop_front().expect("unexpected interrupt")
    }
}
fn output(command: &str) -> Value {
    json!({"role":"assistant", "content":"run action", "extra":{"actions":[{"command":command}]}})
}
fn finish() -> Value {
    output("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done")
}
fn agent(outputs: Vec<Value>, ui: ScriptUi) -> DefaultAgent {
    let mut cfg = common::agent_config(None);
    cfg.mode = ui.mode;
    cfg.cost_limit = 0.0;
    let mut agent = DefaultAgent::new(
        Arc::new(DeterministicModel::new(outputs)),
        Arc::new(common::local_env(std::path::Path::new("."))),
        cfg,
        Box::new(ui),
    );
    agent.set_interactive(true);
    agent
}

#[tokio::test]
async fn d035_d094_human_commands_do_not_consume_model_calls_or_limits() {
    let mut ui = ScriptUi::new(InteractiveMode::Human);
    ui.human = VecDeque::from([
        HumanCommandResult::Command("echo human".into()),
        HumanCommandResult::SwitchMode(InteractiveMode::Yolo),
    ]);
    let mut a = agent(vec![output("echo model"), finish()], ui);
    a.config.step_limit = 2;
    assert_eq!(a.run("task").await.unwrap()["exit_status"], "Submitted");
    assert_eq!(a.n_calls, 2);
    assert_eq!(a.trajectory().info.model_stats.api_calls, 2);
}

#[tokio::test]
async fn n13_ledger_queue_and_edit_note_never_enter_model_history() {
    let mut ui = ScriptUi::new(InteractiveMode::Confirm);
    ui.edit = Some("echo EDITED-OUTPUT".into());
    let mut message = output("echo ORIGINAL-OUTPUT");
    message["content"] = json!(common::fence("echo ORIGINAL-OUTPUT"));
    message["extra"]["response"] = json!({"choices": [{"message": {"role": "assistant", "content": common::fence("echo ORIGINAL-OUTPUT")}}]});
    let mut a = agent(vec![message, finish()], ui);
    a.run("task").await.unwrap();
    let history = serde_json::to_string(&a.messages).unwrap();
    assert!(!history.contains("LEDGER-ONLY-SECRET"));
    assert!(!history.contains("the user edited"));
    assert!(history.contains("EDITED-OUTPUT"));
    assert!(!history.contains("ORIGINAL-OUTPUT"));
    assert_eq!(
        a.messages[2].extra.actions.as_ref().unwrap()[0].command,
        "echo EDITED-OUTPUT"
    );
}

#[tokio::test]
async fn editing_a_batch_never_executes_the_unedited_commands() {
    let temp = tempfile::tempdir().unwrap();
    let marker = temp.path().join("original-ran");
    let mut ui = ScriptUi::new(InteractiveMode::Confirm);
    ui.edit = Some("echo requested-edit".into());
    let batch = json!({"role":"assistant", "extra":{"actions":[
        {"command":format!("touch '{}'", marker.display())},{"command":"echo second"}]}});
    let mut a = agent(vec![batch, finish()], ui);
    assert_eq!(
        a.run("test batch editing").await.unwrap()["exit_status"],
        "Submitted"
    );
    assert!(!marker.exists());
    assert!(a.messages.iter().any(|m| m
        .content_str()
        .to_lowercase()
        .contains("cannot edit multiple actions")));
}

#[tokio::test]
async fn d037_repeated_interruptions_resume_and_preserve_prior_outputs() {
    let interrupted = json!({"extra":{"actions":[{"raise":{"type":"KeyboardInterrupt"}}]}});
    let mut ui = ScriptUi::new(InteractiveMode::Yolo);
    ui.comments = VecDeque::from(["continue".into(), String::new()]);
    let mut a = agent(
        vec![
            output("echo partial"),
            interrupted.clone(),
            interrupted,
            finish(),
        ],
        ui,
    );
    assert_eq!(a.run("task").await.unwrap()["exit_status"], "Submitted");
    let history = serde_json::to_string(&a.messages).unwrap();
    assert!(history.contains("partial"));
    assert!(history.contains("Interrupted by user: continue"));
    assert!(history.contains("Interrupted by user: Temporary interruption caught."));
}

#[tokio::test]
async fn d243_fatal_exception_saves_then_propagates() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = agent(
        vec![json!({"extra":{"actions":[{"raise":{"type":"RuntimeError", "message":"broken"}}]}})],
        ScriptUi::new(InteractiveMode::Yolo),
    );
    let path = dir.path().join("failure.json");
    a.config.output_path = Some(path.clone());
    assert!(a.run("task").await.is_err());
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(saved["info"]["exit_status"], "RuntimeError");
    assert!(
        saved["messages"].as_array().unwrap().last().unwrap()["extra"]["exception_str"].is_string()
    );
}

#[test]
fn d095_interactive_serialization_does_not_change_default_agent_identity() {
    let mut a = agent(vec![], ScriptUi::new(InteractiveMode::Yolo));
    a.set_interactive(false);
    assert_eq!(
        a.trajectory().info.config["agent_type"],
        "minisweagent.agents.default.DefaultAgent"
    );
    a.set_interactive(true);
    assert_eq!(
        a.trajectory().info.config["agent_type"],
        "minisweagent.agents.interactive.InteractiveAgent"
    );
}

#[test]
fn d166_batch_step_status_matches_mini_width_and_precision() {
    assert_eq!(
        bashcrab::swebench::progress::step_status(2, 0.012),
        "Step   2 ($0.01)"
    );
}

#[test]
fn d073_history_timestamp_matches_prompt_toolkit_datetime() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history");
    bashcrab::prompt_user::append_file_history(&path, "hello\nworld").unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    assert!(regex::Regex::new(
        r"^\n# \d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{6}\n\+hello\n\+world\n$"
    )
    .unwrap()
    .is_match(&text));
}

#[test]
fn d085_dotenv_quotes_values_and_preserves_unrelated_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".env");
    std::fs::write(&path, "# keep\nUNCHANGED=plain\nKEY=old\n").unwrap();
    bashcrab::global_config::set_key_in_file(&path, "KEY", "it's a value").unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# keep\nUNCHANGED=plain\nKEY='it\\'s a value'\n"
    );
    bashcrab::global_config::unset_key_in_file(&path, "KEY").unwrap();
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "# keep\nUNCHANGED=plain\n"
    );
}

#[test]
fn d226_d444_default_config_preserves_upstream_defaults() {
    let cfg = bashcrab::config::AppConfig::builtin_default();
    assert_eq!(cfg.agent.cost_limit, 0.0);
    assert!(cfg
        .model
        .format_error_template
        .as_ref()
        .unwrap()
        .contains("TRIPLEBACKTICKSBASH"));
}

#[test]
fn d208_unknown_environment_uses_full_mapping() {
    let text = bashcrab::env::unknown_environment_message("bad.module.Class");
    assert!(text.starts_with("Unknown environment type: bad.module.Class (resolved to bad.module.Class, available: {'docker':"));
    assert!(text.ends_with("'minisweagent.environments.extra.contree.ContreeEnvironment'})"));
}

fn cli(bin: &str, directory: &std::path::Path) -> assert_cmd::Command {
    let mut command = assert_cmd::Command::cargo_bin(bin).unwrap();
    command
        .env("MSWEA_GLOBAL_CONFIG_DIR", directory)
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", directory)
        .env("MSWEA_CONFIGURED", "true")
        .env("MSWEA_SILENT_STARTUP", "1");
    command
}

#[test]
fn d029_d075_d080_setup_consumes_redirected_input() {
    let dir = tempfile::tempdir().unwrap();
    cli("bashcrab-extra", dir.path())
        .args(["config", "setup"])
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("BASHCRAB_MODEL")
        .env_remove("MSWEA_MODEL")
        .write_stdin("openai/test\nSYNTHETIC_PARITY_KEY\nsynthetic-value\n")
        .assert()
        .success();
    let text = std::fs::read_to_string(dir.path().join(".env")).unwrap();
    assert_eq!(text, "MSWEA_MODEL_NAME='openai/test'\nSYNTHETIC_PARITY_KEY='synthetic-value'\nMSWEA_CONFIGURED='true'\n");
}

#[test]
fn d029_setup_eof_is_an_error_and_does_not_mark_configured() {
    let dir = tempfile::tempdir().unwrap();
    cli("bashcrab-extra", dir.path())
        .args(["config", "setup"])
        .write_stdin("")
        .assert()
        .code(1);
    assert!(!dir.path().join(".env").exists());
}

#[test]
fn d088_config_set_and_unset_are_silent() {
    let dir = tempfile::tempdir().unwrap();
    cli("bashcrab-extra", dir.path())
        .args(["config", "set", "X", "value"])
        .assert()
        .success()
        .stdout("")
        .stderr("");
    cli("bashcrab-extra", dir.path())
        .args(["config", "unset", "X"])
        .assert()
        .success()
        .stdout("")
        .stderr("");
}

#[test]
fn d260_d433_startup_precedes_help_without_running_setup() {
    let dir = tempfile::tempdir().unwrap();
    let output = cli("bashcrab", dir.path())
        .env_remove("MSWEA_SILENT_STARTUP")
        .env_remove("BASHCRAB_SILENT_STARTUP")
        .env_remove("MSWEA_CONFIGURED")
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with(&format!("bashcrab {}\n", bashcrab::VERSION)));
    assert!(!text.to_lowercase().contains("mini-swe-agent"));
    assert!(text.find("Loading global config from").unwrap() < text.find("Usage:").unwrap());
    assert!(text.contains("Task/problem statement"));
    assert!(!text.contains("Enter your default model"));
    assert!(!text.contains("Building agent config"));
}

#[test]
fn invalid_cli_arguments_use_exit_one() {
    let dir = tempfile::tempdir().unwrap();
    cli("bashcrab", dir.path())
        .arg("--not-a-flag")
        .assert()
        .code(1);
}

#[test]
fn d258_rust_config_customization_supports_defaults_and_template_vars() {
    let mut a = agent(vec![], ScriptUi::new(InteractiveMode::Yolo));
    // Supported alternative to a Pydantic subclass: validate a typed config,
    // then supply additional rendering inputs explicitly.
    a.config.cost_limit = 12.5;
    a.set_extra_template_vars(serde_json::Map::from_iter([(
        "custom_field".into(),
        json!("custom-value"),
    )]));
    assert_eq!(a.get_template_vars()["cost_limit"], json!(12.5));
    assert_eq!(a.get_template_vars()["custom_field"], json!("custom-value"));
    assert_eq!(
        a.trajectory().info.config["agent"]["cost_limit"],
        json!(12.5)
    );
}

struct InterruptedEnvironment;
#[async_trait]
impl bashcrab::Environment for InterruptedEnvironment {
    async fn execute(
        &self,
        action: &bashcrab::model::Action,
        _: Option<&str>,
        _: Option<u64>,
    ) -> Result<bashcrab::model::CommandOutput, bashcrab::error::AgentFlowError> {
        match action.command.as_str() {
            "first" => Ok(bashcrab::model::CommandOutput {
                output: "retained-output".into(),
                returncode: 0,
                exception_info: String::new(),
                extra: Default::default(),
            }),
            "interrupt" => Err(bashcrab::error::AgentFlowError::fatal(
                "KeyboardInterrupt",
                "",
                "",
            )),
            "finish" => Err(bashcrab::error::AgentFlowError::submitted(
                bashcrab::model::Message::exit("done", "done", "Submitted"),
            )),
            _ => panic!("later action must not execute"),
        }
    }
    fn get_template_vars(&self) -> std::collections::HashMap<String, Value> {
        Default::default()
    }
    fn serialize_info(&self) -> Value {
        json!({})
    }
}

#[tokio::test]
async fn d059_text_completed_siblings_survive_without_unexecuted_observations() {
    let mut ui = ScriptUi::new(InteractiveMode::Yolo);
    ui.comments.push_back("continue".into());
    let mut a = agent(
        vec![
            json!({"role":"assistant", "content":"batch", "extra":{"actions":[{"command":"first"},{"command":"interrupt"},{"command":"must-not-run"}]}}),
            output("finish"),
        ],
        ui,
    );
    a.env = Arc::new(InterruptedEnvironment);
    a.run("task").await.unwrap();
    let retained = a
        .messages
        .iter()
        .position(|m| m.content_str().contains("retained-output"))
        .unwrap();
    let interrupted = a
        .messages
        .iter()
        .position(|m| m.extra.interrupt_type.as_deref() == Some("UserInterruption"))
        .unwrap();
    assert!(retained < interrupted);
    assert_eq!(interrupted, retained + 1);
    assert!(!a.messages.iter().any(|m| m.extra.returncode == Some(-1)));
}

#[tokio::test]
async fn default_agent_submit_has_no_interactive_placeholder_or_config_keys() {
    let mut a = agent(vec![finish()], ScriptUi::new(InteractiveMode::Yolo));
    a.set_interactive(false);
    a.config.confirm_exit = false;
    a.run("task").await.unwrap();
    assert_eq!(a.messages.len(), 4); // system, task, assistant, exit
    let dump = a.trajectory();
    for key in ["mode", "confirm_exit", "whitelist_actions"] {
        assert!(dump.info.config["agent"].get(key).is_none());
    }
}

#[test]
fn review_help_defaults_advanced_group_and_hidden_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let run = cli("bashcrab", dir.path()).arg("--help").output().unwrap();
    assert!(run.status.success());
    let text = String::from_utf8_lossy(&run.stdout);
    assert!(text.contains("Advanced:"));
    assert!(text.contains("[default:"));
    assert!(text.contains("last_run.traj.json"));
    assert!(text.contains("Set to 0 to disable."));
    assert!(text.contains("prompting."));
    for flag in [
        "--no-tui",
        "--base-url",
        "--env ",
        "--step-limit",
        "--image",
    ] {
        assert!(!text.contains(flag), "{text}");
    }
}

#[test]
fn review_environment_error_prints_config_specs_before_value_error() {
    let dir = tempfile::tempdir().unwrap();
    let run = cli("bashcrab", dir.path())
        .env("OPENROUTER_API_KEY", "synthetic")
        .args([
            "--environment-class",
            "not-real",
            "-t",
            "test",
            "-m",
            "test/mock",
        ])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stdout.contains("Building agent config from specs: ['/"),
        "{stdout}"
    );
    assert!(
        stderr.starts_with(
            "Warning: Input is not a terminal (fd=0).\nValueError: Unknown environment type:"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("config error:"));
}

#[test]
fn review_missing_model_error_precedes_environment_error() {
    let dir = tempfile::tempdir().unwrap();
    let run = cli("bashcrab", dir.path())
        .env_remove("BASHCRAB_MODEL")
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("MSWEA_MODEL")
        .args(["--environment-class", "not-real", "-t", "test"])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("model"), "{stderr}");
    assert!(!stderr.contains("Unknown environment"), "{stderr}");
}
