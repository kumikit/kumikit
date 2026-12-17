//! `kumikit.usage`: bundled core plugin for the `kumikit.usage@1` contract (ADR 0052 §9).
//!
//! - Keeps migrated `provider_limits` rows visible as retained values on
//!   `contract:kumikit.usage@1/limits`.
//! - Serves `kumikit.usage@1/refresh { provider }`: coalesces repeated refreshes within
//!   60 seconds, otherwise calls `plugins.call(provider, "kumikit.usage@1", "read-limits", "{}")`,
//!   validates and tidies the snapshot, publishes it retained on `contract:kumikit.usage@1/limits`,
//!   and returns it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use kumikit_plugin::contracts::usage::{
    CONTRACT, LIMITS_TOPIC, Limits, METHOD_READ_LIMITS, METHOD_REFRESH, RefreshParams, Snapshot,
    sanitize_limits,
};
use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, bus, plugins};

/// Refreshes within this many seconds of the previous on-demand read return the stored
/// snapshot instead of calling the provider again.
pub const REFRESH_COALESCE_SECS: i64 = 60;

struct UsagePlugin;

/// Cached `(unix_secs, snapshot)` per provider from on-demand refreshes in this instance.
static LAST_REFRESH: Mutex<Option<HashMap<String, (i64, Snapshot)>>> = Mutex::new(None);

fn with_cache<T>(f: impl FnOnce(&mut HashMap<String, (i64, Snapshot)>) -> T) -> T {
    let mut guard = LAST_REFRESH.lock().unwrap_or_else(|p| p.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Formats UTC unix seconds as RFC 3339 (`YYYY-MM-DDTHH:MM:SS.000Z`).
pub fn format_rfc3339_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    let hour = secs / 3600;
    let minute = (secs % 3600) / 60;
    let second = secs % 60;
    // Howard Hinnant's civil_from_days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.000Z")
}

/// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS[.fff]Z`) into unix seconds.
pub fn parse_rfc3339_utc(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y: i64 = ts.get(0..4)?.parse().ok()?;
    let m: i64 = ts.get(5..7)?.parse().ok()?;
    let d: i64 = ts.get(8..10)?.parse().ok()?;
    let hh: i64 = ts.get(11..13)?.parse().ok()?;
    let mm: i64 = ts.get(14..16)?.parse().ok()?;
    let ss: i64 = ts.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    // Offset at the end (`Z` or `±HH:MM`).
    let mut idx = 19;
    if b.get(idx) == Some(&b'.') {
        idx += 1;
        while b.get(idx).is_some_and(u8::is_ascii_digit) {
            idx += 1;
        }
    }
    let tz = ts.get(idx..)?;
    let offset_secs: i64 = if tz == "Z" || tz == "z" {
        0
    } else if tz.len() == 6 && tz.as_bytes()[3] == b':' {
        let sign = match tz.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let th: i64 = tz.get(1..3)?.parse().ok()?;
        let tm: i64 = tz.get(4..6)?.parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset_secs)
}

/// Whether a previous refresh at `last_secs` is still fresh enough at `now_secs` to coalesce.
pub fn should_coalesce(last_secs: i64, now_secs: i64) -> bool {
    now_secs >= last_secs && (now_secs - last_secs) < REFRESH_COALESCE_SECS
}

/// Picks the newest retained snapshot for `provider` from `items`, preferring `observed`
/// and falling back to the host-stamped `time`.
pub fn newest_retained_for(
    provider: &str,
    items: &[bus::Retained],
) -> Option<(Option<i64>, Snapshot)> {
    let mut best: Option<(Option<i64>, Snapshot)> = None;
    for r in items {
        let Ok(mut snap) = serde_json::from_str::<Snapshot>(&r.data) else {
            continue;
        };
        if snap.provider != provider {
            continue;
        }
        if snap.observed.is_none() && !r.time.is_empty() {
            snap.observed = Some(r.time.clone());
        }
        let ts = snap
            .observed
            .as_deref()
            .and_then(parse_rfc3339_utc)
            .or_else(|| parse_rfc3339_utc(&r.time));
        let replace = match &best {
            None => true,
            Some((best_ts, _)) => match (best_ts, ts) {
                (None, Some(_)) => true,
                (Some(a), Some(b)) => b > *a,
                _ => false,
            },
        };
        if replace {
            best = Some((ts, snap));
        }
    }
    best
}

fn handle_refresh(params: &str) -> Result<String, Error> {
    let p: RefreshParams = serde_json::from_str(params)
        .map_err(|e| Error::new(ErrorCode::InvalidArgument, format!("invalid params: {e}")))?;
    if p.provider.trim().is_empty() {
        return Err(Error::new(
            ErrorCode::InvalidArgument,
            "provider must not be empty",
        ));
    }
    let now = now_unix_secs();

    // 1. Coalesce against our own last refresh within 60 s.
    if let Some(cached) = with_cache(|m| {
        m.get(&p.provider)
            .filter(|(ts, _)| should_coalesce(*ts, now))
            .map(|(_, s)| s.clone())
    }) {
        return serde_json::to_string(&cached)
            .map_err(|e| Error::new(ErrorCode::Internal, e.to_string()));
    }

    // 2. Also check retained store in case this instance was idle-unloaded within 60 s.
    if let Ok(retained) = bus::current(LIMITS_TOPIC, None)
        && let Some((Some(ts), snap)) = newest_retained_for(&p.provider, &retained)
        && should_coalesce(ts, now)
    {
        with_cache(|m| {
            m.insert(p.provider.clone(), (ts, snap.clone()));
        });
        return serde_json::to_string(&snap)
            .map_err(|e| Error::new(ErrorCode::Internal, e.to_string()));
    }

    // 3. Call the provider's `kumikit.usage@1/read-limits` contract method.
    let raw = plugins::call(&p.provider, CONTRACT, METHOD_READ_LIMITS, "{}")?;
    let parsed: Option<Limits> = serde_json::from_str(&raw).map_err(|e| {
        Error::new(
            ErrorCode::Internal,
            format!("provider returned invalid limits JSON: {e}"),
        )
    })?;
    let limits = parsed
        .map(sanitize_limits)
        .transpose()
        .map_err(|e| Error::new(ErrorCode::InvalidArgument, e))?;

    let observed_now = now_unix_secs();
    let snapshot = Snapshot {
        provider: p.provider.clone(),
        limits,
        observed: Some(format_rfc3339_utc(observed_now)),
    };
    let data = serde_json::to_string(&snapshot)
        .map_err(|e| Error::new(ErrorCode::Internal, e.to_string()))?;

    bus::publish(&bus::Message {
        topic: LIMITS_TOPIC.into(),
        scope: None,
        kind: "limits".into(),
        key: Some(p.provider.clone()),
        data: data.clone(),
    })?;

    with_cache(|m| {
        m.insert(p.provider, (observed_now, snapshot));
    });
    Ok(data)
}

impl Plugin for UsagePlugin {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {
        with_cache(HashMap::clear);
    }

    fn handle(method: String, params: String, _ctx: CallContext) -> Result<String, Error> {
        let refresh_method = format!("{CONTRACT}/{METHOD_REFRESH}");
        if method == refresh_method {
            handle_refresh(&params)
        } else {
            Err(Error::new(
                ErrorCode::NotFound,
                format!("no method {method}"),
            ))
        }
    }
}

kumikit_plugin::export_plugin!(UsagePlugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_round_trips_and_coalesce_window_holds() {
        let ts = "2026-11-15T15:30:45.000Z";
        let secs = parse_rfc3339_utc(ts).unwrap();
        assert_eq!(format_rfc3339_utc(secs), ts);

        assert!(should_coalesce(secs, secs));
        assert!(should_coalesce(secs, secs + 59));
        assert!(!should_coalesce(secs, secs + 60));
        assert!(!should_coalesce(secs, secs - 1));
    }

    #[test]
    fn newest_retained_picks_latest_snapshot_across_publishers() {
        let items = vec![
            bus::Retained {
                publisher: "kumikit.usage".into(),
                key: "kumikit.usage/acme.a/a".into(),
                kind: "limits".into(),
                data: r#"{"provider":"acme.a/a","observed":"2026-11-15T10:00:00.000Z","limits":{"windows":[]}}"#.into(),
                time: "2026-11-15T10:00:00.000Z".into(),
            },
            bus::Retained {
                publisher: "acme.a".into(),
                key: "acme.a/acme.a/a".into(),
                kind: "limits".into(),
                data: r#"{"provider":"acme.a/a","observed":"2026-11-15T10:05:00.000Z","limits":{"plan":"Pro","windows":[]}}"#.into(),
                time: "2026-11-15T10:05:00.000Z".into(),
            },
        ];
        let (_, best) = newest_retained_for("acme.a/a", &items).unwrap();
        assert_eq!(best.limits.unwrap().plan.as_deref(), Some("Pro"));
    }
}
