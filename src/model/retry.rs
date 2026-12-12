//! Model query retry helpers (mini `utils/retry.py`, G34).

use std::time::Duration;

/// `MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT` (default 10).
pub fn retry_stop_after_attempt(config_default: u32) -> u32 {
    std::env::var("MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(config_default)
}

/// Tenacity `wait_exponential(multiplier=1, min=4, max=60)` in seconds.
///
/// `attempt_number` is 1-based (first retry after first failure → 1).
pub fn wait_exponential_secs(attempt_number: u32) -> u64 {
    let exp = 1u64
        .checked_shl(attempt_number.saturating_sub(1).min(20))
        .unwrap_or(u64::MAX);
    exp.clamp(4, 60)
}

/// Backoff duration for retries.
///
/// When `initial_backoff_ms` is the production default (≥500), use mini's 4s–60s
/// exponential. Tests may pass a lower value for fast retries.
pub fn backoff_duration(attempt_number: u32, initial_backoff_ms: u64) -> Duration {
    if initial_backoff_ms >= 500 {
        Duration::from_secs(wait_exponential_secs(attempt_number))
    } else {
        let ms = initial_backoff_ms
            .saturating_mul(1u64 << (attempt_number.saturating_sub(1).min(5)))
            .min(60_000)
            .max(initial_backoff_ms);
        Duration::from_millis(ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_matches_tenacity_floor() {
        assert_eq!(wait_exponential_secs(1), 4);
        assert_eq!(wait_exponential_secs(2), 4);
        assert_eq!(wait_exponential_secs(3), 4);
        assert_eq!(wait_exponential_secs(4), 8);
        assert_eq!(wait_exponential_secs(5), 16);
        assert_eq!(wait_exponential_secs(6), 32);
        assert_eq!(wait_exponential_secs(7), 60);
        assert_eq!(wait_exponential_secs(10), 60);
    }

    #[test]
    fn test_fast_backoff_honours_low_initial() {
        let d = backoff_duration(1, 20);
        assert_eq!(d, Duration::from_millis(20));
        let d2 = backoff_duration(2, 20);
        assert_eq!(d2, Duration::from_millis(40));
    }

    #[test]
    fn production_backoff_uses_seconds() {
        assert_eq!(backoff_duration(1, 500), Duration::from_secs(4));
        assert_eq!(backoff_duration(4, 500), Duration::from_secs(8));
    }
}
