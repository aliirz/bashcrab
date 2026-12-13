//! Credential probes use only synthetic values and an isolated child environment.
#![cfg(unix)]

use nix::pty::openpty;
use nix::sys::termios::{tcgetattr, LocalFlags, Termios};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const SECRET: &str = "synthetic-credential-probe-7e3c";
const ENV_SECRET: &str = "synthetic-environment-probe-8f4d";
const VALUE_PROMPT: &str = "Enter your API key value";

fn command(home: &TempDir) -> Command {
    let mut cmd = isolated_command(home, env!("CARGO_BIN_EXE_bashcrab-extra"));
    cmd.args(["config", "setup"]);
    cmd
}

fn isolated_command(home: &TempDir, program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env(
            "BASHCRAB_GLOBAL_CONFIG_DIR",
            home.path().join("config/bashcrab"),
        )
        .env("BASHCRAB_SILENT_STARTUP", "1")
        .env("TERM", "xterm")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home.path());
    cmd
}

struct Terminal {
    child: Child,
    master: File,
    slave: File,
    original: Termios,
    output: Vec<u8>,
    _home: TempDir,
}

impl Terminal {
    fn new() -> Self {
        Self::with_existing(false)
    }

    fn with_existing(existing: bool) -> Self {
        Self::spawn(existing, false)
    }

    fn spawn(existing: bool, fixture: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        if existing {
            let dir = home.path().join("config/bashcrab");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(".env"), format!("SYNTHETIC_API_KEY='{SECRET}'\n")).unwrap();
        }
        let mut cmd = if fixture {
            let mut cmd = isolated_command(&home, std::env::current_exe().unwrap());
            cmd.args([
                "--ignored",
                "--exact",
                "setup_then_wait_fixture",
                "--nocapture",
            ])
            .env("SETUP_SECRETS_FIXTURE", "1");
            cmd
        } else {
            command(&home)
        };
        if existing {
            cmd.env("SYNTHETIC_API_KEY", ENV_SECRET);
        }
        Self::spawn_with_home(home, cmd)
    }

    /// First run of the main binary without MSWEA_CONFIGURED, on a real PTY.
    fn first_run() -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("first-run.yaml");
        std::fs::write(
            &config,
            r#"agent:
  mode: yolo
  system_template: "system"
  instance_template: "{{task}}"
  cost_limit: 0
  confirm_exit: false
model:
  model_class: deterministic
  model_name: synthetic
  outputs:
    - role: assistant
      content: finished
      extra:
        actions:
          - command: "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo first-run-done"
environment:
  cwd: "."
"#,
        )
        .unwrap();
        let mut cmd = isolated_command(&home, env!("CARGO_BIN_EXE_bashcrab"));
        cmd.args(["-c", config.to_str().unwrap(), "-o"])
            .arg(home.path().join("first-run.traj.json"))
            .args(["-t", "first-run setup regression"]);
        Self::spawn_with_home(home, cmd)
    }

    fn spawn_with_home(home: TempDir, mut cmd: Command) -> Self {
        let pty = openpty(None, None).unwrap();
        let slave = File::from(pty.slave);
        let master = File::from(pty.master);
        let original = tcgetattr(&slave).unwrap();
        cmd.stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        // Establish a real controlling terminal, without forking Rust test code.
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
            slave,
            original,
            output: Vec::new(),
            _home: home,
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
                Err(_) => panic!("PTY read failed (transcript withheld)"),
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
                "setup prompt timeout (transcript withheld)"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, text: &str) {
        self.master.write_all(text.as_bytes()).unwrap();
    }

    fn value_prompt(&mut self) {
        self.expect("Enter your default model");
        self.send("\n");
        self.expect("Enter your API key name");
        self.send("SYNTHETIC_API_KEY\n");
        self.expect(VALUE_PROMPT);
    }

    fn finish(&mut self, success: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(
                    status.success() == success,
                    "unexpected setup exit (transcript withheld)"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "setup exit timeout (transcript withheld)"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        self.drain();
        let restored = tcgetattr(&self.master).unwrap();
        assert!(
            restored == self.original,
            "terminal attributes were not restored"
        );
        for secret in [SECRET, ENV_SECRET] {
            assert!(
                !self
                    .output
                    .windows(secret.len())
                    .any(|w| w == secret.as_bytes()),
                "credential appeared in terminal output (transcript withheld)"
            );
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn terminal_secret_is_hidden_before_prompt_and_restored_after_success() {
    use std::os::unix::fs::PermissionsExt;

    let mut terminal = Terminal::new();
    terminal.value_prompt();
    let attrs = tcgetattr(&terminal.slave).unwrap();
    assert!(
        !attrs.local_flags.contains(LocalFlags::ECHO),
        "secret prompt enabled terminal echo"
    );
    terminal.send(&format!("{SECRET}\r"));
    terminal.finish(true);
    let text = std::fs::read_to_string(terminal._home.path().join("config/bashcrab/.env")).unwrap();
    assert!(
        text.contains(&format!("SYNTHETIC_API_KEY='{SECRET}'")),
        "synthetic credential was not stored"
    );
    let dir = terminal._home.path().join("config/bashcrab");
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(dir.join(".env"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn credential_storage_is_private_and_ignores_predictable_temp_symlinks() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("config/bashcrab");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(".env");
    std::fs::write(&path, "# keep this\nOTHER='preserved'\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let victim = home.path().join("unrelated");
    std::fs::write(&victim, "untouched").unwrap();
    symlink(&victim, path.with_extension("env.tmp")).unwrap();

    bashcrab::global_config::set_key_in_file(&path, "SYNTHETIC_API_KEY", SECRET).unwrap();

    assert!(
        std::fs::read_to_string(&victim).unwrap() == "untouched",
        "predictable temp path was followed"
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# keep this\nOTHER='preserved'\n"));
    assert!(
        text.contains(&format!("SYNTHETIC_API_KEY='{SECRET}'")),
        "synthetic credential was not stored"
    );
}

#[test]
fn blank_terminal_input_preserves_existing_credential_without_displaying_it() {
    let mut terminal = Terminal::with_existing(true);
    let path = terminal._home.path().join("config/bashcrab/.env");
    let original = format!("SYNTHETIC_API_KEY='{SECRET}'\n");
    terminal.value_prompt();
    terminal.send("\r");
    terminal.finish(true);
    let text = std::fs::read_to_string(path).unwrap();
    assert!(
        text.starts_with(&original),
        "blank input changed the stored credential"
    );
}

#[test]
fn piped_setup_stores_a_secret_without_printing_it() {
    let home = tempfile::tempdir().unwrap();
    let mut child = command(&home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("test/model\nSYNTHETIC_API_KEY\n{SECRET}\n").as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "piped setup failed (output withheld)"
    );
    for stream in [&output.stdout, &output.stderr] {
        assert!(
            !stream.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()),
            "piped setup disclosed the credential"
        );
    }
    let text = std::fs::read_to_string(home.path().join("config/bashcrab/.env")).unwrap();
    assert!(
        text.contains(&format!("SYNTHETIC_API_KEY='{SECRET}'")),
        "piped credential was not stored"
    );
    assert!(text.contains("MSWEA_CONFIGURED='true'"));
}

#[test]
fn ctrl_c_restores_terminal_without_saving_partial_secret() {
    terminal_abort("\u{3}");
}

#[test]
fn ctrl_d_restores_terminal_without_saving_partial_secret() {
    terminal_abort("\u{4}");
}

fn terminal_abort(control: &str) {
    let mut terminal = Terminal::new();
    terminal.value_prompt();
    terminal.send(SECRET);
    terminal.send(control);
    terminal.finish(false);
    assert!(
        !terminal._home.path().join("config/bashcrab/.env").exists(),
        "aborted setup saved a partial credential"
    );
}

#[test]
fn termination_signals_restore_terminal_without_saving_partial_secret() {
    use nix::sys::signal::{kill, Signal};
    use nix::unistd::Pid;
    for signal in [
        Signal::SIGINT,
        Signal::SIGTERM,
        Signal::SIGHUP,
        Signal::SIGQUIT,
    ] {
        let mut terminal = Terminal::new();
        terminal.value_prompt();
        terminal.send(SECRET);
        kill(Pid::from_raw(terminal.child.id() as i32), signal).unwrap();
        terminal.finish(false);
        assert!(
            !terminal._home.path().join("config/bashcrab/.env").exists(),
            "interrupted setup saved a partial credential"
        );
    }
}

#[test]
fn storage_failure_restores_terminal_without_disclosing_secret_or_leaving_temp_files() {
    let mut terminal = Terminal::new();
    terminal.value_prompt();
    let dir = terminal._home.path().join("config/bashcrab");
    std::fs::create_dir(dir.join(".env")).unwrap();
    terminal.send(&format!("{SECRET}\r"));
    terminal.finish(false);
    assert_eq!(
        std::fs::read_dir(dir).unwrap().count(),
        1,
        "failed setup left a temporary file"
    );
}

#[test]
#[ignore = "subprocess fixture, launched with an isolated home by the signal regression"]
fn setup_then_wait_fixture() {
    assert!(std::env::var("SETUP_SECRETS_FIXTURE").as_deref() == Ok("1"));
    // Exercise the public first-run interface, which returns to the running CLI.
    if bashcrab::global_config::setup_interactive(true).is_err() {
        std::process::exit(1);
    }
    println!("credential fixture complete");
    if std::env::var_os("SETUP_SECRETS_NO_WAIT").is_some() {
        return;
    }
    loop {
        std::thread::park();
    }
}

#[test]
fn returning_from_setup_restores_signal_behavior() {
    use nix::sys::signal::{kill, Signal};
    use nix::unistd::Pid;
    let mut terminal = Terminal::spawn(false, true);
    terminal.value_prompt();
    terminal.send("\r");
    terminal.expect("credential fixture complete");
    kill(Pid::from_raw(terminal.child.id() as i32), Signal::SIGTERM).unwrap();
    terminal.finish(false);
}

#[test]
fn piped_input_ignores_tty_hint_and_blank_preserves_stored_key() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("config/bashcrab");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(".env");
    let original = format!("SYNTHETIC_API_KEY='{SECRET}'\n");
    std::fs::write(&path, &original).unwrap();
    let mut child = isolated_command(&home, std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "setup_then_wait_fixture",
            "--nocapture",
        ])
        .env("SETUP_SECRETS_FIXTURE", "1")
        .env("SETUP_SECRETS_NO_WAIT", "1")
        .env("SYNTHETIC_API_KEY", ENV_SECRET)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\nSYNTHETIC_API_KEY\n\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "piped setup failed (output withheld)"
    );
    for stream in [&output.stdout, &output.stderr] {
        for secret in [SECRET, ENV_SECRET] {
            assert!(
                !stream.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "piped setup disclosed an existing credential"
            );
        }
    }
    let text = std::fs::read_to_string(path).unwrap();
    assert!(
        text.starts_with(&original),
        "blank piped input changed the stored credential"
    );
}

#[test]
fn first_run_setup_completes_on_a_real_tty_and_then_runs() {
    let mut terminal = Terminal::first_run();
    terminal.expect("To get started, we need to set up your global config file.");
    terminal.expect("Enter your default model");
    terminal.send("\n");
    terminal.expect("Enter your API key name");
    terminal.send("\n");
    terminal.expect("API key setup not completed.");
    terminal.expect("Config finished.");
    terminal.expect("Building agent config from specs");
    terminal.expect("finished: Submitted");
    terminal.finish(true);

    let env_path = terminal._home.path().join("config/bashcrab/.env");
    let env_text = std::fs::read_to_string(env_path).unwrap();
    assert!(env_text.contains("MSWEA_CONFIGURED='true'"));
    let traj_path = terminal._home.path().join("first-run.traj.json");
    let traj: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(traj_path).unwrap()).unwrap();
    assert_eq!(traj["info"]["exit_status"], "Submitted");
}
