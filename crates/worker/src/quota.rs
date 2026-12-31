//! Deterministic quota and UTC window helpers.
//!
//! Free-plan allowances are intentionally small constants in the shared protocol crate.
//! The hub counts usage locally and switches a service to its P2P backup at the threshold
//! (80% by default) to keep a 20% safety margin. Windows reset at the next UTC midnight
//! (text) or the first day of the next UTC month (voice).

use blakevoicex_protocol::{
    QuotaLimits, ServiceKind, SwitchReason, TransportMode, TransportPath, UsageRecord,
};

pub const MS_PER_DAY: i64 = 86_400_000;

/// Civil UTC date/time parts derived from Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UtcParts {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

/// Convert Unix milliseconds to a UTC calendar date.
pub fn utc_parts(now_ms: i64) -> UtcParts {
    let days = now_ms.div_euclid(MS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    UtcParts { year, month, day }
}

/// `YYYY-MM-DD` UTC date key for daily usage rows.
pub fn utc_date(now_ms: i64) -> String {
    let p = utc_parts(now_ms);
    format!("{:04}-{:02}-{:02}", p.year, p.month, p.day)
}

/// `YYYY-MM` UTC month key for monthly aggregates.
pub fn utc_month(now_ms: i64) -> String {
    let p = utc_parts(now_ms);
    format!("{:04}-{:02}", p.year, p.month)
}

/// Unix ms of the next UTC midnight strictly after `now_ms`.
pub fn next_utc_midnight_ms(now_ms: i64) -> i64 {
    (now_ms.div_euclid(MS_PER_DAY) + 1) * MS_PER_DAY
}

/// Unix ms of the first instant of the next UTC month after `now_ms`.
pub fn next_month_start_ms(now_ms: i64) -> i64 {
    let p = utc_parts(now_ms);
    let (y, m) = if p.month == 12 {
        (p.year + 1, 1)
    } else {
        (p.year, p.month + 1)
    };
    days_from_civil(y, m, 1) * MS_PER_DAY
}

/// True when `used` has reached `percent`% of `limit`.
pub fn reached_threshold(used: u64, limit: u64, percent: u64) -> bool {
    if limit == 0 {
        return false;
    }
    (used as u128) * 100 >= (limit as u128) * (percent as u128)
}

/// Result of evaluating one day's usage plus the current month's voice totals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageEvaluation {
    pub text_switch: bool,
    pub voice_switch: bool,
    pub text_detail: Option<String>,
    pub voice_detail: Option<String>,
}

/// Sum voice seconds and download bytes for one `YYYY-MM` month.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonthlyTotals {
    pub voice_seconds: u64,
    pub download_bytes: u64,
}

pub fn monthly_totals(rows: &[UsageRecord], month: &str) -> MonthlyTotals {
    let mut totals = MonthlyTotals::default();
    for row in rows {
        if row.date.starts_with(month) {
            totals.voice_seconds = totals.voice_seconds.saturating_add(row.voice_seconds);
            totals.download_bytes = totals.download_bytes.saturating_add(row.download_bytes);
        }
    }
    totals
}

/// Evaluate whether text and/or voice have reached the switch threshold.
pub fn evaluate_usage(
    today: &UsageRecord,
    month_voice_seconds: u64,
    month_download_bytes: u64,
    limits: &QuotaLimits,
) -> UsageEvaluation {
    let pct = limits.switch_threshold_percent;

    let req_hit = reached_threshold(today.requests, limits.daily_requests, pct);
    let write_hit = reached_threshold(today.writes, limits.daily_writes, pct);
    let (text_switch, text_detail) = if req_hit || write_hit {
        let mut parts = Vec::new();
        if req_hit {
            parts.push(format!(
                "daily requests at {} of {}",
                today.requests, limits.daily_requests
            ));
        }
        if write_hit {
            parts.push(format!(
                "daily writes at {} of {}",
                today.writes, limits.daily_writes
            ));
        }
        (
            true,
            Some(format!(
                "Usage reached {}% threshold ({}); switching text to P2P backup",
                pct,
                parts.join(", ")
            )),
        )
    } else {
        (false, None)
    };

    let voice_limit_seconds = limits.monthly_voice_minutes.saturating_mul(60);
    let voice_hit = reached_threshold(month_voice_seconds, voice_limit_seconds, pct);
    let download_hit = reached_threshold(month_download_bytes, limits.monthly_download_bytes, pct);
    let (voice_switch, voice_detail) = if voice_hit || download_hit {
        let mut parts = Vec::new();
        if voice_hit {
            parts.push(format!(
                "monthly voice seconds at {} of {}",
                month_voice_seconds, voice_limit_seconds
            ));
        }
        if download_hit {
            parts.push(format!(
                "monthly download bytes at {} of {}",
                month_download_bytes, limits.monthly_download_bytes
            ));
        }
        (
            true,
            Some(format!(
                "Usage reached {}% threshold ({}); switching voice to P2P backup",
                pct,
                parts.join(", ")
            )),
        )
    } else {
        (false, None)
    };

    UsageEvaluation {
        text_switch,
        voice_switch,
        text_detail,
        voice_detail,
    }
}

/// Reset time for a service's free-plan window.
pub fn next_reset_ms(service: ServiceKind, now_ms: i64) -> i64 {
    match service {
        ServiceKind::Text => next_utc_midnight_ms(now_ms),
        ServiceKind::Voice => next_month_start_ms(now_ms),
    }
}

/// Build the P2P instruction emitted when a quota threshold is crossed.
pub fn p2p_mode(service: ServiceKind, now_ms: i64, detail: Option<String>) -> TransportMode {
    TransportMode {
        service,
        path: TransportPath::P2p,
        until: Some(next_reset_ms(service, now_ms)),
        reason: SwitchReason::UsageThreshold,
        detail,
    }
}

/// Build the restored Cloud instruction emitted after a usage window rolls over.
pub fn restored_cloud_mode(service: ServiceKind) -> TransportMode {
    TransportMode {
        service,
        path: TransportPath::Cloud,
        until: None,
        reason: SwitchReason::Restored,
        detail: Some("Usage window reset; cloud path restored".to_owned()),
    }
}

/// Ensure a decoded transport-mode list always contains both services in a stable order.
pub fn normalize_transport_modes(modes: Vec<TransportMode>) -> Vec<TransportMode> {
    let mut text = None;
    let mut voice = None;
    for mode in modes {
        match mode.service {
            ServiceKind::Text => text = Some(mode),
            ServiceKind::Voice => voice = Some(mode),
        }
    }
    vec![
        text.unwrap_or_else(|| TransportMode::cloud(ServiceKind::Text)),
        voice.unwrap_or_else(|| TransportMode::cloud(ServiceKind::Voice)),
    ]
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m as i64 - 3 } else { m as i64 + 9 };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use blakevoicex_protocol::ServiceKind;

    fn ms(y: i64, m: u32, d: u32, hh: i64, mm: i64, ss: i64) -> i64 {
        days_from_civil(y, m, d) * MS_PER_DAY + hh * 3_600_000 + mm * 60_000 + ss * 1_000
    }

    #[test]
    fn date_windows_are_utc_and_reset_at_boundaries() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(ms(2024, 2, 29, 23, 59, 59)), "2024-02-29");
        assert_eq!(utc_date(ms(2026, 12, 31, 12, 0, 0)), "2026-12-31");
        assert_eq!(utc_month(ms(2026, 12, 31, 12, 0, 0)), "2026-12");
        assert_eq!(
            next_utc_midnight_ms(ms(2026, 12, 31, 23, 59, 59)),
            ms(2027, 1, 1, 0, 0, 0)
        );
        assert_eq!(
            next_utc_midnight_ms(ms(2026, 12, 31, 0, 0, 0)),
            ms(2027, 1, 1, 0, 0, 0)
        );
        assert_eq!(
            next_month_start_ms(ms(2026, 12, 15, 10, 0, 0)),
            ms(2027, 1, 1, 0, 0, 0)
        );
        assert_eq!(
            next_month_start_ms(ms(2024, 2, 29, 10, 0, 0)),
            ms(2024, 3, 1, 0, 0, 0)
        );
    }

    #[test]
    fn threshold_boundaries() {
        assert!(!reached_threshold(79_999, 100_000, 80));
        assert!(reached_threshold(80_000, 100_000, 80));
        assert!(reached_threshold(80_001, 100_000, 80));
        assert!(!reached_threshold(0, 0, 80));
        assert!(reached_threshold(4, 5, 80));
    }

    #[test]
    fn evaluation_flags_services_independently() {
        let limits = QuotaLimits::default();
        let today = UsageRecord {
            date: "2026-12-31".into(),
            requests: 0,
            writes: 0,
            voice_seconds: 0,
            download_bytes: 0,
        };
        let none = evaluate_usage(&today, 0, 0, &limits);
        assert!(!none.text_switch && !none.voice_switch);

        let mut text_hit = today.clone();
        text_hit.requests = limits.daily_requests * 4 / 5;
        let ev = evaluate_usage(&text_hit, 0, 0, &limits);
        assert!(ev.text_switch);
        assert!(!ev.voice_switch);

        let writes_hit = UsageRecord {
            writes: limits.daily_writes * 4 / 5,
            ..today.clone()
        };
        assert!(evaluate_usage(&writes_hit, 0, 0, &limits).text_switch);

        let voice_hit_seconds = limits.monthly_voice_minutes * 60 * 4 / 5;
        let ev = evaluate_usage(&today, voice_hit_seconds, 0, &limits);
        assert!(ev.voice_switch);

        let ev = evaluate_usage(&today, 0, limits.monthly_download_bytes * 4 / 5, &limits);
        assert!(ev.voice_switch);

        let modes = normalize_transport_modes(vec![p2p_mode(
            ServiceKind::Text,
            ms(2026, 12, 31, 12, 0, 0),
            Some("x".into()),
        )]);
        assert_eq!(modes.len(), 2);
        assert!(modes[0].is_backup());
        assert_eq!(modes[0].until, Some(ms(2027, 1, 1, 0, 0, 0)));
        assert!(!modes[1].is_backup());
    }

    #[test]
    fn monthly_totals_only_count_matching_month() {
        let rows = vec![
            UsageRecord {
                date: "2026-12-01".into(),
                requests: 1,
                writes: 1,
                voice_seconds: 30,
                download_bytes: 100,
            },
            UsageRecord {
                date: "2026-12-02".into(),
                requests: 1,
                writes: 1,
                voice_seconds: 20,
                download_bytes: 50,
            },
            UsageRecord {
                date: "2027-01-01".into(),
                requests: 1,
                writes: 1,
                voice_seconds: 999,
                download_bytes: 999,
            },
        ];
        let totals = monthly_totals(&rows, "2026-12");
        assert_eq!(totals.voice_seconds, 50);
        assert_eq!(totals.download_bytes, 150);
    }
}
