//! Real-PTY regressions for the interactive OpenRouter model picker.
//!
//! Every catalog/provider endpoint is a synthetic loopback server. No real
//! credentials are read, written, or sent.

#![cfg(unix)]

use nix::pty::openpty;
use nix::sys::termios::{tcgetattr, Termios};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MODEL_KEY: &str = "synthetic-model-picker-key";

#[derive(Default)]
struct ServerState {
    catalog_requests: usize,
    chat_models: Vec<String>,
    efforts: Vec<Value>,
    chat_authorizations: Vec<Option<String>>,
}

struct MockServer {
    base: String,
    state: Arc<Mutex<ServerState>>,
}

impl MockServer {
    fn start(catalog_name: &str, catalog_id: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(ServerState::default()));
        let thread_state = state.clone();
        let catalog_name = catalog_name.to_string();
        let catalog_id = catalog_id.to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let _ = handle_connection(stream, &thread_state, &catalog_name, &catalog_id);
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            state,
        }
    }

    fn catalog_url(&self) -> String {
        format!("{}/models", self.base)
    }

    fn openrouter_base(&self) -> String {
        format!("{}/v1", self.base)
    }

    fn catalog_requests(&self) -> usize {
        self.state.lock().unwrap().catalog_requests
    }

    fn chat_models(&self) -> Vec<String> {
        self.state.lock().unwrap().chat_models.clone()
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<Mutex<ServerState>>,
    catalog_name: &str,
    catalog_id: &str,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&data[..header_end]).to_string();
    let lines: Vec<&str> = headers.lines().collect();
    let request_line = lines.first().copied().unwrap_or_default().to_string();
    let content_length = lines
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = data[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }

    let response = if request_line.starts_with("GET ") && request_line.contains("/models") {
        state.lock().unwrap().catalog_requests += 1;
        format!(
            r#"{{"data":[{{"id":"{catalog_id}","name":"{catalog_name}","architecture":{{"output_modalities":["text"]}},"supported_parameters":["tools","reasoning"],"reasoning":{{"supported_efforts":["high","low"],"default_effort":"high"}}}}]}}"#
        )
    } else if request_line.starts_with("POST ") && request_line.contains("/chat/completions") {
        let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let model = request
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let authorization = lines
            .iter()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.trim().to_string());
        let mut state = state.lock().unwrap();
        state.chat_models.push(model);
        state.efforts.push(request["reasoning"].clone());
        state.chat_authorizations.push(authorization);
        r#"{"id":"chatcmpl-fixture","object":"chat.completion","created":1,"model":"fixture","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\"}"}}]}}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2,"cost":0.0}}"#.to_string()
    } else {
        r#"{"error":"unexpected request"}"#.to_string()
    };

    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response.len(),
        response
    )?;
    stream.flush()
}

struct Terminal {
    child: Child,
    master: File,
    original: Termios,
    output: Vec<u8>,
}

impl Terminal {
    fn spawn(home: &Path, config: &Path, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let pty = openpty(None, None).unwrap();
        let slave = File::from(pty.slave);
        let master = File::from(pty.master);
        let original = tcgetattr(&slave).unwrap();
        let mut cmd = isolated_command(home, env!("CARGO_BIN_EXE_bashcrab"));
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.args(["-c", config.to_str().unwrap(), "-o"])
            .arg(home.join("run.traj.json"))
            .args(args);
        cmd.stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        unsafe {
            cmd.pre_exec(|| {
                if nix::libc::setsid() < 0 || nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) < 0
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
        let child = cmd.spawn().unwrap();
        Self {
            child,
            master,
            original,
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
                Err(_) => panic!("PTY read failed"),
            }
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    fn expect_since(&mut self, text: &str, since: usize) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            self.drain();
            if self.output[since..]
                .windows(text.len())
                .any(|w| w == text.as_bytes())
            {
                return;
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!(
                    "process exited ({status}) before {text:?}\noutput:\n{}",
                    self.text()
                );
            }
            assert!(
                Instant::now() < deadline,
                "timeout waiting for {text:?}\noutput:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn expect(&mut self, text: &str) {
        self.expect_since(text, 0);
    }

    fn send(&mut self, text: &str) {
        self.master.write_all(text.as_bytes()).unwrap();
        self.master.flush().unwrap();
    }

    fn finish(&mut self, success: bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(
                    status.success(),
                    success,
                    "unexpected exit\noutput:\n{}",
                    self.text()
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "exit timeout\noutput:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        self.drain();
        let restored = tcgetattr(&self.master).unwrap();
        assert_eq!(restored, self.original, "terminal attributes not restored");
        assert!(!self.text().contains(MODEL_KEY), "credential echoed");
        assert!(
            !self.text().contains("\x1b[?1049h"),
            "picker entered alternate screen"
        );
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn isolated_command(home: &Path, program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", home.join("config/bashcrab"))
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("MSWEA_CONFIGURED", "1")
        .env("MSWEA_COST_TRACKING", "ignore_errors")
        .env("TERM", "xterm")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home);
    cmd
}

fn write_config(home: &Path, model: &str) -> PathBuf {
    let path = home.join("picker.yaml");
    std::fs::write(
        &path,
        format!(
            r#"agent:
  mode: yolo
  system_template: "system"
  instance_template: "{{{{task}}}}"
  cost_limit: 0
  confirm_exit: false
model:
{model}environment:
  cwd: "."
"#
        ),
    )
    .unwrap();
    path
}

fn env_file(home: &Path) -> PathBuf {
    home.join("config/bashcrab/.env")
}

#[test]
fn first_launch_picks_loopback_model_and_next_launch_reuses_it_without_catalog() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture One", "demo/one");
    let config = write_config(home.path(), "");
    let catalog_url = server.catalog_url();
    let openrouter_base = server.openrouter_base();
    let envs = [
        ("BASHCRAB_OPENROUTER_CATALOG_URL", catalog_url.as_str()),
        ("OPENROUTER_API_BASE", openrouter_base.as_str()),
    ];

    {
        let mut terminal =
            Terminal::spawn(home.path(), &config, &["-t", "first launch", "-y"], &envs);
        terminal.expect("Select an OpenRouter model");
        terminal.expect("Fixture One");
        terminal.expect("auto (high)");
        terminal.send("\x1b[C");
        terminal.expect("← low →");
        terminal.send("\r");
        terminal.expect("Enter your OpenRouter API key:");
        terminal.send(&format!("{MODEL_KEY}\r"));
        terminal.expect("Submitted");
        terminal.finish(true);
    }

    assert_eq!(server.catalog_requests(), 1, "one catalog fetch");
    assert_eq!(server.chat_models(), vec!["demo/one"]);
    let env_text = std::fs::read_to_string(env_file(home.path())).unwrap();
    assert!(env_text.contains("MSWEA_MODEL_NAME='openrouter/demo/one'"));
    assert!(env_text.contains("OPENROUTER_API_KEY='synthetic-model-picker-key'"));

    let catalog_before = server.catalog_requests();
    {
        let mut terminal =
            Terminal::spawn(home.path(), &config, &["-t", "second launch", "-y"], &envs);
        terminal.expect("Submitted");
        terminal.finish(true);
        assert!(!terminal.text().contains("Select an OpenRouter model"));
        assert!(!terminal.text().contains("Enter your OpenRouter API key:"));
    }
    assert_eq!(
        server.catalog_requests(),
        catalog_before,
        "saved model must not touch the catalog"
    );
    assert_eq!(server.chat_models(), vec!["demo/one", "demo/one"]);
    assert_eq!(
        server.state.lock().unwrap().efforts,
        vec![serde_json::json!({"effort":"low"}); 2]
    );
}

#[test]
fn cancelling_first_launch_picker_does_not_corrupt_config() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture One", "demo/one");
    let config = write_config(home.path(), "");
    let mut terminal = Terminal::spawn(
        home.path(),
        &config,
        &["-t", "cancel launch", "-y"],
        &[
            ("BASHCRAB_OPENROUTER_CATALOG_URL", &server.catalog_url()),
            ("OPENROUTER_API_BASE", &server.openrouter_base()),
        ],
    );
    terminal.expect("Select an OpenRouter model");
    terminal.send("\x1b[D");
    terminal.expect("← high →");
    terminal.send("\x1b");
    terminal.finish(false);
    assert!(!home
        .path()
        .join("config/bashcrab/reasoning-efforts.json")
        .exists());
    assert_eq!(server.catalog_requests(), 1);
    assert!(
        !env_file(home.path()).exists(),
        "cancellation wrote a partial global config"
    );
    assert!(server.chat_models().is_empty());
}

#[test]
fn model_slash_at_initial_task_prompt_loops_and_applies_without_becoming_task() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture Selected", "demo/selected");
    let config = write_config(home.path(), "  model_name: openrouter/demo/initial\n");
    let mut terminal = Terminal::spawn(
        home.path(),
        &config,
        &[],
        &[
            ("BASHCRAB_OPENROUTER_CATALOG_URL", &server.catalog_url()),
            ("OPENROUTER_API_BASE", &server.openrouter_base()),
            ("OPENROUTER_API_KEY", MODEL_KEY),
        ],
    );
    terminal.expect("Submit message:");
    let before_model = terminal.output.len();
    terminal.send("/model\r");
    terminal.expect_since("Select an OpenRouter model", before_model);
    terminal.send("\x1b[C");
    terminal.expect("← low →");
    terminal.send("\r");
    terminal.expect_since("Submit message:", before_model);
    let reopened = terminal.output.len();
    terminal.send("/model\r");
    terminal.expect_since("← low →", reopened);
    terminal.send("\x1b[D");
    terminal.expect_since("auto (high)", reopened);
    let before_model = terminal.output.len();
    terminal.send("\r");
    terminal.expect_since("Submit message:", before_model);
    terminal.send("initial task");
    terminal.send("\u{1b}");
    let before_task_submit = terminal.output.len();
    terminal.expect_since("[Esc armed", before_task_submit);
    std::thread::sleep(Duration::from_millis(150));
    terminal.send("\r");
    terminal.expect("Submitted");
    terminal.finish(true);

    assert_eq!(server.catalog_requests(), 2);
    assert_eq!(server.state.lock().unwrap().efforts, vec![Value::Null]);
    assert_eq!(server.chat_models(), vec!["demo/selected"]);
    let env_text = std::fs::read_to_string(env_file(home.path())).unwrap();
    assert!(env_text.contains("MSWEA_MODEL_NAME='openrouter/demo/selected'"));
}

#[test]
fn unauthenticated_custom_base_and_custom_key_never_prompt_for_openrouter() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Unused", "unused/model");
    let config = write_config(
        home.path(),
        &format!(
            "  model_name: custom/model\n  base_url: \"{}/v1\"\n  model_kwargs:\n    custom_llm_provider: custom\n",
            server.base
        ),
    );
    let mut terminal = Terminal::spawn(
        home.path(),
        &config,
        &["-t", "custom base", "-y"],
        &[("BASHCRAB_OPENROUTER_CATALOG_URL", &server.catalog_url())],
    );
    terminal.expect("Submitted");
    terminal.finish(true);
    assert!(!terminal.text().contains("Enter your OpenRouter API key:"));
    assert_eq!(server.catalog_requests(), 0);
    assert_eq!(server.chat_models().len(), 1);
    if env_file(home.path()).exists() {
        let env_text = std::fs::read_to_string(env_file(home.path())).unwrap();
        assert!(!env_text.contains("OPENROUTER_API_KEY"));
    }
}

#[test]
fn non_tty_missing_model_does_not_open_picker_or_prompt_for_key() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture One", "demo/one");
    let config = write_config(home.path(), "");
    let output = isolated_command(home.path(), env!("CARGO_BIN_EXE_bashcrab"))
        .env("BASHCRAB_OPENROUTER_CATALOG_URL", server.catalog_url())
        .args(["-c", config.to_str().unwrap(), "-t", "piped", "-y"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("No default model set"), "{text}");
    assert!(!text.contains("Select an OpenRouter model"));
    assert!(!text.contains("Enter your OpenRouter API key:"));
    assert_eq!(server.catalog_requests(), 0);
}

#[test]
fn provider_menu_lists_connections_and_cancel_keeps_defaults() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture", "demo/one");
    let config = write_config(home.path(), "");
    let mut terminal = Terminal::spawn(
        home.path(),
        &config,
        &["-t", "cancel"],
        &[
            ("BASHCRAB_OPENROUTER_CATALOG_URL", &server.catalog_url()),
            ("OPENROUTER_API_KEY", MODEL_KEY),
            ("OPENAI_API_KEY", "second-synthetic-key"),
        ],
    );
    terminal.expect("Tab: providers");
    terminal.send("\t");
    terminal.expect("Select a provider");
    terminal.expect("OpenRouter · key configured");
    terminal.expect("ChatGPT plan · signed out");
    terminal.expect("OpenAI API (separate billing) · key configured");
    terminal.send("\u{3}");
    terminal.finish(false);
    assert!(!terminal.text().contains(MODEL_KEY));
    assert!(!terminal.text().contains("second-synthetic-key"));
    assert!(!env_file(home.path()).exists());
    assert!(server.chat_models().is_empty());
}

#[test]
fn disconnect_only_removes_selected_connection() {
    let home = tempfile::tempdir().unwrap();
    let file = env_file(home.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file,"OPENROUTER_API_KEY='synthetic-a'\nOPENAI_API_KEY='synthetic-b'\nMSWEA_MODEL_NAME='chatgpt/example'\n").unwrap();
    let run = |args: &[&str]| {
        let result = isolated_command(home.path(), env!("CARGO_BIN_EXE_bashcrab"))
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success());
        let out = String::from_utf8(result.stdout).unwrap();
        assert!(!out.contains("synthetic-"));
        out
    };
    let status = run(&["auth", "status"]);
    assert_eq!(status.matches("key configured").count(), 2);
    run(&["auth", "logout", "openrouter"]);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(!saved.contains("OPENROUTER_API_KEY"));
    assert!(saved.contains("OPENAI_API_KEY='synthetic-b'"));
    assert!(saved.contains("chatgpt/example"));
    assert_eq!(
        run(&["auth", "status"]).matches("key configured").count(),
        1
    );
}

#[test]
fn signed_out_plan_cannot_fall_back_to_an_api_key() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start("Fixture", "demo/one");
    let run = |args: &[&str]| {
        let out = isolated_command(home.path(), env!("CARGO_BIN_EXE_bashcrab"))
            .env("OPENAI_API_KEY", "synthetic-b")
            .env("OPENROUTER_API_KEY", MODEL_KEY)
            .env("OPENROUTER_API_BASE", server.openrouter_base())
            .args(["-m", "chatgpt/example", "-t", "test", "--exit-immediately"])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.contains(MODEL_KEY));
        assert!(!err.contains("synthetic-b"));
        err
    };
    assert!(run(&[]).contains("auth login chatgpt"));
    assert!(run(&["--cost-limit", "3"]).contains("--step-limit"));
    assert!(run(&["-c", "agent.cost_limit=3"]).contains("--step-limit"));
    assert!(server.chat_models().is_empty());
}
