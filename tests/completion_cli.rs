use assert_cmd::Command;
use predicates::str::contains;
use std::path::Path;
use tempfile::tempdir;

fn isolated_cli(home: &Path) -> Command {
    let mut command = Command::cargo_bin("bashcrab").unwrap();
    command
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.join("global"))
        .current_dir(home);
    command
}

#[test]
fn bash_completion_protocol_stdout_contains_only_candidates() {
    let home = tempdir().unwrap();
    isolated_cli(home.path())
        .env("_BASHCRAB_COMPLETE", "complete_bash")
        .env("COMP_WORDS", "bashcrab --model-c")
        .env("COMP_CWORD", "1")
        .assert()
        .success()
        .stdout("--model-class\n")
        .stderr("");
    assert!(!home.path().join("global").exists());
}

#[test]
fn completion_protocol_includes_generated_help_flag() {
    let home = tempdir().unwrap();
    isolated_cli(home.path())
        .env("_BASHCRAB_COMPLETE", "complete_bash")
        .env("COMP_WORDS", "bashcrab --he")
        .env("COMP_CWORD", "1")
        .assert()
        .success()
        .stdout("--help\n")
        .stderr("");
}

#[test]
fn completion_protocol_preserves_shell_specific_candidate_formats() {
    for (shell, expected) in [
        (
            "zsh",
            "_arguments '*: :((\"--task\":\"Task/problem statement\"))'\n",
        ),
        ("fish", "--task\tTask/problem statement\n"),
        ("pwsh", "--task:::Task/problem statement\n"),
        ("powershell", "--task:::Task/problem statement\n"),
    ] {
        let home = tempdir().unwrap();
        isolated_cli(home.path())
            .env("_BASHCRAB_COMPLETE", format!("complete_{shell}"))
            .env("_TYPER_COMPLETE_ARGS", "bashcrab --ta")
            .env("MSWEA_GLOBAL_CALL_LIMIT", "1")
            .arg("--not-a-cli-flag")
            .assert()
            .success()
            .stdout(expected)
            .stderr("");
        assert!(!home.path().join("global").exists());
    }
}

#[test]
fn source_protocol_stdout_contains_only_the_shell_script() {
    for (shell, script) in [
        ("bash", include_str!("../assets/completions/bashcrab.bash")),
        ("zsh", include_str!("../assets/completions/bashcrab.zsh")),
        ("fish", include_str!("../assets/completions/bashcrab.fish")),
        ("pwsh", include_str!("../assets/completions/bashcrab.pwsh")),
        (
            "powershell",
            include_str!("../assets/completions/bashcrab.pwsh"),
        ),
    ] {
        let home = tempdir().unwrap();
        isolated_cli(home.path())
            .env("_BASHCRAB_COMPLETE", format!("source_{shell}"))
            .env("MSWEA_GLOBAL_CALL_LIMIT", "1")
            .arg("--help")
            .assert()
            .success()
            .stdout(format!("{}\n", script.trim_end()))
            .stderr("");
        assert!(!home.path().join("global").exists());
    }
}

#[test]
fn completion_protocol_handles_no_candidates_without_startup() {
    for shell in ["bash", "zsh", "fish", "pwsh", "powershell"] {
        let home = tempdir().unwrap();
        isolated_cli(home.path())
            .env("_BASHCRAB_COMPLETE", format!("complete_{shell}"))
            .env("COMP_WORDS", "bashcrab --no-such-option")
            .env("COMP_CWORD", "1")
            .env("_TYPER_COMPLETE_ARGS", "bashcrab --no-such-option")
            .assert()
            .success()
            .stdout(if shell == "zsh" { "_files\n" } else { "" })
            .stderr("");
    }
}

#[test]
fn fish_is_args_protocol_reports_status_without_output() {
    for (args, code) in [("bashcrab --ta", 0), ("bashcrab --no-such-option", 1)] {
        let home = tempdir().unwrap();
        isolated_cli(home.path())
            .env("_BASHCRAB_COMPLETE", "complete_fish")
            .env("_TYPER_COMPLETE_ARGS", args)
            .env("_TYPER_COMPLETE_FISH_ACTION", "is-args")
            .assert()
            .code(code)
            .stdout("")
            .stderr("");
        assert!(!home.path().join("global").exists());
    }
}

#[test]
fn invalid_completion_instructions_fail_without_startup() {
    for instruction in ["", "invalid", "complete_invalid", "source_invalid"] {
        let home = tempdir().unwrap();
        isolated_cli(home.path())
            .env("_BASHCRAB_COMPLETE", instruction)
            .assert()
            .code(1)
            .stdout("")
            .stderr("Invalid completion instruction.\n");
        assert!(!home.path().join("global").exists());
    }
}

#[test]
fn piped_help_warns_once_and_lists_completion_flags() {
    let home = tempdir().unwrap();
    let run = isolated_cli(home.path()).arg("--help").output().unwrap();
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stderr),
        "Warning: Input is not a terminal (fd=0).\n"
    );
    let help = String::from_utf8(run.stdout).unwrap();
    assert!(help.find("Loading global config from").unwrap() < help.find("Usage:").unwrap());
    assert!(!help.contains("Enter your default model"));
    assert!(help.contains("--install-completion") && help.contains("--show-completion"));
}

#[test]
fn help_loads_dotenv_before_defaults_and_limits_and_preserves_environment_precedence() {
    let home = tempdir().unwrap();
    let global = home.path().join("global");
    let legacy = home.path().join("legacy");
    std::fs::create_dir(&global).unwrap();
    std::fs::create_dir(&legacy).unwrap();
    std::fs::write(
        global.join(".env"),
        "BASHCRAB_MINI_CONFIG_PATH=from-dotenv.yaml\nMSWEA_GLOBAL_COST_LIMIT=2.5\nMSWEA_GLOBAL_CALL_LIMIT=7\n",
    )
    .unwrap();
    std::fs::write(
        legacy.join(".env"),
        "BASHCRAB_MINI_CONFIG_PATH=wrong-directory.yaml\nMSWEA_GLOBAL_CALL_LIMIT=99\n",
    )
    .unwrap();

    isolated_cli(home.path())
        .env("MSWEA_GLOBAL_CONFIG_DIR", &legacy)
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("[default: from-dotenv.yaml]"))
        .stderr("Warning: Input is not a terminal (fd=0).\nGlobal cost/call limit: $2.5000 / 7\n");

    isolated_cli(home.path())
        .env("MSWEA_GLOBAL_CONFIG_DIR", &legacy)
        .env("BASHCRAB_MINI_CONFIG_PATH", "from-environment.yaml")
        .env("MSWEA_GLOBAL_COST_LIMIT", "3.5")
        .env("MSWEA_GLOBAL_CALL_LIMIT", "11")
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("[default: from-environment.yaml]"))
        .stderr("Warning: Input is not a terminal (fd=0).\nGlobal cost/call limit: $3.5000 / 11\n");
}

#[test]
fn install_and_show_write_identical_bash_function() {
    let home = tempdir().unwrap();
    let shown = isolated_cli(home.path())
        .args(["--show-completion", "bash"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    isolated_cli(home.path())
        .args(["--install-completion", "bash"])
        .assert()
        .success()
        .stdout(contains(
            "Completion will take effect once you restart the terminal",
        ));
    let file = home.path().join(".bash_completions/bashcrab.sh");
    let code = std::fs::read_to_string(&file).unwrap();
    // The human-facing flag retains regular startup output before the script.
    assert!(String::from_utf8(shown)
        .unwrap()
        .ends_with(&format!("{code}\n")));
    assert!(code.contains("_BASHCRAB_COMPLETE=complete_bash"));
    assert!(std::fs::read_to_string(home.path().join(".bashrc"))
        .unwrap()
        .contains(&format!("source '{}'", file.display())));
}
