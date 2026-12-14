#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn uname_is_cached_across_template_reads() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("uname");
    std::fs::write(
        &helper,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$UNAME_CALL_LOG\"\nprintf '%s\\n' \"fixture-$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = dir.path().join("calls");
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "uname_cache_child"])
        .env("PATH", dir.path())
        .env("UNAME_CALL_LOG", &log)
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "-s\n-n\n-r\n-v\n-m\n"
    );
}

#[test]
fn uname_cache_child() {
    if std::env::var_os("UNAME_CALL_LOG").is_none() {
        return;
    }
    for _ in 0..100 {
        let vars = bashcrab::env::uname_vars();
        for (field, flag) in [
            ("system", "s"),
            ("node", "n"),
            ("release", "r"),
            ("version", "v"),
            ("machine", "m"),
        ] {
            assert_eq!(vars[field], format!("fixture--{flag}"));
        }
    }
}
