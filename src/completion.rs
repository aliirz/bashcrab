//! Typer's shell completion protocol (scripts in assets/completions are MIT licensed).
use anyhow::{bail, Context, Result};
use clap::Command;
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

fn script(shell: &str) -> Option<&'static str> {
    Some(
        match shell {
            "bash" => include_str!("../assets/completions/bashcrab.bash"),
            "zsh" => include_str!("../assets/completions/bashcrab.zsh"),
            "fish" => include_str!("../assets/completions/bashcrab.fish"),
            "pwsh" | "powershell" => include_str!("../assets/completions/bashcrab.pwsh"),
            _ => return None,
        }
        .trim_end(),
    )
}

fn current_shell() -> String {
    // As with shellingham, prefer the invoking shell over the login shell.
    let mut pid = std::process::id().to_string();
    for _ in 0..10 {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-o", "ppid=,comm=", "-p", &pid])
            .output()
        else {
            break;
        };
        let line = String::from_utf8_lossy(&out.stdout);
        let mut fields = line.split_whitespace();
        let (Some(parent), Some(cmd)) = (fields.next(), fields.next()) else {
            break;
        };
        let name = Path::new(cmd)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .trim_start_matches('-');
        if script(name).is_some() {
            return name.to_owned();
        }
        pid = parent.into();
        if pid == "0" {
            break;
        }
    }
    env::var("SHELL")
        .ok()
        .and_then(|s| Path::new(&s).file_name()?.to_str().map(str::to_owned))
        .unwrap_or_default()
}

fn read_rc(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn handle(shell: &str, install: bool) -> Result<()> {
    let shell = if shell.is_empty() {
        current_shell()
    } else {
        shell.to_owned()
    };
    let Some(code) = script(&shell) else {
        if install {
            println!("Shell {shell} is not supported.")
        } else {
            eprintln!("Shell {shell} not supported.")
        }
        std::process::exit(1);
    };
    if !install {
        println!("{code}");
        return Ok(());
    }
    let home = dirs::home_dir().context("No home directory")?;
    let path = match shell.as_str() {
        "bash" => home.join(".bash_completions/bashcrab.sh"),
        "zsh" => home.join(".zfunc/_bashcrab"),
        "fish" => home.join(".config/fish/completions/bashcrab.fish"),
        _ => {
            let out = std::process::Command::new(&shell)
                .args(["-NoProfile", "-Command", "$profile"])
                .output()?;
            if !out.status.success() {
                bail!("Couldn't get PowerShell user profile")
            }
            PathBuf::from(String::from_utf8(out.stdout)?.trim())
        }
    };
    fs::create_dir_all(path.parent().context("missing completion directory")?)?;
    match shell.as_str() {
        "bash" => {
            fs::write(&path, code)?;
            let rc = home.join(".bashrc");
            let mut text = read_rc(&rc)?;
            let line = format!(
                "source '{}'",
                path.display().to_string().replace('\'', "'\\''")
            );
            if !text.contains(&line) {
                text.push('\n');
                text.push_str(&line)
            }
            text.push('\n');
            fs::write(rc, text)?;
        }
        "zsh" => {
            fs::write(&path, code)?;
            let rc = home.join(".zshrc");
            let mut text = read_rc(&rc)?;
            let init = "fpath+=~/.zfunc; autoload -Uz compinit; compinit";
            if !text.contains(init) {
                text.push_str(&format!("\n{init}\n"))
            }
            if !text.contains("zstyle") {
                text.push_str("\nzstyle ':completion:*' menu select\n")
            }
            fs::write(rc, format!("{}\n", text.trim()))?;
        }
        "fish" => fs::write(&path, format!("{code}\n"))?,
        _ => writeln!(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?,
            "{code}"
        )?,
    }
    println!("{shell} completion installed in {}\nCompletion will take effect once you restart the terminal",path.display());
    Ok(())
}

pub fn dispatch(cmd: &mut Command) -> bool {
    let Ok(instruction) = env::var("_BASHCRAB_COMPLETE") else {
        return false;
    };
    if let Some(shell) = instruction.strip_prefix("source_") {
        if let Some(code) = script(shell) {
            println!("{code}");
            return true;
        }
    }
    let Some(shell) = instruction
        .strip_prefix("complete_")
        .filter(|s| script(s).is_some())
    else {
        eprintln!("Invalid completion instruction.");
        std::process::exit(1)
    };
    // Include clap-generated options (such as --help) without parsing CLI arguments.
    cmd.build();
    let args = env::var(if shell == "bash" {
        "COMP_WORDS"
    } else {
        "_TYPER_COMPLETE_ARGS"
    })
    .unwrap_or_default();
    let words: Vec<_> = args.split_whitespace().collect();
    let incomplete = if shell == "bash" {
        env::var("COMP_CWORD")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|i| words.get(i).copied())
            .unwrap_or("")
    } else if args.ends_with(char::is_whitespace) {
        ""
    } else {
        words.last().copied().unwrap_or("")
    };
    let mut matches = Vec::new();
    if incomplete.starts_with('-') {
        for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
            let help = arg
                .get_help()
                .map(|h| {
                    h.to_string()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            for name in arg
                .get_short()
                .map(|s| format!("-{s}"))
                .into_iter()
                .chain(arg.get_long().map(|s| format!("--{s}")))
            {
                if name.starts_with(incomplete)
                    && !words
                        .iter()
                        .take(words.len().saturating_sub(1))
                        .any(|w| *w == name)
                {
                    matches.push((name, help.clone()))
                }
            }
        }
    }
    if shell == "fish" && env::var("_TYPER_COMPLETE_FISH_ACTION").as_deref() == Ok("is-args") {
        std::process::exit(i32::from(matches.is_empty()))
    }
    if shell == "zsh" {
        if matches.is_empty() {
            println!("_files")
        } else {
            let escape = |s: &str| {
                s.replace('\\', "\\\\")
                    .replace('"', "\"\"")
                    .replace('\'', "''")
                    .replace('$', "\\$")
                    .replace('`', "\\`")
                    .replace(':', "\\\\:")
            };
            let items = matches
                .iter()
                .map(|(n, h)| format!("\"{}\":\"{}\"", escape(n), escape(h)))
                .collect::<Vec<_>>()
                .join("\n");
            println!("_arguments '*: :(({items}))'")
        }
    } else {
        for (name, help) in matches {
            match shell {
                "bash" => println!("{name}"),
                "fish" => println!("{name}\t{help}"),
                _ => println!("{name}:::{help}"),
            }
        }
    }
    true
}
