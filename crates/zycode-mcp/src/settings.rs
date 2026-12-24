//! The limits of the MCP client (`settings.py`).
//!
//! Two of them can be changed with an environment variable (there is no configuration file, as
//! Phase 6 decided). The others are constants of the code.

use std::time::Duration;

pub const STARTUP_TIMEOUT_ENV: &str = "PI_MCP_STARTUP_TIMEOUT";
pub const CALL_TIMEOUT_ENV: &str = "PI_MCP_CALL_TIMEOUT";
pub const EXPOSURE_ENV: &str = "PI_MCP_EXPOSURE";

/// Seconds from the start of a server to the end of its tool list. Then it counts as failed.
pub const DEFAULT_STARTUP_TIMEOUT: f64 = 60.0;
/// Seconds a tool call may take.
pub const DEFAULT_CALL_TIMEOUT: f64 = 120.0;
/// The first turn waits this long for servers that are still starting, then goes on without
/// them.
pub const BARRIER_WAIT: Duration = Duration::from_secs(10);
/// A server gets this long to end by itself when the session closes. Then its task is stopped.
pub const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// Reconnects in a row that tool calls start by themselves, for one server. A call that gets an
/// answer (or `/mcp reconnect`) starts the count again.
pub const MAX_AUTO_RECONNECTS: u32 = 3;
/// How long `/mcp` waits for a server to answer a ping.
pub const PING_TIMEOUT: Duration = Duration::from_secs(3);
/// The text of a tool result is cut at this size (the limit of the built-in `read` tool).
pub const MAX_RESULT_BYTES: usize = zycode_tools::truncate::DEFAULT_MAX_BYTES;
/// A reason in a message to the user has at most this many characters.
pub const REASON_LIMIT: usize = 300;
/// A server log that is larger than this is started over.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub startup_timeout: f64,
    pub call_timeout: f64,
    /// How long the first turn waits for the servers that start (`BARRIER_WAIT`; no variable
    /// sets it: it is here for the tests, as `pi-mcp`'s tests patch the constant).
    pub barrier_wait: Duration,
    /// Tell the servers that this client shows MCP Apps, and keep what their pages need
    /// ([`crate::apps`]). Off unless the agent turns it on.
    pub apps: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            call_timeout: DEFAULT_CALL_TIMEOUT,
            barrier_wait: BARRIER_WAIT,
            apps: false,
        }
    }
}

impl Settings {
    /// The settings from the environment of this process (a bad value is ignored).
    pub fn from_env() -> Self {
        Self::from_vars(zycode_core::env::var)
    }

    /// The settings with `get` as the environment.
    ///
    /// `PI_MCP_EXPOSURE` is read for its warnings only: `pi-rust` has no `codemode` and no
    /// `tool_search`, so an MCP tool is always given to the model directly, as `pi-mcp` does
    /// when neither is active.
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(raw) = get(EXPOSURE_ENV) {
            let value = zycode_safety::pytext::strip(&raw).to_lowercase();
            match value.as_str() {
                "" | "auto" | "direct" => {}
                "deferred" => tracing::warn!(
                    "{EXPOSURE_ENV}=deferred ignored: neither codemode nor tool_search is active; exposing MCP tools directly so they remain reachable"
                ),
                _ => tracing::warn!("{EXPOSURE_ENV} must be auto, direct or deferred; using auto"),
            }
        }
        Self {
            startup_timeout: seconds(&get, STARTUP_TIMEOUT_ENV, DEFAULT_STARTUP_TIMEOUT),
            call_timeout: seconds(&get, CALL_TIMEOUT_ENV, DEFAULT_CALL_TIMEOUT),
            barrier_wait: BARRIER_WAIT,
            apps: false,
        }
    }
}

fn seconds(get: &impl Fn(&str) -> Option<String>, name: &str, default: f64) -> f64 {
    let Some(raw) = get(name) else {
        return default;
    };
    let text = zycode_safety::pytext::strip(&raw);
    if text.is_empty() {
        return default;
    }
    let value = py_float(text).unwrap_or(0.0);
    if !value.is_finite() || value <= 0.0 {
        tracing::warn!(
            "{name} must be a positive number of seconds; using {}",
            format_g(default)
        );
        return default;
    }
    value
}

/// `float(text)` of Python for a stripped text: digits may be grouped with `_`.
fn py_float(text: &str) -> Option<f64> {
    if let Ok(value) = text.parse::<f64>() {
        return Some(value);
    }
    if !text.contains('_') {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let grouped = chars.iter().enumerate().all(|(i, c)| {
        *c != '_'
            || (i > 0
                && i + 1 < chars.len()
                && chars[i - 1].is_ascii_digit()
                && chars[i + 1].is_ascii_digit())
    });
    grouped
        .then(|| text.replace('_', "").parse::<f64>().ok())
        .flatten()
}

/// `format(value, "g")` of Python: six significant digits, no trailing zeros, the exponent
/// form below 1e-4 and from 1e6 on.
pub fn format_g(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if !value.is_finite() {
        return if value.is_nan() {
            "nan".into()
        } else if value > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    // The exponent of the value after rounding to six significant digits.
    let sci = format!("{value:.5e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if !(-4..6).contains(&exp) {
        let mantissa = trim_zeros(mantissa);
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{mantissa}e{sign}{:02}", exp.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    trim_zeros(&format!("{value:.decimals$}")).to_string()
}

fn trim_zeros(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g_is_the_g_of_python() {
        for (value, text) in [
            (60.0, "60"),
            (0.5, "0.5"),
            (120.0, "120"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (123456.0, "123456"),
            (1234567.0, "1.23457e+06"),
            (2.5e10, "2.5e+10"),
            (0.1 + 0.2, "0.3"),
            (99999.95, "99999.9"),
            (999999.5, "1e+06"),
        ] {
            assert_eq!(format_g(value), text, "{value}");
        }
    }

    #[test]
    fn a_bad_value_gives_the_default() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        let s = Settings::from_vars(env(&[
            (STARTUP_TIMEOUT_ENV, " 2.5 "),
            (CALL_TIMEOUT_ENV, "1_0"),
        ]));
        assert_eq!((s.startup_timeout, s.call_timeout), (2.5, 10.0));
        for bad in ["0", "-1", "x", "inf", "nan", "1__0", "_1"] {
            let s = Settings::from_vars(move |name: &str| {
                (name == CALL_TIMEOUT_ENV).then(|| bad.to_string())
            });
            assert_eq!(s.call_timeout, DEFAULT_CALL_TIMEOUT, "{bad}");
        }
    }
}
