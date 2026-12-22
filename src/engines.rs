//! Engine checks for the settings picker and model suggestions for the orchestrator.
//! Each sign-in check looks up a CLI on PATH and asks it once, under a deadline.
//! A CLI that does not answer reads as `unknown`. Aeon never checks a choice
//! against the lists of models and efforts.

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
pub(crate) const ENGINES: [(&str, &str); 3] =
    [("claude-code", "claude"), ("codex", "codex"), ("agy", "agy")];
/// Claude Code takes these short names for its newest model of each kind.
const CLAUDE_ALIASES: [&str; 3] = ["opus", "sonnet", "haiku"];

/// Why `model` cannot be run by `engine`, when Aeon can tell without a catalog: the
/// Claude aliases belong to Claude Code alone. Any other pairing is left to Tau.
pub(crate) fn pair_problem(engine: &str, model: &str) -> Option<String> {
    let alias = CLAUDE_ALIASES.iter().any(|alias| alias.eq_ignore_ascii_case(model));
    (alias && engine != "claude-code").then(|| {
        format!("`{model}` is a Claude Code alias, not a model of {engine}: name a {engine} model")
    })
}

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
    /// How many checks have finished: the number of the latest one.
    finished: u64,
}

impl Checks {
    /// What the last finished check found, however old.
    pub fn latest(&self) -> Option<&Detection> {
        self.latest.as_ref().map(|(_, detection)| detection)
    }

    /// The latest check with its number, while it is fresh. Otherwise a check is started,
    /// unless one is running, and nothing is returned until it ends. Naming the last check
    /// seen as `after` asks for a later one, so that an answer given to "check again" is
    /// never the answer already on screen.
    pub fn poll(
        &mut self,
        tau: &Path,
        path: OsString,
        after: Option<u64>,
    ) -> Result<Option<(u64, &Detection)>, tokio::task::JoinError> {
        if let Some(result) = self.task.try_join_next() {
            self.latest = Some(result?);
            self.finished += 1;
        }
        let seen = after.is_some_and(|after| after >= self.finished);
        if let Some((at, detection)) = &self.latest
            && at.elapsed() < FRESH_FOR
            && !seen
        {
            return Ok(Some((self.finished, detection)));
        }
        if self.task.is_empty() {
            let tau = tau.to_owned();
            self.task.spawn(async move {
                let detection = detect(catalog(&tau), &path).await;
                (Instant::now(), detection)
            });
        }
        Ok(None)
    }
}

/// Check sign-ins alongside the settings picker's probe or with the orchestrator's cached list.
pub(crate) async fn detect(
    models: impl Future<Output = Result<Catalog, String>>,
    path: &OsStr,
) -> Detection {
    let deadline = PROBE_TIMEOUT;
    let (catalog, claude, codex, agy) = tokio::join!(
        models,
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

pub(crate) type Verdict = (Availability, Option<String>);
/// Engine id -> its suggested models and efforts.
pub(crate) type Catalog = HashMap<String, (Vec<String>, Vec<String>)>;

/// `tau models`: one line per engine, `ENGINE  MODEL, MODEL  EFFORT EFFORT`, columns split
/// by two or more spaces.
pub(crate) async fn catalog(tau: &Path) -> Result<Catalog, String> {
    let mut command = Command::new(tau);
    command.arg("models");
    let output = run(command, PROBE_TIMEOUT).await.map_err(|why| format!("`tau models` {why}"))?;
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

/// Runs a probe in its own process group and kills the whole group when it times out or
/// when the caller is dropped, so a CLI behind a wrapper script leaves no children.
async fn run(mut command: Command, deadline: Duration) -> Result<std::process::Output, String> {
    command.stdin(Stdio::null());
    contain(&mut command);
    let child = command.spawn().map_err(|err| format!("could not run: {err}"))?;
    let pgid = child.id().expect("a child that was just spawned has a pid") as libc::pid_t;
    let mut waiting = std::pin::pin!(child.wait_with_output());
    // Declared after `waiting` so it drops first, while the leader still holds the group id.
    let mut group = GroupKill(Some(pgid));
    match tokio::time::timeout(deadline, &mut waiting).await {
        Err(_) => Err(format!("did not answer within {}s", deadline.as_secs_f32().ceil())),
        Ok(Err(err)) => Err(format!("could not run: {err}")),
        Ok(Ok(output)) => {
            group.0 = None;
            Ok(output)
        }
    }
}

/// Prepares a CLI to run on the subscription login alone, with piped output, as the leader
/// of its own process group, and to die with this process. Hold a [`GroupKill`] for the
/// group while the child runs.
pub(crate) fn contain(command: &mut Command) {
    without_provider_keys(command);
    // Match Tau's additional overrides for subscription-only runs.
    command
        .env_remove("ANTHROPIC_AUTH_TOKEN")
        .env_remove("CLAUDE_CODE_USE_BEDROCK")
        .env_remove("CLAUDE_CODE_USE_VERTEX")
        .env_remove("CLAUDE_CODE_USE_FOUNDRY");
    command.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
    // SAFETY: only async-signal-safe system calls between fork and exec.
    #[cfg(target_os = "linux")]
    unsafe {
        // A daemon that dies without running destructors still takes the child with it.
        let parent = std::process::id() as libc::pid_t;
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// Kills a process group unless disarmed. The leader is unreaped while it is armed, so its
/// pid cannot belong to another group yet.
pub(crate) struct GroupKill(pub(crate) Option<libc::pid_t>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        let Some(pgid) = self.0 else { return };
        // SAFETY: killpg only sends a signal.
        if unsafe { libc::killpg(pgid, libc::SIGKILL) } == -1 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                eprintln!("aeon: could not stop engine probe group {pgid}: {err}");
            }
        }
    }
}

pub(crate) async fn find_on_path(program: &str, path: &OsStr) -> Result<PathBuf, Verdict> {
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
                // As Tau reads it: a setup token (CLAUDE_CODE_OAUTH_TOKEN) is a subscription
                // login too, but only on Anthropic's own API.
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
        // A setup token is a subscription login, as it is to Tau, which runs the agents.
        assert_eq!(claude_login(&output(0, token, "")), (Availability::Ready, None));
        // The same token against a cloud provider is not.
        let cloud = token.replace("firstParty", "bedrock");
        let (state, why) = claude_login(&output(0, &cloud, ""));
        assert_eq!(state, Availability::NotSignedIn);
        assert!(why.unwrap().contains("subscription login"));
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

    #[test]
    fn claude_aliases_belong_to_claude_code_alone() {
        assert!(pair_problem("claude-code", "opus").is_none());
        assert!(pair_problem("codex", "gpt-6.3-astra").is_none());
        assert!(pair_problem("claude-code", "gpt-6.3-astra").is_none());
        for engine in ["codex", "agy"] {
            let why = pair_problem(engine, "Opus").expect("an alias is refused");
            assert!(why.contains(engine), "{why}");
        }
    }

    /// A wrapper that starts a long-lived child and waits for it, as a CLI launcher does.
    fn wrapper_dir(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("aeon-engines-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("wrapper");
        let pidfile = dir.join("child.pid");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nsleep 60 &\necho $! > {}\nwait\n", pidfile.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, pidfile)
    }

    async fn child_pid(pidfile: &Path) -> libc::pid_t {
        for _ in 0..200 {
            if let Some(pid) =
                std::fs::read_to_string(pidfile).ok().and_then(|t| t.trim().parse().ok())
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the wrapper never started its child");
    }

    /// A process is gone once it no longer exists or is only a zombie awaiting its reaper.
    async fn gone(pid: libc::pid_t) -> bool {
        for _ in 0..200 {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if stat.is_empty() || stat.rsplit(") ").next().is_some_and(|rest| rest.starts_with('Z'))
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn a_timed_out_probe_leaves_no_child_behind() {
        let (script, pidfile) = wrapper_dir("timeout");
        let result = run(Command::new(&script), Duration::from_millis(500)).await;
        assert!(result.unwrap_err().contains("did not answer"));
        let pid = child_pid(&pidfile).await;
        assert!(gone(pid).await, "the wrapper's child {pid} outlived the timeout");
        std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn a_dropped_probe_leaves_no_child_behind() {
        let (script, pidfile) = wrapper_dir("dropped");
        let probe = tokio::spawn(run(Command::new(&script), Duration::from_secs(60)));
        let pid = child_pid(&pidfile).await;
        probe.abort();
        let _ = probe.await;
        assert!(gone(pid).await, "the wrapper's child {pid} outlived its dropped probe");
        std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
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
