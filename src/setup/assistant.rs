//! Runs an engine's CLI for one answer with nothing to act with, and proves it had nothing:
//! no tools, no hooks, no project context, no history, no Tau bus. A run that cannot prove
//! it is thrown away, and the caller turns the assistant off.

use std::ffi::OsStr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::daemon::Ctx;
use crate::engines::{GroupKill, contain, find_on_path};
use crate::orchestrator;
use crate::usage::Usage;

const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// More than any answer needs: a run that prints on and on is stopped.
const OUTPUT_BYTES: usize = 512 * 1024;

pub(crate) enum Failure {
    /// The run could not show that it had nothing to act with. Nothing it said is used.
    Unproven(String),
    /// The run was contained but gave no answer: worth another try.
    Failed(String),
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

    /// Claude Code with every source of tools, settings, hooks and memory turned off, and
    /// its stream asked to show any hook that runs all the same.
    fn arguments(self, system: &str) -> Vec<String> {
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
/// else stays behind, the Tau bus and Aeon's home among it.
fn inherits(name: &OsStr) -> bool {
    const KEPT: [&str; 22] = [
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
    ];
    let Some(name) = name.to_str() else { return false };
    KEPT.iter().any(|kept| name.eq_ignore_ascii_case(kept)) || name.starts_with("LC_")
}

/// An empty directory of the run's own, removed when the run is over.
struct Room(PathBuf);

impl Room {
    fn new(name: &str) -> std::io::Result<Room> {
        let path = std::env::temp_dir().join(format!("aeon-{name}"));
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

/// What Claude Code's stream has shown so far.
#[derive(Default)]
struct Proof {
    session: Option<String>,
    answer: Option<Answer>,
}

fn unproven<T>(why: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Unproven(why.into()))
}

impl Proof {
    /// Reads one line of the stream. The first event must say that the run has no tools,
    /// servers, commands or skills; after it, no hook may run and no tool may be used.
    fn see(&mut self, line: &str) -> Result<(), Failure> {
        let Ok(event) = serde_json::from_str::<Value>(line) else { return Ok(()) };
        let kind = event["type"].as_str().unwrap_or_default();
        let subtype = event["subtype"].as_str().unwrap_or_default();
        match (kind, subtype) {
            ("system", "init") => {
                if self.session.is_some() {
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
                let session = event["session_id"].as_str().unwrap_or_default();
                let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
                if !(8..=64).contains(&session.len()) || !session.chars().all(plain) {
                    return unproven("Claude Code did not name its session");
                }
                self.session = Some(session.to_owned());
            }
            ("system", hook) if hook.starts_with("hook") => return unproven("a hook ran"),
            ("assistant" | "user" | "result", _) if self.session.is_none() => {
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

/// Removes any transcript Claude Code kept for `session`, and says whether there was one.
async fn forget_history(claude_dir: &Path, session: &str) -> bool {
    let Ok(mut projects) = tokio::fs::read_dir(claude_dir.join("projects")).await else {
        return false;
    };
    let mut kept = false;
    while let Ok(Some(project)) = projects.next_entry().await {
        let transcript = project.path().join(format!("{session}.jsonl"));
        if tokio::fs::try_exists(&transcript).await.unwrap_or(false) {
            kept = true;
            if let Err(err) = tokio::fs::remove_file(&transcript).await {
                eprintln!("aeon: could not remove {}: {err}", transcript.display());
            }
        }
    }
    kept
}

fn failed(why: impl std::fmt::Display) -> Failure {
    Failure::Failed(why.to_string())
}

/// One answer from `adapter`'s CLI to `message` under the instructions `system`. The CLI
/// runs in an empty directory with a bare environment, is watched as it goes, and is
/// killed with its whole process group at the first sign that it could act, when it takes
/// too long, or when the caller stops waiting.
pub(crate) async fn run(
    ctx: &Ctx,
    adapter: Adapter,
    system: &str,
    message: &str,
) -> Result<Answer, Failure> {
    let path = orchestrator::agent_path(ctx).map_err(failed)?;
    let program = find_on_path(adapter.program(), &path)
        .await
        .map_err(|(_, why)| failed(why.unwrap_or_else(|| "its CLI is missing".into())))?;
    let room = Room::new(&ctx.store.random_name().map_err(failed)?).map_err(failed)?;
    let mut command = Command::new(program);
    command.args(adapter.arguments(system)).current_dir(&room.0).env_clear();
    command.envs(std::env::vars_os().filter(|(name, _)| inherits(name))).env("PATH", &path);
    contain(&mut command);
    command.stdin(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().map_err(|err| failed(format!("could not start: {err}")))?;
    let pgid = child.id().expect("a child that was just spawned has a pid") as libc::pid_t;
    // Declared after `child` so it drops first, while the leader still holds the group id.
    let mut group = GroupKill(Some(pgid));
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut proof = Proof::default();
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
    let status = match tokio::time::timeout(ANSWER_WITHIN, watch).await {
        Ok(status) => status?,
        Err(_) => return Err(failed(format!("no answer within {}s", ANSWER_WITHIN.as_secs()))),
    };
    group.0 = None;
    let Some(session) = proof.session else {
        return unproven(format!(
            "this Claude Code could not be started bare ({status}); it may need an update"
        ));
    };
    let history = ctx.claude_dir().map_err(failed)?;
    if forget_history(&history, &session).await {
        return unproven("Claude Code kept the conversation in its history");
    }
    if !room.is_empty() {
        return unproven("something wrote files where Claude Code ran");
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

    fn watch(lines: &[&str]) -> Result<Proof, String> {
        let mut proof = Proof::default();
        for line in lines {
            match proof.see(line) {
                Ok(()) => {}
                Err(Failure::Unproven(why)) => return Err(format!("unproven: {why}")),
                Err(Failure::Failed(why)) => return Err(format!("failed: {why}")),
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
            INIT.replace("6f7e468f-4de5-494b-97b8-80378faff7d7", "../../etc"),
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
        let arguments = Adapter::ClaudeCode.arguments("fixed");
        for flag in ["--safe-mode", "--strict-mcp-config", "--no-session-persistence"] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        let empty_after = |flag: &str| {
            let at = arguments.iter().position(|argument| argument == flag).unwrap();
            arguments[at + 1].is_empty()
        };
        assert!(empty_after("--tools") && empty_after("--setting-sources"));
        for kept in ["HOME", "PATH_NOT", "LC_ALL", "https_proxy", "CLAUDE_CONFIG_DIR"] {
            assert_eq!(inherits(OsStr::new(kept)), kept != "PATH_NOT", "{kept}");
        }
        let left = ["TAU_BUS", "TAU_NAME", "AEON_HOME", "AEON_AGENT", "ANTHROPIC_API_KEY"];
        assert!(left.iter().all(|name| !inherits(OsStr::new(name))));
    }
}
