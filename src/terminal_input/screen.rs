//! In-place renderer for the inline live region.
//!
//! Each update is one buffered write inside a synchronized-output block.
//! Rows are overwritten and then erased to the end of the line, so the
//! terminal never shows an empty region between two frames.
use std::{
    fmt::Write as _,
    io::{self, Write},
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use unicode_width::UnicodeWidthChar;

const SYNC_BEGIN: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";
const HIDE: &str = "\x1b[?25l";
const SHOW: &str = "\x1b[?25h";
const ERASE_EOL: &str = "\x1b[K";

/// The live region that currently owns the terminal, for stray diagnostics.
static ACTIVE: Mutex<Option<Weak<Mutex<Screen>>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Legacy terminals get no DEC 2026 codes. In-place redraw still applies.
pub(super) fn supports_sync(term: Option<&str>) -> bool {
    let term = term.unwrap_or_default().to_ascii_lowercase();
    !(term == "dumb"
        || term == "ansi"
        || term.starts_with("linux")
        || term.starts_with("vt")
        || term.starts_with("cons"))
}

pub(super) fn terminal_size() -> Option<(usize, usize)> {
    match crossterm::terminal::size() {
        Ok((w, h)) if w > 0 && h > 0 => Some((w as usize, h as usize)),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Screen {
    rows: Vec<String>,
    cursor: (usize, usize),
    /// Real terminal size when the rows were drawn.
    size: Option<(usize, usize)>,
    /// The next draw erases the region and paints every row.
    resized: bool,
    /// The next draw overwrites every row in place.
    repaint: bool,
    sync: bool,
    live: bool,
}

fn up(buf: &mut String, n: usize) {
    if n > 0 {
        let _ = write!(buf, "\x1b[{n}A");
    }
}

fn down(buf: &mut String, n: usize) {
    if n > 0 {
        let _ = write!(buf, "\x1b[{n}B");
    }
}

fn place(buf: &mut String, from: usize, cursor: (usize, usize)) {
    up(buf, from.saturating_sub(cursor.0));
    down(buf, cursor.0.saturating_sub(from));
    buf.push('\r');
    if cursor.1 > 0 {
        let _ = write!(buf, "\x1b[{}C", cursor.1);
    }
}

impl Screen {
    pub(crate) fn new(sync: bool) -> Self {
        Self {
            sync,
            ..Self::default()
        }
    }

    fn wrap(&self, body: &str) -> String {
        let mut out = String::with_capacity(body.len() + 32);
        if self.sync {
            out.push_str(SYNC_BEGIN);
        }
        out.push_str(HIDE);
        out.push_str(body);
        out.push_str(SHOW);
        if self.sync {
            out.push_str(SYNC_END);
        }
        out
    }

    fn width(&self) -> usize {
        self.size.map_or(80, |s| s.0)
    }

    fn observe_size(&mut self, size: Option<(usize, usize)>) {
        if let Some(size) = size {
            if self.size.is_some_and(|old| old != size) && !self.rows.is_empty() {
                self.resized = true;
            }
            self.size = Some(size);
        }
    }

    pub(super) fn mark_resized(&mut self) {
        if !self.rows.is_empty() {
            self.resized = true;
        }
    }

    pub(super) fn mark_repaint(&mut self) {
        self.repaint = true;
    }

    /// Erase from the top of the region to the end of the screen.
    fn erase_all(&mut self, buf: &mut String) {
        buf.push('\r');
        up(buf, self.cursor.0);
        buf.push_str("\x1b[J");
        self.rows.clear();
        self.cursor = (0, 0);
        self.resized = false;
    }

    pub(crate) fn clear_bytes(&mut self) -> String {
        if self.rows.is_empty() {
            return String::new();
        }
        let mut body = String::new();
        self.erase_all(&mut body);
        self.wrap(&body)
    }

    /// Paint every row from the current position, which is the region's top.
    fn paint_all(buf: &mut String, rows: &[String], cursor: (usize, usize), stale: usize) {
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                buf.push_str("\r\n");
            }
            buf.push_str(row);
            buf.push_str(ERASE_EOL);
        }
        let mut at = rows.len() - 1;
        for _ in rows.len()..stale {
            buf.push_str("\r\n");
            buf.push_str(ERASE_EOL);
            at += 1;
        }
        place(buf, at, cursor);
    }

    pub(crate) fn draw_bytes(&mut self, rows: Vec<String>, cursor: (usize, usize)) -> String {
        if rows.is_empty() {
            return String::new();
        }
        let mut body = String::new();
        if self.resized && !self.rows.is_empty() {
            self.erase_all(&mut body);
        }
        self.resized = false;
        let repaint = std::mem::take(&mut self.repaint);
        if self.rows.is_empty() {
            Self::paint_all(&mut body, &rows, cursor, 0);
        } else if repaint {
            body.push('\r');
            up(&mut body, self.cursor.0);
            Self::paint_all(&mut body, &rows, cursor, self.rows.len());
        } else {
            let mut at = self.cursor.0;
            let mut moved = false;
            for (i, row) in rows.iter().enumerate() {
                if self.rows.get(i) == Some(row) {
                    continue;
                }
                if i < self.rows.len() {
                    up(&mut body, at.saturating_sub(i));
                    down(&mut body, i.saturating_sub(at));
                    body.push('\r');
                } else {
                    down(&mut body, (self.rows.len() - 1).saturating_sub(at));
                    body.push_str("\r\n");
                }
                body.push_str(row);
                body.push_str(ERASE_EOL);
                at = i;
                moved = true;
            }
            for i in rows.len()..self.rows.len() {
                down(&mut body, i - at);
                body.push('\r');
                body.push_str(ERASE_EOL);
                at = i;
                moved = true;
            }
            if !moved && cursor == self.cursor {
                return String::new();
            }
            place(&mut body, at, cursor);
        }
        self.rows = rows;
        self.cursor = cursor;
        self.wrap(&body)
    }

    /// Write transcript lines over the region and repaint it below them.
    /// Commit with a new frame for the region below the lines.
    fn commit_into(
        &mut self,
        mut body: String,
        lines: &[String],
        rows: Vec<String>,
        cursor: (usize, usize),
    ) -> String {
        let stale = self.rows.len();
        if stale > 0 {
            body.push('\r');
            up(&mut body, self.cursor.0);
        }
        let width = self.width();
        let mut used = 0usize;
        let mut styled = false;
        for line in lines {
            for part in line.split('\n') {
                let left = stale.saturating_sub(used);
                used += commit_line(&mut body, part, width, left, &mut styled);
                body.push_str("\r\n");
            }
        }
        if styled {
            body.push_str("\x1b[0m");
        }
        Self::paint_all(&mut body, &rows, cursor, stale.saturating_sub(used));
        self.rows = rows;
        self.cursor = cursor;
        self.wrap(&body)
    }

    pub(crate) fn commit_bytes(&mut self, lines: &[String]) -> String {
        if self.rows.is_empty() || lines.is_empty() {
            return String::new();
        }
        let mut body = String::new();
        let width = self.width();
        let (mut rows, mut cursor) = (self.rows.clone(), self.cursor);
        if self.resized {
            // Only reached by diagnostics; the editor relays out before it commits.
            self.erase_all(&mut body);
            let limit = width.saturating_sub(1).max(1);
            rows = rows
                .iter()
                .map(|r| super::fit_width(&super::sanitize_terminal_text(r), limit))
                .collect();
            cursor.1 = cursor.1.min(limit);
            self.repaint = true;
        }
        self.commit_into(body, lines, rows, cursor)
    }

    fn emit(&self, bytes: &str) -> io::Result<()> {
        if !self.live || bytes.is_empty() {
            return Ok(());
        }
        let mut out = io::stderr().lock();
        out.write_all(bytes.as_bytes())?;
        out.flush()
    }
}

/// Shared handle to one live region.
#[derive(Clone, Default)]
pub(crate) struct ScreenHandle(Arc<Mutex<Screen>>);

impl ScreenHandle {
    pub(super) fn new(sync: bool, live: bool) -> Self {
        let mut screen = Screen::new(sync);
        screen.live = live;
        Self(Arc::new(Mutex::new(screen)))
    }

    pub(super) fn get(&self) -> MutexGuard<'_, Screen> {
        lock(&self.0)
    }

    pub(super) fn activate(&self) {
        *lock(&ACTIVE) = Some(Arc::downgrade(&self.0));
    }

    pub(super) fn draw(
        &self,
        rows: Vec<String>,
        cursor: (usize, usize),
        size: Option<(usize, usize)>,
    ) -> io::Result<()> {
        let mut s = self.get();
        s.observe_size(size);
        let bytes = s.draw_bytes(rows, cursor);
        s.emit(&bytes)
    }

    pub(super) fn clear(&self) -> io::Result<()> {
        let mut s = self.get();
        let bytes = s.clear_bytes();
        s.emit(&bytes)
    }

    pub(super) fn size_changed(&self, size: Option<(usize, usize)>) -> bool {
        let s = self.get();
        !s.rows.is_empty() && (s.resized || (size.is_some() && s.size.is_some() && s.size != size))
    }

    /// Returns false when no region is on screen; the caller then prints.
    pub(crate) fn commit(&self, lines: &[String]) -> bool {
        let mut s = self.get();
        if !s.live || s.rows.is_empty() {
            return false;
        }
        if lines.is_empty() {
            return true;
        }
        let size = terminal_size();
        s.observe_size(size);
        let bytes = s.commit_bytes(lines);
        let _ = s.emit(&bytes);
        true
    }
}

/// Print a diagnostic above the live region when one is active.
pub fn eprint_line(text: &str) {
    if !route(text) {
        eprintln!("{text}");
    }
}

fn route(text: &str) -> bool {
    let active = lock(&ACTIVE).as_ref().and_then(Weak::upgrade);
    let Some(active) = active else {
        return false;
    };
    let text = text.strip_suffix('\n').unwrap_or(text);
    ScreenHandle(active).commit(&[text.to_string()])
}

/// stderr writer for log records. Without a live region it is plain stderr.
pub struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if lock(&ACTIVE).is_some() && route(&String::from_utf8_lossy(buf)) {
            return Ok(buf.len());
        }
        io::stderr().write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

/// Characters whose cell width differs between terminals.
fn uncertain(c: char, w: usize) -> bool {
    w == 0 || matches!(c as u32, 0x1f000..=0x1faff | 0xe000..=0xf8ff)
}

/// Append one transcript line. Returns the number of screen rows it uses.
fn commit_line(
    buf: &mut String,
    line: &str,
    width: usize,
    stale: usize,
    styled: &mut bool,
) -> usize {
    let mut text = String::with_capacity(line.len());
    let (mut col, mut used) = (0usize, 1usize);
    let mut unsure = false;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\x1b' {
            let rest = &line[i + 1..];
            let sgr = rest.strip_prefix('[').and_then(|r| {
                let end = r.find(|ch: char| !(ch.is_ascii_digit() || ch == ';' || ch == ':'))?;
                (r.as_bytes()[end] == b'm').then_some(end)
            });
            if let Some(end) = sgr {
                let code = &rest[1..1 + end];
                *styled = !(code.is_empty() || code == "0");
                let stop = i + 3 + end;
                text.push_str(&line[i..stop]);
                while chars.peek().is_some_and(|(j, _)| *j < stop) {
                    chars.next();
                }
            } else {
                unsure = true;
                text.push(c);
            }
            continue;
        }
        if c == '\t' {
            // A tab skips cells and would leave old content in them.
            let n = 8 - (col.min(width - 1) % 8);
            let n = n.min((width - 1).saturating_sub(col));
            text.extend(std::iter::repeat_n(' ', n));
            col += n;
            continue;
        }
        if c == '\r' {
            continue;
        }
        if c.is_control() {
            unsure = true;
            text.push(c);
            continue;
        }
        let w = c.width().unwrap_or(0);
        unsure |= uncertain(c, w);
        if col + w > width {
            // A wide glyph that wraps early leaves the last cell untouched.
            unsure |= col < width;
            used += 1;
            col = 0;
        }
        col += w;
        text.push(c);
    }
    if unsure && stale > 0 {
        // Width is not reliable here. Erase the stale rows this line can
        // cover, inside the same frame, so no cell is lost or left behind.
        let span = (used + 1).min(stale);
        for i in 0..span {
            if i > 0 {
                buf.push_str("\r\n");
            }
            buf.push_str(ERASE_EOL);
        }
        up(buf, span - 1);
        buf.push_str(&text);
        // Count conservatively so leftover rows are still erased.
        return if col < width / 2 {
            (used - 1).max(1)
        } else {
            used
        };
    }
    buf.push_str(&text);
    // At the right margin the cursor waits to wrap, and an erase there
    // would remove the last character.
    if col < width && !unsure {
        buf.push_str(ERASE_EOL);
    }
    used
}
