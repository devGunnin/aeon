//! Subscription usage per provider (Claude, Codex, agy), read from each provider's own
//! usage source. Nothing here starts or talks to an agent.

mod sources;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::store::{Store, now};
use crate::usage::Usage;

pub(crate) use sources::claude_dir;

pub const PROVIDERS: [&str; 3] = ["claude", "codex", "agy"];
/// A `/usage` or Usage tab request reuses a check this recent instead of asking again:
/// Anthropic rate-limits its usage endpoint.
pub const FRESH_SECS: i64 = 5 * 60;
const KEEP_SECS: i64 = 35 * 86_400;
const HISTORY_SECS: i64 = 31 * 86_400;
const HOUR: i64 = 3600;
/// From this share used, a window shows as nearly out whatever its pace.
const NEARLY_OUT: f64 = 90.0;
const BAR_CELLS: usize = 20;

/// One rate-limit window as the provider reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// "5h", "weekly", or a provider's own group, like "Gemini weekly".
    pub label: String,
    /// Percent of the window used, 0 to 100.
    pub used: f64,
    pub resets_at: Option<i64>,
    /// Length of the window; 0 when the provider does not say.
    pub window_secs: i64,
}

/// What one provider said at one check. `error` says why there are no windows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub provider: String,
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    pub error: Option<String>,
}

/// Where the window ends up at the current pace, from the average rate since it began.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pace {
    pub projected: f64,
    /// Set when the pace reaches 100% before the window resets.
    pub runs_out_at: Option<i64>,
}

pub fn pace(window: &Window, now: i64) -> Option<Pace> {
    let resets_at = window.resets_at?;
    let left = resets_at - now;
    let elapsed = window.window_secs - left;
    // Too early in the window (under 5%) to call a pace.
    if window.window_secs <= 0 || left <= 0 || elapsed * 20 < window.window_secs {
        return None;
    }
    if window.used >= 100.0 {
        return Some(Pace { projected: window.used, runs_out_at: Some(now) });
    }
    if window.used <= 0.0 {
        return None;
    }
    let rate = window.used / elapsed as f64;
    let projected = window.used + rate * left as f64;
    // Subtracting a provider's remaining fraction from one can put an exact tie just over 100%.
    let runs_out_at =
        (projected > 100.0 + 1e-9).then(|| now + ((100.0 - window.used) / rate) as i64);
    assert!(projected >= window.used, "a pace never goes backwards");
    assert!(runs_out_at.is_none_or(|at| at <= resets_at), "running out is before the reset");
    Some(Pace { projected, runs_out_at })
}

/// How a window is doing. At risk: the share used is ahead of the share of the window gone,
/// so the pace runs out before the reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Unknown,
    OnPace,
    AtRisk,
    NearlyOut,
    Out,
}

impl Status {
    fn of(window: &Window, pace: Option<Pace>) -> Status {
        if window.used >= 100.0 {
            return Status::Out;
        }
        if window.used >= NEARLY_OUT {
            return Status::NearlyOut;
        }
        match pace {
            None => Status::Unknown,
            Some(pace) if pace.runs_out_at.is_some() => Status::AtRisk,
            Some(_) => Status::OnPace,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Status::Unknown => "No pace yet",
            Status::OnPace => "On pace",
            Status::AtRisk => "At risk",
            Status::NearlyOut => "Nearly out",
            Status::Out => "Out",
        }
    }
}

/// The window's status and its one-line note, shared by `/usage` and the Usage tab:
/// "At risk · resets in 1d 21h · at this pace, runs out ~1d 6h before reset".
fn verdict(window: &Window, now: i64, pace: Option<Pace>) -> (Status, String) {
    assert!((0.0..=100.0).contains(&window.used));
    assert!(pace.is_none() || window.resets_at.is_some_and(|at| at > now));
    let status = Status::of(window, pace);
    // An idle window's reset time moves with the clock, so it says nothing.
    if window.used <= 0.0 {
        return (status, "No usage yet".into());
    }
    let mut parts = vec![status.words().to_string()];
    if let Some(resets_at) = window.resets_at.filter(|at| *at > now) {
        parts.push(format!("resets in {}", span(resets_at - now)));
    }
    match pace {
        Some(Pace { runs_out_at: Some(at), .. }) if status != Status::Out => {
            let resets_at = window.resets_at.expect("a pace needs the reset time");
            parts.push(format!("at this pace, runs out ~{} before reset", span(resets_at - at)));
        }
        Some(Pace { projected, runs_out_at: None }) => {
            parts.push(format!("ends near {projected:.0}%"));
        }
        _ => {}
    }
    (status, parts.join(" · "))
}

impl Store {
    pub fn record_usage(&self, at: i64, reports: &[Report]) -> Result<()> {
        ensure!(at > 0, "a usage check needs its time");
        ensure!(
            reports.iter().all(|r| PROVIDERS.contains(&r.provider.as_str())),
            "unknown provider"
        );
        self.write(|tx| {
            for report in reports {
                let sql =
                    "INSERT INTO subscription_usage (at, provider, report) VALUES (?1, ?2, ?3)";
                tx.execute(sql, params![at, report.provider, serde_json::to_string(report)?])?;
            }
            tx.execute("DELETE FROM subscription_usage WHERE at < ?1", [at - KEEP_SECS])?;
            Ok(())
        })
    }

    /// The newest report per provider, with the time of the oldest of them.
    pub fn latest_usage(&self) -> Result<Option<(i64, Vec<Report>)>> {
        let sql = "SELECT at, report FROM subscription_usage WHERE id IN
                   (SELECT MAX(id) FROM subscription_usage GROUP BY provider)";
        let rows = self.usage_rows(sql, [])?;
        let Some(oldest) = rows.iter().map(|(at, _)| *at).min() else { return Ok(None) };
        let mut reports: Vec<Report> = rows.into_iter().map(|(_, report)| report).collect();
        reports.sort_by_key(|r| PROVIDERS.iter().position(|p| *p == r.provider));
        Ok(Some((oldest, reports)))
    }

    fn usage_since(&self, since: i64) -> Result<Vec<(i64, Report)>> {
        let sql = "SELECT at, report FROM subscription_usage WHERE at >= ?1 ORDER BY id";
        self.usage_rows(sql, [since])
    }

    fn usage_rows(&self, sql: &str, args: impl rusqlite::Params) -> Result<Vec<(i64, Report)>> {
        self.read(|conn| {
            let mut query = conn.prepare_cached(sql)?;
            let rows = query.query_map(args, |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (at, text) = row?;
                let report = serde_json::from_str(&text).context("unreadable usage record")?;
                out.push((at, report));
            }
            Ok(out)
        })
    }

    /// Keeps one orchestrator turn's own usage; its session lives in memory only.
    pub(crate) fn record_orchestrator_spend(&self, engine: &str, spent: Usage) -> Result<()> {
        ensure!(!engine.is_empty() && spent.tokens >= 0, "invalid orchestrator usage");
        self.write(|tx| {
            let sql = "INSERT INTO orchestrator_spend (at, engine, tokens, cost_usd)
                       VALUES (?1, ?2, ?3, ?4)";
            tx.execute(sql, params![now(), engine, spent.tokens, spent.cost_usd])?;
            Ok(())
        })
    }

    /// Engine-reported cost since `since`: a row per finished item, orchestrator turn and
    /// answer of the setup assistant.
    fn spend_since(&self, since: i64) -> Result<Vec<Value>> {
        self.read(|conn| {
            let sql = "SELECT finished_at AS at, engine, cost_usd, tokens, 'item' FROM items
                       WHERE finished_at >= ?1
                       UNION ALL
                       SELECT at, engine, cost_usd, tokens, 'orchestrator' FROM orchestrator_spend
                       WHERE at >= ?1
                       UNION ALL
                       SELECT at, engine, cost_usd, tokens, 'setup' FROM setup_spend
                       WHERE at >= ?1 ORDER BY at";
            let mut query = conn.prepare_cached(sql)?;
            let rows = query.query_map([since], |row| {
                let (at, engine): (i64, String) = (row.get(0)?, row.get(1)?);
                let (cost, tokens): (Option<f64>, i64) = (row.get(2)?, row.get(3)?);
                let source: String = row.get(4)?;
                Ok(json!({ "at": at, "source": source, "engine": engine, "cost_usd": cost,
                    "tokens": tokens }))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

/// The latest check when it is younger than `max_age` secs, else a new one, recorded.
pub async fn refresh_if_stale(store: &Store, max_age: i64) -> Result<(i64, Vec<Report>)> {
    if let Some((at, reports)) = store.latest_usage()?
        && now() - at < max_age
        && reports.len() == PROVIDERS.len()
    {
        return Ok((at, reports));
    }
    let reports = sources::check_all().await;
    let at = now();
    store.record_usage(at, &reports)?;
    Ok((at, reports))
}

/// Checks every `every` until the daemon stops: the history behind the Usage tab.
pub async fn sample(store: Arc<Store>, every: Duration, mut stopped: watch::Receiver<bool>) {
    assert!(every >= Duration::from_secs(60), "usage sampling is low-frequency");
    let max_age = every.as_secs() as i64 / 2;
    loop {
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return,
            result = refresh_if_stale(&store, max_age) => if let Err(err) = result {
                eprintln!("aeon: could not record subscription usage: {err:#}");
            },
        }
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return,
            _ = tokio::time::sleep(every) => {}
        }
    }
}

/// The `/api/usage` answer: current windows with their pace, hourly history, and spend.
pub fn overview(store: &Store, checked_at: i64, reports: &[Report]) -> Result<Value> {
    let now = now();
    let providers: Vec<Value> = reports
        .iter()
        .map(|report| {
            let windows: Vec<Value> = report.windows.iter().map(|window| {
                let pace = pace(window, now);
                let (status, note) = verdict(window, now, pace);
                json!({
                    "label": window.label, "used": window.used, "resets_at": window.resets_at,
                    "window_secs": window.window_secs, "pace": pace, "status": status, "note": note,
                })
            }).collect();
            json!({ "provider": report.provider, "plan": report.plan,
                "error": report.error, "windows": windows })
        })
        .collect();
    let since = now - HISTORY_SECS;
    Ok(json!({
        "checked_at": checked_at,
        "providers": providers,
        "history": hourly(&store.usage_since(since)?),
        "spend": store.spend_since(since)?,
    }))
}

/// The highest reading per provider, window and hour, oldest first.
fn hourly(rows: &[(i64, Report)]) -> Vec<Value> {
    let mut series: BTreeMap<(&str, &str), BTreeMap<i64, f64>> = BTreeMap::new();
    for (at, report) in rows {
        for window in &report.windows {
            let hours = series.entry((&report.provider, &window.label)).or_default();
            let peak = hours.entry(at - at.rem_euclid(HOUR)).or_insert(window.used);
            *peak = peak.max(window.used);
        }
    }
    let mut series: Vec<_> = series.into_iter().collect();
    // Stable colors in the tab: providers in their fixed order, then windows by name.
    series.sort_by_key(|((provider, _), _)| PROVIDERS.iter().position(|p| p == provider));
    series
        .into_iter()
        .map(|((provider, label), hours)| {
            let points: Vec<(i64, f64)> = hours.into_iter().collect();
            json!({ "provider": provider, "label": label, "points": points })
        })
        .collect()
}

/// The `/usage` chat answer, from the latest recorded check.
pub fn text(store: &Store) -> Result<String> {
    let Some((at, reports)) = store.latest_usage()? else {
        return Ok("No subscription usage checked yet.".into());
    };
    Ok(reply(&reports, at, now()))
}

fn reply(reports: &[Report], checked_at: i64, now: i64) -> String {
    assert!(checked_at > 0, "a recorded check has a timestamp");
    assert!(!reports.is_empty(), "a recorded check has at least one provider");
    let age = now - checked_at;
    let when = if age < 60 { "just now".into() } else { format!("{} ago", span(age)) };
    let mut lines = vec![format!("Subscription usage, checked {when}.")];
    for report in reports {
        lines.push(String::new());
        lines.extend(report_lines(report, now));
    }
    lines.join("\n")
}

fn report_lines(report: &Report, now: i64) -> Vec<String> {
    let name = display_name(&report.provider);
    let title = report.plan.as_ref().map_or(name.to_string(), |plan| format!("{name} · {plan}"));
    if let Some(error) = &report.error {
        return vec![format!("{name}: not available ({error})")];
    }
    let width = report.windows.iter().map(|w| w.label.chars().count()).max().unwrap_or(0);
    let mut lines = vec![title];
    for window in &report.windows {
        let (_, note) = verdict(window, now, pace(window, now));
        let (label, bar) = (&window.label, bar(window.used));
        // Show whole percent used without rounding up across the 90% or 100% threshold.
        let used = if window.used > 0.0 { (window.used + 1e-9).floor().max(1.0) } else { 0.0 };
        lines.push(format!("  {label:<width$}  {bar}  {used:>3}%  {note}"));
    }
    lines
}

/// "██████░░░░░░░░░░░░░░" for 30%: any use shows at least one cell.
fn bar(used: f64) -> String {
    let share = used.clamp(0.0, 100.0) / 100.0;
    let filled = ((share * BAR_CELLS as f64).round() as usize).max(usize::from(used > 0.0));
    assert!(filled <= BAR_CELLS, "a bar never overflows");
    "█".repeat(filled) + &"░".repeat(BAR_CELLS - filled)
}

fn display_name(provider: &str) -> &str {
    match provider {
        "claude" => "Claude",
        "codex" => "Codex",
        _ => provider,
    }
}

/// "45m", "3h 05m", "2d 4h".
fn span(secs: i64) -> String {
    if (1..60).contains(&secs) {
        return format!("{secs}s");
    }
    let minutes = secs.max(0) / 60;
    match minutes {
        0..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {:02}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}
