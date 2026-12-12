//! Live batch progress (stderr + exit-status YAML), mini `RunBatchProgressManager`.

use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Thread-safe progress tracker for concurrent SWE-bench workers.
pub struct BatchProgress {
    total: usize,
    completed: AtomicUsize,
    start: Instant,
    statuses: Mutex<BTreeMap<String, String>>,
    exit_statuses: Mutex<BTreeMap<String, Vec<String>>>,
    yaml_report_path: Option<PathBuf>,
}

impl BatchProgress {
    pub fn new(total: usize) -> Self {
        Self::with_yaml_report(total, None)
    }

    pub fn with_yaml_report(total: usize, yaml_report_path: Option<PathBuf>) -> Self {
        Self {
            total,
            completed: AtomicUsize::new(0),
            start: Instant::now(),
            statuses: Mutex::new(BTreeMap::new()),
            exit_statuses: Mutex::new(BTreeMap::new()),
            yaml_report_path,
        }
    }

    pub fn on_instance_start(&self, instance_id: &str) {
        if let Ok(mut g) = self.statuses.lock() {
            g.insert(instance_id.to_string(), "starting".into());
        }
        self.render();
    }

    pub fn update_instance_status(&self, instance_id: &str, status: &str) {
        if let Ok(mut g) = self.statuses.lock() {
            g.insert(instance_id.to_string(), status.to_string());
        }
        self.render();
    }

    pub fn on_instance_end(&self, instance_id: &str, exit_status: &str) {
        let _done = self.completed.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.statuses.lock() {
            g.remove(instance_id);
        }
        if let Ok(mut g) = self.exit_statuses.lock() {
            g.entry(exit_status.to_string())
                .or_default()
                .push(instance_id.to_string());
        }
        self.save_yaml_report();
        self.render();
    }

    /// Match mini: `Uncaught {ExceptionType}`.
    pub fn on_uncaught_exception(&self, instance_id: &str, exception_type: &str) {
        self.on_instance_end(instance_id, &format!("Uncaught {exception_type}"));
    }

    pub fn n_completed(&self) -> usize {
        self.completed.load(Ordering::SeqCst)
    }

    pub fn instances_by_exit_status(&self) -> BTreeMap<String, Vec<String>> {
        self.exit_statuses
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn save_yaml_report(&self) {
        let Some(path) = &self.yaml_report_path else {
            return;
        };
        let Ok(g) = self.exit_statuses.lock() else {
            return;
        };
        // mini: instances_by_exit_status dict — use YAML via serde_yaml
        let map: BTreeMap<String, Vec<String>> = g.clone();
        let doc = json!({ "instances_by_exit_status": map });
        // Prefer YAML round-trip matching mini's yaml.dump
        if let Ok(text) = serde_yaml::to_string(&doc) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, text);
        }
    }

    fn render(&self) {
        let done = self.n_completed();
        let elapsed = self.start.elapsed().as_secs();
        let active = self
            .statuses
            .lock()
            .map(|g| {
                g.iter()
                    .take(4)
                    .map(|(id, st)| format!("{id}:{st}"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_default();
        let exits = self
            .exit_statuses
            .lock()
            .map(|g| {
                g.iter()
                    .map(|(k, v)| format!("{k}={}", v.len()))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let pct = if self.total == 0 {
            100
        } else {
            (done * 100) / self.total
        };
        let _ = writeln!(
            std::io::stderr(),
            "[bashcrab swebench] {done}/{} ({pct}%) elapsed={elapsed}s {exits}  {active}",
            self.total
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn writes_exit_status_yaml() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("exit_statuses.yaml");
        let p = BatchProgress::with_yaml_report(2, Some(path.clone()));
        p.on_instance_start("a");
        p.on_instance_end("a", "Submitted");
        p.on_uncaught_exception("b", "IoError");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("instances_by_exit_status"));
        assert!(text.contains("Submitted"));
        assert!(text.contains("Uncaught IoError"));
    }
}
