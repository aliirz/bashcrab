//! Ledger's public approval boundary must fail closed without a terminal.
#![cfg(unix)]

use bashcrab::agent::{assess_risk, ConfirmDecision, InteractiveMode, UiSink};
use bashcrab::tui::create_ledger_ui;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

#[test]
fn ledger_approval_without_terminal_never_runs() {
    const CHILD: &str = "BASHCRAB_FRONTEND_APPROVAL_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            for (mode, command) in [
                (InteractiveMode::Confirm, "echo must-not-run"),
                (InteractiveMode::Yolo, "rm -rf synthetic-must-not-run"),
            ] {
                let mut ui = create_ledger_ui(
                    "fixture".into(),
                    std::env::current_dir().unwrap(),
                    0,
                    0.0,
                    mode,
                    false,
                );
                let decision = ui
                    .confirm_command("synthetic approval", command, &assess_risk(command))
                    .await;
                assert!(matches!(decision, ConfirmDecision::Quit), "{decision:?}");
                assert!(
                    ui.input_error().is_some(),
                    "approval failure must be reported"
                );
            }
        });
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "ledger_approval_without_terminal_never_runs",
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", root.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", root.path())
        .env("MSWEA_GLOBAL_CONFIG_DIR", root.path())
        .current_dir(root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A separate session prevents crossterm from opening the test runner's /dev/tty.
    unsafe {
        child.pre_exec(|| {
            nix::unistd::setsid()
                .map(|_| ())
                .map_err(std::io::Error::from)
        });
    }
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
