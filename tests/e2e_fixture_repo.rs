//! Real-repo e2e: mock model edits a fixture until its tests pass.

mod common;

use common::*;
use std::path::PathBuf;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

fn fixture_src() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/broken_adder")
}

fn copy_fixture(dest: &std::path::Path) {
    for name in ["adder.py", "test_adder.py", "README.md"] {
        std::fs::copy(fixture_src().join(name), dest.join(name)).unwrap();
    }
}

#[tokio::test]
async fn fixture_repo_edit_and_verify_loop() {
    let server = MockServer::start().await;
    let dir = tempdir().unwrap();
    copy_fixture(dir.path());

    // Confirm the fixture is actually broken before the agent runs.
    // PYTHONDONTWRITEBYTECODE avoids leaving a stale .pyc that would mask a
    // same-length source edit (return a - b → return a + b) under timestamp
    // invalidation — but the agent still clears __pycache__ as a real fix would.
    let before = std::process::Command::new("python3")
        .arg("test_adder.py")
        .current_dir(dir.path())
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    assert!(
        !before.status.success(),
        "fixture should fail before the fix"
    );

    // 1) Overwrite the buggy module and drop bytecode cache.
    // Heredoc + rm is more reliable than an in-place same-length replace, which
    // can leave CPython importing a stale __pycache__ when mtime+size match.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence(
                r#"cat > adder.py << 'EOF'
def add(a: int, b: int) -> int:
    """Return the sum of a and b."""
    return a + b
EOF
rm -rf __pycache__"#,
            ),
            0.001,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    // 2) Run tests
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence("python3 test_adder.py"), 0.001))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    // 3) Submit
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("tests-pass"), 0.001))
        .mount(&server)
        .await;

    let traj = dir.path().join("fixture.traj.json");
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(Some(traj)),
    );

    let result = agent
        .run("Fix adder.py so python3 test_adder.py passes, then submit.")
        .await
        .unwrap();

    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );

    let after = std::process::Command::new("python3")
        .arg("test_adder.py")
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        after.status.success(),
        "fixture tests should pass after agent edits: {}",
        String::from_utf8_lossy(&after.stderr)
    );

    let fixed = std::fs::read_to_string(dir.path().join("adder.py")).unwrap();
    assert!(
        fixed.contains("return a + b"),
        "adder.py was not fixed: {fixed}"
    );
    assert!(
        !fixed.contains("return a - b"),
        "buggy subtraction still present: {fixed}"
    );
}
