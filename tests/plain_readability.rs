//! Real-PTY readability regressions for the default plain frontend.
#![cfg(unix)]

use nix::pty::openpty;
use serde_json::json;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct PtyRun {
    child: Child,
    master: File,
    output: Vec<u8>,
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn fixture(home: &std::path::Path, no_color: bool) -> PtyRun {
    let config = home.join("config.yaml");
    let trajectory = home.join("trajectory.json");
    let outputs = [
        "THOUGHT: first\n```mswea_bash_command\necho unique-one\n```",
        "THOUGHT: second\n```mswea_bash_command\necho unique-two\n```",
        "THOUGHT: third\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo final-answer\n```",
    ]
    .into_iter()
    .map(|content| json!({"role": "assistant", "content": content}))
    .collect::<Vec<_>>();
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic readability fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home}
        }))
        .unwrap(),
    )
    .unwrap();

    let pty = openpty(None, None).unwrap();
    let slave = File::from(pty.slave);
    let master = File::from(pty.master);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bashcrab"));
    cmd.env_clear()
        .env("HOME", home)
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home)
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "readability", "-y"])
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    unsafe {
        cmd.pre_exec(|| {
            if nix::libc::setsid() < 0 || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0 {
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
    let child = cmd.spawn().unwrap();
    // Parent must not keep the slave open, or the master never reaches EIO.
    drop(slave);
    PtyRun {
        child,
        master,
        output: Vec::new(),
    }
}

impl PtyRun {
    fn drain(&mut self) {
        let mut buf = [0; 4096];
        loop {
            match self.master.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.output.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(nix::libc::EIO) => break,
                Err(_) => break,
            }
        }
    }

    fn finish(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "fixture failed: {}", self.text());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "fixture timeout: {}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        self.drain();
        self.text()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }
}

fn fixture_with_messages(
    home: &std::path::Path,
    no_color: bool,
    contents: &[String],
    trajectory: &std::path::Path,
) -> PtyRun {
    fixture_with_messages_mode(home, no_color, contents, trajectory, true)
}

fn fixture_with_messages_mode(
    home: &std::path::Path,
    no_color: bool,
    contents: &[String],
    trajectory: &std::path::Path,
    tui: bool,
) -> PtyRun {
    let config = home.join("config.yaml");
    let outputs = contents
        .iter()
        .map(|content| json!({"role": "assistant", "content": content}))
        .collect::<Vec<_>>();
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic stream fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home}
        }))
        .unwrap(),
    )
    .unwrap();

    let pty = openpty(None, None).unwrap();
    let slave = File::from(pty.slave);
    let master = File::from(pty.master);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bashcrab"));
    cmd.env_clear()
        .env("HOME", home)
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home)
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(trajectory)
        .args(["-t", "stream readability", "-y"])
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    cmd.arg(if tui { "--tui" } else { "--no-tui" });
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    unsafe {
        cmd.pre_exec(|| {
            if nix::libc::setsid() < 0 || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0 {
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
    let child = cmd.spawn().unwrap();
    drop(slave);
    PtyRun {
        child,
        master,
        output: Vec::new(),
    }
}

// These fixtures spawn full CLI processes. Concurrent PTYs can exhaust the
// intentionally bounded change-snapshot budget on macOS CI.
static PTY_FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn pty_500_line_output_keeps_head_tail_marker_and_full_trajectory() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for tui in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let trajectory = home.path().join("trajectory.json");
        let expected = (1..=500).map(|i| format!("line {i}\n")).collect::<String>();
        std::fs::write(
            &trajectory,
            serde_json::to_vec(&json!({"messages":[{"content":expected}]})).unwrap(),
        )
        .unwrap();
        let command = "i=1; while [ $i -le 500 ]; do echo \"line $i\"; i=$((i+1)); done";
        let contents = vec![
        format!("THOUGHT: long\n```mswea_bash_command\n{command}\n```"),
        "THOUGHT: finish\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n```"
            .to_string(),
    ];
        let raw =
            fixture_with_messages_mode(home.path(), true, &contents, &trajectory, tui).finish();
        let clean = strip_ansi(&raw);
        assert!(clean.contains("line 1"), "{clean}");
        assert!(clean.contains("line 500"), "{clean}");
        assert!(clean.contains("… 490 more lines"), "{clean}");
        assert!(clean.contains("full output:"), "{clean}");
        assert!(!clean.matches("  line 1\n").count().gt(&1), "{clean}");

        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&trajectory).unwrap()).unwrap();
        let text = serde_json::to_string(&saved).unwrap();
        assert!(
            text.contains("line 1\\nline 2"),
            "full head missing from trajectory"
        );
        assert!(
            text.contains("line 500\\n"),
            "full tail missing from trajectory"
        );
        let location = clean
            .lines()
            .find_map(|line| line.split("full output: ").nth(1))
            .expect("full output location");
        let path = std::path::Path::new(location.trim());
        assert_eq!(
            path.parent().unwrap(),
            home.path().join("global/screen-output")
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let contents = std::fs::read_to_string(path).unwrap();
        assert!(contents.contains("line 1\nline 2"));
        assert!(contents.contains("line 500\n"));
        assert_eq!(contents, expected);
        std::fs::remove_file(location.trim()).unwrap();
    }
}

#[test]
fn pty_live_last_line_previews_before_exit_without_a_second_transcript() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let trajectory = home.path().join("trajectory.json");
    let command = "echo LIVE_PREVIEW_ONE; sleep 4; echo LIVE_FINAL";
    let contents = vec![
        format!("THOUGHT: stream\n```mswea_bash_command\n{command}\n```"),
        "THOUGHT: finish\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n```"
            .to_string(),
    ];
    let mut run = fixture_with_messages(home.path(), true, &contents, &trajectory);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_live = false;
    while Instant::now() < deadline {
        run.drain();
        if run.text().contains("LIVE_PREVIEW_ONE") {
            saw_live = true;
            break;
        }
        assert!(
            run.child.try_wait().unwrap().is_none(),
            "process exited before the live preview: {}",
            run.text()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        saw_live,
        "no live preview while command was running: {:?}",
        run.text()
    );
    let clean = strip_ansi(&run.finish()).replace("\r\n", "\n");
    assert_eq!(
        clean.matches("  LIVE_PREVIEW_ONE\n").count(),
        1,
        "observation must have one permanent transcript entry:\n{clean}"
    );
    assert!(clean.contains("LIVE_FINAL"), "{clean}");
}

#[test]
fn pty_plain_output_is_clean_bounded_and_not_duplicated() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let raw = fixture(home.path(), false).finish();
    let output = strip_ansi(&raw);

    // The old static status line must not accumulate in scrollback.
    assert!(
        !output.contains("Waiting for the LM"),
        "status line must be transient:\n{output}"
    );
    // Three readable step headers.
    for step in 1..=3 {
        assert!(
            output.contains(&format!("step {step} ·")),
            "missing step {step} header:\n{output}"
        );
    }
    // Each command is rendered exactly once; the assistant fence must not leak.
    for command in ["echo unique-one", "echo unique-two"] {
        assert_eq!(
            output.matches(&format!("$ {command}")).count(),
            1,
            "command {command:?} must appear once:\n{output}"
        );
    }
    // Each observation is shown once, never as raw JSON.
    assert_eq!(output.matches("  unique-one").count(), 1, "{output}");
    assert_eq!(output.matches("  unique-two").count(), 1, "{output}");
    assert!(
        !output.contains("Tool:"),
        "raw observation leaked:\n{output}"
    );
    assert!(
        !output.contains("\"returncode\""),
        "raw observation JSON leaked:\n{output}"
    );
    // The final submission is rendered once, followed by the single end summary
    // that retains the real trajectory path.
    assert!(output.contains("Submission:"), "{output}");
    assert!(output.contains("final-answer"), "{output}");
    assert!(output.contains("✓ Submitted"), "{output}");
    assert!(output.contains("3 steps"), "{output}");
    assert!(output.contains("trajectory:"), "{output}");
    assert!(
        output.contains(&home.path().join("trajectory.json").display().to_string()),
        "summary must show the configured path:\n{output}"
    );
    assert!(!output.contains("finished:"), "{output}");
    assert!(!output.contains("bashcrab summary"), "{output}");
}

#[test]
fn no_color_tty_has_no_sgr_colour() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let output = fixture(home.path(), true).finish();
    for code in ["\x1b[1;38;5;208m", "\x1b[32m", "\x1b[31m", "\x1b[2m"] {
        assert!(
            !output.contains(code),
            "NO_COLOR must disable {code:?}:\n{output}"
        );
    }
    assert!(output.contains("step 1 ·"), "{output}");
}

#[test]
fn piped_stdout_has_no_escape_codes() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.yaml");
    let outputs = [
        "THOUGHT: first\n```mswea_bash_command\necho piped-one\n```",
        "THOUGHT: done\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n```",
    ]
    .into_iter()
    .map(|content| json!({"role": "assistant", "content": content}))
    .collect::<Vec<_>>();
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic piped fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .args(["-t", "piped", "-y"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "{stdout}");
    assert!(
        !stdout.contains('\u{1b}'),
        "piped stdout must be plain:\n{stdout}"
    );
    assert!(stdout.contains("$ echo piped-one"), "{stdout}");
    assert!(stdout.contains("  piped-one"), "{stdout}");
}

#[test]
fn sed_edit_shows_coloured_diff_and_sanitizes_file_contents() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    run_git(home.path(), &["init", "-q"]);
    std::fs::write(home.path().join("app.txt"), "value = one \u{1b}[35mPWNED\n").unwrap();
    run_git(home.path(), &["add", "app.txt"]);
    run_git(
        home.path(),
        &[
            "-c",
            "user.name=Synthetic",
            "-c",
            "user.email=synthetic@example.invalid",
            "commit",
            "-qm",
            "initial",
        ],
    );

    let config = home.path().join("config.yaml");
    let trajectory = home.path().join("trajectory.json");
    let outputs = [
        "THOUGHT: edit\n```mswea_bash_command\nsed -i.bak 's/one/two/' app.txt && rm -f app.txt.bak\n```",
        "THOUGHT: finish\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; printf 'edit complete\\n'\n```",
    ]
    .into_iter()
    .map(|content| json!({"role": "assistant", "content": content}))
    .collect::<Vec<_>>();
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic diff fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let pty = openpty(None, None).unwrap();
    let slave = File::from(pty.slave);
    let master = File::from(pty.master);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bashcrab"));
    cmd.env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        // Include Homebrew so UI-only `git ls-files` snapshots find a real git
        // on Apple Silicon runners (not only the /usr/bin stub).
        .env("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "edit fixture", "-y"])
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    unsafe {
        cmd.pre_exec(|| {
            if nix::libc::setsid() < 0 || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0 {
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
    let child = cmd.spawn().unwrap();
    drop(slave);
    let raw = PtyRun {
        child,
        master,
        output: Vec::new(),
    }
    .finish();
    let clean = strip_ansi(&raw);

    assert!(clean.contains("$ sed -i.bak"), "{clean}");
    assert!(clean.contains("app.txt  +1 -1"), "{clean}");
    assert!(clean.contains("-value = one PWNED"), "{clean}");
    assert!(clean.contains("+value = two PWNED"), "{clean}");
    assert!(
        clean.find("$ sed -i.bak").unwrap() < clean.find("app.txt  +1 -1").unwrap()
            && clean.find("app.txt  +1 -1").unwrap() < clean.find("✓ Submitted").unwrap(),
        "diff must settle before the end summary:\n{clean}"
    );
    assert!(
        raw.contains("\u{1b}[31m") && raw.contains("\u{1b}[32m"),
        "diff must be red/green on a colour TTY"
    );
    assert!(
        !raw.contains("\u{1b}[35m"),
        "file contents must not inject raw ANSI:\n{raw:?}"
    );
    assert!(clean.contains("Submission:"), "{clean}");
    assert!(clean.contains("edit complete"), "{clean}");
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .status()
        .expect("git is required for the synthetic diff fixture");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn repeated_actions_each_show_their_own_execution_and_result() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.yaml");
    let trajectory = home.path().join("trajectory.json");
    let duplicate = "echo duplicate-batch-output";
    let outputs = [
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [
                {"id": "dup-1", "type": "function", "function": {
                    "name": "bash", "arguments": {"command": duplicate}
                }},
                {"id": "dup-2", "type": "function", "function": {
                    "name": "bash", "arguments": {"command": duplicate}
                }}
            ],
            "extra": {"actions": [
                {"command": duplicate, "tool_call_id": "dup-1"},
                {"command": duplicate, "tool_call_id": "dup-2"}
            ]}
        }),
        json!({
            "role": "assistant",
            "content": "THOUGHT: finish\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n```"
        }),
    ];
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic duplicate fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "duplicate fixture", "-y"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout.matches(&format!("$ {duplicate}")).count(),
        2,
        "{stdout}"
    );
    assert_eq!(
        stdout.matches("  duplicate-batch-output").count(),
        2,
        "{stdout}"
    );
}

#[test]
fn closing_reply_appears_once_as_rendered_answer() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("test-config.yaml");
    let trajectory = home.path().join("trajectory.json");
    let outputs = vec![json!({
        "role": "assistant",
        "content": "Implemented **SK-3401**:\n\n- Cancelled bookings.",
        "extra": {"actions": [{"command": "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT"}]}
    })];
    std::fs::write(
        &config,
        serde_json::to_string(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic closing answer fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "closing reply fixture", "-y"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("Answer:").count(), 1, "{stdout}");
    assert_eq!(
        stdout.matches("Implemented SK-3401:").count(),
        1,
        "{stdout}"
    );
    assert!(!stdout.contains("**SK-3401**"), "{stdout}");
}

#[test]
fn trivial_closing_reply_omits_answer_block_in_yolo_run() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("test-config.yaml");
    let trajectory = home.path().join("trajectory.json");
    let outputs = vec![json!({
        "role": "assistant",
        "content": "Done.",
        "extra": {"actions": [{"command": "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT"}]}
    })];
    std::fs::write(
        &config,
        serde_json::to_string(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic trivial closing fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "trivial closing fixture", "-y"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("Answer:"), "{stdout}");
    assert!(stdout.contains("Done."), "{stdout}");
    assert!(stdout.contains("✓ Submitted"), "{stdout}");
}

#[test]
fn repeated_command_nudge_shows_once_on_screen_and_in_observation() {
    let _fixture = PTY_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("test-config.yaml");
    let trajectory = home.path().join("trajectory.json");
    let outputs = vec![
        json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"command": "echo same"}]}
        }),
        json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"command": "echo same"}]}
        }),
        json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"command": "echo same"}]}
        }),
        json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"command": "echo same"}]}
        }),
        json!({
            "role": "assistant",
            "content": "Done.",
            "extra": {"actions": [{"command": "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT"}]}
        }),
    ];
    std::fs::write(
        &config,
        serde_json::to_string(&json!({
            "agent": {
                "mode": "yolo",
                "system_template": "Synthetic repeat nudge fixture",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {"cwd": home.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", home.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "repeat nudge fixture", "-y"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let note =
        "You've run this exact command 3 times in a row with the same result; change approach";
    assert_eq!(stdout.matches(note).count(), 1, "{stdout}");

    let traj: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&trajectory).unwrap()).unwrap();
    let obs_hits = traj["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["content"].as_str().is_some_and(|c| c.contains(note)))
        .count();
    assert_eq!(obs_hits, 1, "{traj}");
}
