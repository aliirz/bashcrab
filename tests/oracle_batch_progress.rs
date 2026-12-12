//! Oracle: mini `tests/run/test_batch_progress.py`.
//! `BatchProgress` mirrors `RunBatchProgressManager`.

use bashcrab::swebench::BatchProgress;
use tempfile::tempdir;

#[test]
fn manager_lifecycle_and_yaml_report() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("exit_statuses.yaml");
    let p = BatchProgress::with_yaml_report(3, Some(path.clone()));
    assert_eq!(p.n_completed(), 0);

    p.on_instance_start("task_1");
    p.on_instance_end("task_1", "Submitted");
    assert_eq!(p.n_completed(), 1);

    p.on_instance_start("task_2");
    p.on_uncaught_exception("task_2", "ValueError");
    assert_eq!(p.n_completed(), 2);

    let by = p.instances_by_exit_status();
    assert_eq!(
        by.get("Submitted").map(|v| v.as_slice()),
        Some(&["task_1".to_string()][..])
    );
    assert!(by
        .keys()
        .any(|k| k.contains("Uncaught") && k.contains("ValueError")));

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("instances_by_exit_status"));
    assert!(text.contains("Submitted"));
}
