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

#[tokio::test]
async fn docker_full_output_is_inside_environment_and_pageable() {
    if !docker_available() {
        return;
    }
    let env = DockerEnvironment::new(DockerEnvironmentConfig {
        image: "python:3.12-slim".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let text = (1..=1000)
        .map(|n| format!("{n:04} {}\n", "x".repeat(45)))
        .collect::<String>();
    let mut output = bashcrab::model::CommandOutput {
        output: text.clone(),
        returncode: 0,
        exception_info: String::new(),
        extra: Default::default(),
    };
    bashcrab::agent::long_output::persist(&env, &mut output).await;
    let path = output.extra["full_output_path"].as_str().unwrap();
    let full = env.execute_command(&format!("cat '{path}'")).await.unwrap();
    assert_eq!(full.output, text);
    let page = env
        .execute_command(&format!("sed -n '500,501p' '{path}'"))
        .await
        .unwrap();
    assert!(page.output.starts_with("0500 "));
    assert!(page.output.contains("0501 "));
    assert!(bashcrab::agent::long_output::notice(&output)
        .unwrap()
        .contains(path));
    env.cleanup().await.unwrap();
}

#[tokio::test]
async fn docker_timeout_preserves_output_and_stops_children() {
    if !docker_available() {
        return;
    }
    let env = DockerEnvironment::new(DockerEnvironmentConfig {
        image: "python:3.12-slim".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let output = env
        .execute(
            &bashcrab::model::Action {
                command: "echo partial; (sleep 3; touch /tmp/leaked) & wait".into(),
                tool_call_id: None,
                timeout: Some(1),
            },
            None,
            Some(1),
        )
        .await
        .unwrap();
    assert!(output.output.contains("partial"));
    assert!(output.exception_info.contains("TimeoutExpired"));
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let check = env.execute_command("test ! -e /tmp/leaked").await.unwrap();
    assert_eq!(check.returncode, 0);
    env.cleanup().await.unwrap();
}

/// Real dpkg state, synthetic local package and mock model: no apt mirrors.
#[tokio::test]
async fn interrupted_package_install_is_repaired_before_submit() {
    if !docker_available() {
        return;
    }
    let docker = DockerEnvironment::new(DockerEnvironmentConfig {
        image: "python:3.12-slim".into(),
        timeout: 1,
        ..Default::default()
    })
    .await
    .unwrap();
    let setup = r#"mkdir -p /tmp/pkg/DEBIAN
printf 'Package: bashcrab-synthetic\nVersion: 1\nArchitecture: all\nMaintainer: Synthetic <synthetic@example.invalid>\nDescription: Timeout recovery fixture\n' > /tmp/pkg/DEBIAN/control
cat > /tmp/pkg/DEBIAN/postinst <<'SCRIPT'
#!/bin/sh
if [ ! -f /tmp/configure-retry ]; then
  touch /tmp/configure-retry
  sleep 30
fi
touch /tmp/configured-ok
SCRIPT
chmod 755 /tmp/pkg/DEBIAN/postinst
dpkg-deb --build /tmp/pkg /tmp/pkg.deb"#;
    let output = docker
        .execute(
            &bashcrab::model::Action {
                command: setup.into(),
                tool_call_id: None,
                timeout: None,
            },
            None,
            Some(60),
        )
        .await
        .unwrap();
    assert_eq!(output.returncode, 0, "{}", output.output);
    let server = MockServer::start().await;
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = count.clone();
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(move |request: &wiremock::Request| {
            let step = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            let command = match step {
                0 => "dpkg -i /tmp/pkg.deb",
                1 => {
                    let history = body["messages"].to_string();
                    assert!(history.contains("Package-manager command was cut off"), "{history}");
                    assert!(history.contains("dpkg --configure -a"));
                    "dpkg --configure -a && test -f /tmp/configured-ok && test -z \"$(dpkg --audit)\" && echo PACKAGE_REPAIRED"
                },
                _ => {
                    assert!(body["messages"].to_string().contains("PACKAGE_REPAIRED"));
                    "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo repaired"
                },
            };
            assistant_response(&fence(command), 0.0)
        }).expect(3).mount(&server).await;
    let mut agent = DefaultAgent::new(
        Arc::new(test_model(&server.uri())),
        Arc::new(docker),
        agent_config(None),
        Box::new(PlainUi::yolo()),
    );
    let result = agent
        .run("install the synthetic package and finish")
        .await
        .unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    agent.env.cleanup().await.unwrap();
}
