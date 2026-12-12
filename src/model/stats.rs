//! Process-wide model cost / call counters (mini `GlobalModelStats` parity).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Exact mini error prefix; values filled with `${cost:.4f} / {n_calls}`.
pub const GLOBAL_LIMIT_EXCEEDED_PREFIX: &str = "Global cost/call limit exceeded:";

/// Thread-safe global cost and call tracker with optional env-driven limits.
#[derive(Debug)]
pub struct GlobalModelStats {
    cost_bits: AtomicU64,
    n_calls: AtomicU64,
    /// Serialize limit checks with increments (stronger than mini's lock scope).
    lock: Mutex<()>,
    pub cost_limit: f64,
    pub call_limit: u64,
}

impl GlobalModelStats {
    pub fn from_env() -> Self {
        let cost_limit = std::env::var("MSWEA_GLOBAL_COST_LIMIT")
            .or_else(|_| std::env::var("BASHCRAB_GLOBAL_COST_LIMIT"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        let call_limit = std::env::var("MSWEA_GLOBAL_CALL_LIMIT")
            .or_else(|_| std::env::var("BASHCRAB_GLOBAL_CALL_LIMIT"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let silent = std::env::var("MSWEA_SILENT_STARTUP").is_ok()
            || std::env::var("BASHCRAB_SILENT_STARTUP").is_ok();
        if (cost_limit > 0.0 || call_limit > 0) && !silent {
            eprintln!("Global cost/call limit: ${cost_limit:.4} / {call_limit}");
        }
        Self {
            cost_bits: AtomicU64::new(0.0f64.to_bits()),
            n_calls: AtomicU64::new(0),
            lock: Mutex::new(()),
            cost_limit,
            call_limit,
        }
    }

    pub fn cost(&self) -> f64 {
        f64::from_bits(self.cost_bits.load(Ordering::SeqCst))
    }

    pub fn n_calls(&self) -> u64 {
        self.n_calls.load(Ordering::SeqCst)
    }

    /// Reset counters (tests).
    pub fn reset(&self) {
        let _g = self.lock.lock().unwrap();
        self.cost_bits.store(0.0f64.to_bits(), Ordering::SeqCst);
        self.n_calls.store(0, Ordering::SeqCst);
    }

    /// Add cost for one model call. Returns Err with the exact mini error string when limits trip.
    pub fn add(&self, cost: f64) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let new_cost = self.cost() + cost;
        let new_calls = self.n_calls() + 1;
        self.cost_bits.store(new_cost.to_bits(), Ordering::SeqCst);
        self.n_calls.store(new_calls, Ordering::SeqCst);
        // Match mini: `0 < limit < cost` and `0 < call_limit < n_calls + 1` after increment
        // (i.e. trip when n_calls >= call_limit).
        if (self.cost_limit > 0.0 && new_cost > self.cost_limit)
            || (self.call_limit > 0 && new_calls >= self.call_limit)
        {
            // Mini formats as `$X.XXXX / N` where N is `_n_calls` after increment.
            return Err(format!(
                "{GLOBAL_LIMIT_EXCEEDED_PREFIX} ${new_cost:.4} / {new_calls}"
            ));
        }
        // Mini's check is `call_limit < _n_calls + 1` AFTER increment, which is
        // `_n_calls >= call_limit`. Also cost: `cost_limit < _cost`. Done above.
        Ok(())
    }
}

static GLOBAL: OnceLock<GlobalModelStats> = OnceLock::new();

/// Process-wide singleton (lazy; reads env on first access).
pub fn global_model_stats() -> &'static GlobalModelStats {
    GLOBAL.get_or_init(GlobalModelStats::from_env)
}

/// Test helper: replace limits by constructing a fresh instance (not the singleton).
#[cfg(test)]
pub fn stats_with_limits(cost_limit: f64, call_limit: u64) -> GlobalModelStats {
    GlobalModelStats {
        cost_bits: AtomicU64::new(0.0f64.to_bits()),
        n_calls: AtomicU64::new(0),
        lock: Mutex::new(()),
        cost_limit,
        call_limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn error_message_exact_format() {
        let s = stats_with_limits(1.0, 0);
        assert!(s.add(0.5).is_ok());
        let err = s.add(0.6).unwrap_err();
        assert!(err.starts_with(GLOBAL_LIMIT_EXCEEDED_PREFIX), "got {err}");
        assert!(err.contains("$1.1000"), "got {err}");
        assert!(err.ends_with(" / 2"), "got {err}");
    }

    #[test]
    fn call_limit_trips() {
        let s = stats_with_limits(0.0, 2);
        assert!(s.add(0.0).is_ok());
        let err = s.add(0.0).unwrap_err();
        assert_eq!(err, "Global cost/call limit exceeded: $0.0000 / 2");
    }

    #[test]
    fn concurrent_adds_are_consistent() {
        let s = Arc::new(stats_with_limits(0.0, 0));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let s = Arc::clone(&s);
            handles.push(thread::spawn(move || {
                for _ in 0..100 {
                    s.add(0.01).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(s.n_calls(), 800);
        let expected = 8.0; // 800 * 0.01
        assert!((s.cost() - expected).abs() < 1e-9, "cost={}", s.cost());
    }
}
