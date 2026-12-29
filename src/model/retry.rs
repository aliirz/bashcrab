//! Model query retry helpers (mini `utils/retry.py`, G34).

use crate::error::{BashcrabError, Result};
use std::time::Duration;

/// Mini exception classes that abort the retry loop immediately
/// (`LitellmModel.abort_exceptions`) plus Bashcrab config/interrupt errors.
pub fn is_retryable(err: &BashcrabError) -> bool {
    match err {
        BashcrabError::Auth(_) | BashcrabError::Config(_) | BashcrabError::Model(_) => false,
        BashcrabError::Api { class, .. } => !matches!(
            class.as_str(),
            "UnsupportedParamsError"
                | "NotFoundError"
                | "PermissionDeniedError"
                | "ContextWindowExceededError"
                | "AuthenticationError"
                | "OpenRouterAuthenticationError"
                | "RequestyAuthenticationError"
                | "KeyboardInterrupt"
        ),
        // Mini Portkey abort list is only KeyboardInterrupt/TypeError/ValueError;
        // all portkey_ai status/connection errors are retried.
        BashcrabError::PortkeyApi { .. } => true,
        BashcrabError::Other(s) if s == "interrupted" => false,
        BashcrabError::Other(_) => false,
        BashcrabError::Http(_) => true,
        _ => false,
    }
}

/// Mini `utils/retry.py`: retry every failure except `is_retryable`'s abort list,
/// `stop_after_attempt(max_attempts)`, `wait_exponential(multiplier=1, min=4, max=60)`.
pub async fn retry_model_request<T, F, Fut>(
    max_attempts: u32,
    initial_backoff_ms: u64,
    mut attempt_fn: F,
) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let max_attempts = max_attempts.max(1);
    let mut attempt = 0u32;
    loop {
        tokio::select! {
            biased;
            _ = tokio::signal::ctrl_c() => {
                return Err(BashcrabError::Other("interrupted".into()));
            }
            result = attempt_fn() => match result {
                Ok(value) => return Ok(value),
                Err(e) if !is_retryable(&e) => return Err(e),
                Err(e) if attempt + 1 >= max_attempts => return Err(e),
                Err(e) => {
                    attempt += 1;
                    let backoff = backoff_duration(attempt, initial_backoff_ms);
                    // Mini `before_sleep_log`: the log record is exactly this text,
                    // with no tracing timestamp/level prefix and no ANSI styling.
                    let warning = retry_warning_text(&e, backoff);
                    crate::terminal_input::screen::eprint_line(&warning);
                    crate::utils::log::write_to_file_handlers("WARNING", &warning);
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {
                            return Err(BashcrabError::Other("interrupted".into()));
                        }
                        _ = tokio::time::sleep(backoff) => {}
                    }
                }
            }
        }
    }
}

/// Tenacity's `before_sleep_log` message (`sec_format="%.3g"`).
pub fn retry_warning_text(err: &BashcrabError, backoff: Duration) -> String {
    let (class, message) = match err {
        BashcrabError::Api { class, message } => (class.as_str(), message.as_str()),
        BashcrabError::PortkeyApi { class, message } => (class.as_str(), message.as_str()),
        BashcrabError::Http(e) if e.is_timeout() => ("APITimeoutError", "Request timed out."),
        BashcrabError::Http(_) => ("APIConnectionError", "Connection error."),
        other => {
            return format!(
                "Retrying <unknown> in {} seconds as it raised {}: {}.",
                tenacity_secs(backoff),
                other.exception_name(),
                other
            );
        }
    };
    format!(
        "Retrying <unknown> in {} seconds as it raised {class}: {message}.",
        tenacity_secs(backoff)
    )
}

/// Format seconds like Python's `%.3g`, as tenacity does for its warning.
fn tenacity_secs(backoff: Duration) -> String {
    let secs = backoff.as_secs_f64();
    if secs == 0.0 {
        return "0".into();
    }
    let mut text = if secs >= 100.0 {
        format!("{secs:.0}")
    } else if secs >= 10.0 {
        format!("{secs:.1}")
    } else if secs >= 1.0 {
        format!("{secs:.2}")
    } else {
        let decimals = (-secs.log10()).ceil().max(0.0) as usize + 2;
        format!("{secs:.decimals$}")
    };
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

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

    #[test]
    fn tenacity_warning_text_has_exception_class_and_message() {
        let err = BashcrabError::api(
            "BadRequestError",
            "litellm.BadRequestError: OpenAIException - bad model",
        );
        assert_eq!(
            retry_warning_text(&err, Duration::from_secs(8)),
            "Retrying <unknown> in 8 seconds as it raised BadRequestError: litellm.BadRequestError: OpenAIException - bad model."
        );
        assert_eq!(tenacity_secs(Duration::from_millis(20)), "0.02");
        assert_eq!(tenacity_secs(Duration::from_micros(1250)), "0.00125");
        assert_eq!(tenacity_secs(Duration::from_millis(1)), "0.001");
    }
}
