//! Each provider's own usage source. Claude and Codex: the usage endpoint their CLIs use,
//! with the CLI's saved login (read only, never refreshed here). agy: `agy usage --json`.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{Report, Window};
use crate::store::now;

const CLAUDE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CODEX_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const TIMEOUT: Duration = Duration::from_secs(20);
const FIVE_HOURS: i64 = 5 * 3600;
const WEEK: i64 = 7 * 86_400;

pub(super) async fn check_all() -> Vec<Report> {
    let (claude, codex, agy) = tokio::join!(claude(), codex(), agy());
    vec![report("claude", claude), report("codex", codex), report("agy", agy)]
}

fn report(provider: &str, result: Result<(Option<String>, Vec<Window>)>) -> Report {
    let (plan, windows, error) = match result {
        Ok((plan, windows)) => (plan, windows, None),
        Err(err) => (None, Vec::new(), Some(format!("{err:#}"))),
    };
    Report { provider: provider.into(), plan, windows, error }
}

fn config_dir(env: &str, default: &str) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(env).filter(|dir| !dir.is_empty()) {
        return Ok(dir.into());
    }
    let home =
        std::env::var_os("HOME").filter(|home| !home.is_empty()).context("HOME is not set")?;
    Ok(PathBuf::from(home).join(default))
}

pub(crate) fn claude_dir() -> Result<PathBuf> {
    config_dir("CLAUDE_CONFIG_DIR", ".claude")
}

fn read_login(path: PathBuf, cli: &str) -> Result<Value> {
    let text = match std::fs::read_to_string(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => bail!("not signed in to {cli}"),
        read => read.with_context(|| format!("could not read {}", path.display()))?,
    };
    serde_json::from_str(&text).with_context(|| format!("unreadable {cli} login"))
}

async fn claude() -> Result<(Option<String>, Vec<Window>)> {
    let login = read_login(claude_dir()?.join(".credentials.json"), "Claude Code")?;
    let oauth = &login["claudeAiOauth"];
    let token = oauth["accessToken"].as_str().context("no Claude subscription login")?;
    // Claude Code refreshes its own login; refreshing here would rotate it underneath it.
    if oauth["expiresAt"].as_i64().is_some_and(|ms| ms / 1000 <= now()) {
        bail!("the Claude Code login expired; run claude once to refresh it");
    }
    let headers = format!("Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\n");
    let body = fetch(CLAUDE_URL, &headers, "claude").await?;
    let plan = oauth["subscriptionType"].as_str().map(str::to_string);
    Ok((plan, claude_windows(&body)?))
}

pub(super) fn claude_windows(body: &Value) -> Result<Vec<Window>> {
    ensure!(body.get("seven_day").is_some(), "unexpected answer from Claude's usage endpoint");
    let mut windows = Vec::new();
    for (key, label, window_secs) in
        [("five_hour", "5h", FIVE_HOURS), ("seven_day", "weekly", WEEK)]
    {
        // A null window has no usage yet.
        let window = &body[key];
        let used = if window.is_null() { 0.0 } else { percent(&window["utilization"])? };
        let resets_at = window["resets_at"].as_str().map(parse_time).transpose()?;
        windows.push(Window { label: label.into(), used, resets_at, window_secs });
    }
    Ok(windows)
}

async fn codex() -> Result<(Option<String>, Vec<Window>)> {
    let login = read_login(config_dir("CODEX_HOME", ".codex")?.join("auth.json"), "Codex")?;
    let tokens = &login["tokens"];
    let (Some(token), Some(account)) =
        (tokens["access_token"].as_str(), tokens["account_id"].as_str())
    else {
        bail!("Codex is not signed in with a ChatGPT subscription");
    };
    let headers =
        format!("Authorization: Bearer {token}\nChatGPT-Account-Id: {account}\nUser-Agent: aeon\n");
    let body = fetch(CODEX_URL, &headers, "codex").await?;
    let plan = body["plan_type"].as_str().map(str::to_string);
    Ok((plan, codex_windows(&body)?))
}

pub(super) fn codex_windows(body: &Value) -> Result<Vec<Window>> {
    let limits = body.get("rate_limit").context("unexpected answer from Codex's usage endpoint")?;
    let mut windows = Vec::new();
    for key in ["primary_window", "secondary_window"] {
        let window = &limits[key];
        if window.is_null() {
            continue;
        }
        let window_secs =
            window["limit_window_seconds"].as_i64().context("a Codex window without its length")?;
        ensure!(window_secs > 0, "a Codex window of {window_secs}s");
        let label = match window_secs {
            FIVE_HOURS => "5h".to_string(),
            WEEK => "weekly".to_string(),
            secs => format!("{}h", secs / 3600),
        };
        let used = percent(&window["used_percent"])?;
        windows.push(Window { label, used, resets_at: window["reset_at"].as_i64(), window_secs });
    }
    Ok(windows)
}

async fn agy() -> Result<(Option<String>, Vec<Window>)> {
    let child = Command::new("agy")
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let child = match child {
        Err(err) if err.kind() == ErrorKind::NotFound => bail!("agy is not installed"),
        spawned => spawned.context("could not run agy")?,
    };
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("agy usage did not answer within {}s", TIMEOUT.as_secs()))??;
    let stdout = String::from_utf8_lossy(&output.stdout);
    ensure!(
        output.status.success(),
        "agy usage failed: {}",
        clip(&String::from_utf8_lossy(&output.stderr))
    );
    let body: Value = serde_json::from_str(stdout.trim()).context("agy usage gave no JSON")?;
    Ok((None, agy_windows(&body)?))
}

pub(super) fn agy_windows(body: &Value) -> Result<Vec<Window>> {
    ensure!(body["status"] == "SUCCESS", "agy usage said {}", clip(&body["response"].to_string()));
    let groups =
        body["command"]["data"]["groups"].as_array().context("agy usage has no limit groups")?;
    let mut windows = Vec::new();
    for group in groups {
        let name = group["name"].as_str().context("an agy limit group without a name")?;
        let name = name.trim_end_matches(" Models").trim_end_matches(" models");
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let window = bucket["window"].as_str().context("an agy limit without its window")?;
            let left =
                bucket["remaining_fraction"].as_f64().context("an agy limit without a fraction")?;
            ensure!((0.0..=1.0).contains(&left), "agy reported {left} of a limit left");
            let window_secs = match window {
                "5h" => FIVE_HOURS,
                "weekly" => WEEK,
                _ => 0,
            };
            let resets_at = bucket["reset_time"].as_str().map(parse_time).transpose()?;
            let used = (1.0 - left) * 100.0;
            windows.push(Window {
                label: format!("{name} {window}"),
                used,
                resets_at,
                window_secs,
            });
        }
    }
    ensure!(!windows.is_empty(), "agy usage listed no limits");
    Ok(windows)
}

/// GETs `url` with curl. Headers go through stdin so tokens never show in a process list;
/// `-q` skips ~/.curlrc, whose options (like `-v`) could echo the token into an error.
async fn fetch(url: &str, headers: &str, provider: &str) -> Result<Value> {
    let mut child = Command::new("curl")
        .args(["-q", "-sS", "--max-time", "15", "-H", "@-", "-w", "\n%{http_code}", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("could not run curl")?;
    let mut stdin = child.stdin.take().context("curl has no stdin")?;
    stdin.write_all(headers.as_bytes()).await?;
    drop(stdin);
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("{provider} usage did not answer within {}s", TIMEOUT.as_secs()))??;
    ensure!(
        output.status.success(),
        "could not reach {provider}: {}",
        clip(&String::from_utf8_lossy(&output.stderr))
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, code) = stdout.rsplit_once('\n').context("curl gave no status")?;
    match code {
        "200" => serde_json::from_str(body).with_context(|| format!("unreadable {provider} usage")),
        "401" | "403" => {
            bail!(
                "the {provider} login was refused (HTTP {code}); run {provider} once or sign in again"
            )
        }
        "429" => bail!("{provider} is rate limiting usage checks; try again later"),
        _ => bail!("{provider} usage answered HTTP {code}"),
    }
}

fn percent(value: &Value) -> Result<f64> {
    let used = value.as_f64().context("a usage window without a percentage")?;
    ensure!(used.is_finite() && used >= 0.0, "a usage of {used}%");
    Ok(used.min(100.0))
}

fn clip(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

/// Unix seconds from RFC 3339, like `2026-12-16T06:00:00.27+00:00` or `...Z`.
pub(super) fn parse_time(text: &str) -> Result<i64> {
    let bad = || anyhow!("not a time: {text}");
    let number = |range: std::ops::Range<usize>| -> Result<i64> {
        let part = text.get(range).ok_or_else(bad)?;
        ensure!(part.bytes().all(|b| b.is_ascii_digit()), "not a time: {text}");
        part.parse().map_err(|_| bad())
    };
    ensure!(text.is_ascii() && text.len() >= 20 && &text[10..11] == "T", "not a time: {text}");
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let clock = number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
    ensure!((1..=12).contains(&month) && (1..=31).contains(&day), "not a time: {text}");
    let zone = text[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone {
        "Z" | "z" => 0,
        _ => {
            ensure!(zone.len() == 6 && &zone[3..4] == ":", "not a time: {text}");
            let sign = match &zone[..1] {
                "+" => 1,
                "-" => -1,
                _ => bail!("not a time: {text}"),
            };
            let at = text.len() - 6;
            sign * (number(at + 1..at + 3)? * 3600 + number(at + 4..at + 6)? * 60)
        }
    };
    Ok(days_from_civil(year, month, day) * 86_400 + clock - offset)
}

/// Days since 1970-01-01 in the proleptic Gregorian calendar (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
