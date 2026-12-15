//! Which agent engines this machine can run, for the settings picker. Each CLI is looked
//! up on PATH and asked once for its sign-in, under a deadline: a CLI that does not answer
//! reads as `unknown`, never as a guess. The lists of models and efforts are only
//! suggestions; Aeon never checks a choice against them.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;
use tokio::task::JoinSet;

use crate::shell::without_provider_keys;

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const FRESH_FOR: Duration = Duration::from_secs(10);
/// Engine ids as Tau knows them, with the CLI each one runs.
const ENGINES: [(&str, &str); 3] = [("claude-code", "claude"), ("codex", "codex"), ("agy", "agy")];
/// Claude Code takes these short names for its newest model of each kind.
const CLAUDE_ALIASES: [&str; 3] = ["opus", "sonnet", "haiku"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Ready,
    NotInstalled,
    NotSignedIn,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Engine {
    pub id: &'static str,
    pub state: Availability,
    /// Why the engine is not `ready`; `None` when it is.
    pub reason: Option<String>,
    pub models: Vec<String>,
    pub efforts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Detection {
    pub engines: Vec<Engine>,
    /// Why the model and effort suggestions are missing, when they are.
    pub catalog_error: Option<String>,
}

/// One on-demand check per daemon. Dropping the daemon aborts any outstanding probes.
#[derive(Default)]
pub(crate) struct Checks {
    task: JoinSet<(Instant, Detection)>,
    latest: Option<(Instant, Detection)>,
}

impl Checks {
    pub fn poll(
        &mut self,
        tau: &Path,
        path: OsString,
    ) -> Result<Option<&Detection>, tokio::task::JoinError> {
        if let Some(result) = self.task.try_join_next() {
            self.latest = Some(result?);
        }
        if let Some((at, detection)) = &self.latest
            && at.elapsed() < FRESH_FOR
        {
            return Ok(Some(detection));
        }
        if self.task.is_empty() {
            let tau = tau.to_owned();
            self.task.spawn(async move {
                let detection = detect(&tau, &path).await;
                (Instant::now(), detection)
            });
        }
        Ok(None)
    }
}

async fn detect(tau: &Path, path: &OsStr) -> Detection {
    let deadline = PROBE_TIMEOUT;
    let (catalog, claude, codex, agy) = tokio::join!(
        catalog(tau, deadline),
        sign_in("claude", path, &["auth", "status"], deadline, claude_login),
        sign_in("codex", path, &["login", "status"], deadline, codex_login),
        sign_in("agy", path, &["login", "--status"], deadline, agy_login),
    );
    let (catalog, catalog_error) = match catalog {
        Ok(catalog) => (catalog, None),
        Err(reason) => (Catalog::new(), Some(reason)),
    };
    let mut engines = Vec::new();
    for ((id, _), (state, reason)) in ENGINES.into_iter().zip([claude, codex, agy]) {
        let (listed, efforts) = catalog.get(id).cloned().unwrap_or_default();
        let aliases = CLAUDE_ALIASES.iter().filter(|_| id == "claude-code").map(|a| a.to_string());
        let models = aliases.chain(listed).collect();
        engines.push(Engine { id, state, reason, models, efforts });
    }
    Detection { engines, catalog_error }
}

type Verdict = (Availability, Option<String>);
/// Engine id -> its suggested models and efforts.
type Catalog = HashMap<String, (Vec<String>, Vec<String>)>;

/// `tau models`: one line per engine, `ENGINE  MODEL, MODEL  EFFORT EFFORT`, columns split
/// by two or more spaces.
async fn catalog(tau: &Path, deadline: Duration) -> Result<Catalog, String> {
    let mut command = Command::new(tau);
    command.arg("models");
    let output = run(command, deadline).await.map_err(|why| format!("`tau models` {why}"))?;
    if !output.status.success() {
        return Err(format!("`tau models` exited with {}", output.status));
    }
    let catalog = parse_catalog(&String::from_utf8_lossy(&output.stdout));
    if !ENGINES.iter().any(|(id, _)| catalog.contains_key(*id)) {
        return Err("`tau models` returned no recognized engines".into());
    }
    Ok(catalog)
}

fn parse_catalog(text: &str) -> Catalog {
    let mut catalog = Catalog::new();
    for line in text.lines() {
        let columns: Vec<&str> =
            line.split("  ").map(str::trim).filter(|c| !c.is_empty()).collect();
        let [engine, models, efforts] = columns[..] else { continue };
        let models = models.split(',').map(str::trim).filter(|m| !m.is_empty());
        let efforts = efforts.split_whitespace();
        let lists = (models.map(str::to_owned).collect(), efforts.map(str::to_owned).collect());
        catalog.insert(engine.to_owned(), lists);
    }
    catalog
}

async fn run(mut command: Command, deadline: Duration) -> Result<std::process::Output, String> {
    without_provider_keys(&mut command);
    // Match Tau's additional overrides for subscription-only runs.
    command
        .env_remove("ANTHROPIC_AUTH_TOKEN")
        .env_remove("CLAUDE_CODE_USE_BEDROCK")
        .env_remove("CLAUDE_CODE_USE_VERTEX")
        .env_remove("CLAUDE_CODE_USE_FOUNDRY");
    command.stdin(Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(deadline, command.output()).await {
        Err(_) => Err(format!("did not answer within {}s", deadline.as_secs_f32().ceil())),
        Ok(Err(err)) => Err(format!("could not run: {err}")),
        Ok(Ok(output)) => Ok(output),
    }
}

async fn find_on_path(program: &str, path: &OsStr) -> Result<PathBuf, Verdict> {
    use std::os::unix::fs::PermissionsExt;
    let mut problem = None;
    for dir in std::env::split_paths(path) {
        let candidate = dir.join(program);
        match tokio::fs::metadata(&candidate).await {
            Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o111 != 0 => {
                return Ok(candidate);
            }
            Ok(meta) if meta.is_file() => problem = Some(format!("{program} is not executable.")),
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => problem = Some(format!("Could not check for {program} on PATH: {err}")),
        }
    }
    if let Some(reason) = problem {
        return Err((Availability::Unknown, Some(reason)));
    }
    Err((
        Availability::NotInstalled,
        Some(format!("No {program} found on PATH. Install it to use this engine.")),
    ))
}

async fn sign_in(
    program: &str,
    path: &OsStr,
    args: &[&str],
    deadline: Duration,
    read: fn(&std::process::Output) -> Verdict,
) -> Verdict {
    let start = tokio::time::Instant::now();
    let binary = match tokio::time::timeout(deadline, find_on_path(program, path)).await {
        Ok(Ok(binary)) => binary,
        Ok(Err(verdict)) => return verdict,
        Err(_) => {
            return (Availability::Unknown, Some(format!("Timed out looking for {program}.")));
        }
    };
    let mut command = Command::new(binary);
    command.args(args).env("PATH", path);
    match run(command, deadline.saturating_sub(start.elapsed())).await {
        Ok(output) => read(&output),
        Err(why) => (Availability::Unknown, Some(format!("`{program} {}` {why}", args.join(" ")))),
    }
}

fn signed_out(program: &str) -> Verdict {
    (Availability::NotSignedIn, Some(format!("Run {program} once to sign in.")))
}

/// Status output can contain account details. Only report the process status.
fn unreadable(program: &str, output: &std::process::Output) -> Verdict {
    let reason = format!("Could not confirm {program} sign-in ({}).", output.status);
    (Availability::Unknown, Some(reason))
}

fn subscription_required(login: &str) -> Verdict {
    (Availability::NotSignedIn, Some(format!("Tau requires a {login} subscription login.")))
}

fn claude_login(output: &std::process::Output) -> Verdict {
    let Ok(report) = serde_json::from_slice::<Value>(&output.stdout) else {
        return unreadable("claude", output);
    };
    match (output.status.code(), report["loggedIn"].as_bool()) {
        (Some(0), Some(true)) => {
            match (report["authMethod"].as_str(), report["apiProvider"].as_str()) {
                (Some("claude.ai" | "oauth_token"), Some("firstParty")) => {
                    (Availability::Ready, None)
                }
                (Some(_), Some(_)) => subscription_required("Claude"),
                _ => unreadable("claude", output),
            }
        }
        (Some(1), Some(false)) => signed_out("claude"),
        _ => unreadable("claude", output),
    }
}

/// Status may be printed to stderr alongside unrelated warnings.
fn codex_login(output: &std::process::Output) -> Verdict {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut lines = stdout.lines().chain(stderr.lines()).map(str::trim);
    let login = lines.clone().find_map(|line| line.strip_prefix("Logged in using "));
    let logged_out = lines.any(|line| line == "Not logged in");
    match (output.status.code(), login, logged_out) {
        (Some(0), Some("ChatGPT"), false) => (Availability::Ready, None),
        (Some(0), Some(method), false) if method.starts_with("an API key") => {
            subscription_required("ChatGPT")
        }
        (Some(1), None, true) => signed_out("codex"),
        _ => unreadable("codex", output),
    }
}

fn agy_login(output: &std::process::Output) -> Verdict {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let login = stdout.lines().find(|line| line.starts_with("Signed in as "));
    let logged_out = stdout.lines().any(|line| line.trim() == "Not signed in.");
    match (output.status.code(), login, logged_out) {
        (Some(0), Some(line), false) if line.trim_end().ends_with(" (Google OAuth).") => {
            (Availability::Ready, None)
        }
        (Some(0), Some(line), false) if line.trim_end().ends_with(" (API key).") => {
            subscription_required("Google OAuth")
        }
        (Some(0 | 1), None, true) => signed_out("agy"),
        _ => unreadable("agy", output),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};

    use super::*;

    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn tau_models_lines_become_suggestions() {
        let text = "claude-code   opus-x, sonnet-y    low medium high\n\
                    codex         gpt-a    low high\nnot a listing\n";
        let catalog = parse_catalog(text);
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog["claude-code"].0, ["opus-x", "sonnet-y"]);
        assert_eq!(catalog["claude-code"].1, ["low", "medium", "high"]);
        assert_eq!(catalog["codex"].0, ["gpt-a"]);
    }

    #[test]
    fn claude_signed_in_out_or_not_understood() {
        let (state, why) = claude_login(&output(
            0,
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"a@b"}"#,
            "",
        ));
        assert_eq!((state, why), (Availability::Ready, None));
        let (state, why) = claude_login(&output(1, r#"{"loggedIn":false}"#, ""));
        assert_eq!(state, Availability::NotSignedIn);
        assert!(why.unwrap().contains("to sign in"));
        let (state, why) = claude_login(&output(0, "<html>", ""));
        assert_eq!(state, Availability::Unknown);
        assert!(!why.unwrap().contains("<html>"));
    }

    #[test]
    fn only_subscription_logins_are_ready() {
        let key = r#"{"loggedIn":true,"authMethod":"api_key","apiProvider":"firstParty"}"#;
        let token = r#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty"}"#;
        assert_eq!(claude_login(&output(0, token, "")).0, Availability::Ready);
        assert_eq!(
            agy_login(&output(0, "Signed in as private (Google OAuth).", "")),
            (Availability::Ready, None)
        );
        assert_eq!(agy_login(&output(1, "Not signed in.", "")).0, Availability::NotSignedIn);
        for (state, why) in [
            claude_login(&output(0, key, "")),
            codex_login(&output(0, "", "Logged in using an API key - private")),
            agy_login(&output(0, "Signed in as private (API key).", "")),
        ] {
            assert_eq!(state, Availability::NotSignedIn);
            assert!(!why.unwrap().contains("private"));
        }
    }

    #[test]
    fn failed_probes_do_not_reveal_output_or_guess_a_login() {
        let failures = [
            codex_login(&output(101, "", "private diagnostic")),
            codex_login(&output(1, "", "error: Not logged in check failed")),
            codex_login(&output(0, "", "")),
            claude_login(&output(2, r#"{"loggedIn":true}"#, "")),
            claude_login(&output(2, r#"{"loggedIn":false}"#, "")),
        ];
        assert!(
            failures.iter().all(|(state, why)| {
                *state == Availability::Unknown
                    && why.as_ref().is_some_and(|s| !s.contains("private"))
            }),
            "{failures:?}"
        );
    }

    #[test]
    fn codex_signed_in_out_or_not_understood() {
        assert_eq!(codex_login(&output(0, "Logged in using ChatGPT", "")).0, Availability::Ready);
        let signed_out = codex_login(&output(1, "", "WARNING: x\nNot logged in"));
        assert_eq!(signed_out.0, Availability::NotSignedIn);
        // A crash is not a sign-out.
        let crashed = codex_login(&output(101, "", "thread panicked"));
        assert_eq!(crashed.0, Availability::Unknown);
    }

    #[tokio::test]
    async fn a_missing_cli_is_not_installed_and_a_silent_one_is_unknown() {
        let dir = std::env::temp_dir().join(format!("aeon-engines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let slow = dir.join("slow");
        std::fs::write(&slow, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        std::fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let path = dir.clone().into_os_string();
        let quick = Duration::from_millis(300);
        let missing = sign_in("nowhere", &path, &["x"], quick, claude_login).await;
        assert_eq!(missing.0, Availability::NotInstalled);
        std::fs::write(dir.join("blocked"), "not executable").unwrap();
        let blocked = sign_in("blocked", &path, &["x"], quick, agy_login).await;
        assert_eq!(blocked.0, Availability::Unknown);
        assert!(blocked.1.unwrap().contains("not executable"));
        let (state, why) = sign_in("slow", &path, &["x"], quick, claude_login).await;
        assert_eq!(state, Availability::Unknown);
        let why = why.unwrap();
        assert!(why.contains("did not answer"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
