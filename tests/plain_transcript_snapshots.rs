//! Golden snapshots for the default plain CLI transcript.
//!
//! These are end-to-end CLI runs: a local loopback model supplies three fixed
//! replies so the real binary exercises cost accounting, command output, the
//! unified-diff renderer, a failing command, and the finish summary. The same
//! disposable Git fixture is used for both the colour and `NO_COLOR` runs.

#![cfg(unix)]

use nix::pty::openpty;
use regex::Regex;
use serde_json::json;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const BRANCH: &str = "plain-fixture";
const REPLY_COST: f64 = 0.0003;
const NORMAL_MARKER: &str = "NORMAL_OUTPUT_MARKER";
const FAIL_MARKER: &str = "FAILING_OUTPUT_MARKER";

struct Fixture {
    home: TempDir,
    repo: PathBuf,
    config: PathBuf,
    trajectory: PathBuf,
    head: String,
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    let output = Command::new("git")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z")
        .env("GIT_AUTHOR_NAME", "Plain Fixture")
        .env("GIT_AUTHOR_EMAIL", "plain@example.invalid")
        .env("GIT_COMMITTER_NAME", "Plain Fixture")
        .env("GIT_COMMITTER_EMAIL", "plain@example.invalid")
        .env("LC_ALL", "C")
        .output()
        .expect("git should be available offline");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn fixture() -> Fixture {
    let home = tempfile::Builder::new()
        .prefix("bashcrab-plain-")
        .tempdir()
        .unwrap();
    let repo = home.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("tracked.txt"), "one\n").unwrap();
    std::fs::write(
        repo.join("README.md"),
        "# Synthetic plain transcript fixture\n",
    )
    .unwrap();
    git(&repo, &["init", "-q", "-b", BRANCH]);
    git(&repo, &["add", "tracked.txt", "README.md"]);
    git(&repo, &["commit", "-qm", "initial fixture"]);
    let head = String::from_utf8(git(&repo, &["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    let branch = String::from_utf8(git(&repo, &["symbolic-ref", "--short", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(branch, BRANCH);

    let config = home.path().join("config.yaml");
    let trajectory = home.path().join("run.traj.json");
    Fixture {
        home,
        repo,
        config,
        trajectory,
        head,
    }
}

fn fenced(thought: &str, command: &str) -> String {
    format!("THOUGHT: {thought}\n```mswea_bash_command\n{command}\n```")
}

fn replies() -> Vec<String> {
    vec![
        fenced(
            "update the tracked file and show the tiny unified diff",
            "printf 'two\\n' > tracked.txt && git --no-pager -c color.ui=false diff -- tracked.txt && git -c user.name=Fixture -c user.email=test@example.invalid commit -qam update && echo NORMAL_OUTPUT_MARKER",
        ),
        fenced(
            "show a failing command",
            "sh -c 'echo FAILING_OUTPUT_MARKER; exit 7'",
        ),
        fenced(
            "finish with the synthetic answer",
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo synthetic-final",
        ),
    ]
}

/// Minimal HTTP/1.1 loopback model. The deterministic test model has a fixed
/// $1 call price, so real $0.0003 usage costs come from an offline local socket.
fn loopback_model(replies: Vec<String>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut served = 0usize;
        while served < replies.len() && Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => {
                    if serve_reply(stream, &replies[served]) {
                        served += 1;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (url, handle)
}

fn serve_reply(mut stream: TcpStream, content: &str) -> bool {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            // An idle/preconnected socket is not a model request.
            Ok(0) | Err(_) if request.is_empty() => return false,
            Ok(0) | Err(_) => panic!("incomplete fixture HTTP request"),
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    // Drain the complete POST before closing the socket. Closing with unread
    // bytes can reset the connection and discard an otherwise valid reply.
    let end = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let payload_len = std::str::from_utf8(&request[..end])
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .map(|(_, v)| v.trim().parse::<usize>().unwrap())
        .unwrap();
    assert!(payload_len < 1_000_000);
    let remaining = (end + payload_len).saturating_sub(request.len());
    stream.read_exact(&mut vec![0; remaining]).unwrap();
    let body = json!({
        "id": "chatcmpl-plain-loopback",
        "object": "chat.completion",
        "created": 1,
        "model": "synthetic/plain",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {"role": "assistant", "content": content}
        }],
        "usage": {
            "prompt_tokens": 1,
            "completion_tokens": 1,
            "total_tokens": 2,
            "cost": REPLY_COST
        }
    })
    .to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(response.as_bytes()).unwrap();
    stream.flush().unwrap();
    true
}

fn write_config(fixture: &Fixture, base_url: &str) {
    let config = json!({
        "agent": {
            "mode": "yolo",
            "system_template": "SYSTEM_PROMPT_MUST_NOT_LEAK",
            "instance_template": "INSTANCE_PROMPT_MUST_NOT_LEAK {{task}}",
            "step_limit": 0,
            "cost_limit": 0,
            "confirm_exit": false
        },
        "model": {
            "model_class": "openrouter_textbased",
            "model_name": "synthetic/plain",
            "base_url": base_url,
            "api_key": "loopback-test-key",
            "cost_tracking": "ignore_errors",
            "max_retries": 1,
            "timeout_secs": 5
        },
        "environment": {"cwd": fixture.repo}
    });
    std::fs::write(&fixture.config, serde_json::to_vec(&config).unwrap()).unwrap();
}

struct CliRun {
    child: Child,
    master: File,
    output: Vec<u8>,
    stderr: PathBuf,
}

fn spawn_cli(fixture: &Fixture, no_color: bool) -> CliRun {
    let pty = openpty(None, None).unwrap();
    let slave = File::from(pty.slave);
    let master = File::from(pty.master);
    let stderr = fixture.home.path().join(if no_color {
        "stderr-no-color.log"
    } else {
        "stderr-color.log"
    });
    let stderr_file = File::create(&stderr).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_bashcrab"));
    command
        .env_clear()
        .env("HOME", fixture.home.path())
        .env(
            "BASHCRAB_GLOBAL_CONFIG_DIR",
            fixture.home.path().join("global"),
        )
        .env(
            "MSWEA_GLOBAL_CONFIG_DIR",
            fixture.home.path().join("global"),
        )
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("TERM", "xterm")
        .env("COLUMNS", "80")
        .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
        .current_dir(&fixture.repo)
        .arg("-c")
        .arg(&fixture.config)
        .arg("-o")
        .arg(&fixture.trajectory)
        .args(["-t", "show a tiny diff and finish", "-y"])
        .stdin(Stdio::null())
        .stdout(slave.try_clone().unwrap())
        .stderr(stderr_file);
    if no_color {
        command.env("NO_COLOR", "1");
    }

    let child = command.spawn().unwrap();
    drop(slave);
    let flags = unsafe { nix::libc::fcntl(master.as_raw_fd(), nix::libc::F_GETFL) };
    assert!(flags >= 0);
    let set = unsafe {
        nix::libc::fcntl(
            master.as_raw_fd(),
            nix::libc::F_SETFL,
            flags | nix::libc::O_NONBLOCK,
        )
    };
    assert!(set >= 0);
    CliRun {
        child,
        master,
        output: Vec::new(),
        stderr,
    }
}

impl CliRun {
    fn finish(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut buffer = [0u8; 4096];
            loop {
                match self.master.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => self.output.extend_from_slice(&buffer[..read]),
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            || error.raw_os_error() == Some(nix::libc::EIO) =>
                    {
                        break
                    }
                    Err(_) => break,
                }
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                let stderr = std::fs::read_to_string(&self.stderr).unwrap_or_default();
                assert!(
                    status.success(),
                    "cli failed: {}\n{}",
                    String::from_utf8_lossy(&self.output),
                    stderr
                );
                break;
            }
            assert!(Instant::now() < deadline, "cli fixture timed out");
            thread::sleep(Duration::from_millis(20));
        }
        let mut buffer = [0u8; 4096];
        loop {
            match self.master.read(&mut buffer) {
                Ok(read) if read > 0 => self.output.extend_from_slice(&buffer[..read]),
                _ => break,
            }
        }
        String::from_utf8(self.output).unwrap()
    }
}

fn strip_sgr(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(character);
        }
    }
    out
}

/// Drop cursor/erase/control sequences and carriage-return moves, but keep SGR
/// (the colour snapshots intentionally contain readable `\x1b[...m`).
fn normalize(fixture: &Fixture, raw: &str) -> String {
    let mut kept = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {}
            '\x1b' if chars.peek() == Some(&'[') => {
                chars.next();
                let mut sequence = String::new();
                for next in chars.by_ref() {
                    sequence.push(next);
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
                if sequence.ends_with('m') {
                    kept.push('\x1b');
                    kept.push('[');
                    kept.push_str(&sequence);
                }
            }
            other if other.is_control() && other != '\n' && other != '\t' => {}
            other => kept.push(other),
        }
    }

    let mut text = kept;
    let home = fixture.home.path().display().to_string();
    text = text.replace(&home, "<TMP>");
    if let Ok(canonical) = fixture.home.path().canonicalize() {
        text = text.replace(&canonical.display().to_string(), "<TMP>");
    }
    text = Regex::new(r"\b\d+(?:\.\d+)? (?:ms|s)\b")
        .unwrap()
        .replace_all(&text, "<TIME>")
        .into_owned();
    text = Regex::new(r"\b\d{2}:\d{2}\b")
        .unwrap()
        .replace_all(&text, "<CLOCK>")
        .into_owned();
    text = Regex::new(r"\b[0-9a-f]{7,40}\b")
        .unwrap()
        .replace_all(&text, "<HASH>")
        .into_owned();
    format!("{}\n", text.trim_end())
}

fn assert_transcript(fixture: &Fixture, output: &str, color: bool) {
    let clean = strip_sgr(output).replace("\r\n", "\n");
    assert!(!clean.contains("SYSTEM_PROMPT_MUST_NOT_LEAK"), "{clean}");
    assert!(!clean.contains("INSTANCE_PROMPT_MUST_NOT_LEAK"), "{clean}");
    assert!(!clean.contains("\nSystem:\n"), "{clean}");
    assert!(!clean.contains("\nUser:\n"), "{clean}");
    assert!(
        clean.lines().any(|line| line.contains("step 1 · $0.0003")
            && line.contains("synthetic/plain")
            && line.contains("token")
            && !line.contains("update the tracked file")),
        "first step must show the non-rounded reply cost:\n{clean}"
    );
    assert!(
        clean
            .lines()
            .any(|line| line.trim() == "update the tracked file and show the tiny unified diff"),
        "{clean}"
    );
    assert!(clean.contains("bashcrab-extra inspect"), "{clean}");
    assert!(!clean.contains("step 1 · $0.00 "), "{clean}");
    assert_eq!(
        clean.matches(&format!("\n  {NORMAL_MARKER}\n")).count(),
        1,
        "{clean}"
    );
    assert_eq!(
        clean.matches(&format!("\n  {FAIL_MARKER}\n")).count(),
        1,
        "{clean}"
    );
    assert_eq!(
        clean.matches("$ printf 'two\\n' > tracked.txt").count(),
        1,
        "{clean}"
    );
    assert_eq!(
        clean
            .matches("$ sh -c 'echo FAILING_OUTPUT_MARKER; exit 7'")
            .count(),
        1,
        "{clean}"
    );
    assert!(!clean.contains("Tool:"), "{clean}");
    assert!(!clean.contains("\"returncode\""), "{clean}");
    assert!(clean.contains("✗ 7") || clean.contains("X 7"), "{clean}");
    assert!(clean.contains("--- a/tracked.txt"), "{clean}");
    assert!(clean.contains("+++ b/tracked.txt"), "{clean}");
    assert!(clean.contains("-one"), "{clean}");
    assert!(clean.contains("+two"), "{clean}");

    let short_head = &fixture.head[..7];
    let after = String::from_utf8(git(&fixture.repo, &["rev-parse", "HEAD"]).stdout).unwrap();
    assert_ne!(short_head, &after[..7]);
    assert!(
        clean.lines().any(|line| line.contains(BRANCH)
            && line.contains(short_head)
            && line.contains('→')
            && line.contains(&after[..7])),
        "finish must report the actual read-only HEAD state:\n{clean}"
    );
    assert!(clean.contains("1 insertion(+), 1 deletion(-)"), "{clean}");
    assert!(clean.contains("tracked.txt"), "{clean}");

    let trajectory = fixture.trajectory.display().to_string();
    let trajectory_line = format!("trajectory: {trajectory}");
    assert!(
        clean
            .lines()
            .any(|line| line.trim_start() == trajectory_line),
        "trajectory must be a distinct final line:\n{clean}"
    );
    let summary = clean
        .lines()
        .find(|line| line.contains("Submitted"))
        .expect("finish summary");
    assert!(!summary.contains("trajectory:"), "{summary}");
    assert!(summary.contains("3 steps"), "{summary}");
    assert!(summary.contains("$0.0009"), "{summary}");

    if color {
        assert!(
            output.contains("\x1b[2msynthetic/plain · yolo · repo (plain-fixture)\x1b[0m"),
            "session header must be dim: {output:?}"
        );
        assert!(output.contains("\x1b[1;38;5;208m"), "colour run lost SGR");
        assert!(output.contains("\x1b[31m"), "failing red SGR missing");
    } else {
        assert!(
            !output.contains('\x1b'),
            "NO_COLOR run retained SGR:\n{output}"
        );
    }
}

#[test]
fn plain_transcript_golden_snapshots() {
    let fixture = fixture();
    let replies = replies();

    let (color_url, color_server) = loopback_model(replies.clone());
    write_config(&fixture, &color_url);
    let color = spawn_cli(&fixture, false).finish();
    color_server.join().unwrap();
    assert_transcript(&fixture, &color, true);
    insta::assert_snapshot!("plain_transcript_color", normalize(&fixture, &color));

    // Restore the disposable test repo to its starting commit for the second run.
    git(&fixture.repo, &["reset", "--hard", &fixture.head]);
    let (no_color_url, no_color_server) = loopback_model(replies);
    write_config(&fixture, &no_color_url);
    let no_color = spawn_cli(&fixture, true).finish();
    no_color_server.join().unwrap();
    assert_transcript(&fixture, &no_color, false);
    insta::assert_snapshot!("plain_transcript_no_color", normalize(&fixture, &no_color));
}
