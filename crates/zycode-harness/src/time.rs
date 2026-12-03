//! ISO times as `pi-python` writes them: UTC, milliseconds, `Z`.

use chrono::{DateTime, SecondsFormat, Utc};

pub fn iso_now() -> String {
    iso_of(Utc::now())
}

pub fn iso_of(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Milliseconds since the epoch of an ISO time; 0 when it cannot be read.
pub fn iso_to_ms(timestamp: &str) -> i64 {
    DateTime::parse_from_rfc3339(timestamp)
        .map(|t| t.timestamp_millis())
        .unwrap_or(0)
}

/// The time as a file name part: `2026-12-03T04:55:53.265Z` → `20261203T045553265Z`.
pub fn filename_timestamp(timestamp: &str) -> String {
    timestamp.replace([':', '-', '.', '+'], "")
}
