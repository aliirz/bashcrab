//! Regression tests for mini interactive / CLI parity (G15–G19).
//!
//! Pure unit coverage lives in `agent::slash`; this file covers CLI flag surface,
//! default mode, traj path under global config dir, and reject / SwitchToHuman
//! message shapes through the agent helpers.

use assert_cmd::cargo::cargo_bin;
use assert_cmd::Command;
use bashcrab::agent::slash::{
    finalize_interrupt_note, handle_slash_line, help_text, human_command_content,
    interpret_confirm_line, interrupted_by_user, rejection_message, ConfirmLineDecision,
    SlashOutcome, LAST_RUN_TRAJ_NAME, SWITCH_HUMAN_MESSAGE, TEMPORARY_INTERRUPTION,
};
use bashcrab::agent::{whitelist_matches, ConfirmDecision, InteractiveMode};
use bashcrab::config::AppConfig;
use bashcrab::global_config::global_config_dir;
use predicates::prelude::*;
use std::path::PathBuf;
use tempfile::tempdir;

static GLOBAL_CONFIG_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn cli_exposes_mini_flags() {
    Command::new(cargo_bin("bashcrab"))
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("-t, --task"))
        .stdout(predicate::str::contains("-c, --config"))
        .stdout(predicate::str::contains("-m, --model"))
        .stdout(predicate::str::contains("-y, --yolo"));
}

#[test]
fn default_mode_is_confirm_for_mini_and_agent_parse() {
    let cfg = AppConfig::builtin_mini();
    assert_eq!(cfg.agent.mode, "confirm");
    assert_eq!(
        InteractiveMode::parse(&cfg.agent.mode),
        InteractiveMode::Confirm
    );
    assert_eq!(InteractiveMode::default(), InteractiveMode::Confirm);
}

#[test]
fn already_in_mode_and_switch_messages() {
    match handle_slash_line(InteractiveMode::Confirm, "/c") {
        SlashOutcome::AlreadyInMode { message } => {
            assert_eq!(message, "Already in confirm mode.");
        }
        other => panic!("expected AlreadyInMode, got {other:?}"),
    }
    match handle_slash_line(InteractiveMode::Yolo, "/y") {
        SlashOutcome::AlreadyInMode { message } => {
            assert_eq!(message, "Already in yolo mode.");
        }
        other => panic!("expected AlreadyInMode, got {other:?}"),
    }
    match handle_slash_line(InteractiveMode::Confirm, "/y") {
        SlashOutcome::Switched { mode, message, .. } => {
            assert_eq!(mode, InteractiveMode::Yolo);
            assert_eq!(message, "Switched to yolo mode.");
        }
        other => panic!("expected Switched, got {other:?}"),
    }
}

#[test]
fn confirm_enter_approve_reject_and_u_to_human() {
    let (_, d, _) = interpret_confirm_line(InteractiveMode::Confirm, "");
    assert_eq!(
        d,
        ConfirmLineDecision::Approve {
            switch_to_yolo: false
        }
    );

    let (mode, d, msg) = interpret_confirm_line(InteractiveMode::Confirm, "/y");
    assert_eq!(mode, InteractiveMode::Yolo);
    assert_eq!(
        d,
        ConfirmLineDecision::Approve {
            switch_to_yolo: true
        }
    );
    assert_eq!(msg.as_deref(), Some("Switched to yolo mode."));

    let (_, d, _) = interpret_confirm_line(InteractiveMode::Confirm, "no thanks");
    assert_eq!(d, ConfirmLineDecision::Reject("no thanks".into()));
    // Agent wraps once — never double-wrap.
    assert_eq!(
        rejection_message("no thanks"),
        "Commands not executed. The user rejected your commands with the following message: no thanks"
    );

    let (mode, d, _) = interpret_confirm_line(InteractiveMode::Confirm, "/u");
    assert_eq!(mode, InteractiveMode::Human);
    assert_eq!(d, ConfirmLineDecision::SwitchHuman);
    assert_eq!(
        SWITCH_HUMAN_MESSAGE,
        "Commands not executed. Switching to human mode"
    );
    // SwitchToHuman must NOT go through rejection_message.
    assert!(!SWITCH_HUMAN_MESSAGE.contains("rejected your commands"));
}

#[test]
fn confirm_already_c_reprompts_not_approve() {
    let (mode, d, msg) = interpret_confirm_line(InteractiveMode::Confirm, "/c");
    assert_eq!(mode, InteractiveMode::Confirm);
    assert_eq!(d, ConfirmLineDecision::Reprompt);
    assert_eq!(msg.as_deref(), Some("Already in confirm mode."));
}

#[test]
fn human_user_command_format() {
    assert_eq!(
        human_command_content("pwd"),
        "User command: \n```bash\npwd\n```"
    );
}

#[test]
fn interrupt_empty_or_mode_slash_is_temporary() {
    assert_eq!(finalize_interrupt_note(""), TEMPORARY_INTERRUPTION);
    assert_eq!(finalize_interrupt_note("/y"), TEMPORARY_INTERRUPTION);
    assert_eq!(finalize_interrupt_note("/u"), TEMPORARY_INTERRUPTION);
    assert_eq!(
        interrupted_by_user(&finalize_interrupt_note("")),
        "Interrupted by user: Temporary interruption caught."
    );
    assert_eq!(
        interrupted_by_user("look at logs"),
        "Interrupted by user: look at logs"
    );
}

#[test]
fn help_text_lists_modes_like_mini() {
    let h = help_text(InteractiveMode::Confirm);
    assert!(h.starts_with("Current mode: confirm"));
    assert!(h.contains("/y to switch to yolo mode"));
    assert!(h.contains("/c to switch to confirmation mode"));
    assert!(h.contains("/u to switch to human mode"));
    assert!(h.contains("/m to enter multiline comment"));
}

#[test]
fn whitelist_re_match_start_anchored() {
    assert!(whitelist_matches(r"ls\b.*", "ls -la"));
    assert!(!whitelist_matches(r"ls\b.*", "prefix ls -la"));
    assert!(whitelist_matches(r"echo.*", "echo hi"));
    assert!(!whitelist_matches(r"echo.*", "xecho hi"));
}

#[test]
fn traj_name_and_default_path_under_global_config_dir() {
    let _guard = GLOBAL_CONFIG_ENV.lock().unwrap();
    let dir = tempdir().unwrap();
    std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
    let got = global_config_dir();
    assert_eq!(got, dir.path());
    let traj = got.join(LAST_RUN_TRAJ_NAME);
    assert_eq!(
        traj.file_name().and_then(|s| s.to_str()),
        Some("last_run.traj.json")
    );
    // Ensure path is under the global config dir (not data_local).
    assert!(traj.starts_with(dir.path()));
    std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
}

#[test]
fn switch_to_human_decision_is_distinct_from_reject() {
    // Compile-time / shape guard: SwitchToHuman must exist and differ from Reject.
    let a = ConfirmDecision::SwitchToHuman;
    let b = ConfirmDecision::Reject(SWITCH_HUMAN_MESSAGE.into());
    assert!(!matches!(a, ConfirmDecision::Reject(_)));
    assert!(matches!(b, ConfirmDecision::Reject(_)));
}

#[test]
fn mswea_mini_config_path_via_cli_env_loads_custom() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("alt.yaml");
    std::fs::write(
        &cfg_path,
        concat!(
            "agent:\n",
            "  mode: confirm\n",
            "  cost_limit: 1.25\n",
            "  system_template: ALT_SYS\n",
            "  instance_template: '{{task}}'\n",
        ),
    )
    .unwrap();

    // Library path (same resolution CLI uses when `-c` omitted).
    std::env::set_var("MSWEA_MINI_CONFIG_PATH", &cfg_path);
    let cfg = AppConfig::default_for_cli().unwrap();
    std::env::remove_var("MSWEA_MINI_CONFIG_PATH");
    assert_eq!(cfg.agent.system_template.trim(), "ALT_SYS");
    assert!((cfg.agent.cost_limit - 1.25).abs() < f64::EPSILON);
}

#[test]
fn startup_prints_global_config_dir() {
    let dir = tempdir().unwrap();
    // Missing model → exits after printing config dir (still asserts the print).
    let assert = Command::new(cargo_bin("bashcrab"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("BASHCRAB_MODEL")
        .env_remove("MSWEA_MODEL")
        .env_remove("MSWEA_SILENT_STARTUP")
        .env_remove("BASHCRAB_SILENT_STARTUP")
        .args(["-t", "noop", "--no-tui", "-y"])
        .assert();
    // May fail on missing model/API — still must print the config dir first.
    let output = assert.get_output();
    let err = String::from_utf8_lossy(&output.stderr);
    let out = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{err}{out}");
    assert!(
        combined.contains("Loading global config from")
            && combined.contains(dir.path().to_string_lossy().as_ref()),
        "expected global config path print, got:\n{combined}"
    );
}

#[test]
fn should_ask_confirmation_matches_mini() {
    // Mirror DefaultAgent::should_ask_confirmation via the same whitelist helper.
    let whitelist = [r"ls\b.*".to_string()];
    let ask = |mode: InteractiveMode, cmd: &str| match mode {
        InteractiveMode::Confirm => !whitelist.iter().any(|p| whitelist_matches(p, cmd)),
        InteractiveMode::Step => true,
        InteractiveMode::Yolo | InteractiveMode::Human => false,
    };
    assert!(ask(InteractiveMode::Confirm, "rm -rf /"));
    assert!(!ask(InteractiveMode::Confirm, "ls -la"));
    assert!(!ask(InteractiveMode::Yolo, "rm -rf /")); // mini: yolo never confirms
    assert!(!ask(InteractiveMode::Human, "rm -rf /"));
}

#[test]
fn default_output_traj_under_global_config_when_run_starts() {
    let _guard = GLOBAL_CONFIG_ENV.lock().unwrap();
    // When model is missing we still want the resolved default path semantics
    // covered at the library layer (CLI sets output_path before model build).
    let dir = tempdir().unwrap();
    std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
    let expected: PathBuf = global_config_dir().join(LAST_RUN_TRAJ_NAME);
    assert_eq!(expected, dir.path().join("last_run.traj.json"));
    std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
}

#[test]
fn eof_at_confirm_prompt_saves_eoferror_and_exits_one() {
    let dir = tempdir().unwrap();
    let config = dir.path().join("eof.yaml");
    std::fs::write(
        &config,
        r#"agent:
  mode: confirm
  system_template: "system"
  instance_template: "{{task}}"
  cost_limit: 0
  confirm_exit: false
model:
  model_class: deterministic
  model_name: synthetic
  outputs:
    - role: assistant
      content: pending action
      extra:
        actions:
          - command: echo this-must-not-run
environment:
  cwd: "."
"#,
    )
    .unwrap();
    let trajectory = dir.path().join("eof.traj.json");

    let output = Command::new(cargo_bin("bashcrab"))
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(dir.path())
        .args(["-c", config.to_str().unwrap(), "-o"])
        .arg(&trajectory)
        .args(["-t", "EOF regression"])
        .write_stdin("")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1), "EOF must exit nonzero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Aborted."), "stderr:\n{stderr}");

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&trajectory).unwrap()).unwrap();
    assert_eq!(saved["info"]["exit_status"], "EOFError");
    let last = saved["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["role"], "exit");
    assert_eq!(last["extra"]["exit_status"], "EOFError");
    assert_eq!(last["extra"]["traceback"], "EOFError");
}

#[test]
fn default_name_does_not_overwrite_legacy_trajectory() {
    let dir = tempdir().unwrap();
    let legacy = dir.path().join("last_mini_run.traj.json");
    std::fs::write(&legacy, "legacy bytes").unwrap();
    let config = dir.path().join("synthetic.yaml");
    std::fs::write(
        &config,
        r#"
agent:
  mode: yolo
  cost_limit: 0
  confirm_exit: false
model:
  model_class: deterministic
  model_name: synthetic
  outputs:
    - role: assistant
      content: completed
      extra:
        actions:
          - command: echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT
"#,
    )
    .unwrap();
    Command::new(cargo_bin("bashcrab"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .args(["run", "-t", "synthetic", "-c"])
        .arg(config)
        .assert()
        .success();
    assert_eq!(std::fs::read_to_string(legacy).unwrap(), "legacy bytes");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("last_run.traj.json")).unwrap())
            .unwrap();
    assert_eq!(saved["info"]["exit_status"], "Submitted");
    assert!(!dir.path().join("last_run.traj.jsonl").exists());
}
