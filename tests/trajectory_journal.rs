use bashcrab::model::Message;
use bashcrab::trajectory::{Trajectory, TrajectoryJournal};
use serde_json::json;
use std::io::Write;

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
