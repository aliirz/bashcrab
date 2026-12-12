//! Ctrl-C / interrupt counting (mini interactive KeyboardInterrupt parity).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;

static CTRL_C_COUNT: AtomicU32 = AtomicU32::new(0);
static INSTALL: Once = Once::new();

/// Install a process-wide Ctrl-C handler (idempotent).
pub fn install_ctrl_c_handler() {
    INSTALL.call_once(|| {
        // Use Tokio's signal registry, shared with model clients. Installing ctrlc's
        // sigaction independently lets whichever library initializes last steal SIGINT.
        let (ready, installed) = std::sync::mpsc::sync_channel(0);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("signal runtime");
            runtime.block_on(async move {
                let mut signal =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                        .expect("SIGINT listener");
                let _ = ready.send(());
                while signal.recv().await.is_some() {
                    CTRL_C_COUNT.fetch_add(1, Ordering::SeqCst);
                }
            });
        });
        let _ = installed.recv();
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

/// Wait for a new interrupt without installing a competing signal handler.
pub async fn wait_for_ctrl_c(seen: u32) {
    while ctrl_c_count() == seen {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Raw-mode frontends receive Ctrl+C as a key event instead of SIGINT.
pub fn record_ctrl_c() {
    CTRL_C_COUNT.fetch_add(1, Ordering::SeqCst);
}
