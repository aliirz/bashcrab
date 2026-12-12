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
    total_cost: Mutex<f64>,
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
            total_cost: Mutex::new(0.0),
        }
    }

    pub fn on_instance_start(&self, instance_id: &str) {
        if let Ok(mut g) = self.statuses.lock() {
            g.insert(instance_id.to_string(), "Task initialized".into());
        }
        self.render();
    }

    pub fn update_instance_status(&self, instance_id: &str, status: &str) {
        if let Ok(mut g) = self.statuses.lock() {
            g.insert(instance_id.to_string(), shorten(status, 30));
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

    pub fn add_cost(&self, cost: f64) {
        if let Ok(mut g) = self.total_cost.lock() {
            *g += cost;
        }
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

    fn eta_text(&self) -> String {
        let done = self.n_completed();
        if done == 0 {
            return String::new();
        }
        let elapsed = self.start.elapsed().as_secs_f64();
        let remaining = elapsed / done as f64 * (self.total.saturating_sub(done)) as f64;
        let secs = remaining.max(0.0) as u64;
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        if h > 0 {
            format!("eta: {h}:{m:02}:{s:02}")
        } else {
            format!("eta: {m}:{s:02}")
        }
    }

    fn save_yaml_report(&self) {
        let Some(path) = &self.yaml_report_path else {
            return;
        };
        let Ok(g) = self.exit_statuses.lock() else {
            return;
        };
        let map: BTreeMap<String, Vec<String>> = g.clone();
        let doc = json!({ "instances_by_exit_status": map });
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
        let cost = self.total_cost.lock().map(|g| *g).unwrap_or(0.0);
        let eta = self.eta_text();
        let active = self
            .statuses
            .lock()
            .map(|g| {
                g.iter()
                    .take(4)
                    .map(|(id, st)| format!("{}:{st}", shorten_left(id, 35)))
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_default();
        // Exit-status table (mini rich Table): status, count, most recent ids
        let exits = self
            .exit_statuses
            .lock()
            .map(|g| {
                let mut rows: Vec<_> = g.iter().collect();
                rows.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
                rows.iter()
                    .map(|(k, v)| {
                        let recent =
                            shorten(&v.iter().rev().cloned().collect::<Vec<_>>().join(", "), 55);
                        format!("{k}={} [{recent}]", v.len())
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default();
        let pct = (done * 100).checked_div(self.total.max(1)).unwrap_or(100);
        // Rich-like overall line: Overall Progress ($cost) bar MofN eta
        let _ = writeln!(
            std::io::stderr(),
            "[bashcrab swebench] Overall Progress (${cost:.2}) {done}/{} ({pct}%) elapsed={elapsed}s {eta}",
            self.total
        );
        if !exits.is_empty() {
            let _ = writeln!(std::io::stderr(), "  exits: {exits}");
        }
        if !active.is_empty() {
            let _ = writeln!(std::io::stderr(), "  active: {active}");
        }
    }
}

fn shorten(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        return s.to_string();
    }
    if max_len <= 3 {
        return s[..max_len].to_string();
    }
    format!("{}...", &s[..max_len - 3])
}

fn shorten_left(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        return s.to_string();
    }
    if max_len <= 3 {
        return s[s.len().saturating_sub(max_len)..].to_string();
    }
    format!("...{}", &s[s.len() - (max_len - 3)..])
}

/// Batch query progress uses the same UiSink events as the interactive frontend.
pub struct ProgressUi {
    pub progress: std::sync::Arc<BatchProgress>,
    pub instance_id: String,
}

#[async_trait::async_trait]
impl crate::agent::UiSink for ProgressUi {
    fn on_event(&mut self, _: crate::agent::AgentEvent) {}
    fn on_step(&mut self, step: u64, cost: f64) {
        self.progress
            .update_instance_status(&self.instance_id, &step_status(step, cost));
    }
    fn mode(&self) -> crate::agent::InteractiveMode {
        crate::agent::InteractiveMode::Yolo
    }
    async fn confirm_command(
        &mut self,
        _: &str,
        _: &str,
        _: &crate::agent::RiskAssessment,
    ) -> crate::agent::ConfirmDecision {
        crate::agent::ConfirmDecision::Run
    }
    async fn on_limits_exceeded(
        &mut self,
        _: u64,
        _: u32,
        _: f64,
        _: f64,
    ) -> crate::agent::LimitDecision {
        crate::agent::LimitDecision::Stop
    }
    async fn on_agent_wants_to_finish(&mut self, _: &str) -> crate::agent::ConfirmDecision {
        crate::agent::ConfirmDecision::Run
    }
}

pub fn step_status(step: u64, cost: f64) -> String {
    format!("Step {step:3} (${cost:.2})")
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

    #[test]
    fn eta_empty_until_progress() {
        let p = BatchProgress::new(10);
        assert!(p.eta_text().is_empty());
        p.on_instance_end("x", "Submitted");
        assert!(p.eta_text().starts_with("eta:"));
    }
}
