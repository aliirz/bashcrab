mod common;

use bashcrab::model::Message;
use bashcrab::trajectory::{Trajectory, TrajectoryJournal};
use serde_json::json;
use std::io::Write;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

#[test]
fn checkpoints_append_only_new_messages_and_recover_a_torn_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.jsonl");
    let mut journal = TrajectoryJournal::create(&path).unwrap();
    let metadata = Trajectory::new(vec![], 0.0, 0, json!({}), json!({}), json!({}));
    let mut messages = vec![];
    let mut sizes = vec![];
    let mut previous = 0;
    for _ in 0..100 {
        messages.push(Message::user("x".repeat(50_000)));
        journal.checkpoint(&metadata, &messages).unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        sizes.push(size - previous);
        previous = size;
    }
    // Record size depends on the new output, never the preceding 5 MB history.
    assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() < 10);
    drop(journal);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"from\":100")
        .unwrap();
    let recovered = Trajectory::recover_journal(&path).unwrap();
    assert_eq!(
        serde_json::to_value(recovered.messages).unwrap(),
        serde_json::to_value(messages).unwrap()
    );
}

#[test]
fn recovery_rejects_corrupt_complete_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.jsonl");
    std::fs::write(&path, b"not json\n").unwrap();
    assert!(Trajectory::recover_journal(&path).is_err());
}

#[test]
#[ignore = "benchmark: explicit CI run"]
fn benchmark_checkpoint_growth() {
    let dir = tempfile::tempdir().unwrap();
    let mut journal = TrajectoryJournal::create(&dir.path().join("run.jsonl")).unwrap();
    let metadata = Trajectory::new(vec![], 0.0, 0, json!({}), json!({}), json!({}));
    let mut messages = vec![];
    let mut before = vec![];
    let mut after = vec![];
    for _ in 0..100 {
        messages.push(Message::user("x".repeat(50_000)));
        let start = std::time::Instant::now();
        let mut full = metadata.clone();
        full.messages = messages.clone();
        full.save(&dir.path().join("before.json")).unwrap();
        before.push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        journal.checkpoint(&metadata, &messages).unwrap();
        after.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    fn median(values: &[f64]) -> f64 {
        let mut values = values.to_vec();
        values.sort_by(f64::total_cmp);
        (values[4] + values[5]) / 2.0
    }
    println!("100 checkpoints, 50 KB new output each: full rewrite first10={:.3}ms last10={:.3}ms; journal first10={:.3}ms last10={:.3}ms", median(&before[..10]), median(&before[90..]), median(&after[..10]), median(&after[90..]));
}

#[tokio::test]
async fn normal_run_removes_jsonl_sidecar_after_saving_trajectory() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response("echo step-one", "c1", 0.01))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c2",
            0.01,
        ))
        .mount(&server)
        .await;

    let traj = dir.path().join("traj.json");
    let journal = dir.path().join("traj.jsonl");
    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(Some(traj.clone())),
    );
    let result = agent.run("run and clean up journal").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert!(traj.exists(), "expected final trajectory at {traj:?}");
    assert!(
        !journal.exists(),
        "expected jsonl sidecar {journal:?} to be removed after normal save"
    );
}

#[tokio::test]
async fn failed_final_save_keeps_jsonl_sidecar_for_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response("echo step-one", "c1", 0.01))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "mkdir -p traj.json && echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c2",
            0.01,
        ))
        .mount(&server)
        .await;

    let traj = dir.path().join("traj.json");
    let journal = dir.path().join("traj.jsonl");
    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(Some(traj.clone())),
    );
    assert!(
        agent.run("fail final save").await.is_err(),
        "final save into a directory must fail"
    );
    assert!(
        journal.exists(),
        "expected jsonl sidecar {journal:?} to remain when final save fails"
    );
    let recovered = Trajectory::recover_journal(&journal).unwrap();
    assert!(
        recovered
            .messages
            .iter()
            .any(|m| m.get_content_string().contains("step-one")),
        "expected recovered journal to contain step-one: {:?}",
        recovered.messages
    );
}
