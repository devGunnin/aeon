//! Runs one agent through the `pneuma` CLI and reads its JSON lines. The CLI is the
//! whole contract: Agora knows nothing about Claude Code or Codex beyond the engine name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::shell::without_provider_keys;

/// How long a stopped `pneuma` gets to print `done` before its group is killed.
const STOP_GRACE: Duration = Duration::from_secs(15);
const STDERR_TAIL_BYTES: usize = 2000;
const STDERR_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Default)]
pub struct RunSpec {
    pub engine: String,
    pub model: String,
    pub effort: Option<String>,
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub time_limit_secs: Option<i64>,
    pub extra_system: Option<String>,
    pub prompt: String,
    pub env: Vec<(String, OsString)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct Tokens {
    #[serde(default)]
    pub input: i64,
    #[serde(default)]
    pub output: i64,
    #[serde(default)]
    pub cache_read: i64,
    #[serde(default)]
    pub cache_write: i64,
}

impl Tokens {
    pub fn total(self) -> i64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Done {
    /// `ok`, `failed`, `timed_out` or `cancelled`.
    pub status: String,
    #[serde(default)]
    pub final_text: String,
    #[serde(default)]
    pub tokens: Tokens,
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub seconds: f64,
    pub session: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Not a Pneuma line: the process was started with this pid.
    #[serde(skip)]
    Spawned {
        pid: u32,
    },
    Session {
        id: String,
    },
    Text {
        text: String,
    },
    Tool {
        name: String,
        #[serde(default)]
        summary: String,
    },
    Usage {
        #[serde(flatten)]
        tokens: Tokens,
        cost_usd: Option<f64>,
    },
    Done(Done),
    /// A line type this version does not know: ignored, as the contract may grow.
    #[serde(other)]
    Unknown,
}

/// A stop request for one run, with the reason the caller attaches.
#[derive(Clone)]
pub struct Cancel<R: Clone + Send + Sync + 'static> {
    reason: Arc<watch::Sender<Option<R>>>,
}

impl<R: Clone + Send + Sync + 'static> Default for Cancel<R> {
    fn default() -> Self {
        Cancel { reason: Arc::new(watch::channel(None).0) }
    }
}

impl<R: Clone + Send + Sync + 'static> Cancel<R> {
    /// The first reason wins: a later one never rewrites why the run stopped.
    pub fn cancel(&self, reason: R) {
        self.reason.send_if_modified(|current| {
            let first = current.is_none();
            if first {
                *current = Some(reason);
            }
            first
        });
    }

    pub fn reason(&self) -> Option<R> {
        self.reason.borrow().clone()
    }

    async fn cancelled(&self) {
        let mut seen = self.reason.subscribe();
        // The sender lives in `self`, so the channel cannot close while we wait.
        let _ = seen.wait_for(|reason| reason.is_some()).await;
    }
}

fn failed(error: String) -> Done {
    Done { status: "failed".into(), error: Some(error), ..Done::default() }
}

fn command(bin: &Path, spec: &RunSpec) -> Command {
    let mut command = Command::new(bin);
    without_provider_keys(&mut command);
    command.arg("run").args(["--engine", &spec.engine, "--model", &spec.model]);
    command.arg("--cwd").arg(&spec.cwd);
    let optional = [
        ("--effort", spec.effort.clone()),
        ("--resume", spec.resume.clone()),
        ("--time-limit", spec.time_limit_secs.map(|secs| secs.to_string())),
        ("--extra-system", spec.extra_system.clone()),
    ];
    for (flag, value) in optional {
        if let Some(value) = value {
            command.arg(format!("{flag}={value}"));
        }
    }
    // `-` makes Pneuma read the prompt from stdin: no length limit, nothing in `ps`.
    command.arg("-").envs(spec.env.iter().map(|(key, value)| (key, value)));
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group: a Ctrl-C at the daemon's terminal does not reach it.
    command.process_group(0);
    command
}

/// Runs the agent to its end and returns Pneuma's `done`. Every failure to run it, or a
/// stream that ends without `done`, comes back as a `failed` result, never as nothing.
pub async fn run<R: Clone + Send + Sync + 'static>(
    bin: &Path,
    spec: &RunSpec,
    cancel: &Cancel<R>,
    mut on_event: impl FnMut(&Event),
) -> Done {
    assert!(!spec.prompt.is_empty(), "a run needs a prompt");
    assert!(spec.cwd.is_absolute(), "the working directory must be absolute");
    let mut child = match command(bin, spec).spawn() {
        Ok(child) => child,
        Err(err) => return failed(format!("could not start `{}`: {err}", bin.display())),
    };
    let pid = child.id().expect("a child that was just spawned has a pid");
    on_event(&Event::Spawned { pid });
    let mut stdin = child.stdin.take().expect("stdin is piped");
    if let Err(err) = stdin.write_all(spec.prompt.as_bytes()).await {
        signal(pid as i32, libc::SIGTERM);
        return failed(format!("could not hand the prompt to pneuma: {err}"));
    }
    drop(stdin);
    let stderr = tokio::spawn(read_tail(child.stderr.take().expect("stderr is piped")));
    let done = read_events(&mut child, pid, cancel, &mut on_event).await;
    let status = child.wait().await;
    // A process the agent left behind may hold stderr open: do not wait for it.
    let stderr = tokio::time::timeout(STDERR_WAIT, stderr).await;
    let stderr = stderr.ok().and_then(Result::ok).unwrap_or_default();
    done.unwrap_or_else(|| {
        failed(format!("pneuma ended without a result ({status:?}): {}", stderr.trim()))
    })
}

async fn read_events<R: Clone + Send + Sync + 'static>(
    child: &mut Child,
    pid: u32,
    cancel: &Cancel<R>,
    on_event: &mut impl FnMut(&Event),
) -> Option<Done> {
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let mut done = None;
    let mut stopping = false;
    let kill_at = tokio::time::sleep(Duration::MAX);
    tokio::pin!(kill_at);
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { break };
                let Ok(event) = serde_json::from_str::<Event>(&line) else { continue };
                on_event(&event);
                // `done` is the last line by contract; whatever still holds the pipe is not awaited.
                if let Event::Done(result) = event {
                    done = Some(result);
                    break;
                }
            }
            _ = cancel.cancelled(), if !stopping => {
                stopping = true;
                signal(pid as i32, libc::SIGTERM);
                kill_at.as_mut().reset(tokio::time::Instant::now() + STOP_GRACE);
            }
            _ = &mut kill_at => {
                signal(-(pid as i32), libc::SIGKILL);
                break;
            }
        }
    }
    done
}

async fn read_tail(mut stderr: impl AsyncReadExt + Unpin) -> String {
    let mut bytes = Vec::new();
    // A read error only shortens the diagnostic text; the run's result does not depend on it.
    let _ = stderr.read_to_end(&mut bytes).await;
    let from = bytes.len().saturating_sub(STDERR_TAIL_BYTES);
    String::from_utf8_lossy(&bytes[from..]).into_owned()
}

/// Sends `signal` to a process (or, for a negative id, a process group) we started.
pub fn signal(pid: i32, signal: i32) {
    assert!(pid != 0 && pid != -1 && pid != 1, "refusing to signal pid {pid}");
    // SAFETY: kill has no memory effects; a stale pid yields ESRCH, which is fine here.
    unsafe {
        libc::kill(pid, signal);
    }
}

pub fn is_alive(pid: i32) -> bool {
    assert!(pid > 1, "not a pid of ours: {pid}");
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_line_of_the_contract() {
        let usage = r#"{"type":"usage","input":4,"output":80,"cache_read":9,"cache_write":7,"cost_usd":null}"#;
        let tokens = Tokens { input: 4, output: 80, cache_read: 9, cache_write: 7 };
        assert_eq!(
            serde_json::from_str::<Event>(usage).unwrap(),
            Event::Usage { tokens, cost_usd: None }
        );
        assert_eq!(tokens.total(), 100);
        let done = r#"{"type":"done","status":"ok","final_text":"hi","tokens":{"input":1,"output":2,"cache_read":3,"cache_write":4},"cost_usd":0.5,"seconds":4.5,"session":"s1"}"#;
        let Event::Done(done) = serde_json::from_str::<Event>(done).unwrap() else { panic!() };
        assert_eq!((done.status.as_str(), done.session.as_deref()), ("ok", Some("s1")));
        assert_eq!((done.tokens.total(), done.cost_usd), (10, Some(0.5)));
        let tool = r#"{"type":"tool","name":"Bash","summary":"ls"}"#;
        let expected = Event::Tool { name: "Bash".into(), summary: "ls".into() };
        assert_eq!(serde_json::from_str::<Event>(tool).unwrap(), expected);
        let future = r#"{"type":"something_new","x":1}"#;
        assert_eq!(serde_json::from_str::<Event>(future).unwrap(), Event::Unknown);
    }

    #[test]
    fn the_first_cancel_reason_wins() {
        let cancel = Cancel::<&str>::default();
        assert_eq!(cancel.reason(), None);
        cancel.cancel("operator");
        cancel.cancel("shutdown");
        assert_eq!(cancel.reason(), Some("operator"));
    }
}
