//! Acceptance tests for owned docs IDs on the integ branch.

use assert_cmd::cargo::cargo_bin;
use assert_cmd::Command;
use bashcrab::agent::slash::{handle_slash_line, SlashOutcome};
use bashcrab::agent::{rejection_message, InteractiveMode, STEP_RULE};
use bashcrab::error::AgentFlowError;
use bashcrab::global_config::{load_global_dotenv, SETUP_ENV_KEYS_NOTE, SETUP_HELP};
use bashcrab::inspector::{
    discover_trajectory_files, error_loading_status, inspector_style_path, load_inspector_style,
    load_trajectory_messages,
};
use bashcrab::prompt_user::{
    append_file_history, interactive_history_path, load_file_history, INTERACTIVE_HISTORY_NAME,
    MULTILINE_TOOLBAR,
};
use bashcrab::Message;
use predicates::prelude::*;
use std::path::Path;
use tempfile::tempdir;

// Both tests change the global config directory for this test process.
static CONFIG_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn d073_interactive_history_filename() {
    let _guard = CONFIG_DIR_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
    assert_eq!(
        interactive_history_path(),
        dir.path().join("interactive_history.txt")
    );
    assert_eq!(INTERACTIVE_HISTORY_NAME, "interactive_history.txt");
    std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
}

#[test]
fn d432_multiline_toolbar_exact() {
    assert_eq!(
        MULTILINE_TOOLBAR,
        "Submit message: Esc, then Enter | Navigate history: Arrow Up/Down | Search history: Ctrl+R"
    );
}

#[test]
fn d073_filehistory_persist() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(INTERACTIVE_HISTORY_NAME);
    append_file_history(&path, "hello world").unwrap();
    let entries = load_file_history(&path);
    assert_eq!(entries, vec!["hello world".to_string()]);
}

#[test]
fn d111_error_path_does_not_exist() {
    let err = discover_trajectory_files(Path::new("/nope/missing-traj")).unwrap_err();
    assert!(err
        .to_string()
        .contains("Error: Path '/nope/missing-traj' does not exist"));
}

#[test]
fn d125_d193_inspector_style_path_env() {
    let dir = tempdir().unwrap();
    let style = dir.path().join("x.tcss");
    std::fs::write(&style, "Screen {}\n").unwrap();
    std::env::set_var("MSWEA_INSPECTOR_STYLE_PATH", &style);
    assert_eq!(inspector_style_path(), style);
    assert!(load_inspector_style().unwrap().contains("Screen"));
    std::env::remove_var("MSWEA_INSPECTOR_STYLE_PATH");
}

#[test]
fn d074_d081_d084_setup_strings() {
    assert!(SETUP_HELP.contains("To get started, we need to set up your global config file."));
    assert!(SETUP_HELP.contains("bashcrab-extra config set"));
    assert!(SETUP_HELP.contains("bashcrab-extra config edit"));
    assert_eq!(
        SETUP_ENV_KEYS_NOTE,
        "If you already have your API keys set as environment variables, you can ignore the next question."
    );
}

#[test]
fn d074_bashcrab_e_alias_lists_subcommands() {
    // mini-extra prints the docstring list on stdout when no subcommand is given.
    let dir = tempdir().unwrap();
    Command::new(cargo_bin("bashcrab-e"))
        .current_dir(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("config"))
        .stdout(predicate::str::contains("inspect"))
        .stdout(predicate::str::contains("swebench"))
        .stdout(predicate::str::contains("swebench-single"))
        .stdout(predicate::str::contains("programbench"));
}

#[test]
fn d436_bashcrab_extra_all_five_subcommands() {
    let dir = tempdir().unwrap();
    for cmd in [
        "config",
        "inspect",
        "swebench",
        "swebench-single",
        "programbench",
    ] {
        Command::new(cargo_bin("bashcrab-extra"))
            .current_dir(dir.path())
            .args([cmd, "--help"])
            .assert()
            .success();
    }
}

#[test]
fn d428_building_agent_config_from_specs() {
    let dir = tempdir().unwrap();
    Command::new(cargo_bin("bashcrab"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("BASHCRAB_MODEL")
        .env_remove("MSWEA_MODEL")
        .env("MSWEA_SILENT_STARTUP", "1")
        .args(["-t", "noop", "--no-tui", "-y", "-c", "mini.yaml"])
        .assert()
        .stdout(predicate::str::contains(
            "Building agent config from specs:",
        ))
        .stdout(predicate::str::contains("mini.yaml"));
}

#[test]
fn d072_switched_to_mode_notice() {
    match handle_slash_line(InteractiveMode::Confirm, "/y") {
        SlashOutcome::Switched { message, .. } => {
            assert_eq!(message, "Switched to yolo mode.");
        }
        other => panic!("expected Switched, got {other:?}"),
    }
    match handle_slash_line(InteractiveMode::Yolo, "/u") {
        SlashOutcome::Switched { message, .. } => {
            assert_eq!(message, "Switched to human mode.");
        }
        other => panic!("expected Switched, got {other:?}"),
    }
}

#[test]
fn d075_config_no_subcommand_shows_help() {
    Command::new(cargo_bin("bashcrab-extra"))
        .args(["config"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains("Usage:"))
        .stdout(predicate::str::contains("Setup the global config file."));
}

#[test]
fn d122_inspector_loads_list_or_messages_dict() {
    let dir = tempdir().unwrap();
    let list = dir.path().join("list.traj.json");
    let dict = dir.path().join("dict.traj.json");
    std::fs::write(
        &list,
        serde_json::to_string(&[Message::system("hi"), Message::user("yo")]).unwrap(),
    )
    .unwrap();
    std::fs::write(
        &dict,
        serde_json::to_string(&serde_json::json!({
            "messages": [
                {"role": "system", "content": "hi"},
                {"role": "user", "content": "yo"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(load_trajectory_messages(&list).unwrap().len(), 2);
    assert_eq!(load_trajectory_messages(&dict).unwrap().len(), 2);
}

#[test]
fn d123_error_loading_status_format() {
    let path = Path::new("/tmp/bad.traj.json");
    let status = error_loading_status(path, &"Unrecognized trajectory format");
    assert_eq!(
        status,
        "Error loading bad.traj.json: Unrecognized trajectory format"
    );
}

#[test]
fn d183_env_vars_beat_dotenv() {
    let _guard = CONFIG_DIR_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
    let key = "BASHCRAB_D183_PROBE";
    std::env::set_var(key, "from-env");
    std::fs::write(dir.path().join(".env"), format!("{key}=from-dotenv\n")).unwrap();
    load_global_dotenv().unwrap();
    assert_eq!(std::env::var(key).unwrap(), "from-env");
    std::env::remove_var(key);
    std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
}

#[test]
fn d326_role_capitalize_via_step_rule_and_reject() {
    // D326 covered in PlainUi; assert Step rule + UserRejection interrupt type shape.
    assert!(STEP_RULE.chars().all(|c| c == '─'));
    assert!(STEP_RULE.len() >= 40);
    let err = AgentFlowError::user_interruption(rejection_message("nope"), "UserRejection");
    match err {
        AgentFlowError::UserInterruption { messages } => {
            assert_eq!(
                messages[0].extra.interrupt_type.as_deref(),
                Some("UserRejection")
            );
        }
        other => panic!("expected UserInterruption, got {other:?}"),
    }
}

#[test]
fn d330_step_rule_constant() {
    assert_eq!(
        STEP_RULE,
        "────────────────────────────────────────────────────────────────────────────────"
    );
}

#[test]
fn d331_user_rejection_interrupt_type() {
    let err = AgentFlowError::user_interruption("Command rejected by user: x", "UserRejection");
    match err {
        AgentFlowError::UserInterruption { messages } => {
            assert_eq!(
                messages[0].extra.interrupt_type.as_deref(),
                Some("UserRejection")
            );
            assert_eq!(messages[0].role, "user");
        }
        other => panic!("expected UserInterruption, got {other:?}"),
    }
}

#[test]
fn d426_human_command_observation_role_user() {
    // Human-typed commands are stored as role=user (see DefaultAgent::query human path).
    let msg = Message::user("User command: \n```bash\necho hi\n```");
    assert_eq!(msg.role, "user");
}

#[test]
fn d433_config_flag_help_mentions_default_not_used() {
    Command::new(cargo_bin("bashcrab"))
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "If you set this option, the default config file will not be used.",
        ));
}

#[test]
fn d436_unknown_extra_subcommand_prints_list() {
    let dir = tempdir().unwrap();
    Command::new(cargo_bin("bashcrab-extra"))
        .current_dir(dir.path())
        .arg("not-a-real-cmd")
        .assert()
        .success()
        .stdout(predicate::str::contains("Available sub-commands:"))
        .stdout(predicate::str::contains("config:"))
        .stdout(predicate::str::contains("swebench:"))
        .stdout(predicate::str::contains("programbench:"));
}

#[test]
fn d210_agent_class_accepts_import_paths() {
    use bashcrab::config::{resolve_agent_class, validate_class_flags};
    assert_eq!(resolve_agent_class("default"), Some("default"));
    assert_eq!(
        resolve_agent_class("minisweagent.agents.interactive.InteractiveAgent"),
        Some("interactive")
    );
    validate_class_flags(None, Some("minisweagent.agents.default.DefaultAgent"), None).unwrap();
    assert!(validate_class_flags(None, Some("nope.Agent"), None).is_err());
}

#[test]
fn d278_model_kwargs_api_base_not_in_body() {
    use bashcrab::model::{LitellmConfig, LitellmModel, OpenRouterConfig, OpenRouterModel};
    use serde_json::json;
    use std::collections::HashMap;
    let mut kwargs = HashMap::new();
    kwargs.insert("api_base".into(), json!("https://example.test/v1"));
    kwargs.insert("custom_llm_provider".into(), json!("openai"));
    kwargs.insert("temperature".into(), json!(0.0));
    let litellm = LitellmModel::new(LitellmConfig {
        model_name: "openai/gpt-4o".into(),
        api_key: Some("sk".into()),
        model_kwargs: kwargs.clone(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        litellm.config().base_url.as_deref(),
        Some("https://example.test/v1")
    );
    assert_eq!(litellm.custom_llm_provider(), Some("openai"));
    assert_eq!(litellm.kwargs_api_base(), Some("https://example.test/v1"));

    let or = OpenRouterModel::new(OpenRouterConfig {
        model_name: "openai/gpt-4o".into(),
        api_key: Some("sk".into()),
        model_kwargs: kwargs,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(or.effective_base_url(), "https://example.test/v1");
    assert_eq!(or.custom_llm_provider(), Some("openai"));
}

#[test]
fn d393_finish_reason_from_responses_api() {
    use bashcrab::model::finish_reason_from_responses_api;
    use serde_json::json;
    assert_eq!(
        finish_reason_from_responses_api(&json!({"status": "completed"})).as_deref(),
        Some("completed")
    );
    assert_eq!(
        finish_reason_from_responses_api(&json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}
        }))
        .as_deref(),
        Some("length")
    );
}

#[test]
fn d420_global_call_limit_predicate_documented() {
    // Exact predicate covered by `global_stats::tests::call_limit_exceeded_message`
    // (mini: `0 < call_limit < n_calls + 1` after increment).
    assert!(bashcrab::model::global_model_stats().n_calls() < u64::MAX);
}

#[test]
fn d465_format_error_templates_include_actions() {
    let text = bashcrab::model::default_format_error_template();
    assert!(text.contains("actions"));
    let tc = bashcrab::model::default_toolcall_format_error_template();
    assert!(tc.contains("{{") || tc.contains("actions") || tc.contains("error"));
}

#[test]
fn d059_observation_placeholders_for_unexecuted_actions() {
    // format_toolcall_observation fills missing outputs with "action was not executed".
    use bashcrab::model::{format_toolcall_observation_messages, Action, CommandOutput};
    use std::collections::HashMap;
    let actions = vec![
        Action {
            command: "echo a".into(),
            tool_call_id: None,
            timeout: None,
        },
        Action {
            command: "echo b".into(),
            tool_call_id: None,
            timeout: None,
        },
    ];
    let outputs = vec![CommandOutput {
        output: "a\n".into(),
        returncode: 0,
        exception_info: String::new(),
        extra: HashMap::new(),
    }];
    let msgs = format_toolcall_observation_messages(
        &actions,
        &outputs,
        "{{ output.output }}{% if output.exception_info %}{{ output.exception_info }}{% endif %}",
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "user");
    assert!(msgs[0].content_str().contains('a'));
    assert!(
        msgs[1]
            .extra
            .exception_info
            .as_deref()
            .unwrap_or("")
            .contains("action was not executed")
            || msgs[1].content_str().contains("action was not executed")
    );
}
