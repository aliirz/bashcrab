//! No default run limits. Explicit limits ask in a terminal and stop without one.
mod common;

use async_trait::async_trait;
use bashcrab::agent::{
    AgentConfig, AgentEvent, ConfirmDecision, DefaultAgent, InteractiveMode, LimitDecision,
    RiskAssessment, UiSink,
};
use bashcrab::config::{AgentSection, AppConfig};
use bashcrab::model::{Action, CommandOutput, DeterministicModel, Message, Model};
use bashcrab::AgentFlowError;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// A deterministic model that reports itself as a ChatGPT plan model.
struct PlanModel(DeterministicModel);

#[async_trait]
impl Model for PlanModel {
    fn is_chatgpt_plan(&self) -> bool {
        true
    }
    async fn query(&self, messages: &[Message]) -> Result<Message, AgentFlowError> {
        self.0.query(messages).await
    }
    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        vars: &HashMap<String, Value>,
    ) -> bashcrab::error::Result<Vec<Message>> {
        self.0.format_observation_messages(actions, outputs, vars)
    }
    fn get_template_vars(&self) -> HashMap<String, Value> {
        HashMap::from([("model_name".into(), json!("chatgpt/fixture"))])
    }
    fn serialize_info(&self) -> Value {
        json!({"model": {"model_name": "chatgpt/fixture", "billing": "chatgpt_plan"}})
    }
}

/// Records each limit prompt as (steps, step_limit) and gives a fixed answer.
struct LimitUi {
    prompts: Arc<Mutex<Vec<(u64, u32)>>>,
    decision: LimitDecision,
}

#[async_trait]
impl UiSink for LimitUi {
    fn on_event(&mut self, _: AgentEvent) {}
    fn mode(&self) -> InteractiveMode {
        InteractiveMode::Yolo
    }
    async fn confirm_command(&mut self, _: &str, _: &str, _: &RiskAssessment) -> ConfirmDecision {
        ConfirmDecision::Run
    }
    async fn on_limits_exceeded(
        &mut self,
        steps: u64,
        step_limit: u32,
        _: f64,
        _: f64,
    ) -> LimitDecision {
        self.prompts.lock().unwrap().push((steps, step_limit));
        self.decision.clone()
    }
    async fn on_agent_wants_to_finish(&mut self, _: &str) -> ConfirmDecision {
        ConfirmDecision::Run
    }
}

fn output(command: &str) -> Value {
    json!({"role": "assistant", "content": "run action", "extra": {"actions": [{"command": command}]}})
}

/// Exactly this many model calls. The last one submits.
fn outputs(calls: usize) -> Vec<Value> {
    let mut all: Vec<Value> = (1..calls).map(|i| output(&format!("echo {i}"))).collect();
    all.push(output(
        "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done",
    ));
    all
}

/// Shipped defaults with short prompts.
fn default_config() -> AgentConfig {
    let shipped = AppConfig::builtin_mini().agent;
    let mut cfg = common::agent_config(None);
    cfg.step_limit = shipped.step_limit;
    cfg.cost_limit = shipped.cost_limit;
    cfg
}

async fn run_plan(
    calls: usize,
    cfg: AgentConfig,
    decision: LimitDecision,
) -> (DefaultAgent, String, Vec<(u64, u32)>) {
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let mut agent = DefaultAgent::new(
        Arc::new(PlanModel(DeterministicModel::new(outputs(calls)))),
        Arc::new(common::local_env(Path::new("."))),
        cfg,
        Box::new(LimitUi {
            prompts: prompts.clone(),
            decision,
        }),
    );
    agent.set_interactive(true);
    let status = agent.run("task").await.unwrap()["exit_status"].clone();
    let seen = prompts.lock().unwrap().clone();
    (agent, status, seen)
}

/// Run the real CLI without a terminal. Each deterministic call costs $1.
fn run_cli(calls: usize, flags: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("model.yaml");
    let trajectory = dir.path().join("run.traj.json");
    let model = json!({"model": {"model_class": "deterministic", "model_name": "fixture", "outputs": outputs(calls)}});
    std::fs::write(&config, model.to_string()).unwrap();
    let run = assert_cmd::Command::cargo_bin("bashcrab")
        .unwrap()
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("MSWEA_GLOBAL_CONFIG_DIR", dir.path())
        .env("MSWEA_CONFIGURED", "true")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(dir.path())
        .args([
            "run",
            "-y",
            "--exit-immediately",
            "-t",
            "task",
            "-c",
            "mini.yaml",
            "-c",
        ])
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(flags)
        .write_stdin("")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    serde_json::from_str(&std::fs::read_to_string(trajectory).unwrap()).unwrap()
}

#[test]
fn shipped_configs_have_no_default_limits() {
    let mut configs = vec![
        AgentSection::default(),
        AppConfig::from_yaml_str("agent: {}").unwrap().agent,
    ];
    for name in ["mini.yaml", "mini_textbased.yaml", "default.yaml"] {
        configs.push(AppConfig::from_spec(name).unwrap().agent);
    }
    for cfg in configs {
        assert_eq!(cfg.step_limit, 0);
        assert_eq!(cfg.cost_limit, 0.0);
        assert_eq!(cfg.wall_time_limit_seconds, 0);
        assert_eq!(cfg.time_budget_seconds, 0);
    }
}

#[test]
fn cli_run_without_limits_passes_the_old_cost_cap() {
    let doc = run_cli(6, &[]);
    assert_eq!(doc["info"]["exit_status"], "Submitted");
    assert_eq!(doc["info"]["config"]["agent"]["cost_limit"], 0.0);
    assert_eq!(doc["info"]["config"]["agent"]["step_limit"], 0);
    assert_eq!(doc["info"]["model_stats"]["instance_cost"], 6.0);
}

#[test]
fn cli_run_without_terminal_stops_at_explicit_limits() {
    for (flags, calls) in [
        (["--step-limit", "2"], 2),
        (["--cost-limit", "3"], 3),
        (["-c", "agent.step_limit=2"], 2),
        (["-c", "agent.cost_limit=3"], 3),
    ] {
        let doc = run_cli(6, &flags);
        assert_eq!(doc["info"]["exit_status"], "LimitsExceeded", "{flags:?}");
        assert_eq!(doc["info"]["model_stats"]["api_calls"], calls, "{flags:?}");
    }
}

#[tokio::test]
async fn plan_run_without_limit_passes_thirty_calls() {
    let (agent, status, prompts) = run_plan(35, default_config(), LimitDecision::Stop).await;
    assert_eq!(status, "Submitted");
    assert_eq!(agent.n_calls, 35);
    assert!(prompts.is_empty());
    let doc = serde_json::to_value(agent.trajectory()).unwrap();
    common::assert_mini_trajectory(&doc);
    let saved = &doc["info"]["config"]["agent"];
    assert_eq!(saved["step_limit"], 0);
    assert_eq!(saved.get("cost_limit"), Some(&Value::Null));
}

#[tokio::test]
async fn plan_run_at_explicit_limit_asks_and_continues() {
    let mut cfg = default_config();
    cfg.step_limit = 2;
    let raise = LimitDecision::Raise {
        step_limit: 10,
        cost_limit: 0.0,
    };
    let (agent, status, prompts) = run_plan(5, cfg, raise).await;
    assert_eq!(prompts, vec![(2, 2)]);
    assert_eq!(status, "Submitted");
    assert_eq!(agent.n_calls, 5);
    assert_eq!(agent.trajectory().info.config["agent"]["step_limit"], 10);
}

#[tokio::test]
async fn plan_run_at_explicit_limit_stops_when_ui_declines() {
    let mut cfg = default_config();
    cfg.step_limit = 2;
    let (agent, status, prompts) = run_plan(5, cfg, LimitDecision::Stop).await;
    assert_eq!(prompts, vec![(2, 2)]);
    assert_eq!(status, "LimitsExceeded");
    assert_eq!(agent.n_calls, 2);
    assert_eq!(agent.trajectory().info.config["agent"]["step_limit"], 2);
}

#[cfg(unix)]
mod pty {
    use super::*;
    use bashcrab::agent::PlainUi;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const CHILD: &str = "BASHCRAB_TEST_PLAN_LIMIT_CHILD";

    /// Runs a plan agent in this test binary again, inside a PTY.
    #[test]
    fn plan_run_in_terminal_asks_only_for_steps_and_continues() {
        if std::env::var_os(CHILD).is_some() {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let mut cfg = default_config();
                cfg.step_limit = 2;
                let mut agent = DefaultAgent::new(
                    Arc::new(PlanModel(DeterministicModel::new(outputs(4)))),
                    Arc::new(common::local_env(Path::new("."))),
                    cfg,
                    Box::new(PlainUi::yolo()),
                );
                agent.set_interactive(true);
                let status = agent.run("task").await.unwrap()["exit_status"].clone();
                println!("CHILD RESULT {status} {}", agent.n_calls);
            });
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let pty = nix::pty::openpty(None, None).unwrap();
        let slave = File::from(pty.slave);
        let mut master = File::from(pty.master);
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.env_clear()
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path())
            .env("MSWEA_GLOBAL_CONFIG_DIR", home.path())
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .current_dir(home.path())
            .args([
                "--exact",
                "pty::plan_run_in_terminal_asks_only_for_steps_and_continues",
                "--nocapture",
            ])
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave);
        unsafe {
            cmd.pre_exec(|| {
                if nix::libc::setsid() < 0 || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
            let flags = nix::libc::fcntl(master.as_raw_fd(), nix::libc::F_GETFL);
            assert!(
                nix::libc::fcntl(
                    master.as_raw_fd(),
                    nix::libc::F_SETFL,
                    flags | nix::libc::O_NONBLOCK
                ) >= 0
            );
        }
        let mut child = cmd.spawn().unwrap();
        drop(cmd);
        let mut output = Vec::new();
        let mut answered = false;
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let status = child.try_wait().unwrap();
            let mut buf = [0; 8192];
            while let Ok(n) = master.read(&mut buf) {
                if n == 0 {
                    break;
                }
                output.extend_from_slice(&buf[..n]);
            }
            let text = String::from_utf8_lossy(&output);
            if let Some(status) = status {
                assert!(status.success(), "{text}");
                break;
            }
            if !answered && text.contains("New step limit:") {
                master.write_all(b"10\n").unwrap();
                answered = true;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("PTY timeout: {text}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = String::from_utf8_lossy(&output);
        assert!(answered, "{text}");
        assert!(text.contains("Limit: 2 steps."), "{text}");
        assert!(!text.contains("New cost limit:"), "{text}");
        assert!(text.contains("CHILD RESULT Submitted 4"), "{text}");
    }
}
