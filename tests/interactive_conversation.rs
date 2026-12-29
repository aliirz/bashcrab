//! Real controlling-PTY, synthetic HTTP model; no credentials or live service.
#![cfg(unix)]
use nix::pty::openpty;
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::Command,
    time::{Duration, Instant},
};
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_answers_continue_same_conversation_without_prompt_echo() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id":"synthetic", "object":"chat.completion", "created":1, "model":"synthetic",
            "choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Synthetic final answer."}}],
            "usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15,"cost":0.0}
        }))).expect(2).mount(&server).await;
    let home = tempfile::tempdir().unwrap();
    let trajectory = home.path().join("trajectory.json");
    std::fs::create_dir(home.path().join("global")).unwrap();
    std::fs::write(
        home.path().join("global/CLAUDE.md"),
        "Global synthetic instructions",
    )
    .unwrap();
    std::fs::write(
        home.path().join("AGENTS.md"),
        "Local synthetic {{literal}} instructions",
    )
    .unwrap();
    let pty = openpty(None, None).unwrap();
    let slave = File::from(pty.slave);
    let mut master = File::from(pty.master);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bashcrab"));
    cmd.env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env("OPENAI_API_KEY", "synthetic-only")
        .env("LINEAR_API_KEY", "synthetic-secret-must-not-appear")
        .env("MSWEA_COST_TRACKING", "ignore_errors")
        .env("TERM", "xterm")
        .env("NO_COLOR", "1")
        .current_dir(home.path())
        .args([
            "-m",
            "openai/synthetic",
            "--base-url",
            &server.uri(),
            "-t",
            "first question",
            "-y",
            "-l",
            "0",
            "-o",
        ])
        .arg(&trajectory)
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
        assert!(
            nix::libc::fcntl(
                master.as_raw_fd(),
                nix::libc::F_SETFL,
                flags | nix::libc::O_NONBLOCK
            ) >= 0
        );
    }
    let mut child = cmd.spawn().unwrap();
    drop(slave);
    let mut output = Vec::new();
    let mut sent = 0;
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let mut buf = [0; 8192];
        while let Ok(n) = master.read(&mut buf) {
            if n == 0 {
                break;
            }
            output.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&output);
        let answers = text.matches("Synthetic final answer.").count();
        if answers > sent
            && text.rfind("Ask bashcrab").unwrap_or(0)
                > text.rfind("Synthetic final answer.").unwrap_or(0)
        {
            master
                .write_all(if sent == 0 {
                    b"follow-up question\r"
                } else {
                    b"\x04"
                })
                .unwrap();
            sent += 1;
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{text}");
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("PTY timeout: {text}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(sent, 2);
    let text = String::from_utf8_lossy(&output);
    // One editor for the whole session, drawn in synchronized frames.
    assert_eq!(text.matches("\x1b[?2004h").count(), 1, "{text}");
    assert_eq!(text.matches("\x1b[?2004l").count(), 1, "{text}");
    let frames = text.matches("\x1b[?2026h").count();
    assert!(frames > 0, "{text}");
    assert_eq!(frames, text.matches("\x1b[?2026l").count(), "{text}");
    assert!(!text.contains("\x1b[2K"), "{text}");
    assert!(text.rfind("\x1b[?25h") > text.rfind("\x1b[?25l"), "{text}");
    for hidden in [
        "System:",
        "User:",
        "Got that, thanks!",
        "No tool calls found",
        "format error",
        "Building agent config",
        "Loading global config",
        "You are bashcrab",
        "Global synthetic instructions",
        "Local synthetic {{literal}} instructions",
    ] {
        assert!(!text.contains(hidden), "unexpected {hidden}: {text}");
    }
    let requests = server.received_requests().await.unwrap();
    let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert!(!second
        .to_string()
        .contains("synthetic-secret-must-not-appear"));
    let messages = second["messages"].as_array().unwrap();
    assert!(messages[0]["content"]
        .as_str()
        .unwrap()
        .contains("<network_guidance>"));
    assert_eq!(messages.len(), 4);
    assert!(messages[0]["content"]
        .as_str()
        .unwrap()
        .starts_with("You are bashcrab"));
    let system = messages[0]["content"].as_str().unwrap();
    assert!(system.contains(&format!(
        "<cwd>{}</cwd>",
        home.path().canonicalize().unwrap().display()
    )));
    assert!(system.contains("<project_context>"));
    assert!(system.contains("Local synthetic {{literal}} instructions"));
    assert!(
        system.find("Global synthetic instructions").unwrap()
            < system.find("Local synthetic").unwrap()
    );
    assert!(text.contains("context: "));
    assert_eq!(messages[1]["content"], "first question");
    assert_eq!(messages[2]["content"], "Synthetic final answer.");
    assert_eq!(messages[3]["content"], "follow-up question");
    assert!(!text.contains("synthetic-secret-must-not-appear"));
    let saved: Value = serde_json::from_slice(&std::fs::read(trajectory).unwrap()).unwrap();
    assert!(!saved
        .to_string()
        .contains("synthetic-secret-must-not-appear"));
    assert!(saved["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("You are bashcrab"));
}
