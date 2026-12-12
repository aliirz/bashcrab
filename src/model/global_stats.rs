//! Process-wide model cost / call limits (mini `GlobalModelStats`, G18).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Global counters shared by all model instances in the process.
pub struct GlobalModelStats {
    cost_bits: AtomicU64,
    n_calls: AtomicU64,
    cost_limit: f64,
    call_limit: u64,
    /// Serialise limit checks with updates (mirrors mini's threading.Lock).
    lock: Mutex<()>,
}

impl GlobalModelStats {
    fn new() -> Self {
        let cost_limit = std::env::var("MSWEA_GLOBAL_COST_LIMIT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        let call_limit = std::env::var("MSWEA_GLOBAL_CALL_LIMIT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if (cost_limit > 0.0 || call_limit > 0) && std::env::var("MSWEA_SILENT_STARTUP").is_err() {
            eprintln!("Global cost/call limit: ${cost_limit:.4} / {call_limit}");
        }
        Self {
            cost_bits: AtomicU64::new(0.0f64.to_bits()),
            n_calls: AtomicU64::new(0),
            cost_limit,
            call_limit,
            lock: Mutex::new(()),
        }
    }

    /// Add a model call cost; raise if global limits exceeded.
    ///
    /// Semantics match mini: `cost_limit < cost` or `call_limit < n_calls+1`
    /// (checked after incrementing calls, using post-add cost).
    pub fn add(&self, cost: f64) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let prev = f64::from_bits(self.cost_bits.load(Ordering::Relaxed));
        let new_cost = prev + cost;
        self.cost_bits.store(new_cost.to_bits(), Ordering::Relaxed);
        let n = self.n_calls.fetch_add(1, Ordering::Relaxed) + 1;
        if (self.cost_limit > 0.0 && self.cost_limit < new_cost)
            || (self.call_limit > 0 && self.call_limit < n + 1)
        {
            return Err(format!(
                "Global cost/call limit exceeded: ${new_cost:.4} / {n}"
            ));
        }
        Ok(())
    }

    pub fn cost(&self) -> f64 {
        f64::from_bits(self.cost_bits.load(Ordering::Relaxed))
    }

    pub fn n_calls(&self) -> u64 {
        self.n_calls.load(Ordering::Relaxed)
    }

    /// Test helper: reset counters (does not re-read env limits).
    #[cfg(test)]
    pub fn reset_for_test(&self) {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.cost_bits.store(0.0f64.to_bits(), Ordering::Relaxed);
        self.n_calls.store(0, Ordering::Relaxed);
    }
}

static GLOBAL: OnceLock<GlobalModelStats> = OnceLock::new();

pub fn global_model_stats() -> &'static GlobalModelStats {
    GLOBAL.get_or_init(GlobalModelStats::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn concurrent_adds_are_safe() {
        // Use a fresh local instance to avoid env pollution.
        let stats = Arc::new(GlobalModelStats {
            cost_bits: AtomicU64::new(0.0f64.to_bits()),
            n_calls: AtomicU64::new(0),
            cost_limit: 0.0,
            call_limit: 0,
            lock: Mutex::new(()),
        });
        let mut handles = Vec::new();
        for _ in 0..8 {
            let s = Arc::clone(&stats);
            handles.push(thread::spawn(move || {
                for _ in 0..100 {
                    s.add(0.01).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(stats.n_calls(), 800);
        assert!((stats.cost() - 8.0).abs() < 1e-9);
    }

    #[test]
    fn call_limit_exceeded_message() {
        let stats = GlobalModelStats {
            cost_bits: AtomicU64::new(0.0f64.to_bits()),
            n_calls: AtomicU64::new(0),
            cost_limit: 0.0,
            call_limit: 2,
            lock: Mutex::new(()),
        };
        stats.add(0.0).unwrap(); // n=1; check call_limit < 1+1 → 2 < 2 false
        let err = stats.add(0.0).unwrap_err(); // n=2; 2 < 3 → exceed
        assert!(
            err.starts_with("Global cost/call limit exceeded:"),
            "got {err}"
        );
    }
}
