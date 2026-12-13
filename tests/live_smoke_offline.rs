//! Offline smoke regression: replace the provider and container transport; run real fixture checks.
#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

#[test]
fn smoke_selects_main_binary_and_only_publishes_verified_runs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for scenario in ["success", "limit", "tamper", "leak", "error"] {
        let tmp = tempfile::tempdir().unwrap();
        let cargo = tmp.path().join("cargo");
        fs::write(&cargo, r#"#!/usr/bin/env bash
set -eu
[[ $PWD != "$CALLER" && -f adder.py && -f test_adder.py ]]
[[ " $* " == *' --bin bashcrab -- -t '* && " $* " == *' --cost-limit 0.05 --step-limit 25 '* ]]
[[ ${!#} = /* ]]
status=Submitted
case "$SCENARIO" in
  error) echo "$OPENROUTER_API_KEY"; exit 1;;
  leak) printf '{"info":{"exit_status":"Submitted"},"secret":"%s"}' "$OPENROUTER_API_KEY" > "${!#}"; exit;;
  limit) status=LimitsExceeded;;
  tamper) echo 'pass' > test_adder.py;;
  success) sed 's/return a - b/return a + b/' adder.py > fixed && mv fixed adder.py;;
esac
printf '{"info":{"exit_status":"%s"}}' "$status" > "${!#}"
"#).unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
        let docker = tmp.path().join("docker");
        fs::write(
            &docker,
            r#"#!/usr/bin/env bash
set -eu
[[ " $* " == *' --network=none '* && " $* " == *' --cap-drop=ALL '* ]]
while [[ $1 != '-v' ]]; do shift; done
cd "${2%:/work:ro}"
exec python3 -B test_adder.py
"#,
        )
        .unwrap();
        fs::set_permissions(&docker, fs::Permissions::from_mode(0o700)).unwrap();
        let result = Command::new("bash")
            .arg(root.join("scripts/live_smoke.sh"))
            .env_clear()
            .env("HOME", tmp.path())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    tmp.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("CALLER", tmp.path())
            .env("SCENARIO", scenario)
            .env("BASHCRAB_SMOKE_OUT", "results")
            .env("OPENROUTER_API_KEY", "synthetic-only-key")
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(result.status.success(), scenario == "success", "{scenario}");
        for stream in [result.stdout, result.stderr] {
            assert!(!String::from_utf8_lossy(&stream).contains("synthetic-only-key"));
        }
        assert_eq!(
            tmp.path().join("results/live-smoke.traj.json").exists(),
            scenario == "success"
        );
    }
}
