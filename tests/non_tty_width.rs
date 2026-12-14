#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn piped_width_never_spawns_tput() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("tput");
    std::fs::write(
        &helper,
        "#!/bin/sh\necho called >> \"$TPUT_CALL_LOG\"\necho 99\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (columns, expected) in [("123", 123), ("invalid", 80), ("1", 20)] {
        let log = dir.path().join("calls");
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "non_tty_width_child"])
            .env("PATH", dir.path())
            .env("COLUMNS", columns)
            .env("EXPECTED_WIDTH", expected.to_string())
            .env("TPUT_CALL_LOG", &log)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result);
        assert!(!log.exists(), "tput must not run with piped stdout");
    }
}

#[test]
fn non_tty_width_child() {
    let Ok(expected) = std::env::var("EXPECTED_WIDTH") else {
        return;
    };
    for _ in 0..100 {
        assert_eq!(
            bashcrab::agent::display::terminal_width(),
            expected.parse::<usize>().unwrap()
        );
    }
}
