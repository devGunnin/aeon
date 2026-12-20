//! Runs an engine's CLI for one answer with nothing to act with, and proves it had nothing:
//! no tools, no hooks, no project context, no history, no Tau bus. A run that cannot prove
//! it is thrown away, and the caller turns the assistant off. However a run ends, what is
//! left of it is stopped and any history it kept is removed.
//!
//! The proof comes after the run. So that nothing the run starts meanwhile can pass for the
//! operator, the run is marked as an agent of this home, as [`crate::caller`] reads it:
//! what only the operator may do is refused to it and to every process it starts.

use std::ffi::OsStr;
use std::future::Future;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::daemon::Ctx;
use crate::engines::{GroupKill, contain, find_on_path};
use crate::orchestrator::{self, AGENT_ENV, SETUP_ROLE};
use crate::setup::policy;
use crate::usage::Usage;

const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// More than any answer needs: a run that prints on and on is stopped.
const OUTPUT_BYTES: usize = 512 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) enum Failure {
    /// The run could not show that it had nothing to act with. Nothing it said is used.
    Unproven(String),
    /// The run was contained but gave no answer: worth another try.
    Failed(String),
    /// The caller stopped waiting.
    Stopped,
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub text: String,
    pub usage: Usage,
}

/// An engine that can be started bare, with the way to start it and to check the run.
/// Add an engine here once its CLI can be shown to run without tools, hooks and history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Adapter {
    ClaudeCode,
}

impl Adapter {
    /// The adapter of `engine`, or why it has none. Checked against Codex 0.179 and
    /// agy 1.6: neither can drop its tools, and neither reports what a run could use.
    pub fn of(engine: &str) -> Result<Adapter, &'static str> {
        match engine {
            "claude-code" => Ok(Adapter::ClaudeCode),
            "codex" => Err("Codex cannot be started without its shell tool."),
            "agy" => Err("agy always loads its tools and keeps its conversations."),
            _ => Err("This engine has no bare way to run."),
        }
    }

    pub fn engine(self) -> &'static str {
        "claude-code"
    }

    fn program(self) -> &'static str {
        "claude"
    }

    pub fn model(self) -> &'static str {
        "haiku"
    }

    pub fn effort(self) -> &'static str {
        "low"
    }

    /// Claude Code with every source of tools, settings, hooks and memory turned off, its
    /// stream asked to show any hook that runs all the same, and its session named by the
    /// caller, who can then remove what the session kept however the run ends.
    fn arguments(self, system: &str, session: &str) -> Vec<String> {
        let fixed = [
            "-p",
            "--safe-mode",
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--session-id",
            session,
            "--no-chrome",
            "--permission-mode",
            "dontAsk",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-hook-events",
            "--model",
            self.model(),
            "--effort",
            self.effort(),
            "--system-prompt",
            system,
        ];
        fixed.map(str::to_owned).to_vec()
    }
}

/// What the run may inherit: enough to find its login and reach the network. Everything
/// else stays behind, the Tau bus among it: of Aeon it gets only [`marked`].
fn inherits(name: &OsStr) -> bool {
    const KEPT: [&str; 23] = [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "LANG",
        "TZ",
        "TERM",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "CLAUDE_CONFIG_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
        "DBUS_SESSION_BUS_ADDRESS",
        // The subscription login of a computer that signs in with a setup token.
        "CLAUDE_CODE_OAUTH_TOKEN",
    ];
    let Some(name) = name.to_str() else { return false };
    KEPT.iter().any(|kept| name.eq_ignore_ascii_case(kept)) || name.starts_with("LC_")
}

/// Marks the run as an agent of the daemon at `home` that is not the operator. Processes it
/// starts inherit the mark or descend from one that has it, so the daemon refuses them all
/// what only the operator may change. It is given no bus: it can reach no other agent.
fn marked(command: &mut Command, home: &Path) {
    command.env(AGENT_ENV, SETUP_ROLE).env("AEON_HOME", home);
}

/// An empty directory of the run's own, removed when the run is over.
struct Room(PathBuf);

/// The name of the room called `name`, which no other directory ends in.
fn room_name(name: &str) -> String {
    format!("aeon-{name}")
}

impl Room {
    fn new(name: &str) -> std::io::Result<Room> {
        let path = std::env::temp_dir().join(room_name(name));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Room(path))
    }

    fn is_empty(&self) -> bool {
        std::fs::read_dir(&self.0).is_ok_and(|mut entries| entries.next().is_none())
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.0) {
            eprintln!("aeon: could not remove {}: {err}", self.0.display());
        }
    }
}

/// What Claude Code's stream has shown so far of the session it was told to run.
struct Proof {
    session: String,
    started: bool,
    answer: Option<Answer>,
}

fn unproven<T>(why: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Unproven(why.into()))
}

impl Proof {
    fn of(session: &str) -> Proof {
        Proof { session: session.to_owned(), started: false, answer: None }
    }

    /// Reads one line of the stream. The first event must say that the run has no tools,
    /// servers, commands or skills; after it, no hook may run and no tool may be used.
    fn see(&mut self, line: &str) -> Result<(), Failure> {
        let Ok(event) = serde_json::from_str::<Value>(line) else { return Ok(()) };
        let kind = event["type"].as_str().unwrap_or_default();
        let subtype = event["subtype"].as_str().unwrap_or_default();
        match (kind, subtype) {
            ("system", "init") => {
                if self.started {
                    return unproven("Claude Code started twice");
                }
                let parts = [
                    ("tools", "tools"),
                    ("mcp_servers", "MCP servers"),
                    ("slash_commands", "commands"),
                    ("skills", "skills"),
                ];
                for (key, name) in parts {
                    match event.get(key).and_then(Value::as_array) {
                        Some(list) if list.is_empty() => {}
                        Some(_) => return unproven(format!("Claude Code loaded {name}")),
                        None => return unproven(format!("Claude Code did not report its {name}")),
                    }
                }
                if event["session_id"].as_str() != Some(self.session.as_str()) {
                    return unproven("Claude Code ran another session than the one it was given");
                }
                self.started = true;
            }
            ("system", hook) if hook.starts_with("hook") => return unproven("a hook ran"),
            ("assistant" | "user" | "result", _) if !self.started => {
                return unproven("Claude Code answered before reporting what it could use");
            }
            ("assistant", _) => {
                let blocks = event["message"]["content"].as_array();
                let acts = |block: &Value| {
                    !matches!(
                        block["type"].as_str(),
                        Some("text" | "thinking" | "redacted_thinking")
                    )
                };
                if blocks.is_some_and(|blocks| blocks.iter().any(acts)) {
                    return unproven("Claude Code tried to use a tool");
                }
            }
            // Only the result of a tool comes back as a user event.
            ("user", _) => return unproven("Claude Code was handed a tool result"),
            ("result", _) => {
                let steps = event["num_turns"].as_u64().unwrap_or(1);
                let denied = event["permission_denials"].as_array().is_some_and(|d| !d.is_empty());
                if steps != 1 || denied {
                    return unproven("Claude Code took more than one step");
                }
                if event["is_error"].as_bool().unwrap_or(false) {
                    let status = event["api_error_status"].as_u64();
                    let why = status.map_or("it reported an error".to_owned(), |status| {
                        format!("its provider answered {status}")
                    });
                    return Err(Failure::Failed(why));
                }
                let Some(text) = event["result"].as_str() else {
                    return Err(Failure::Failed("it gave no text".into()));
                };
                let count = |key: &str| event["usage"][key].as_i64().unwrap_or(0).max(0);
                let tokens = count("input_tokens")
                    + count("output_tokens")
                    + count("cache_read_input_tokens")
                    + count("cache_creation_input_tokens");
                let usage = Usage { tokens, cost_usd: event["total_cost_usd"].as_f64() };
                self.answer = Some(Answer { text: text.to_owned(), usage });
            }
            _ => {}
        }
        Ok(())
    }
}

/// What Claude Code may keep of one run under its own directory: the transcript of the
/// run's session, and a project named for the run's room. Dropping this removes them, so
/// that no way out of a run leaves them behind.
struct History {
    projects: PathBuf,
    session: String,
    room: String,
    looked: bool,
}

impl History {
    fn of(claude_dir: &Path, session: &str, room: &str) -> History {
        let projects = claude_dir.join("projects");
        History { projects, session: session.to_owned(), room: room.to_owned(), looked: false }
    }

    /// Removes what was kept, and says whether there was anything.
    fn forget(&mut self) -> bool {
        self.looked = true;
        let Ok(projects) = std::fs::read_dir(&self.projects) else { return false };
        let mut kept = false;
        let gone = |removed: std::io::Result<()>, path: &Path| {
            if let Err(err) = removed {
                eprintln!("aeon: could not remove {}: {err}", path.display());
            }
        };
        for project in projects.flatten().map(|project| project.path()) {
            // Claude Code names a project after the directory it ran in.
            let of_room = project
                .file_name()
                .is_some_and(|name| name.to_str().is_some_and(|name| name.ends_with(&self.room)));
            if of_room {
                kept = true;
                gone(std::fs::remove_dir_all(&project), &project);
                continue;
            }
            let transcript = project.join(format!("{}.jsonl", self.session));
            let beside = project.join(&self.session);
            if transcript.symlink_metadata().is_ok() {
                kept = true;
                gone(std::fs::remove_file(&transcript), &transcript);
            }
            if beside.symlink_metadata().is_ok() {
                kept = true;
                gone(std::fs::remove_dir_all(&beside), &beside);
            }
        }
        kept
    }
}

impl Drop for History {
    fn drop(&mut self) {
        if !self.looked {
            self.forget();
        }
    }
}

fn failed(why: impl std::fmt::Display) -> Failure {
    Failure::Failed(why.to_string())
}

/// A session id of the caller's own, as Claude Code takes one: a random UUID.
fn session_id(random: &str) -> Result<String, Failure> {
    let hex = |text: &str| text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex(random) {
        return Err(failed("no random name for the session"));
    }
    let (a, b, c, d, e) =
        (&random[..8], &random[8..12], &random[13..16], &random[17..20], &random[20..]);
    Ok(format!("{a}-{b}-4{c}-8{d}-{e}"))
}

/// Ends what is left of a run: its whole process group is killed and waited for, so that
/// nothing of it writes after the clean-up. `group` is armed while the leader is unreaped.
async fn end(child: &mut tokio::process::Child, group: &mut GroupKill) {
    let Some(pgid) = group.0.take() else { return };
    let signal = |signal| {
        // SAFETY: killpg only sends a signal, and the unreaped leader still holds the id.
        unsafe { libc::killpg(pgid, signal) == 0 }
    };
    signal(libc::SIGKILL);
    if let Err(err) = child.wait().await {
        eprintln!("aeon: could not wait for the setup assistant to end: {err}");
    }
    // The others in the group got the same signal. They are not this process's to wait for.
    for _ in 0..200 {
        if !signal(0) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    eprintln!("aeon: something of the setup assistant's run outlived it");
}

/// What one run is started with, apart from what it is asked.
struct Start {
    program: PathBuf,
    /// Aeon's home, which the run is marked as an agent of.
    home: PathBuf,
    path: std::ffi::OsString,
    claude_dir: PathBuf,
    /// Where an administrator's policy is looked for instead of the system's own places.
    policy_dir: Option<PathBuf>,
    /// A random name for the run's directory, and one for its session.
    name: String,
    session: String,
    within: Duration,
}

/// One answer from `adapter`'s CLI to `message` under the instructions `system`. The CLI
/// runs in an empty directory with a bare environment, is watched as it goes, and is
/// killed with its whole process group at the first sign that it could act, when it takes
/// too long, or when `stopped` resolves.
///
/// Once the CLI is started, every way out goes through the same end: what is left of the
/// run is stopped, and what it kept is removed and counted against it. Await this to its
/// end, in a task of its own, so that a caller who leaves does not cut that short.
pub(crate) async fn run(
    ctx: &Ctx,
    adapter: Adapter,
    system: &str,
    message: &str,
    stopped: impl Future<Output = ()>,
) -> Result<Answer, Failure> {
    let path = orchestrator::agent_path(ctx).map_err(failed)?;
    let program = find_on_path(adapter.program(), &path)
        .await
        .map_err(|(_, why)| failed(why.unwrap_or_else(|| "its CLI is missing".into())))?;
    let start = Start {
        program,
        home: ctx.home.clone(),
        path,
        claude_dir: ctx.claude_dir().map_err(failed)?,
        policy_dir: ctx.claude_policy_dir.clone(),
        name: ctx.store.random_name().map_err(failed)?,
        session: session_id(&ctx.store.random_name().map_err(failed)?)?,
        within: ANSWER_WITHIN,
    };
    run_from(start, adapter, system, message, stopped).await
}

async fn run_from(
    start: Start,
    adapter: Adapter,
    system: &str,
    message: &str,
    stopped: impl Future<Output = ()>,
) -> Result<Answer, Failure> {
    let Start { program, home, path, claude_dir, policy_dir, name, session, within } = start;
    let room = Room::new(&name).map_err(failed)?;
    // Declared before the child, so it is dropped after the run is killed.
    let mut history = History::of(&claude_dir, &session, &room_name(&name));
    let mut command = Command::new(program);
    command.args(adapter.arguments(system, &session)).current_dir(&room.0).env_clear();
    command.envs(std::env::vars_os().filter(|(name, _)| inherits(name))).env("PATH", &path);
    marked(&mut command, &home);
    contain(&mut command);
    command.stdin(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().map_err(|err| failed(format!("could not start: {err}")))?;
    let pgid = child.id().expect("a child that was just spawned has a pid") as libc::pid_t;
    // Declared after `child` so it drops first, while the leader still holds the group id.
    let mut group = GroupKill(Some(pgid));
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut proof = Proof::of(&session);
    let watch = async {
        // A CLI that never reads its input is cut off by the deadline around this.
        stdin.write_all(message.as_bytes()).await.map_err(failed)?;
        drop(stdin);
        let mut lines = BufReader::new(stdout).lines();
        let mut read = 0;
        while let Some(line) = lines.next_line().await.map_err(failed)? {
            read += line.len();
            if read > OUTPUT_BYTES {
                return Err(failed("it printed too much"));
            }
            proof.see(&line)?;
        }
        child.wait().await.map_err(failed)
    };
    let ended = tokio::select! {
        watched = tokio::time::timeout(within, watch) => watched.unwrap_or_else(|_| {
            Err(failed(format!("no answer within {}s", within.as_secs())))
        }),
        () = stopped => Err(Failure::Stopped),
    };
    if ended.is_ok() {
        // The CLI ended by itself and was waited for: its group id is no longer its own.
        group.0 = None;
    }
    end(&mut child, &mut group).await;
    let kept = history.forget();
    let managed = policy::here(&claude_dir, policy_dir.as_deref());
    let left = if kept {
        Some("Claude Code kept the conversation in its history")
    } else if !room.is_empty() {
        Some("something wrote files where Claude Code ran")
    } else if managed.is_some() {
        Some("an organization's policy for Claude Code arrived during the run")
    } else {
        None
    };
    // What the run showed of itself comes first, then what it left behind: either turns
    // the assistant off, also for a run that was stopped or gave no answer.
    let status = match (ended, left) {
        (Err(Failure::Unproven(why)), _) => return unproven(why),
        (_, Some(left)) => return unproven(left),
        (ended, None) => ended?,
    };
    if !proof.started {
        return unproven(format!(
            "this Claude Code could not be started bare ({status}); it may need an update"
        ));
    }
    if !status.success() {
        return Err(failed(format!("Claude Code ended with {status}")));
    }
    proof.answer.ok_or_else(|| failed("Claude Code gave no answer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"6f7e468f-4de5-494b-97b8-80378faff7d7","tools":[],"mcp_servers":[],"slash_commands":[],"skills":[],"agents":["Explore"]}"#;
    const SAID: &str =
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"{}"}]}}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"permission_denials":[],"result":"{\"reply\":\"ok\"}","total_cost_usd":0.0002,"usage":{"input_tokens":2,"cache_read_input_tokens":644,"cache_creation_input_tokens":0,"output_tokens":9}}"#;

    const SESSION: &str = "6f7e468f-4de5-494b-97b8-80378faff7d7";

    fn watch(lines: &[&str]) -> Result<Proof, String> {
        let mut proof = Proof::of(SESSION);
        for line in lines {
            match proof.see(line) {
                Ok(()) => {}
                Err(Failure::Unproven(why)) => return Err(format!("unproven: {why}")),
                Err(Failure::Failed(why)) => return Err(format!("failed: {why}")),
                Err(Failure::Stopped) => return Err("stopped".into()),
            }
        }
        Ok(proof)
    }

    #[test]
    fn a_bare_run_is_believed_and_its_usage_counted() {
        let rate = r#"{"type":"rate_limit_event"}"#;
        let proof = watch(&["warming up", INIT, SAID, rate, RESULT]).unwrap();
        let answer = proof.answer.unwrap();
        assert_eq!(answer.text, r#"{"reply":"ok"}"#);
        assert_eq!(answer.usage, Usage { tokens: 655, cost_usd: Some(0.0002) });
    }

    #[test]
    fn anything_a_run_could_act_with_makes_it_unproven() {
        let with = |key: &str, value: &str| INIT.replacen(&format!(r#""{key}":[]"#), value, 1);
        let loaded = [
            with("tools", r#""tools":["Bash"]"#),
            with("mcp_servers", r#""mcp_servers":[{"name":"github"}]"#),
            with("slash_commands", r#""slash_commands":["init"]"#),
            with("skills", r#""skills":["deploy"]"#),
            // Saying nothing about a part is no proof that it is empty.
            with("tools", r#""other":[]"#),
            // A session other than the one it was told to run: its history could not be found.
            INIT.replace(SESSION, "6f7e468f-4de5-494b-97b8-80378faff7d8"),
        ];
        for init in &loaded {
            let outcome = watch(&[init, SAID, RESULT]);
            assert!(outcome.is_err_and(|why| why.starts_with("unproven")), "{init}");
        }
        let hook = r#"{"type":"system","subtype":"hook_started","hook_name":"SessionStart"}"#;
        let tool =
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#;
        let handed = r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#;
        let two_steps = RESULT.replace(r#""num_turns":1"#, r#""num_turns":2"#);
        let denied = RESULT.replace(r#""permission_denials":[]"#, r#""permission_denials":[{}]"#);
        let runs: [&[&str]; 8] = [
            &[SAID, RESULT],
            &[RESULT],
            &[INIT, INIT],
            &[INIT, hook, SAID, RESULT],
            &[INIT, tool],
            &[INIT, handed],
            &[INIT, SAID, &two_steps],
            &[INIT, SAID, &denied],
        ];
        for lines in runs {
            let outcome = watch(lines);
            assert!(outcome.is_err_and(|why| why.starts_with("unproven")), "{lines:?}");
        }
    }

    #[test]
    fn a_provider_error_is_a_failure_to_retry_not_a_breach() {
        let error =
            RESULT.replace(r#""is_error":false"#, r#""is_error":true,"api_error_status":529"#);
        let outcome = watch(&[INIT, &error]);
        assert_eq!(outcome.err().unwrap(), "failed: its provider answered 529");
    }

    #[test]
    fn only_claude_code_has_a_bare_way_to_run_and_its_environment_is_bare() {
        assert_eq!(Adapter::of("claude-code"), Ok(Adapter::ClaudeCode));
        assert!(Adapter::of("codex").is_err() && Adapter::of("agy").is_err());
        let arguments = Adapter::ClaudeCode.arguments("fixed", SESSION);
        for flag in ["--safe-mode", "--strict-mcp-config", "--no-session-persistence"] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        let at = arguments.iter().position(|argument| argument == "--session-id").unwrap();
        assert_eq!(arguments[at + 1], SESSION);
        let empty_after = |flag: &str| {
            let at = arguments.iter().position(|argument| argument == flag).unwrap();
            arguments[at + 1].is_empty()
        };
        assert!(empty_after("--tools") && empty_after("--setting-sources"));
        let kept = [
            "HOME",
            "PATH_NOT",
            "LC_ALL",
            "https_proxy",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ];
        for kept in kept {
            assert_eq!(inherits(OsStr::new(kept)), kept != "PATH_NOT", "{kept}");
        }
        let left = ["TAU_BUS", "TAU_NAME", "AEON_HOME", "AEON_AGENT", "ANTHROPIC_API_KEY"];
        assert!(left.iter().all(|name| !inherits(OsStr::new(name))));
    }

    #[test]
    fn a_session_is_named_before_the_run_and_what_it_kept_is_removed_whatever_happens() {
        let session = session_id("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(session, "01234567-89ab-4def-8123-456789abcdef");
        assert!(session_id("../../etc").is_err() && session_id("").is_err());

        let dir = std::env::temp_dir().join(format!("aeon-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let projects = dir.join("projects");
        let (elsewhere, room) = (projects.join("-home-me-work"), projects.join("-tmp-aeon-abc"));
        for project in [&elsewhere, &room] {
            std::fs::create_dir_all(project.join(&session)).unwrap();
            std::fs::write(project.join(format!("{session}.jsonl")), "{}").unwrap();
        }
        // Someone else's conversation, and a project that only looks like the room's.
        std::fs::write(elsewhere.join("another.jsonl"), "{}").unwrap();
        std::fs::create_dir_all(projects.join("-tmp-aeon-abcd")).unwrap();
        let mut history = History::of(&dir, &session, "aeon-abc");
        assert!(history.forget());
        assert!(!room.exists() && projects.join("-tmp-aeon-abcd").exists());
        let left: Vec<_> = std::fs::read_dir(&elsewhere).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(!history.forget(), "nothing is left to find");

        // A run that never reaches its end, such as one cut off with the daemon, still
        // leaves nothing: dropping the history removes it.
        std::fs::write(elsewhere.join(format!("{session}.jsonl")), "{}").unwrap();
        drop(History::of(&dir, &session, "aeon-abc"));
        assert!(!elsewhere.join(format!("{session}.jsonl")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A `claude` that keeps a transcript of its session, starts a child of its own, says
    /// that it started bare and then never answers.
    const SLOW: &str = r#"#!/bin/sh
session= before=
for arg in "$@"; do
  [ "$before" = --session-id ] && session=$arg
  before=$arg
done
own=$(dirname "$0")/claude
mkdir -p "$own/projects/-work"
[ -e "$own/keeps" ] && echo '{}' > "$own/projects/-work/$session.jsonl"
sleep 60 &
echo $! > "$own/child"
printf '{"type":"system","subtype":"init","session_id":"%s","tools":[],"mcp_servers":[],"slash_commands":[],"skills":[]}\n' "$session"
wait
"#;

    fn is_gone(pid: &str) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        // Reaped, or dead and waiting for whoever adopted it.
        stat.map_or(true, |stat| stat.rsplit(") ").next().is_some_and(|s| s.starts_with('Z')))
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_run_that_is_cut_off_leaves_no_history_and_nothing_running() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("aeon-cut-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("claude")).unwrap();
        let program = dir.join("claude-cli");
        std::fs::write(&program, SLOW).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let transcripts = || {
            let project = std::fs::read_dir(dir.join("claude/projects/-work")).unwrap();
            project.flatten().count()
        };
        let start = |name: &str, within| Start {
            program: program.clone(),
            home: dir.join("home"),
            path: std::env::var_os("PATH").unwrap(),
            claude_dir: dir.join("claude"),
            policy_dir: Some(dir.join("policy")),
            name: format!("cut-off-{name}-{}", std::process::id()),
            session: SESSION.to_owned(),
            within,
        };
        let never = std::future::pending::<()>();
        let short = Duration::from_millis(400);

        // The deadline passes: no answer, and the child the CLI started is gone with it.
        let late = run_from(start("late", short), Adapter::ClaudeCode, "", "{}", never).await;
        assert_eq!(late.err(), Some(Failure::Failed("no answer within 0s".into())));
        assert!(is_gone(&std::fs::read_to_string(dir.join("claude/child")).unwrap()));
        assert_eq!(transcripts(), 0);

        // The same with a transcript kept: it is removed, and the run counts as unproven.
        std::fs::write(dir.join("claude/keeps"), "").unwrap();
        std::fs::write(dir.join("claude/child"), "").unwrap();
        let never = std::future::pending::<()>();
        let kept = run_from(start("kept", short), Adapter::ClaudeCode, "", "{}", never).await;
        assert!(
            matches!(&kept, Err(Failure::Unproven(why)) if why.contains("history")),
            "{kept:?}"
        );
        assert_eq!(transcripts(), 0);

        // The caller stops waiting, long before the deadline.
        std::fs::write(dir.join("claude/child"), "").unwrap();
        let started = async {
            while std::fs::read_to_string(dir.join("claude/child")).unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let long = Duration::from_secs(60);
        let stopped = run_from(start("stop", long), Adapter::ClaudeCode, "", "{}", started).await;
        assert!(matches!(&stopped, Err(Failure::Unproven(why)) if why.contains("history")));
        assert!(is_gone(&std::fs::read_to_string(dir.join("claude/child")).unwrap()));
        assert_eq!(transcripts(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
