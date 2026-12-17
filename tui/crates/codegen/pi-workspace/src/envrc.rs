//! The time budget for loading a directory's `.envrc`.
//!
//! The loader itself was part of the old workspace server and is gone. The
//! pager still sizes its session RPC timeout from this budget, so the budget
//! and its `GROK_ENVRC_TIMEOUT_SECS` override stay here.

use std::time::Duration;

const ENVRC_LOAD_TIMEOUT: Duration = Duration::from_secs(10);
const ENVRC_TIMEOUT_ENV: &str = "GROK_ENVRC_TIMEOUT_SECS"; // seconds; 0 disables
const MAX_TIMEOUT: Duration = Duration::from_secs(3600);

/// Loader-side slack over the evaluator deadline (covers a wedged stat).
const JOIN_SLACK: Duration = Duration::from_secs(10);

fn effective_timeout() -> Duration {
    timeout_from(std::env::var(ENVRC_TIMEOUT_ENV).ok().as_deref())
}

/// Total budget callers should allow an in-flight load.
pub fn loader_budget() -> Duration {
    effective_timeout() + JOIN_SLACK
}

fn timeout_from(overriding: Option<&str>) -> Duration {
    let trimmed = overriding.map(str::trim).unwrap_or_default();
    if trimmed.is_empty() {
        return ENVRC_LOAD_TIMEOUT;
    }
    match trimmed.parse::<u64>() {
        Ok(secs) => {
            let capped = Duration::from_secs(secs).min(MAX_TIMEOUT);
            if capped.as_secs() < secs {
                tracing::warn!(secs, "clamping {ENVRC_TIMEOUT_ENV} to one hour");
            }
            capped
        }
        Err(_) => {
            tracing::warn!(value = trimmed, "ignoring unparseable {ENVRC_TIMEOUT_ENV}");
            ENVRC_LOAD_TIMEOUT
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_override_parses_and_clamps() {
        assert_eq!(timeout_from(None), ENVRC_LOAD_TIMEOUT);
        assert_eq!(timeout_from(Some("")), ENVRC_LOAD_TIMEOUT);
        assert_eq!(timeout_from(Some("  ")), ENVRC_LOAD_TIMEOUT);
        assert_eq!(timeout_from(Some(" 3 ")), Duration::from_secs(3));
        assert_eq!(timeout_from(Some("0")), Duration::ZERO);
        assert_eq!(timeout_from(Some("not-a-number")), ENVRC_LOAD_TIMEOUT);
        assert_eq!(timeout_from(Some(&u64::MAX.to_string())), MAX_TIMEOUT);
    }
}
