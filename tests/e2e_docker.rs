//! Docker environment e2e — runs only when Docker is available.

mod common;

use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{DockerEnvironment, DockerEnvironmentConfig};
use bashcrab::{Environment, Model};
use common::*;
use std::process::Command;
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

fn docker_available() -> bool {
    Command::new("docker")
        .args(["info"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn docker_python_slim_completes_task() {
    if !docker_available() {
        eprintln!("skipping docker e2e: docker not available");
        return;
    }

    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence("python -c 'open(\"/tmp/hello.txt\",\"w\").write(\"docker-ok\")'"),
            0.001,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence("python -c 'print(open(\"/tmp/hello.txt\").read())'"),
            0.001,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("docker-done"), 0.001))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("docker.traj.json");

    let docker = DockerEnvironment::new(DockerEnvironmentConfig {
        image: "python:3.12-slim".into(),
        cwd: "/tmp".into(),
        timeout: 60,
        pull_timeout: 180,
        ..Default::default()
    })
    .await
    .expect("start docker env");

    let mut agent = DefaultAgent::new(
        Arc::new(test_model(&server.uri())) as Arc<dyn Model>,
        Arc::new(docker) as Arc<dyn Environment>,
        AgentConfig {
            output_path: Some(traj.clone()),
            ..agent_config(None)
        },
        Box::new(PlainUi::yolo()),
    );

    let result = agent
        .run("write and read a file inside the container, then finish")
        .await
        .expect("docker agent run");

    let _ = agent.env.cleanup().await;

    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    let traj_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(traj).unwrap()).unwrap();
    assert_mini_trajectory(&traj_val);
}
