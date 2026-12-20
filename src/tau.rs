//! Runs one agent through the `tau` CLI and reads its JSON lines. The CLI is the
//! whole contract: Aeon knows nothing about Claude Code or Codex beyond the engine name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::redact::{bus_credential, redact_with};
use crate::shell::without_provider_keys;

/// How long a stopped `tau` gets to print `done` before its group is killed.
const STOP_GRACE: Duration = Duration::from_secs(15);
const STDERR_TAIL_BYTES: usize = 2000;
const PIPE_DRAIN_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Default)]
pub struct RunSpec {
    pub engine: String,
    pub model: String,
    pub effort: String,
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
    pub total_tokens: Option<i64>,
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub seconds: f64,
    pub session: Option<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
}

impl Done {
    pub fn usage(&self) -> i64 {
        self.total_tokens.unwrap_or_else(|| self.tokens.total())
    }

    pub(crate) fn includes_prior_turns(&self) -> bool {
        self.warning.as_deref().is_some_and(|warning| {
            warning.ends_with("token counts include the session's earlier runs")
        })
    }

    pub fn cost(&self) -> Option<f64> {
        self.total_cost_usd.or(self.cost_usd)
    }

    /// The warning to record on item `id`, with a way forward when Tau stopped the worker's jobs.
    pub(crate) fn item_warning(&self, id: i64) -> Option<String> {
        let warning = self.warning.as_deref()?;
        if !warning.contains(STOPPED_JOBS) {
            return Some(warning.to_string());
        }
        // First, so that the clipped chat line keeps it.
        Some(format!(
            "the result may be incomplete: `aeon retry {id} --message TEXT` can have the worker \
             rerun what Tau stopped and wait for it. Tau: {warning}"
        ))
    }
}

/// Part of Tau's report that cleanup stopped processes left running outside the CLI's session.
/// Tau does not know which of them the agent's commands started.
const STOPPED_JOBS: &str = "still running outside the CLI's session";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Not a Tau line: the process was started with this pid.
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

pub(crate) fn failed(error: String) -> Done {
    Done { status: "failed".into(), error: Some(error), ..Done::default() }
}

fn command(bin: &Path, spec: &RunSpec) -> Command {
    let mut command = Command::new(bin);
    without_provider_keys(&mut command);
    command.env_remove("TAU_RUN").env_remove("TAU_PARENT").env_remove("TAU_DEPTH");
    command.arg("run").args(["--engine", &spec.engine, "--model", &spec.model]);
    command.arg("--cwd").arg(&spec.cwd);
    command.arg(format!("--effort={}", spec.effort));
    let optional = [
        ("--resume", spec.resume.clone()),
        ("--time-limit", spec.time_limit_secs.map(|secs| secs.to_string())),
        ("--extra-system", spec.extra_system.clone()),
    ];
    for (flag, value) in optional {
        if let Some(value) = value {
            command.arg(format!("{flag}={value}"));
        }
    }
    // `-` makes Tau read the prompt from stdin: no length limit, nothing in `ps`.
    command.arg("-").envs(spec.env.iter().map(|(key, value)| (key, value)));
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group: a Ctrl-C at the daemon's terminal does not reach it.
    command.process_group(0).kill_on_drop(true);
    command
}

/// Returns Tau's result, recovering a lost result from the bus.
/// Without a verified result the run fails with the last available usage.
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
    let env = |name: &str| spec.env.iter().find(|(key, _)| key == name)?.1.to_str();
    let bus = env("TAU_BUS");
    let credential = bus.and_then(bus_credential).map(str::to_owned);
    let stderr = read_tail(child.stderr.take().expect("stderr is piped"), credential);
    tokio::pin!(stderr);
    let mut last = Done::default();
    let mut observe = |event: &Event| {
        match event {
            Event::Session { id } => last.session = Some(id.clone()),
            Event::Usage { tokens, cost_usd } => {
                last.tokens = *tokens;
                last.cost_usd = *cost_usd;
            }
            _ => {}
        }
        on_event(event);
    };
    let (result, tail) = {
        let run = exchange(&mut child, pid, cancel, &spec.prompt, &mut observe);
        tokio::pin!(run);
        tokio::select! {
            tail = &mut stderr => (run.await, tail),
            result = &mut run => {
                let tail = tokio::time::timeout(PIPE_DRAIN_WAIT, stderr).await
                    .unwrap_or_else(|err| Err(std::io::Error::new(std::io::ErrorKind::TimedOut, err)));
                (result, tail)
            }
        }
    };
    let error = match result {
        Ok(done) => return done,
        Err(err) => err,
    };
    let stderr = tail.unwrap_or_else(|err| format!("could not drain stderr: {err}"));
    let why = format!("{error:#}: {}", stderr.trim());
    recover_result(bus, env("TAU_NAME"), last, why).await
}

async fn recover_result(
    bus: Option<&str>,
    name: Option<&str>,
    mut last: Done,
    mut why: String,
) -> Done {
    debug_assert!(last.status.is_empty(), "the foreground stream returned no result");
    debug_assert!(!why.is_empty(), "a lost result needs a failure reason");
    // A streamed session proves this run registered. Before that, /wait could return an old run.
    if let (Some(url), Some(id), Some(session)) = (bus, name, &last.session) {
        match crate::bus::completed_run(url, id, session).await {
            // Deliver a verified completed result once instead of discarding it.
            Ok(record) if record.status == "ok" => return record,
            Ok(record) => last = record,
            Err(err) => why.push_str(&format!(" (could not recover totals: {err:#})")),
        }
    }
    Done { status: "failed".into(), error: Some(why), final_text: String::new(), ..last }
}

async fn exchange<R: Clone + Send + Sync + 'static>(
    child: &mut Child,
    pid: u32,
    cancel: &Cancel<R>,
    prompt: &str,
    observe: &mut impl FnMut(&Event),
) -> Result<Done> {
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let input = async move {
        stdin.write_all(prompt.as_bytes()).await.context("could not hand the prompt to tau")
    };
    let pipes = async { tokio::try_join!(input, read_events(stdout, observe)) };
    let exit = wait_for_exit(pid, cancel);
    tokio::pin!(pipes, exit);
    let result = tokio::select! {
        result = &mut pipes => {
            if result.is_ok() {
                exit.await?;
            }
            result
        }
        stopped = &mut exit => {
            stopped?;
            // A descendant can inherit stdout even after the CLI has exited.
            tokio::time::timeout(PIPE_DRAIN_WAIT, pipes).await
                .context("tau ended without a result before its pipe drain deadline")
                .and_then(|result| result)
        }
    };
    // Keep the leader unreaped until the last group signal so its ID cannot be recycled.
    signal(-(pid as i32), libc::SIGKILL);
    let status = child.wait().await.context("could not reap tau")?;
    let (_, done) = result?;
    done.with_context(|| format!("tau ended without a result ({status})"))
}

async fn wait_for_exit<R: Clone + Send + Sync + 'static>(
    pid: u32,
    cancel: &Cancel<R>,
) -> Result<()> {
    let exited = observe_exit(pid);
    tokio::pin!(exited);
    tokio::select! {
        _ = cancel.cancelled() => signal(pid as i32, libc::SIGTERM),
        status = &mut exited => return status,
    }
    match tokio::time::timeout(STOP_GRACE, exited).await {
        Ok(status) => status,
        Err(_) => {
            signal(-(pid as i32), libc::SIGKILL);
            Ok(())
        }
    }
}

async fn observe_exit(pid: u32) -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut changes = signal(SignalKind::child()).context("could not monitor tau")?;
    while !has_exited(pid)? {
        changes.recv().await.context("lost the child signal stream")?;
    }
    Ok(())
}

fn has_exited(pid: u32) -> Result<bool> {
    assert!(pid > 1, "expected a child process");
    loop {
        // SAFETY: waitid fills this writable buffer. WNOWAIT leaves reaping to Child.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("could not check whether tau exited");
        }
        // SAFETY: on success the initialized field identifies the exited child, or zero.
        let exited = unsafe { info.si_pid() };
        assert!(exited == 0 || exited == pid as i32);
        return Ok(exited != 0);
    }
}

async fn read_events(
    stdout: tokio::process::ChildStdout,
    observe: &mut impl FnMut(&Event),
) -> Result<Option<Done>> {
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("could not read tau stdout")? {
        let Ok(event) = serde_json::from_str::<Event>(&line) else { continue };
        observe(&event);
        if let Event::Done(done) = event {
            return Ok(Some(done));
        }
    }
    Ok(None)
}

async fn read_tail(
    mut stderr: impl AsyncReadExt + Unpin,
    credential: Option<String>,
) -> std::io::Result<String> {
    let mut tail = Vec::with_capacity(2 * STDERR_TAIL_BYTES);
    let mut chunk = [0; STDERR_TAIL_BYTES];
    let mut partial = false;
    loop {
        let read = stderr.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        assert!(read <= chunk.len(), "read past the chunk");
        tail.extend_from_slice(&chunk[..read]);
        let drop = tail.len().saturating_sub(STDERR_TAIL_BYTES);
        if drop > 0 {
            partial = tail[drop - 1] != b'\n';
            tail.drain(..drop);
        }
        assert!(tail.len() <= STDERR_TAIL_BYTES, "the stderr tail must stay bounded");
    }
    // Omit a partial line at the byte limit, where a credential could be split.
    let start = if partial {
        tail.iter().position(|byte| *byte == b'\n').map_or(tail.len(), |at| at + 1)
    } else {
        0
    };
    Ok(redact_with(&String::from_utf8_lossy(&tail[start..]), credential.as_deref()))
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
    use std::os::unix::fs::PermissionsExt;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, ReadBuf};

    use super::*;

    #[test]
    fn stopped_jobs_get_a_way_forward_and_other_warnings_pass_through() {
        let done = |warning: &str| Done { warning: Some(warning.into()), ..Done::default() };
        // Tau says whether the run was stopped, whether cleanup succeeded, and whether the
        // agent was asked.
        for (after, cleanup, what, asked) in [
            (
                "after the CLI exited",
                "stopped",
                "1 process",
                "Tau had asked the agent once whether to wait for processes still running",
            ),
            (
                "after the CLI exited",
                "stopped",
                "2 processes",
                "Tau had not asked the agent whether to wait",
            ),
            (
                "after the run was stopped",
                "tried to stop",
                "1 process",
                "Tau had not asked the agent whether to wait",
            ),
        ] {
            let tau = format!(
                "{after}, the run's cleanup {cleanup} {what} still running outside the CLI's \
                 session: 4242 ./bench --all; 4243 sleep 30. {asked}"
            );
            let warning = done(&tau).item_warning(7).unwrap();
            let retry = "the result may be incomplete: `aeon retry 7 --message TEXT`";
            assert!(warning.starts_with(retry), "{warning}");
            assert!(warning.ends_with(&format!("Tau: {tau}")), "{warning}");
            // Codex's usage warning stays last, so Aeon still recognizes cumulative counts.
            let usage = "token counts include the session's earlier runs";
            let both = done(&format!("{tau}. {usage}"));
            assert!(both.includes_prior_turns(), "{tau}");
            let both = both.item_warning(7).unwrap();
            assert!(both.starts_with(retry) && both.ends_with(usage), "{both}");
        }
        let other = "token counts include the session's earlier runs";
        assert_eq!(done(other).item_warning(7).as_deref(), Some(other));
        assert_eq!(Done::default().item_warning(7), None);
    }

    /// Serves `data` in short reads and records the largest buffer it was offered.
    struct Source {
        data: Vec<u8>,
        sent: usize,
        largest_offer: usize,
    }

    impl AsyncRead for Source {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.largest_offer = self.largest_offer.max(buf.remaining());
            let len = buf.remaining().min(self.data.len() - self.sent).min(701);
            buf.put_slice(&self.data[self.sent..self.sent + len]);
            self.sent += len;
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn stderr_tail_is_read_in_bounded_memory() {
        let data = b"abcdefghijklmnopqrs\n".repeat(50_000);
        let expected = String::from_utf8(data[data.len() - STDERR_TAIL_BYTES..].to_vec()).unwrap();
        let mut source = Source { data, sent: 0, largest_offer: 0 };
        assert_eq!(read_tail(&mut source, None).await.unwrap(), expected);
        // A buffer that grows with the input means every byte is being retained.
        assert!(source.largest_offer <= STDERR_TAIL_BYTES, "offered {}", source.largest_offer);
    }

    #[tokio::test]
    async fn stderr_tail_drops_a_split_token_and_masks_a_complete_one() {
        let token = "0123456789abcdef0123456789abcdef";
        let last = format!("error from _{token}_\n");
        let padding = "x".repeat(STDERR_TAIL_BYTES - last.len() - 10);
        let stderr = format!("_{token}_{padding}\n{last}");
        let clipped_at = stderr.len() - STDERR_TAIL_BYTES;
        assert!((1..token.len()).contains(&clipped_at), "the raw cap splits the first token");
        assert_eq!(
            read_tail(stderr.as_bytes(), Some(token.into())).await.unwrap(),
            "error from _[redacted]_\n"
        );
    }

    #[tokio::test]
    async fn a_successful_client_leaves_no_background_writer() {
        let dir = std::env::temp_dir().join(format!("aeon-stderr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("tau");
        let script = r#"#!/bin/sh
set -eu
cat >/dev/null
exec 4>"$0.lock"
flock 4
sleep 10 &
echo '{"type":"done","status":"ok"}'
"#;
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = RunSpec { cwd: dir.clone(), prompt: "go".into(), ..RunSpec::default() };
        let done = run(&bin, &spec, &Cancel::<()>::default(), |_| {}).await;
        assert_eq!(done.status, "ok", "{done:?}");
        let lock = std::fs::File::open(bin.with_extension("lock")).unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) => {
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    Err(err) => panic!("could not check writer lock: {err}"),
                }
            }
        })
        .await
        .expect("the client left its writer running");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_every_line_of_the_contract() {
        let usage = r#"{"type":"usage","input":4,"output":80,"cache_read":9,"cache_write":7,"cost_usd":null}"#;
        let tokens = Tokens { input: 4, output: 80, cache_read: 9, cache_write: 7 };
        assert_eq!(
            serde_json::from_str::<Event>(usage).unwrap(),
            Event::Usage { tokens, cost_usd: None }
        );
        assert_eq!(tokens.total(), 100);
        let done = r#"{"type":"done","status":"ok","final_text":"hi","total_tokens":251,"total_cost_usd":0.8,"tokens":{"input":1,"output":2,"cache_read":3,"cache_write":4},"cost_usd":0.5,"seconds":4.5,"session":"s1"}"#;
        let Event::Done(done) = serde_json::from_str::<Event>(done).unwrap() else { panic!() };
        assert_eq!((done.status.as_str(), done.session.as_deref()), ("ok", Some("s1")));
        assert_eq!((done.tokens.total(), done.cost_usd), (10, Some(0.5)));
        assert_eq!((done.usage(), done.cost()), (251, Some(0.8)));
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
