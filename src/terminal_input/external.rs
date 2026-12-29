//! Explicit local actions only. No shell interpolation or new model tools.
use super::*;
use std::{
    env, fs,
    io::Read,
    process::{Command, Stdio},
};

fn edit(draft: &str) -> io::Result<String> {
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|key| env::var(key).ok())
        .find(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "vi".to_string());
    let mut words = editor.split_whitespace();
    let mut file = tempfile::Builder::new().suffix(".md").tempfile()?;
    file.write_all(draft.as_bytes())?;
    let status = Command::new(words.next().unwrap())
        .args(words)
        .arg(file.path())
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Editor cancelled"));
    }
    Ok(fs::read_to_string(file.path())?
        .trim_end_matches('\n')
        .to_string())
}

fn clipboard_png() -> io::Result<String> {
    let mut source = if cfg!(target_os = "macos") {
        let mut cmd = Command::new("pngpaste");
        cmd.arg("-");
        cmd
    } else if env::var_os("WAYLAND_DISPLAY").is_some() {
        let mut cmd = Command::new("wl-paste");
        cmd.args(["--no-newline", "--type", "image/png"]);
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", "-t", "image/png", "-o"]);
        cmd
    };
    let mut child = source
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut png = Vec::new();
    const LIMIT: u64 = 4 * 1024 * 1024;
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(LIMIT + 1)
        .read_to_end(&mut png);
    if read.is_err() || png.len() as u64 > LIMIT {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other(
            "Cannot read clipboard or PNG exceeds 4 MiB",
        ));
    }
    if !child.wait()?.success() || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(io::Error::other("No PNG in clipboard"));
    }
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&png)?;
    let output = Command::new("base64").stdin(file.reopen()?).output()?;
    if !output.status.success() {
        return Err(io::Error::other("Cannot encode PNG"));
    }
    let data = String::from_utf8_lossy(&output.stdout).replace(['\r', '\n'], "");
    Ok(format!("<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>data:image/png;base64,{data}</MSWEA_MULTIMODAL_CONTENT>"))
}

impl Editor {
    /// Lend the terminal to another program or prompt.
    pub(crate) fn suspend(&mut self) -> io::Result<()> {
        self.clear()?;
        execute!(io::stderr(), DisableBracketedPaste)?;
        disable_raw_mode()
    }

    pub(crate) fn resume(&mut self) -> io::Result<()> {
        enable_raw_mode()?;
        execute!(io::stderr(), EnableBracketedPaste)?;
        if let Some((w, h)) = screen::terminal_size() {
            self.width = w.max(8);
            self.height = h.max(3);
        }
        Ok(())
    }

    pub(super) fn open_external(&mut self) -> io::Result<()> {
        self.suspend()?;
        let result = edit(&self.text);
        self.resume()?;
        match result {
            Ok(text) => self.replace(sanitize_terminal_text(&text)),
            Err(err) => self.notice = Some(format!("Could not edit draft: {err}")),
        }
        Ok(())
    }

    fn marker(&mut self, payload: String) -> String {
        let marker = format!("[PNG {}]", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        self.images.push((marker.clone(), payload));
        marker
    }

    pub(super) fn fold_images(&mut self, text: String) -> String {
        const PREFIX: &str = "<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>data:image/png;base64,";
        const END: &str = "</MSWEA_MULTIMODAL_CONTENT>";
        if !text.contains(PREFIX) || text.trim_start().starts_with(['!', '/']) {
            return text;
        }
        let mut draft = String::new();
        let mut rest = text.as_str();
        while let Some((before, content)) = rest.split_once(PREFIX) {
            let Some((data, tail)) = content.split_once(END) else {
                break;
            };
            if !data
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
            {
                break;
            }
            draft.push_str(before);
            draft.push_str(&self.marker(format!("{PREFIX}{data}{END}")));
            rest = tail;
        }
        draft.push_str(rest);
        draft
    }

    /// Recover the exact model message for submission or saving interrupted input.
    pub fn draft(&self) -> String {
        let mut text = self.text.clone();
        for (marker, payload) in &self.images {
            text = text.replace(marker, payload);
        }
        text
    }

    pub(super) fn paste_image(&mut self) {
        match clipboard_png() {
            Ok(payload) => {
                let marker = self.marker(payload);
                self.insert(&marker);
            }
            Err(err) => self.notice = Some(format!("PNG paste failed: {err}")),
        }
    }
}
