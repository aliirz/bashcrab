//! Simple live batch progress (stderr), mini `RunBatchProgressManager` spirit.

use std::collections::BTreeMap;
use std::io::Write;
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
}

impl BatchProgress {
    pub fn new(total: usize) -> Self {
        Self {
            total,
            completed: AtomicUsize::new(0),
            start: Instant::now(),
            statuses: Mutex::new(BTreeMap::new()),
            exit_statuses: Mutex::new(BTreeMap::new()),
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
        let done = self.completed.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.statuses.lock() {
            g.remove(instance_id);
        }
        if let Ok(mut g) = self.exit_statuses.lock() {
            g.entry(exit_status.to_string())
                .or_default()
                .push(instance_id.to_string());
        }
        let _ = done;
        self.render();
    }

    pub fn on_uncaught_exception(&self, instance_id: &str, err: &str) {
        self.on_instance_end(instance_id, &format!("Uncaught:{err}"));
    }

    pub fn n_completed(&self) -> usize {
        self.completed.load(Ordering::SeqCst)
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
