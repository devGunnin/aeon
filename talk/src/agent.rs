//! A warm CLI is a spare which has never received user input. A process that has
//! answered once holds conversation history in memory, even with persistence off.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};

// Safe mode still loads built-in plugins. The init frame independently checks
// the resolved plugin list, including newly bundled ones.
const SETTINGS: &str = r#"{
  "enabledPlugins": {
    "cc-plugin-agents-md@builtin": false,
    "cc-plugin-privacy@builtin": false,
    "cc-plugin-plugin-authoring@builtin": false,
    "cc-plugin-flag-gate@builtin": false,
    "cc-plugin-flag@builtin": false,
    "cc-plugin-verbs@builtin": false
  },
  "disableAllHooks": true,
  "disableClaudeAiConnectors": true
}"#;

const IDLE: Duration = Duration::from_secs(60);
/// How long an affirmative usage check covers new turns.
const INCLUDED: Duration = Duration::from_secs(300);
const DEADLINE: Duration = Duration::from_secs(90);
const OUTPUT_BYTES: u64 = 512 * 1024;

pub struct Agent {
    home: PathBuf,
    state: Arc<Mutex<State>>,
    // Held through a check, so a turn waits for one that warming began instead of repeating it.
    included: tokio::sync::Mutex<Option<(String, Instant)>>,
}

#[derive(Default)]
struct State {
    // A typed question on another device must not cut off the voice answer.
    active: [Option<oneshot::Sender<()>>; 2],
    spare: Option<Spare>,
}

struct Spare {
    cli: Cli,
    deadline: Instant,
    timer: tokio::task::JoinHandle<()>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(spare) = &self.spare {
            spare.timer.abort();
        }
    }
}

impl Agent {
    pub fn new(home: &Path) -> Self {
        Self { home: home.to_owned(), state: Arc::default(), included: Default::default() }
    }

    /// Gets the slow steps of the next turn out of its way while the Captain still speaks:
    /// the usage check and the start of a CLI. Sends the model nothing.
    pub async fn warm(&self, system: &str, model: &str, effort: &str) -> Result<()> {
        let host = Host::local()?;
        let token = host.subscription()?;
        self.check(&token, INCLUDED / 2).await?;
        self.warm_with(&host, [system, model, effort], IDLE, &token)
    }

    fn warm_with(
        &self,
        host: &Host,
        options: [&str; 3],
        idle: Duration,
        token: &str,
    ) -> Result<()> {
        host.check_policy()?;
        ensure!(host.subscription()? == token, "Claude login changed. Please ask again.");
        let spare = self.take_spare();
        let cli = match spare {
            Some(cli) if cli.fits(options, token)? => cli,
            _ => Cli::start(host, &self.home, options, token)?,
        };
        self.keep(cli, idle);
        Ok(())
    }

    async fn check(&self, token: &str, max_age: Duration) -> Result<()> {
        let mut included = self.included.lock().await;
        if !included.as_ref().is_some_and(|(of, at)| of == token && at.elapsed() < max_age) {
            *included = None;
            check_included(token).await?;
            *included = Some((token.to_owned(), Instant::now()));
        }
        Ok(())
    }

    fn take_spare(&self) -> Option<Cli> {
        self.state.lock().unwrap().spare.take().map(|spare| {
            spare.timer.abort();
            spare.cli
        })
    }

    fn keep(&self, cli: Cli, idle: Duration) {
        let mut state = self.state.lock().unwrap();
        let weak = Arc::downgrade(&self.state);
        let deadline = Instant::now() + idle;
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(state) = weak.upgrade() {
                let mut state = state.lock().unwrap();
                if state.spare.as_ref().is_some_and(|spare| spare.deadline <= Instant::now()) {
                    state.spare.take();
                }
            }
        });
        if let Some(old) = state.spare.replace(Spare { cli, deadline, timer }) {
            old.timer.abort();
        }
    }

    pub async fn ask(
        &self,
        system: &str,
        input: &str,
        model: &str,
        effort: &str,
        voice: bool,
    ) -> Result<String> {
        let host = Host::local()?;
        let token = host.subscription()?;
        self.check(&token, INCLUDED).await?;
        self.ask_with(&host, [system, model, effort], input, IDLE, &token, voice).await
    }

    async fn ask_with(
        &self,
        host: &Host,
        options: [&str; 3],
        input: &str,
        idle: Duration,
        verified: &str,
        voice: bool,
    ) -> Result<String> {
        let lane = usize::from(voice);
        let (cancel, mut cancelled) = oneshot::channel();
        // Closing the previous sender interrupts a blocked read or write.
        self.state.lock().unwrap().active[lane] = Some(cancel);
        let spare = self.take_spare();

        let generate = async {
            host.check_policy()?;
            let token = host.subscription()?;
            ensure!(token == verified, "Claude login changed. Please ask again.");
            let mut cli = match spare {
                Some(cli) if cli.fits(options, &token)? => cli,
                _ => Cli::start(host, &self.home, options, &token)?,
            };
            cli.room.check()?;
            // The answer may ask for a read that takes milliseconds, so the CLI for the turn
            // after it starts now. Warming is opportunistic and cannot fail this answer.
            let next = Cli::start(host, &self.home, options, &token).ok();
            let answer = cli.generate(input).await?;
            cli.room.check()?;
            drop(cli);
            host.check_policy()?;
            let current = host.subscription()?;
            ensure!(current == token, "Claude subscription changed during generation");
            Ok::<_, anyhow::Error>((answer, next))
        };
        let (answer, next) = tokio::select! {
            biased;
            _ = &mut cancelled => bail!("Talk generation superseded"),
            result = timeout(DEADLINE, generate) => result.context("Talk generation timed out")??,
        };

        {
            let mut state = self.state.lock().unwrap();
            ensure!(
                matches!(cancelled.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
                "Talk generation superseded"
            );
            state.active[lane].take();
        }
        if let Some(cli) = next {
            self.keep(cli, idle);
        }
        Ok(answer)
    }
}

struct Host {
    program: PathBuf,
    config: PathBuf,
    profile: PathBuf,
    policy: PathBuf,
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<T> {
    let mut bytes = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "Claude configuration exceeds size limit");
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Deserialize)]
struct Profile {
    #[serde(rename = "oauthAccount")]
    account: Account,
}

#[derive(Deserialize)]
struct Account {
    #[serde(rename = "hasExtraUsageEnabled")]
    credits_enabled: bool,
}

const CREDIT_CHECK: &str = "Talk needs paid extra usage off. In Claude Settings → Usage, turn off usage credits and auto-reload. Then sign in again on the Aeon computer with claude auth login.";

// Claude's local account cache can lag a change to paid overflow. Check the
// signed-in account too, once per login and at most five minutes before a turn.
// Like Aeon's Usage view, send the expiring OAuth header over stdin only.
async fn check_included(token: &str) -> Result<()> {
    let retry =
        "Cannot verify included usage. Check your connection and Claude sign-in, then try again.";
    let mut child = Command::new("curl")
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "8",
            "-H",
            "@-",
            "https://api.anthropic.com/api/oauth/usage",
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("Install curl to check included Claude usage")?;
    let headers = format!("Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\n");
    child.stdin.take().unwrap().write_all(headers.as_bytes()).await.context(retry)?;
    let output =
        timeout(Duration::from_secs(10), child.wait_with_output()).await.context(retry)??;
    ensure!(output.status.success(), retry);
    let usage: Value = serde_json::from_slice(&output.stdout).context(retry)?;
    ensure!(usage["extra_usage"]["is_enabled"] == false, CREDIT_CHECK);
    Ok(())
}

impl Host {
    fn local() -> Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").context("HOME is missing")?);
        let custom = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
        let (config, profile) = match custom {
            Some(dir) => (PathBuf::from(&dir), PathBuf::from(dir).join(".claude.json")),
            None => (home.join(".claude"), home.join(".claude.json")),
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        use std::os::unix::fs::PermissionsExt;
        let program = std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("claude"))
            .find(|p| {
                p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
            .context("Claude Code is missing from PATH")?;
        let policy = if cfg!(target_os = "macos") {
            "/Library/Application Support/ClaudeCode"
        } else {
            "/etc/claude-code"
        };
        Ok(Self { program, config, profile, policy: policy.into() })
    }

    // Read the saved subscription only. The private CLI home receives the expiring
    // access token, never the refresh token, API credentials, or global settings.
    fn subscription(&self) -> Result<String> {
        let profile: Profile = read_json(&self.profile, 32 * 1024 * 1024).context(CREDIT_CHECK)?;
        ensure!(!profile.account.credits_enabled, CREDIT_CHECK);
        let login: Value = read_json(&self.config.join(".credentials.json"), 1024 * 1024)
            .context("Run claude auth login on the host to save a personal subscription login")?;
        let oauth = &login["claudeAiOauth"];
        ensure!(
            matches!(oauth["subscriptionType"].as_str(), Some("pro" | "max" | "ultra")),
            "Sign in to a personal Claude subscription with claude auth login"
        );
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        ensure!(
            oauth["expiresAt"].as_u64().is_some_and(|expiry| u128::from(expiry) > now),
            "Run Claude Code on the host to refresh the subscription login"
        );
        Ok(oauth["accessToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Missing Claude OAuth access token")?
            .to_owned())
    }

    fn check_policy(&self) -> Result<()> {
        for name in ["managed-settings.json", "managed-settings.d", "managed-mcp.json"] {
            match fs::symlink_metadata(self.policy.join(name)) {
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Ok(m) if m.is_dir() && fs::read_dir(self.policy.join(name))?.next().is_none() => (),
                _ => bail!("Use a personal Claude installation without managed tools or policy"),
            }
        }
        check_remote_policy(&self.config)?;
        #[cfg(target_os = "macos")]
        {
            let root = Path::new("/Library/Managed Preferences");
            let entries = match fs::read_dir(root) {
                Ok(entries) => entries,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            for entry in entries {
                let entry = entry?;
                ensure!(
                    entry.file_name() != "com.anthropic.claudecode.plist",
                    "Claude has device policy"
                );
                if entry.file_type()?.is_dir() {
                    ensure!(
                        !entry.path().join("com.anthropic.claudecode.plist").try_exists()?,
                        "Claude has user policy"
                    );
                }
            }
        }
        #[cfg(target_os = "linux")]
        ensure!(
            !fs::read_to_string("/proc/sys/kernel/osrelease")?
                .to_ascii_lowercase()
                .contains("microsoft"),
            "Run Talk on a Linux host where Claude device policy can be verified outside WSL"
        );
        Ok(())
    }
}

fn check_remote_policy(config: &Path) -> Result<()> {
    let path = config.join("remote-settings.json");
    if path.try_exists()? {
        ensure!(
            read_json::<Value>(&path, 1024 * 1024)?.as_object().is_some_and(|map| map.is_empty()),
            "Use a personal subscription without managed account settings"
        );
    }
    Ok(())
}

struct Room(PathBuf);

impl Room {
    fn new() -> Result<(Self, String)> {
        let mut random = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        random[6] = (random[6] & 15) | 0x40;
        random[8] = (random[8] & 63) | 0x80;
        let hex = format!("{:032x}", u128::from_be_bytes(random));
        let id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        let dir = std::env::temp_dir().join(format!("talk-{id}"));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let room = Self(dir);
        fs::create_dir(room.0.join("work"))?;
        Ok((room, id))
    }

    fn check(&self) -> Result<()> {
        ensure!(
            fs::read_dir(self.0.join("work"))?.next().is_none(),
            "Claude wrote files in its working directory"
        );
        check_remote_policy(&self.0.join("config"))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Cli {
    child: Child,
    room: Room,
    session: String,
    options: [String; 3],
    token: String,
}

impl Cli {
    fn start(host: &Host, home: &Path, options: [&str; 3], token: &str) -> Result<Self> {
        let [system, model, effort] = options;
        let (room, session) = Room::new()?;
        let mut cmd = Command::new(&host.program);
        cmd.env_clear()
            .current_dir(room.0.join("work"))
            .env("HOME", &room.0)
            .env("CLAUDE_CONFIG_DIR", room.0.join("config"))
            .env("PATH", "/usr/bin:/bin")
            .env("AEON_HOME", home)
            .env("AEON_AGENT", "talk")
            .env("CLAUDE_CODE_OAUTH_TOKEN", token)
            .env("CLAUDE_CODE_MAX_RETRIES", "0")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1")
            .env("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")
            .env("CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS", "1")
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .env("CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK", "1")
            .env("CLAUDE_CODE_DISABLE_ADVISOR_TOOL", "1")
            .env("CLAUDE_CODE_DISABLE_FAST_MODE", "1")
            .args([
                "-p",
                "--safe-mode",
                "--restricted",
                "--tools",
                "",
                "--strict-mcp-config",
                "--setting-sources",
                "",
                "--settings",
                SETTINGS,
                "--disable-slash-commands",
                "--no-session-persistence",
                "--no-chrome",
                "--permission-mode",
                "dontAsk",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-hook-events",
                "--max-turns",
                "1",
                "--session-id",
                &session,
                "--model",
                model,
                "--effort",
                effort,
                "--system-prompt",
                system,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id() as libc::pid_t;
            // SAFETY: both system calls are async-signal-safe between fork and exec.
            unsafe {
                cmd.pre_exec(move || {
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
        let child = cmd.spawn().context("Could not start Claude Code")?;
        Ok(Self {
            child,
            room,
            session,
            options: options.map(str::to_owned),
            token: token.to_owned(),
        })
    }

    fn fits(&self, options: [&str; 3], token: &str) -> Result<bool> {
        Ok(self.options == options && self.token == token && self.ready_for_input()?)
    }

    fn ready_for_input(&self) -> Result<bool> {
        // A closed pipe or unsolicited output invalidates a spare. Check before
        // sending any input, so a dead spare can be replaced without a retry.
        let fd = self.child.stdout.as_ref().context("Missing spare stdout")?.as_raw_fd();
        let mut pollfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: the fd and the one-element poll array live through this call.
        match unsafe { libc::poll(&mut pollfd, 1, 0) } {
            -1 => Err(std::io::Error::last_os_error().into()),
            0 => Ok(true),
            _ => Ok(false),
        }
    }

    async fn generate(&mut self, input: &str) -> Result<String> {
        let mut frame = serde_json::to_vec(&json!({"type":"user", "session_id":self.session,
            "parent_tool_use_id":null, "message":{"role":"user","content":[{"type":"text","text":input}]}}))?;
        frame.push(b'\n');
        let mut stdin = self.child.stdin.take().context("Missing Claude stdin")?;
        stdin.write_all(&frame).await?;
        drop(stdin);
        let stdout = self.child.stdout.take().context("Missing Claude stdout")?;
        let mut stream = BufReader::new(stdout).take(OUTPUT_BYTES + 1);
        let mut line = Vec::new();
        let mut started = false;
        let mut answer = None;
        while stream.read_until(b'\n', &mut line).await? > 0 {
            ensure!(stream.limit() > 0, "Claude output exceeded its limit");
            let event: Value = serde_json::from_slice(&line).context("Invalid Claude stream")?;
            ensure!(
                answer.is_none() || event["type"] == "rate_limit_event",
                "Unexpected event after the Claude result"
            );
            let text = observe(&event, &self.session, &mut started)?;
            if let Some(text) = text {
                ensure!(answer.replace(text).is_none(), "Duplicate Claude result");
            }
            line.clear();
        }
        let answer = answer.context("Claude ended without an answer. Check the model in Talk settings and sign in on the host")?;
        // Observe exit without reaping. Drop can still kill descendants even on
        // a normal exit; Tokio reaps the leader after the group has been killed.
        let pid = self.child.id().context("Claude process already reaped")?;
        loop {
            {
                let mut status = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
                // SAFETY: waitid writes one siginfo_t. WNOHANG leaves si_pid zero
                // when there is no exit to report. The Child owns the leader PID.
                unsafe {
                    if libc::waitid(
                        libc::P_PID,
                        pid,
                        status.as_mut_ptr(),
                        libc::WNOHANG | libc::WEXITED | libc::WNOWAIT,
                    ) < 0
                    {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    let status = status.assume_init();
                    if status.si_pid() != 0 {
                        ensure!(
                            status.si_code == libc::CLD_EXITED && status.si_status() == 0,
                            "Claude Code exited unsuccessfully"
                        );
                        return Ok(answer);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            // SAFETY: an unreaped child leader owns this process group ID.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

fn observe(event: &Value, session: &str, started: &mut bool) -> Result<Option<String>> {
    ensure!(
        event["session_id"].as_str() == Some(session) && event["parent_tool_use_id"].is_null(),
        "Unexpected Claude session or subagent"
    );
    match (event["type"].as_str(), event["subtype"].as_str()) {
        (Some("system"), Some("init")) if !*started => {
            for key in ["tools", "mcp_servers", "skills", "slash_commands", "plugins"] {
                ensure!(
                    event[key].as_array().is_some_and(Vec::is_empty),
                    "Check your Claude Code installation. Talk needs an empty {key} list"
                );
            }
            ensure!(
                event
                    .get("agents")
                    .is_none_or(|agents| agents.as_array().is_some_and(Vec::is_empty)),
                "Claude loaded agents"
            );
            ensure!(
                matches!(event["apiKeySource"].as_str(), Some("none" | "oauth")),
                "Claude reported API key authentication"
            );
            ensure!(
                event
                    .get("additional_directories")
                    .is_none_or(|dirs| dirs.as_array().is_some_and(Vec::is_empty)),
                "Claude loaded additional directories"
            );
            *started = true;
        }
        // Reasoning models emit progress notices even with no tools available.
        (Some("system"), Some("thinking_tokens" | "status")) if *started => {}
        (Some("assistant"), _) if *started => {
            let blocks =
                event["message"]["content"].as_array().context("Invalid assistant content")?;
            ensure!(
                blocks.iter().all(|b| matches!(
                    b["type"].as_str(),
                    Some("text" | "thinking" | "redacted_thinking")
                )),
                "Claude attempted a tool or non-text action"
            );
        }
        (Some("rate_limit_event"), _) => {
            let rate = &event["rate_limit_info"];
            ensure!(
                rate.is_object()
                    && rate["isUsingOverage"] == false
                    && matches!(rate["status"].as_str(), Some("allowed" | "allowed_warning"))
                    && !matches!(
                        rate["overageStatus"].as_str(),
                        Some("allowed" | "allowed_warning")
                    ),
                "Claude reported a subscription limit or usage credits"
            );
        }
        (Some("result"), Some("success")) if *started => {
            ensure!(
                event["is_error"] == false
                    && event["num_turns"] == 1
                    && event["permission_denials"].as_array().is_some_and(Vec::is_empty),
                "Claude did not complete one tool-free turn"
            );
            return Ok(Some(
                event["result"].as_str().context("Missing Claude result text")?.to_owned(),
            ));
        }
        _ => bail!(
            "Claude returned {} / {}. Check available usage or choose a different model.",
            event["type"].as_str().unwrap_or("unknown"),
            event["subtype"].as_str().unwrap_or("unspecified")
        ),
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const MOCK: &str = r#"#!/usr/bin/python3
import json, os, sys, time
from pathlib import Path
args = sys.argv[1:]
arg = lambda name: args[args.index(name) + 1]
root = Path(__file__).parent
pid = str(os.getpid())
assert arg('--tools') == arg('--setting-sources') == ''
assert all(flag in args for flag in ('--safe-mode', '--strict-mcp-config', '--no-session-persistence', '--disable-slash-commands'))
assert os.environ['CLAUDE_CODE_OAUTH_TOKEN'] == 'fake-subscription-token'
assert os.environ['CLAUDE_CODE_DISABLE_ATTACHMENTS'] == '1'
assert not any(k in os.environ for k in ('ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','TAU_BUS','ANTHROPIC_BASE_URL'))
assert Path.cwd().parent == Path.home() and not any(Path.cwd().iterdir())
(root / ('ready-' + pid)).touch()
session = arg('--session-id')
frame = json.loads(sys.stdin.readline())
assert frame['type'] == 'user' and frame['session_id'] == session
text = frame['message']['content'][0]['text']
def emit(**event):
    print(json.dumps(dict(session_id=session, **event)), flush=True)
if text == 'stall':
    import subprocess
    descendant = subprocess.Popen(['/bin/sleep', '60'])
    (root / 'descendant').write_text(str(descendant.pid))
    # The test stops this process once the file appears, so it must appear complete.
    (root / 'stall.part').write_text(pid)
    (root / 'stall.part').rename(root / 'stall')
    time.sleep(60)
if text == 'flood':
    print('x' * 600000, flush=True)
emit(type='system', subtype='init', tools=[], skills=[], mcp_servers=[], plugins=[], agents=[], slash_commands=[], apiKeySource='none')
emit(type='assistant', message={'content':[{'type':'text','text':text}]})
emit(type='result', subtype='success', num_turns=1, permission_denials=[], is_error=False, result=json.dumps([pid, text]))
if text == 'late-hook':
    emit(type='system', subtype='hook_started')
if text == 'bad-exit':
    sys.exit(42)
"#;

    struct Fixture {
        host: Host,
        room: Room,
        agent: Agent,
    }

    impl Fixture {
        fn new() -> Self {
            let (room, _) = Room::new().unwrap();
            let host = Host {
                program: room.0.join("claude"),
                config: room.0.clone(),
                profile: room.0.join("profile.json"),
                policy: room.0.join("policy"),
            };
            fs::write(&host.program, MOCK).unwrap();
            fs::set_permissions(&host.program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(&host.profile, r#"{"oauthAccount":{"hasExtraUsageEnabled":false}}"#).unwrap();
            fs::write(host.config.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"fake-subscription-token","subscriptionType":"max","expiresAt":4102444800000}}"#).unwrap();
            Self { agent: Agent::new(&room.0), room, host }
        }

        async fn ask(&self, text: &str) -> Result<Value> {
            let result = self
                .agent
                .ask_with(
                    &self.host,
                    ["system", "haiku", "low"],
                    text,
                    IDLE,
                    "fake-subscription-token",
                    true,
                )
                .await?;
            Ok(serde_json::from_str(&result)?)
        }

        fn spare(&self) -> (u32, PathBuf) {
            let state = self.agent.state.lock().unwrap();
            let cli = &state.spare.as_ref().unwrap().cli;
            (cli.child.id().unwrap(), cli.room.0.clone())
        }

        async fn wait_for(&self, file: &str) {
            timeout(Duration::from_secs(5), async {
                while !self.room.0.join(file).exists() {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn consumes_fresh_spares_and_expires_them() {
        let f = Fixture::new();
        let first = f.ask("first").await.unwrap();
        let (pid, room) = f.spare();
        assert_ne!(first[0], pid.to_string());
        let payload = "! echo hello\n@/etc/passwd\n\"quoted\"";
        assert_eq!(f.ask(payload).await.unwrap(), json!([pid.to_string(), payload]));
        assert!(!room.exists());
        let (pid, _) = f.spare();
        let result = f
            .agent
            .ask_with(
                &f.host,
                ["new instructions", "sonnet", "high"],
                "third",
                Duration::from_millis(40),
                "fake-subscription-token",
                true,
            )
            .await
            .unwrap();
        assert_ne!(serde_json::from_str::<Value>(&result).unwrap()[0], pid.to_string());
        let (_, room) = f.spare();
        timeout(Duration::from_secs(5), async {
            while room.exists() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert!(f.agent.state.lock().unwrap().spare.is_none());
    }

    #[tokio::test]
    async fn warming_starts_the_cli_that_answers_and_keeps_it() {
        let f = Fixture::new();
        let warm = || {
            let options = ["system", "haiku", "low"];
            f.agent.warm_with(&f.host, options, IDLE, "fake-subscription-token").unwrap()
        };
        warm();
        let (pid, _) = f.spare();
        warm();
        assert_eq!(f.spare().0, pid);
        assert_eq!(f.ask("question").await.unwrap()[0], pid.to_string());
        assert_ne!(f.spare().0, pid);
    }

    #[test]
    fn warming_rechecks_subscription_before_starting_a_cli() {
        let f = Fixture::new();
        let warm = |token| f.agent.warm_with(&f.host, ["system", "haiku", "low"], IDLE, token);
        assert!(warm("stale-token").unwrap_err().to_string().contains("login changed"));
        fs::write(&f.host.profile, r#"{"oauthAccount":{"hasExtraUsageEnabled":true}}"#).unwrap();
        assert!(warm("fake-subscription-token").unwrap_err().to_string().contains("usage credits"));
        assert!(f.agent.state.lock().unwrap().spare.is_none());
    }

    #[tokio::test]
    async fn credit_policy_and_stream_failures_discard_spares() {
        let f = Fixture::new();
        for text in ["flood", "late-hook", "bad-exit"] {
            assert!(f.ask(text).await.is_err(), "{text}");
            assert!(f.agent.state.lock().unwrap().spare.is_none());
        }
        f.ask("warm").await.unwrap();
        let (_, room) = f.spare();
        for profile in ["{}", "malformed", r#"{"oauthAccount":{"hasExtraUsageEnabled":true}}"#] {
            fs::write(&f.host.profile, profile).unwrap();
            assert!(f.ask("blocked").await.unwrap_err().to_string().contains("usage credits"));
            assert!(!room.exists());
        }
        fs::write(f.host.config.join("remote-settings.json"), r#"{"hooks":{}}"#).unwrap();
        assert!(f.ask("blocked").await.unwrap_err().to_string().contains("managed"));
    }

    #[tokio::test]
    async fn caller_drop_and_replacement_both_stop_the_process() {
        let f = Fixture::new();
        for replace in [false, true] {
            f.ask("warm").await.unwrap();
            let (_, room) = f.spare();
            let mut call = Box::pin(f.ask("stall"));
            tokio::select! {
                _ = &mut call => panic!("stall returned"),
                _ = f.wait_for("stall") => (),
            }
            if replace {
                // The other device types while a voice turn is pending.
                let typed = f
                    .agent
                    .ask_with(
                        &f.host,
                        ["system", "haiku", "low"],
                        "typed",
                        IDLE,
                        "fake-subscription-token",
                        false,
                    )
                    .await
                    .unwrap();
                assert_eq!(serde_json::from_str::<Value>(&typed).unwrap()[1], "typed");
                assert!(room.exists());
                let (old, new) = tokio::join!(call, f.ask("replacement"));
                assert!(old.unwrap_err().to_string().contains("superseded"));
                assert_eq!(new.unwrap()[1], "replacement");
            } else {
                drop(call);
            }
            assert!(!room.exists());
            #[cfg(target_os = "linux")]
            for file in ["stall", "descendant"] {
                let pid = fs::read_to_string(f.room.0.join(file)).unwrap();
                timeout(Duration::from_secs(3), async {
                    while fs::read_to_string(format!("/proc/{pid}/stat"))
                        .is_ok_and(|stat| !stat.contains(") Z "))
                    {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                })
                .await
                .expect("Claude group survived cancellation");
            }
            fs::remove_file(f.room.0.join("stall")).unwrap();
        }
    }

    #[test]
    fn requires_a_current_subscription_login() {
        let f = Fixture::new();
        let path = f.host.config.join(".credentials.json");
        for login in [
            json!({"apiKey":"synthetic"}),
            json!({"claudeAiOauth":{"subscriptionType":"free","accessToken":"x","expiresAt":4102444800000_i64}}),
            json!({"claudeAiOauth":{"subscriptionType":"pro","accessToken":"x","expiresAt":1}}),
        ] {
            fs::write(&path, serde_json::to_vec(&login).unwrap()).unwrap();
            assert!(f.host.subscription().is_err());
        }
    }

    #[test]
    fn rejects_unproven_initialization_tools_and_overage() {
        let init = json!({"type":"system","subtype":"init","session_id":"s","tools":[],"skills":[],
            "mcp_servers":[],"plugins":[],"agents":[],"slash_commands":[],"apiKeySource":"none"});
        for field in [
            "tools",
            "skills",
            "plugins",
            "mcp_servers",
            "agents",
            "slash_commands",
            "apiKeySource",
            "session_id",
        ] {
            let mut invalid = init.clone();
            invalid[field] = json!(["unexpected"]);
            assert!(observe(&invalid, "s", &mut false).is_err());
        }
        let mut started = false;
        observe(&init, "s", &mut started).unwrap();
        let progress = json!({"session_id":"s","type":"system","subtype":"thinking_tokens"});
        assert!(observe(&progress, "s", &mut started).unwrap().is_none());
        for event in [
            json!({"type":"assistant","message":{"content":[{"type":"tool_use"}]}}),
            json!({"type":"control_request"}),
            json!({"type":"rate_limit_event","rate_limit_info":{"isUsingOverage":true}}),
            json!({"type":"rate_limit_event","rate_limit_info":{"overageStatus":"allowed"}}),
        ] {
            let mut event = event;
            event["session_id"] = "s".into();
            assert!(observe(&event, "s", &mut started).is_err());
        }
    }
}
