//! File logging helper matching mini `minisweagent.utils.log.add_file_handler`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

static FILE_SINKS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

fn sinks() -> &'static Mutex<Vec<PathBuf>> {
    FILE_SINKS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Append-only file sink for tracing events (mini: `Logging to '{path}'`).
pub fn add_file_handler(path: impl AsRef<Path>, print_path: bool) -> std::io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Touch / create the file so mini's path always exists even before first log.
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(
        f,
        "{} - minisweagent - INFO - file handler attached",
        chrono_like_now()
    )?;
    if let Ok(mut g) = sinks().lock() {
        g.push(path.to_path_buf());
    }
    if print_path {
        // Mini prints to stdout (not the rich logger).
        println!("Logging to '{}'", path.display());
    }
    Ok(())
}

fn chrono_like_now() -> String {
    // Compact local timestamp; exact strftime not required for parity beyond presence.
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

/// Write a line to every registered mini log file (best-effort).
pub fn write_to_file_handlers(level: &str, message: &str) {
    let Ok(paths) = sinks().lock() else {
        return;
    };
    let line = format!(
        "{} - minisweagent - {level} - {message}\n",
        chrono_like_now()
    );
    for path in paths.iter() {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// Optional tracing layer that mirrors INFO+ events into minisweagent.log files.
pub struct FileHandlerLayer;

impl<S> Layer<S> for FileHandlerLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        if *meta.level() > tracing::Level::INFO {
            return;
        }
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        if let Some(msg) = visitor.message {
            write_to_file_handlers(meta.level().as_str(), &msg);
        }
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: Option<String>,
}

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = Some(format!("{value:?}").trim_matches('"').to_string());
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn creates_minisweagent_log_and_prints_path() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("minisweagent.log");
        add_file_handler(&path, false).unwrap();
        assert!(path.is_file());
        write_to_file_handlers("INFO", "hello from test");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("hello from test"));
        assert!(text.contains("minisweagent"));
    }
}
