//! CI proof: tiny SWE-bench fixture + wiremock model + local environment.

mod common;

use bashcrab::swebench::{
    filter_instances, get_swebench_docker_image_name, load_instances_file, run_swebench_batch,
    SwebenchBatchArgs, SwebenchInstance,
};
use common::{assert_mini_trajectory, toolcall_response};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct ScriptedModel {
    calls: AtomicUsize,
    /// Commands for tool-calling responses (swebench.yaml defaults to litellm/toolcalls).
    commands: Vec<String>,
}

impl Respond for ScriptedModel {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let i = self.calls.fetch_add(1, Ordering::SeqCst);
        let cmd =
            self.commands.get(i).cloned().unwrap_or_else(|| {
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho fallback".into()
            });
        toolcall_response(&cmd, &format!("call-{i}"), 0.001)
    }
}

#[tokio::test]
async fn swebench_batch_writes_preds_and_traj() {
    let server = MockServer::start().await;

    // Two instances × ~2 model calls each (action + submit). Script enough replies.
    let responder = ScriptedModel {
        calls: AtomicUsize::new(0),
        commands: vec![
            // instance 1
            "echo ok > solved.txt".into(),
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho demo-1-done".into(),
            // instance 2
            "echo hi > greeting.txt".into(),
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho demo-2-done".into(),
        ],
    };
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(responder)
        .mount(&server)
        .await;

    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/swebench_tiny.json");
    let out = tempdir().unwrap();

    let args = SwebenchBatchArgs {
        subset: fixture.to_string_lossy().into(),
        split: "test".into(),
        output: out.path().to_path_buf(),
        workers: 2,
        model: Some("test/mock".into()),
        base_url: Some(server.uri()),
        environment_class: Some("local".into()),
        ..Default::default()
    };

    run_swebench_batch(args).await.expect("batch");

    let preds: HashMap<String, Value> = serde_json::from_str(
        &std::fs::read_to_string(out.path().join("preds.json")).expect("preds.json"),
    )
    .unwrap();
    assert_eq!(preds.len(), 2);

    // G20: exit_statuses_*.yaml overview (mini RunBatchProgressManager)
    let yaml_reports: Vec<_> = std::fs::read_dir(out.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("exit_statuses_") && n.ends_with(".yaml"))
        })
        .collect();
    assert_eq!(yaml_reports.len(), 1, "expected one exit_statuses yaml");
    let yaml_text = std::fs::read_to_string(&yaml_reports[0]).unwrap();
    assert!(yaml_text.contains("instances_by_exit_status"));
    assert!(yaml_text.contains("Submitted"));
    for id in ["bashcrab__demo-1", "bashcrab__demo-2"] {
        let entry = preds.get(id).unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(entry["instance_id"], id);
        assert_eq!(entry["model_name_or_path"], "test/mock");
        assert!(
            entry["model_patch"].as_str().unwrap().contains("done"),
            "patch={}",
            entry["model_patch"]
        );

        let traj_path = out.path().join(id).join(format!("{id}.traj.json"));
        let traj: Value =
            serde_json::from_str(&std::fs::read_to_string(&traj_path).unwrap()).unwrap();
        assert_mini_trajectory(&traj);
        assert_eq!(traj["instance_id"], id);
        assert_eq!(traj["info"]["exit_status"], "Submitted");
    }
}

#[tokio::test]
async fn swebench_resume_skips_existing() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let calls2 = calls.clone();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |_req: &Request| {
            let i = calls2.fetch_add(1, Ordering::SeqCst);
            toolcall_response(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho only-second",
                &format!("call-{i}"),
                0.0,
            )
        })
        .mount(&server)
        .await;

    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/swebench_tiny.json");
    let out = tempdir().unwrap();
    std::fs::write(
        out.path().join("preds.json"),
        r#"{
  "bashcrab__demo-1": {
    "model_name_or_path": "prior",
    "instance_id": "bashcrab__demo-1",
    "model_patch": "already"
  }
}"#,
    )
    .unwrap();

    let args = SwebenchBatchArgs {
        subset: fixture.to_string_lossy().into(),
        split: "test".into(),
        output: out.path().to_path_buf(),
        workers: 1,
        model: Some("test/mock".into()),
        base_url: Some(server.uri()),
        redo_existing: false,
        environment_class: Some("local".into()),
        ..Default::default()
    };
    run_swebench_batch(args).await.unwrap();

    let preds: HashMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(out.path().join("preds.json")).unwrap())
            .unwrap();
    assert_eq!(preds["bashcrab__demo-1"]["model_patch"], "already");
    assert!(preds["bashcrab__demo-2"]["model_patch"]
        .as_str()
        .unwrap()
        .contains("only-second"));
    assert!(calls.load(Ordering::SeqCst) >= 1);
}

#[test]
fn fixture_image_naming_and_filter() {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/swebench_tiny.json");
    let instances = load_instances_file(&fixture).unwrap();
    assert_eq!(instances.len(), 2);
    let filtered = filter_instances(&instances, r"bashcrab__demo-2", "", false).unwrap();
    assert_eq!(filtered.len(), 1);

    let no_image = SwebenchInstance {
        instance_id: "org__repo__1".into(),
        problem_statement: "x".into(),
        image_name: None,
        docker_image: None,
        extra: HashMap::new(),
    };
    assert_eq!(
        get_swebench_docker_image_name(&no_image),
        "docker.io/swebench/sweb.eval.x86_64.org_1776_repo_1776_1:latest"
    );
}

fn extra_batch_command(root: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("bashcrab-extra"));
    cmd.env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", root.join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", root.join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(root);
    cmd
}

#[tokio::test]
async fn swebench_batch_cli_end_to_end_with_progress() {
    let server = MockServer::start().await;
    let responder = ScriptedModel {
        calls: AtomicUsize::new(0),
        commands: vec![
            "echo cli-one > solved.txt".into(),
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho cli-demo-1".into(),
            "echo cli-two > greeting.txt".into(),
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho cli-demo-2".into(),
        ],
    };
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(responder)
        .mount(&server)
        .await;

    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/swebench_tiny.json");
    let root = tempdir().unwrap();
    let out = root.path().join("out");
    let output = extra_batch_command(root.path())
        .args([
            "swebench",
            "--subset",
            fixture.to_str().unwrap(),
            "--split",
            "test",
            "--output",
            out.to_str().unwrap(),
            "--workers",
            "2",
            "--model",
            "test/mock",
            "--base-url",
            &server.uri(),
            "--environment-class",
            "local",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "swebench CLI failed\nstdout:\n{}\nstderr:\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("[bashcrab swebench] Overall Progress"),
        "missing batch progress line:\n{stderr}"
    );
    assert!(
        stderr.contains("Step") && stderr.contains("($0.00)"),
        "missing per-instance Step N ($x) progress:\n{stderr}"
    );

    let preds: HashMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(out.join("preds.json")).unwrap()).unwrap();
    assert_eq!(preds.len(), 2);
    for id in ["bashcrab__demo-1", "bashcrab__demo-2"] {
        let traj: Value = serde_json::from_str(
            &std::fs::read_to_string(out.join(id).join(format!("{id}.traj.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(traj["info"]["exit_status"], "Submitted");
    }
}

#[tokio::test]
async fn swebench_single_cli_end_to_end() {
    let server = MockServer::start().await;
    let responder = ScriptedModel {
        calls: AtomicUsize::new(0),
        commands: vec![
            "echo single > solved.txt".into(),
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho single-done".into(),
        ],
    };
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(responder)
        .mount(&server)
        .await;

    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/swebench_tiny.json");
    let root = tempdir().unwrap();
    let traj = root.path().join("single.traj.json");
    let output = extra_batch_command(root.path())
        .args([
            "swebench-single",
            "--subset",
            fixture.to_str().unwrap(),
            "--split",
            "test",
            "--instance",
            "bashcrab__demo-1",
            "--model",
            "test/mock",
            "--base-url",
            &server.uri(),
            "--environment-class",
            "local",
            "--yolo",
            "--output",
            traj.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "swebench-single CLI failed\nstdout:\n{}\nstderr:\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("exit_status=Submitted"),
        "stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&traj).unwrap()).unwrap();
    assert_eq!(saved["info"]["exit_status"], "Submitted");
    assert_eq!(saved["instance_id"], "bashcrab__demo-1");
}
