//! End-to-end agent loop with a mocked OpenAI-compatible model server.

mod common;

use common::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[tokio::test]
async fn multi_step_task_to_submission() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence("echo bashcrab-ok > marker.txt"),
            0.001,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence("cat marker.txt"), 0.001))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("all-good"), 0.002))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("test.traj.json");
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(Some(traj.clone())),
    );

    let result = agent.run("write a marker, read it, finish").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert!(result
        .get("submission")
        .map(|s| s.contains("all-good"))
        .unwrap_or(false));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("marker.txt"))
            .unwrap()
            .trim(),
        "bashcrab-ok"
    );

    let traj_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&traj).unwrap()).unwrap();
    assert_mini_trajectory(&traj_val);
    assert_eq!(
        traj_val
            .pointer("/info/exit_status")
            .and_then(|v| v.as_str()),
        Some("Submitted")
    );
    assert!(
        traj_val
            .pointer("/info/model_stats/api_calls")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            >= 3
    );
}

#[tokio::test]
async fn format_error_then_recover() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response("I forgot the fence entirely.", 0.0))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("recovered"), 0.0))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );

    let result = agent.run("finish please").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    // History should include a format-error user message.
    assert!(
        agent
            .messages
            .iter()
            .any(|m| m.content_str().contains("Format error")
                || m.content_str().contains("exactly 1"))
    );
}

#[tokio::test]
async fn command_timeout_kills_process_group() {
    let server = MockServer::start().await;
    let dir = tempdir().unwrap();
    let child_pid_file = dir.path().join("child.pid");
    let child_pid_path = child_pid_file.display().to_string();

    // Parent starts a child sleep in a new process group member, records its pid, then sleeps.
    let spawn_cmd = format!("bash -c 'sleep 120 & echo $! > {child_pid_path}; wait'");

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence(&spawn_cmd), 0.0))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("timed-out-ok"), 0.0))
        .mount(&server)
        .await;

    let env = bashcrab::env::LocalEnvironment::new(bashcrab::env::LocalEnvironmentConfig {
        cwd: dir.path().to_string_lossy().into(),
        timeout: 1, // force timeout on the long sleep tree
        ..Default::default()
    });

    let mut agent = make_agent(test_model(&server.uri()), env, agent_config(None));
    let result = agent.run("spawn children then finish").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );

    // After timeout + killpg, the recorded child should be dead (or never started).
    if child_pid_file.exists() {
        let pid: i32 = std::fs::read_to_string(&child_pid_file)
            .unwrap()
            .trim()
            .parse()
            .expect("pid");
        // kill(pid, 0) returns Err if process does not exist.
        let still_alive = unsafe { libc_kill(pid, 0) == 0 };
        assert!(
            !still_alive,
            "child pid {pid} should have been killed with the process group"
        );
    }
}

#[tokio::test]
async fn step_limit_ends_cleanly() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence("echo keep-going"), 0.0))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("limits.traj.json");
    let mut cfg = agent_config(Some(traj.clone()));
    cfg.step_limit = 2;
    cfg.cost_limit = 0.0; // disable cost

    let mut agent = make_agent(test_model(&server.uri()), local_env(dir.path()), cfg);
    let result = agent.run("never finish").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("LimitsExceeded")
    );
    let traj_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&traj).unwrap()).unwrap();
    assert_mini_trajectory(&traj_val);
    assert_eq!(
        traj_val
            .pointer("/info/exit_status")
            .and_then(|v| v.as_str()),
        Some("LimitsExceeded")
    );
}

#[tokio::test]
async fn cost_limit_ends_cleanly() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence("echo spend"), 0.05))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut cfg = agent_config(None);
    cfg.step_limit = 0;
    cfg.cost_limit = 0.04; // first call costs 0.05 → next query hits limit

    let mut agent = make_agent(test_model(&server.uri()), local_env(dir.path()), cfg);
    let result = agent.run("spend money").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("LimitsExceeded")
    );
    assert!(agent.cost >= 0.04);
}

struct RetryThenOk {
    calls: AtomicUsize,
}

impl Respond for RetryThenOk {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        match n {
            0 => ResponseTemplate::new(429).set_body_string("rate limited"),
            1 => ResponseTemplate::new(503).set_body_string("unavailable"),
            _ => assistant_response(&submit_fence("after-retries"), 0.001),
        }
    }
}

#[tokio::test]
async fn retries_on_429_and_5xx() {
    let server = MockServer::start().await;
    let responder = RetryThenOk {
        calls: AtomicUsize::new(0),
    };
    let counter = Arc::new(AtomicUsize::new(0));
    // Mirror count via wrapper
    struct Counted {
        inner: RetryThenOk,
        counter: Arc<AtomicUsize>,
    }
    impl Respond for Counted {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            self.counter.fetch_add(1, Ordering::SeqCst);
            self.inner.respond(req)
        }
    }

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(Counted {
            inner: responder,
            counter: counter.clone(),
        })
        .expect(3..)
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let result = agent.run("survive retries").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert!(
        counter.load(Ordering::SeqCst) >= 3,
        "expected 429 + 503 + success"
    );
}

#[tokio::test]
async fn trajectory_json_matches_mini_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("schema"), 0.01))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("schema.traj.json");
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(Some(traj.clone())),
    );
    let _ = agent.run("schema check").await.unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(traj).unwrap()).unwrap();
    assert_mini_trajectory(&v);
    assert!(v.pointer("/info/config/agent").is_some());
    assert!(
        v.pointer("/info/config/model").is_some() || v.pointer("/info/config/model_type").is_some()
    );
    assert!(
        v.pointer("/info/config/environment").is_some()
            || v.pointer("/info/config/environment_type").is_some()
    );
}

/// libc kill(2) without pulling the full libc crate into every test.
unsafe fn libc_kill(pid: i32, sig: i32) -> i32 {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    kill(pid, sig)
}
