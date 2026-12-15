//! Which agent engines this machine can run, for the settings picker. Each CLI is looked
//! up on PATH and asked once for its sign-in, under a deadline: a CLI that does not answer
//! reads as `unknown`, never as a guess. The lists of models and efforts are only
//! suggestions; Aeon never checks a choice against them.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

use crate::shell::without_provider_keys;

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const REASON_CHARS: usize = 160;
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

pub async fn detect(tau: &Path, path: &OsStr) -> Detection {
    let deadline = PROBE_TIMEOUT;
    let (catalog, claude, codex, agy) = tokio::join!(
        catalog(tau, deadline),
        sign_in("claude", path, &["auth", "status"], deadline, claude_login),
        sign_in("codex", path, &["login", "status"], deadline, codex_login),
        installed_only("agy", path),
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
    Ok(parse_catalog(&String::from_utf8_lossy(&output.stdout)))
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
    command.stdin(Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(deadline, command.output()).await {
        Err(_) => Err(format!("did not answer within {}s", deadline.as_secs_f32().ceil())),
        Ok(Err(err)) => Err(format!("could not run: {err}")),
        Ok(Ok(output)) => Ok(output),
    }
}

fn find_on_path(program: &str, path: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path).map(|dir| dir.join(program)).find(|candidate| {
        candidate
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

fn not_installed(program: &str) -> Verdict {
    (
        Availability::NotInstalled,
        Some(format!("No {program} found on PATH. Install it to use this engine.")),
    )
}

/// An engine whose CLI has no sign-in check Aeon can run: installed is all it can tell.
async fn installed_only(program: &str, path: &OsStr) -> Verdict {
    match find_on_path(program, path) {
        Some(_) => {
            (Availability::Unknown, Some("Installed; Aeon cannot check its sign-in.".into()))
        }
        None => not_installed(program),
    }
}

async fn sign_in(
    program: &str,
    path: &OsStr,
    args: &[&str],
    deadline: Duration,
    read: fn(&std::process::Output) -> Verdict,
) -> Verdict {
    let Some(binary) = find_on_path(program, path) else { return not_installed(program) };
    let mut command = Command::new(binary);
    command.args(args).env("PATH", path);
    match run(command, deadline).await {
        Ok(output) => read(&output),
        Err(why) => (Availability::Unknown, Some(format!("`{program} {}` {why}", args.join(" ")))),
    }
}

fn signed_out(program: &str) -> Verdict {
    (Availability::NotSignedIn, Some(format!("Run {program} once to sign in.")))
}

fn unreadable(program: &str, output: &std::process::Output) -> Verdict {
    let text =
        String::from_utf8_lossy(&[&output.stdout[..], &output.stderr[..]].concat()).into_owned();
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("no output");
    let line: String = line.chars().take(REASON_CHARS).collect();
    (Availability::Unknown, Some(format!("the {program} login check was not understood: {line}")))
}

/// `claude auth status` prints JSON with `loggedIn`, and exits 1 when it is false.
fn claude_login(output: &std::process::Output) -> Verdict {
    match serde_json::from_slice::<Value>(&output.stdout).ok().and_then(|v| v["loggedIn"].as_bool())
    {
        Some(true) => (Availability::Ready, None),
        Some(false) => signed_out("claude"),
        None => unreadable("claude", output),
    }
}

/// `codex login status` exits 0 when signed in, else prints "Not logged in" and exits 1.
fn codex_login(output: &std::process::Output) -> Verdict {
    if output.status.success() {
        return (Availability::Ready, None);
    }
    let text =
        String::from_utf8_lossy(&[&output.stdout[..], &output.stderr[..]].concat()).to_string();
    if text.contains("Not logged in") { signed_out("codex") } else { unreadable("codex", output) }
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
        let (state, why) = claude_login(&output(0, r#"{"loggedIn":true,"email":"a@b"}"#, ""));
        assert_eq!((state, why), (Availability::Ready, None));
        let (state, why) = claude_login(&output(1, r#"{"loggedIn":false}"#, ""));
        assert_eq!(state, Availability::NotSignedIn);
        assert!(why.unwrap().contains("to sign in"));
        let (state, why) = claude_login(&output(0, "<html>", ""));
        assert_eq!(state, Availability::Unknown);
        assert!(why.unwrap().contains("<html>"));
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
        let agy = installed_only("slow", &path).await;
        assert_eq!(agy.0, Availability::Unknown);
        let (state, why) = sign_in("slow", &path, &["x"], quick, claude_login).await;
        assert_eq!(state, Availability::Unknown);
        let why = why.unwrap();
        assert!(why.contains("did not answer"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
