//! Ctrl-C / interrupt counting (mini interactive KeyboardInterrupt parity).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;

static CTRL_C_COUNT: AtomicU32 = AtomicU32::new(0);
static INSTALL: Once = Once::new();

/// Install a process-wide Ctrl-C handler (idempotent).
pub fn install_ctrl_c_handler() {
    INSTALL.call_once(|| {
        let _ = ctrlc::set_handler(|| {
            CTRL_C_COUNT.fetch_add(1, Ordering::SeqCst);
        });
    });
}

pub fn ctrl_c_count() -> u32 {
    CTRL_C_COUNT.load(Ordering::SeqCst)
}

pub fn take_ctrl_c_delta(last_seen: &mut u32) -> u32 {
    let now = ctrl_c_count();
    let delta = now.saturating_sub(*last_seen);
    *last_seen = now;
    delta
}

#[cfg(test)]
#[allow(dead_code)]
pub fn reset_ctrl_c_for_tests() {
    CTRL_C_COUNT.store(0, Ordering::SeqCst);
}
