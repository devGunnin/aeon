use std::path::Path;

use serde_json::json;

use super::sources::{agy_windows, claude_windows, codex_windows, parse_time};
use super::*;

fn window(label: &str, used: f64, resets_in: i64, window_secs: i64, now: i64) -> Window {
    Window { label: label.into(), used, resets_at: Some(now + resets_in), window_secs }
}

fn memory_store() -> Store {
    Store::open(Path::new(":memory:")).unwrap()
}

#[test]
fn parses_rfc3339_times() {
    assert_eq!(parse_time("1970-01-01T00:00:00Z").unwrap(), 0);
    assert_eq!(parse_time("2026-12-14T11:27:09Z").unwrap(), 1_797_247_629);
    assert_eq!(parse_time("2026-12-16T06:00:00.274207+00:00").unwrap(), 1_797_400_800);
    assert_eq!(parse_time("2026-12-16T08:00:00+02:00").unwrap(), 1_797_400_800);
    assert!(parse_time("2026-13-01T00:00:00Z").is_err());
    assert!(parse_time("yesterday").is_err());
    assert!(parse_time("2026-12-1é00:00:00Z").is_err(), "non-ASCII is refused, not a panic");
}

#[test]
fn reads_claude_windows() {
    let body = json!({
        "five_hour": null,
        "seven_day": { "utilization": 88.7, "resets_at": "2026-12-16T06:00:00.274207+00:00" },
    });
    let windows = claude_windows(&body).unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(
        (windows[0].label.as_str(), windows[0].used, windows[0].resets_at),
        ("5h", 0.0, None)
    );
    assert_eq!(windows[1].used, 88.7);
    assert_eq!(windows[1].resets_at, Some(1_797_400_800));
    assert_eq!(windows[1].window_secs, 7 * 86_400);
    assert!(claude_windows(&json!({ "error": "nope" })).is_err());
}

#[test]
fn reads_codex_windows() {
    let body = json!({ "plan_type": "pro", "rate_limit": {
        "primary_window": { "used_percent": 12, "limit_window_seconds": 18000, "reset_at": 100 },
        "secondary_window": { "used_percent": 77, "limit_window_seconds": 604800, "reset_at": 900 },
    }});
    let windows = codex_windows(&body).unwrap();
    let labels: Vec<_> = windows.iter().map(|w| (w.label.as_str(), w.used, w.resets_at)).collect();
    assert_eq!(labels, [("5h", 12.0, Some(100)), ("weekly", 77.0, Some(900))]);
    let weekly_only = json!({ "rate_limit": { "primary_window": {
        "used_percent": 5, "limit_window_seconds": 604800, "reset_at": 1 }, "secondary_window": null }});
    assert_eq!(codex_windows(&weekly_only).unwrap().len(), 1);
    assert!(codex_windows(&json!({ "detail": "Unauthorized" })).is_err());
}

#[test]
fn reads_agy_groups() {
    let body = json!({ "status": "SUCCESS", "command": { "data": { "groups": [
        { "name": "Gemini Models", "buckets": [
            { "window": "weekly", "remaining_fraction": 0.25, "reset_time": "1970-01-02T00:00:00Z" },
            { "window": "5h", "remaining_fraction": 1 },
        ]},
    ]}}});
    let windows = agy_windows(&body).unwrap();
    assert_eq!(windows[0].label, "Gemini weekly");
    assert_eq!(
        (windows[0].used, windows[0].resets_at, windows[0].window_secs),
        (75.0, Some(86_400), 604_800)
    );
    assert_eq!((windows[1].label.as_str(), windows[1].used), ("Gemini 5h", 0.0));
    assert!(agy_windows(&json!({ "status": "ERROR", "response": "signed out" })).is_err());
}

#[test]
fn projects_the_pace_to_the_reset() {
    let now = 1_000_000;
    // Halfway through a 5h window at 30%: on pace for 60%.
    let half = pace(&window("5h", 30.0, 9000, 18_000, now), now).unwrap();
    assert!((half.projected - 60.0).abs() < 1e-9);
    assert_eq!(half.runs_out_at, None);
    // Halfway at 80%: runs out at 62.5% of the window, 2250s from now.
    let fast = pace(&window("5h", 80.0, 9000, 18_000, now), now).unwrap();
    assert_eq!(fast.runs_out_at, Some(now + 2250));
    assert_eq!(pace(&window("5h", 100.0, 60, 18_000, now), now).unwrap().runs_out_at, Some(now));
    // Too early, idle, or without a reset time: no call.
    assert_eq!(pace(&window("5h", 10.0, 17_900, 18_000, now), now), None);
    assert_eq!(pace(&window("5h", 0.0, 9000, 18_000, now), now), None);
    assert_eq!(pace(&Window { resets_at: None, ..window("5h", 50.0, 0, 18_000, now) }, now), None);
}

#[test]
fn colors_by_pace_and_share_left() {
    let now = 1_000_000;
    let status = |used, resets_in| {
        let limit = window("5h", used, resets_in, 18_000, now);
        verdict(&limit, now, pace(&limit, now))
    };
    assert_eq!(status(0.0, 9000), (Status::Unknown, "No usage yet".into()));
    assert_eq!(
        status(30.0, 9000),
        (Status::OnPace, "On pace · resets in 2h 30m · ends near 60%".into())
    );
    // Half the window gone at 80%: 100% comes 2250s from now, 6750s before the reset.
    let risk = "At risk · resets in 2h 30m · at this pace, runs out ~1h 52m before reset";
    assert_eq!(status(80.0, 9000), (Status::AtRisk, risk.into()));
    assert_eq!(status(92.0, 600).0, Status::NearlyOut);
    assert_eq!(status(100.0, 600), (Status::Out, "Out · resets in 10m".into()));
    assert_eq!(status(90.0, 9000).0, Status::NearlyOut);
    assert_eq!(status(90.0, 17_900).0, Status::NearlyOut);
    assert_eq!(status(8.0, 17_101).0, Status::Unknown);
    assert_eq!(status(8.0, 17_100).0, Status::AtRisk);
    assert_eq!(status((1.0 - 0.95) * 100.0, 17_100).0, Status::OnPace);
    assert_eq!(status(50.0, 9000).0, Status::OnPace);
    assert!(status(50.0, 9001).1.contains("~2s before reset"));
    assert_eq!(bar(0.0), "░".repeat(20));
    assert_eq!(bar(1.0), format!("█{}", "░".repeat(19)));
    assert_eq!(bar(120.0), "█".repeat(20));
}

#[test]
fn records_latest_per_provider_and_drops_old_checks() {
    let store = memory_store();
    let now = now();
    let report = |provider: &str, used: f64| Report {
        provider: provider.into(),
        plan: None,
        windows: vec![window("weekly", used, 86_400, 604_800, now)],
        error: None,
    };
    store.record_usage(now - 40 * 86_400, &[report("claude", 1.0)]).unwrap();
    store.record_usage(now - 120, &[report("claude", 10.0), report("codex", 20.0)]).unwrap();
    store.record_usage(now - 60, &[report("claude", 12.0)]).unwrap();
    let (at, reports) = store.latest_usage().unwrap().unwrap();
    assert_eq!(at, now - 120, "the oldest of the latest reports dates the check");
    let used: Vec<_> = reports.iter().map(|r| (r.provider.as_str(), r.windows[0].used)).collect();
    assert_eq!(used, [("claude", 12.0), ("codex", 20.0)]);
    let rows = store.usage_since(0).unwrap();
    assert_eq!(rows.len(), 3, "the 40-day-old check is pruned");
    assert!(store.record_usage(now, &[report("gemini", 1.0)]).is_err());
}

#[test]
fn history_keeps_each_hours_peak() {
    let hour = 1_797_000_000 - 1_797_000_000 % HOUR;
    let report = |used: f64| Report {
        provider: "codex".into(),
        plan: None,
        windows: vec![Window { label: "weekly".into(), used, resets_at: None, window_secs: 0 }],
        error: None,
    };
    let rows = [(hour + 10, report(5.0)), (hour + 900, report(7.0)), (hour + HOUR, report(6.0))];
    let series = hourly(&rows);
    assert_eq!(series.len(), 1);
    assert_eq!(series[0]["points"], json!([[hour, 7.0], [hour + HOUR, 6.0]]));
}

#[test]
fn usage_text_shows_windows_pace_and_unavailable_providers() {
    let store = memory_store();
    assert_eq!(text(&store).unwrap(), "No subscription usage checked yet.");
    let now = 1_000_000;
    let claude = Report {
        provider: "claude".into(),
        plan: Some("max".into()),
        windows: vec![
            window("5h", 0.0, 18_000, 18_000, now),
            window("weekly", 94.0, 86_400, 7 * 86_400, now),
        ],
        error: None,
    };
    let codex = Report {
        provider: "codex".into(),
        plan: Some("pro".into()),
        windows: vec![
            window("5h", 80.0, 9000, 18_000, now),
            window("weekly", 30.0, 4 * 86_400, 7 * 86_400, now),
        ],
        error: None,
    };
    let agy = Report {
        provider: "agy".into(),
        plan: None,
        windows: vec![],
        error: Some("agy is not installed".into()),
    };
    let reports = [claude, codex, agy];
    let sample = include_str!("../../tests/usage-reply.txt").trim_end();
    assert_eq!(reply(&reports, now, now), sample);
    assert!(reply(&reports, now - 120, now).starts_with("Subscription usage, checked 2m ago."));
}
