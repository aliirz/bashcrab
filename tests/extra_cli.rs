//! CLI tests for bashcrab-extra config + inspector loading.

use assert_cmd::cargo::cargo_bin;
use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn config_set_and_unset() {
    let dir = tempdir().unwrap();
    let env_dir = dir.path().join("cfg");
    fs::create_dir_all(&env_dir).unwrap();

    Command::new(cargo_bin("bashcrab-extra"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", &env_dir)
        .args(["config", "set", "BASHCRAB_MODEL", "openai/gpt-4o"])
        .assert()
        .success()
        .stdout(predicate::str::contains("set BASHCRAB_MODEL").not());

    let dotenv = fs::read_to_string(env_dir.join(".env")).unwrap();
    assert!(dotenv.contains("BASHCRAB_MODEL='openai/gpt-4o'"));

    Command::new(cargo_bin("bashcrab-extra"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", &env_dir)
        .args(["config", "unset", "BASHCRAB_MODEL"])
        .assert()
        .success();

    let dotenv = fs::read_to_string(env_dir.join(".env")).unwrap();
    assert!(!dotenv.contains("BASHCRAB_MODEL"));
}

#[test]
fn inspector_loads_fixture_noninteractive_via_lib() {
    // Library path covered in unit tests; here ensure the binary accepts --help
    // and the fixture file is valid JSON with messages.
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.traj.json");
    let text = fs::read_to_string(&fixture).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("messages").unwrap().as_array().unwrap().len() >= 3);

    Command::new(cargo_bin("bashcrab-extra"))
        .args(["inspect", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("trajectory").or(predicate::str::contains("Browse")));
}

#[test]
fn programbench_dry_run_jsonl() {
    let dir = tempdir().unwrap();
    let jsonl = dir.path().join("instances.jsonl");
    fs::write(
        &jsonl,
        r#"{"instance_id":"t1","problem_statement":"print hi"}
{"instance_id":"t2","statement":"fix x"}
"#,
    )
    .unwrap();
    let out = dir.path().join("out");

    Command::new(cargo_bin("bashcrab-extra"))
        .current_dir(dir.path())
        // A developer's saved model must never turn this dry run into real jobs.
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path().join("config"))
        .env_remove("MSWEA_GLOBAL_CONFIG_DIR")
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("BASHCRAB_MODEL")
        .args([
            "programbench",
            "-i",
            jsonl.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("2 instance"))
        .stdout(predicate::str::contains("dry-run"));
}

#[test]
fn config_edit_help() {
    Command::new(cargo_bin("bashcrab-extra"))
        .args(["config", "edit", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Edit the global config file."));
}

#[cfg(unix)]
mod pty_inspector {
    use nix::pty::openpty;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    struct InspectorPty {
        child: Child,
        master: File,
        output: Vec<u8>,
    }

    impl InspectorPty {
        fn spawn(path: &std::path::Path) -> Self {
            let pty = openpty(None, None).unwrap();
            let slave = File::from(pty.slave);
            let master = File::from(pty.master);
            let size = nix::libc::winsize {
                ws_row: 24,
                ws_col: 100,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            assert_eq!(
                unsafe { nix::libc::ioctl(master.as_raw_fd(), nix::libc::TIOCSWINSZ as _, &size,) },
                0
            );
            let mut command = Command::new(assert_cmd::cargo::cargo_bin("bashcrab-extra"));
            command
                .env_clear()
                .env("HOME", path.parent().unwrap())
                .env(
                    "BASHCRAB_GLOBAL_CONFIG_DIR",
                    path.parent().unwrap().join("cfg"),
                )
                .env("BASHCRAB_SILENT_STARTUP", "1")
                .env("TERM", "xterm")
                .env("PATH", "/usr/bin:/bin")
                .args(["inspect"])
                .arg(path)
                .stdin(slave.try_clone().unwrap())
                .stdout(slave.try_clone().unwrap())
                .stderr(slave.try_clone().unwrap());
            unsafe {
                command.pre_exec(|| {
                    if nix::libc::setsid() < 0
                        || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
                let flags = nix::libc::fcntl(master.as_raw_fd(), nix::libc::F_GETFL);
                assert!(flags >= 0);
                assert!(
                    nix::libc::fcntl(
                        master.as_raw_fd(),
                        nix::libc::F_SETFL,
                        flags | nix::libc::O_NONBLOCK,
                    ) >= 0
                );
            }
            Self {
                child: command.spawn().unwrap(),
                master,
                output: Vec::new(),
            }
        }

        fn drain(&mut self) {
            let mut buf = [0; 4096];
            loop {
                match self.master.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => self.output.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.raw_os_error() == Some(nix::libc::EIO) => break,
                    Err(e) => panic!("PTY read failed: {e}"),
                }
            }
        }

        fn expect(&mut self, text: &str) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.drain();
                if self
                    .output
                    .windows(text.len())
                    .any(|w| w == text.as_bytes())
                {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "inspector timeout waiting for {text:?}; output:\n{}",
                    String::from_utf8_lossy(&self.output)
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn quit(mut self) {
            self.master.write_all(b"q").unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.drain();
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert!(status.success(), "inspector exited with {status}");
                    return;
                }
                assert!(Instant::now() < deadline, "inspector did not quit");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for InspectorPty {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn inspect_runs_on_a_real_tty_and_quits_cleanly() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sample.traj.json");
        let mut inspector = InspectorPty::spawn(&fixture);
        inspector.expect("Trajectory 1/1 - sample.traj.json - Step 1/3");
        inspector.expect("SYSTEM");
        inspector.expect("USER");
        inspector.quit();
    }

    #[test]
    fn inspect_empty_trajectory_uses_mini_no_data_title() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.traj.json");
        std::fs::write(&path, r#"{"messages":[]}"#).unwrap();
        let mut inspector = InspectorPty::spawn(&path);
        inspector.expect("Trajectory Inspector - No Data");
        inspector.quit();
    }
}

#[test]
fn programbench_cli_local_synthetic_instance_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let instances = dir.path().join("instances.jsonl");
    fs::write(
        &instances,
        r#"{"instance_id":"synthetic-prog-1","image_name":"unused/local","problem_statement":"print hi"}
"#,
    )
    .unwrap();
    let config = dir.path().join("local-programbench-run.yaml");
    fs::write(
        &config,
        r#"agent:
  mode: yolo
  system_template: "system"
  instance_template: "{{task}}"
  cost_limit: 0
  confirm_exit: false
  wall_time_limit_seconds: 60
environment:
  environment_class: local
  cwd: "."
model:
  model_class: deterministic
  model_name: synthetic
  outputs:
    - role: assistant
      content: finished
      extra:
        actions:
          - command: "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo programbench-done"
"#,
    )
    .unwrap();
    let out = dir.path().join("out");

    let output = std::process::Command::new(cargo_bin("bashcrab-extra"))
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(dir.path())
        .args([
            "programbench",
            "--instances",
            instances.to_str().unwrap(),
            "--output",
            out.to_str().unwrap(),
            "--model",
            "synthetic",
            "--environment-class",
            "local",
            "--config",
            config.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "programbench CLI failed\nstdout:\n{}\nstderr:\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("[bashcrab swebench] Overall Progress"),
        "missing progress line:\n{stderr}"
    );
    assert!(
        stderr.contains("Step") && stderr.contains("($0.00)"),
        "missing Step N ($x) progress:\n{stderr}"
    );

    let traj_path = out
        .join("synthetic-prog-1")
        .join("synthetic-prog-1.traj.json");
    let traj: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(traj_path).unwrap()).unwrap();
    assert_eq!(traj["info"]["exit_status"], "Submitted");
    assert_eq!(traj["instance_id"], "synthetic-prog-1");
}

#[test]
fn programbench_local_preserves_repo_git_identity() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();

    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed:\n{}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["config", "--local", "user.name", "sentinel-user"]);
    git(&[
        "config",
        "--local",
        "user.email",
        "sentinel@example.invalid",
    ]);

    let config_before = fs::read_to_string(repo.join(".git/config")).unwrap();
    let name_before = git(&["config", "--local", "--get", "user.name"]);
    let email_before = git(&["config", "--local", "--get", "user.email"]);
    assert_eq!(name_before, "sentinel-user");
    assert_eq!(email_before, "sentinel@example.invalid");

    let instances = dir.path().join("instances.jsonl");
    fs::write(
        &instances,
        r#"{"instance_id":"synthetic-git-1","image_name":"unused/local","problem_statement":"check git"}
"#,
    )
    .unwrap();
    let config = dir.path().join("local-programbench-git.yaml");
    fs::write(
        &config,
        r#"agent:
  mode: yolo
  system_template: "system"
  instance_template: "{{task}}"
  cost_limit: 0
  confirm_exit: false
  wall_time_limit_seconds: 60
environment:
  environment_class: local
  cwd: "."
model:
  model_class: deterministic
  model_name: synthetic
  outputs:
    - role: assistant
      content: capture identity
      extra:
        actions:
          - command: "git var GIT_AUTHOR_IDENT > author.txt"
    - role: assistant
      content: finished
      extra:
        actions:
          - command: "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo programbench-done"
"#,
    )
    .unwrap();
    let out = dir.path().join("out");

    let output = std::process::Command::new(cargo_bin("bashcrab-extra"))
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", dir.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(&repo)
        .args([
            "programbench",
            "--instances",
            instances.to_str().unwrap(),
            "--output",
            out.to_str().unwrap(),
            "--model",
            "synthetic",
            "--environment-class",
            "local",
            "--config",
            config.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "programbench CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let config_after = fs::read_to_string(repo.join(".git/config")).unwrap();
    assert_eq!(config_after, config_before, "CLI rewrote .git/config");
    assert_eq!(
        git(&["config", "--local", "--get", "user.name"]),
        name_before
    );
    assert_eq!(
        git(&["config", "--local", "--get", "user.email"]),
        email_before
    );
    assert!(
        !config_after.contains("mini-swe-agent"),
        "host repo config must not contain ProgramBench identity:\n{config_after}"
    );

    // The agent process still sees mini's identity through per-process git env.
    let author = fs::read_to_string(repo.join("author.txt")).unwrap();
    assert!(
        author.contains("mini-swe-agent <mini-swe-agent@proton.me>"),
        "unexpected author identity: {author}"
    );
}

#[test]
fn default_global_config_path_is_bashcrab_not_mini_slug() {
    let home = tempdir().unwrap();
    let output = std::process::Command::new(cargo_bin("bashcrab-extra"))
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_SILENT_STARTUP", "1")
        .current_dir(home.path())
        .args(["config", "path"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "config path failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let path = stdout.trim();
    assert!(
        path.starts_with(home.path().to_str().unwrap()),
        "default config must live under HOME, got:\n{stdout}"
    );
    assert!(
        path.ends_with(".env") && path.contains("bashcrab"),
        "default path must use the bashcrab product name, got:\n{stdout}"
    );
    assert!(
        !path.to_lowercase().contains("mini-swe-agent"),
        "default path should use the bashcrab product name:\n{stdout}"
    );
}
