//! Tau owns the bus. Its event stream wakes us and its matching JSONL journal
//! supplies the same changes without gaps or duplicates across reconnects.

use std::collections::HashMap;
use std::fs::File;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::body::Body;
use http_body_util::BodyExt;
use hyper::Request;
use hyper_util::rt::TokioIo;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

use crate::cards;
use crate::daemon::Ctx;
use crate::model::Item;
use crate::orchestrator::{AGENT_ENV, agent_path};
use crate::redact::bus_credential;
use crate::shell::without_provider_keys;
use crate::tau::{Done, signal};
use crate::usage::SessionUsage;

// R7 can take up to three seconds to kill engine groups and two more to drain output.
const STOP_GRACE: Duration = Duration::from_secs(6);
const SEND_LIMIT: Duration = Duration::from_secs(10);
const JOURNAL: &str = "bus.jsonl";

#[derive(Default)]
pub(crate) struct Bus {
    url: Option<String>,
    runs: HashMap<String, Run>,
    messages: Vec<Message>,
    orchestrator_unread: bool,
}

#[derive(Deserialize, Serialize)]
struct Run {
    id: String,
    parent: Option<String>,
    engine: String,
    model: String,
    effort: String,
    #[serde(default)]
    status: String,
}

#[derive(Deserialize, Serialize)]
struct Message {
    from: String,
    to: String,
    text: String,
    ts: f64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Change {
    Register {
        job: Run,
    },
    Started {
        id: String,
    },
    Finished {
        id: String,
        done: Done,
        ts: f64,
    },
    Send {
        message: Message,
    },
    Consume {
        id: String,
    },
    Cancel,
    #[serde(other)]
    Other,
}

impl Bus {
    pub fn url(&self) -> Result<&str> {
        self.url.as_deref().context("Tau bus is restarting")
    }

    /// Whether a run goes on: `running` once its agent does, `pending` before.
    pub fn status(&self, id: &str) -> Option<&str> {
        let status = self.runs.get(id)?.status.as_str();
        matches!(status, "running" | "pending").then_some(status)
    }

    pub fn snapshot(&self) -> String {
        let runs: Vec<_> = self.runs.values().collect();
        json!({"type":"bus","reset":true,"runs":runs,"messages":self.messages}).to_string()
    }

    fn apply(&mut self, change: Change, ctx: &Ctx, new_offset: Option<i64>) -> Result<()> {
        let mut message = None;
        let mut sent_directly = false;
        let run = match change {
            Change::Register { mut job } => {
                if let Some(offset) = new_offset {
                    record_registration(ctx, offset, &job)?;
                }
                job.status = "pending".into();
                Some(self.runs.entry(job.id.clone()).insert_entry(job).into_mut())
            }
            Change::Started { id } => {
                let run = self.runs.get_mut(&id).context("start without a registered run")?;
                run.status = "running".into();
                Some(run)
            }
            Change::Finished { id, done, ts } => {
                let run = self.runs.get_mut(&id).context("finish without a registered run")?;
                run.status = done.status;
                // Tau delivers this to the parent as part of finished, with no separate send.
                if let Some(to) = &run.parent {
                    let summary = done.error.unwrap_or(done.final_text);
                    let text = format!("{id} finished ({}): {summary}", run.status);
                    message = Some(Message { from: id, to: to.clone(), text, ts });
                }
                Some(run)
            }
            Change::Send { message: sent } => {
                let answered = worker_id(&sent.to).filter(|_| sent.from == cards::SENDER);
                if let (Some(offset), Some(item)) = (new_offset, answered) {
                    record_once(ctx, offset, |tx| ctx.store.answers_sent(tx, item))?;
                }
                sent_directly = true;
                message = Some(sent);
                None
            }
            Change::Consume { id } if id == "orchestrator" => {
                self.orchestrator_unread = false;
                return Ok(());
            }
            Change::Consume { id } => {
                // Recorded even when nothing was sent: read again later, it must not count.
                if let (Some(offset), Some(item)) = (new_offset, worker_id(&id)) {
                    record_once(ctx, offset, |tx| ctx.store.inbox_read(tx, item))?;
                }
                return Ok(());
            }
            Change::Cancel | Change::Other => return Ok(()),
        };
        if let Some(m) = &mut message {
            m.from = ctx.store.redactor.redact(&m.from);
            m.to = ctx.store.redactor.redact(&m.to);
            m.text = ctx.store.redactor.redact(&m.text);
            if m.to == "orchestrator" {
                // A card comes back when the operator answered it, never as a message of its agent.
                let from_card = m.from.starts_with(cards::NAME_PREFIX);
                if let Some(offset) = new_offset.filter(|_| !from_card) {
                    let from = &m.from;
                    // Only a running worker's own message can still get a reply.
                    let text = if sent_directly && from.starts_with("item-") {
                        format!(
                            "{from} says (reply with `tau send {from} TEXT` while it runs): {}",
                            m.text
                        )
                    } else {
                        format!("{from}: {}", m.text)
                    };
                    record_once(ctx, offset, |tx| {
                        ctx.store.insert_chat(tx, "event", &text, false)?;
                        Ok(())
                    })?;
                }
                self.orchestrator_unread = true;
            }
        }
        if self.url.is_some() && ctx.live.receiver_count() > 0 {
            let frame = json!({"type":"bus","reset":false,"runs":run.as_slice(),"messages":message.as_slice()});
            ctx.publish(None, frame.to_string());
        }
        self.messages.extend(message);
        Ok(())
    }
}

/// The item whose worker goes by this name.
fn worker_id(name: &str) -> Option<i64> {
    name.strip_prefix("item-")?.parse().ok().filter(|id| *id > 0)
}

fn record_registration(ctx: &Ctx, offset: i64, job: &Run) -> Result<()> {
    let Some(id) = job.parent.as_deref().and_then(worker_id) else { return Ok(()) };
    let text =
        format!("registered helper {} ({}, {}, {})", job.id, job.engine, job.model, job.effort);
    record_once(ctx, offset, |tx| ctx.store.insert_log(tx, id, "note", &text))
}

// Commit the event and its journal position together before draining Tau's inbox.
fn record_once(
    ctx: &Ctx,
    offset: i64,
    record: impl FnOnce(&Transaction) -> Result<()>,
) -> Result<()> {
    ctx.store.write(|tx| {
        let sql = "INSERT INTO bus_cursor VALUES (1, ?1)
                   ON CONFLICT(id) DO UPDATE SET position=?1 WHERE position < ?1";
        let fresh = tx.execute(sql, [offset])?;
        if fresh == 1 {
            record(tx)?;
        }
        Ok(())
    })
}

// Only the turn owner can drain the inbox. A running engine may be waiting on it.
pub(crate) async fn consume_before_turn(ctx: &Ctx) -> Result<()> {
    let url = {
        let bus = ctx.bus.lock().unwrap();
        if !bus.orchestrator_unread {
            return Ok(());
        }
        bus.url()?.to_owned()
    };
    request(&url, "/inbox", Some(json!({"id":"orchestrator","timeout":0})))
        .await?
        .collect()
        .await?;
    Ok(())
}

/// Puts a message in an agent's inbox, where it stays until read.
pub(crate) async fn send(url: &str, from: &str, to: &str, text: &str) -> Result<()> {
    let message = json!({ "from": from, "to": to, "text": text });
    let sent = async { Ok(request(url, "/send", Some(message)).await?.collect().await?) };
    let sent: Result<_> =
        tokio::time::timeout(SEND_LIMIT, sent).await.context("the bus is stuck")?;
    sent.map(|_| ())
}

async fn request(url: &str, route: &str, body: Option<Value>) -> Result<hyper::body::Incoming> {
    let (base, token) = url.split_once("/#").context("invalid Tau URL")?;
    let addr: SocketAddr = base.strip_prefix("http://").context("expected HTTP")?.parse()?;
    ensure!(addr.ip().is_loopback() && !token.is_empty(), "expected a private local bus");
    let stream = tokio::net::TcpStream::connect(addr).await?;
    let (mut client, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("aeon: bus connection: {err}");
        }
    });
    let request = Request::builder()
        .uri(route)
        .header("Host", addr.to_string())
        .header("Authorization", format!("Bearer {token}"));
    let request = if let Some(body) = body {
        request
            .method("POST")
            .header("Content-Type", "application/json")
            .body(Body::from(body.to_string()))?
    } else {
        request.body(Body::empty())?
    };
    let response = client.send_request(request).await?;
    ensure!(response.status().is_success(), "bus {route}: {}", response.status());
    Ok(response.into_body())
}

/// A lost foreground client can still leave a complete run and helper totals on the bus.
pub(crate) async fn completed_run(url: &str, id: &str, session: &str) -> Result<Done> {
    let query = json!({"ids": [id], "timeout": STOP_GRACE.as_secs()});
    let read = async {
        let body = request(url, "/wait", Some(query)).await?.collect().await?;
        let [record]: [Value; 1] = serde_json::from_slice(&body.to_bytes())?;
        ensure!(record["id"] == id && record["type"] == "done", "unexpected Tau result");
        let done: Done = serde_json::from_value(record)?;
        ensure!(done.session.as_deref() == Some(session), "Tau session changed");
        ensure!(
            done.total_tokens.is_some() && done.usage() >= done.tokens.total(),
            "missing or invalid Tau run totals"
        );
        Ok(done)
    };
    tokio::time::timeout(STOP_GRACE, read).await.context("recovering Tau usage timed out")?
}

/// Reconstruct a missing legacy checkpoint from a bounded snapshot of the journal.
pub(crate) async fn session_history(
    home: &Path,
    item: &Item,
    session: &str,
    exclude_current: bool,
) -> Result<SessionUsage> {
    let file = tokio::fs::File::open(home.join(JOURNAL)).await.context("opening Tau journal")?;
    let length = file.metadata().await?.len();
    let mut reader = BufReader::new(file.take(length));
    let id = format!("item-{}", item.id);
    let mut line = Vec::new();
    let mut pending = None;
    let mut usage: Option<SessionUsage> = None;
    loop {
        line.clear();
        reader.read_until(b'\n', &mut line).await?;
        if !line.ends_with(b"\n") {
            break;
        }
        let event = serde_json::from_slice(&line).context("invalid Tau journal entry")?;
        if let Change::Finished { id: worker, done, .. } = event
            && worker == id
            && done.session.as_deref() == Some(session)
        {
            // On restart /wait is for the newest run. Its result is reconciled separately.
            let done = if exclude_current { pending.replace(done) } else { Some(done) };
            if let Some(done) = done {
                usage = Some(usage.unwrap_or_default().finish(&item.engine, &done, 0)?.session);
            }
        }
    }
    let usage = usage.context("no prior matching worker result")?;
    ensure!(usage.counted.tokens <= item.tokens, "worker tokens exceed item total");
    ensure!(usage.counted.cost_usd <= item.cost_usd, "worker cost exceeds item total");
    Ok(usage)
}

async fn peers(url: &str) -> Result<Vec<Run>> {
    let body = request(url, "/peers", None).await?.collect().await?.to_bytes();
    serde_json::from_slice(&body).context("invalid Tau peers")
}

async fn register_orchestrator(url: &str) -> Result<()> {
    if peers(url).await?.iter().any(|run| run.id == "orchestrator") {
        return Ok(());
    }
    // R7 registers via /run. Expire the placeholder at the login check, before any turn.
    let job = json!({
        "id": "orchestrator", "engine": "claude-code", "model": "default", "effort": "low",
        "prompt": "Reserve the orchestrator inbox.", "time_limit": {"secs": 0, "nanos": 1},
    });
    let body = request(url, "/run", Some(job)).await?.collect().await?.to_bytes();
    let done: Value = serde_json::from_slice(&body).context("invalid Tau registration result")?;
    ensure!(
        done["type"] == "done" && done["id"] == "orchestrator",
        "Tau did not finish the orchestrator registration"
    );
    ensure!(
        matches!(done["status"].as_str(), Some("timed_out" | "failed")),
        "Tau ran the orchestrator placeholder past its login check"
    );
    Ok(())
}

async fn follow(ctx: &Ctx, url: &str) -> Result<()> {
    let mut events = request(url, "/events", None).await?;
    let file = tokio::fs::File::open(ctx.home.join(JOURNAL)).await?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    // Rebuild threads from the whole journal, taking write locks only for unseen records.
    let recorded: i64 = ctx.store.read(|conn| {
        let sql = "SELECT COALESCE(MAX(position), 0) FROM bus_cursor";
        Ok(conn.query_row(sql, [], |row| row.get(0))?)
    })?;
    let mut offset = 0;
    let mut view = Bus::default();
    let mut initial = true;
    loop {
        let mut refresh = initial;
        while reader.read_until(b'\n', &mut line).await? > 0 {
            if !line.ends_with(b"\n") {
                break;
            }
            offset += line.len() as i64;
            let change = serde_json::from_slice(&line).context("invalid Tau event")?;
            refresh |= matches!(change, Change::Cancel);
            line.clear();
            let new_offset = (offset > recorded).then_some(offset);
            if initial {
                view.apply(change, ctx, new_offset)?;
            } else {
                ctx.bus.lock().unwrap().apply(change, ctx, new_offset)?;
            }
        }
        // Cancellation may also change descendants that already finished.
        if refresh {
            let runs = peers(url).await?;
            let mut bus = ctx.bus.lock().unwrap();
            if initial {
                *bus = std::mem::take(&mut view);
                bus.url = Some(url.to_owned());
            }
            bus.runs = runs.into_iter().map(|run| (run.id.clone(), run)).collect();
            if ctx.live.receiver_count() > 0 {
                ctx.publish(None, bus.snapshot());
            }
            initial = false;
        }
        events.frame().await.context("Tau event stream closed")??;
    }
}

pub(crate) async fn wait_for_journal(home: &Path) -> Result<()> {
    let file = match File::open(home.join(JOURNAL)) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).context("could not open the Tau journal"),
    };
    // Tau holds this lock through shutdown, including engine cleanup.
    tokio::time::timeout(STOP_GRACE, async {
        loop {
            // SAFETY: the file owns the descriptor for the lifetime of the lock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != ErrorKind::WouldBlock {
                return Err(err).context("could not lock the Tau journal");
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("the previous Tau server still holds the journal")?
}

/// Makes kill(-1), a signal to every process of the user, fail with EPERM in the calling
/// process and all it starts. A cleanup that mistakes a group for 1 calls it: killpg(1).
/// Everything else stays allowed, but the kernel requires no_new_privs, which stops sudo.
///
/// # Safety
/// Meant for a forked child before exec: only async-signal-safe system calls.
#[cfg(target_os = "linux")]
unsafe fn refuse_broadcast_signals() -> std::io::Result<()> {
    use libc::{BPF_ABS, BPF_JEQ, BPF_JMP, BPF_JUMP, BPF_K, BPF_LD, BPF_RET, BPF_STMT, BPF_W};
    use std::mem::offset_of;

    const LOAD: u16 = (BPF_LD | BPF_W | BPF_ABS) as u16;
    const IF_EQUAL: u16 = (BPF_JMP | BPF_JEQ | BPF_K) as u16;
    const RETURN: u16 = (BPF_RET | BPF_K) as u16;
    // AUDIT_ARCH_*: a 32-bit program gives the same numbers to other calls.
    let arch = match std::env::consts::ARCH {
        "x86_64" => 0xc000_003e,
        "aarch64" => 0xc000_00b7,
        _ => return Err(std::io::Error::from_raw_os_error(libc::EOPNOTSUPP)),
    };
    // SAFETY: the filter outlives the calls, and the kernel copies it.
    unsafe {
        let mut filter = [
            BPF_STMT(LOAD, offset_of!(libc::seccomp_data, arch) as u32),
            BPF_JUMP(IF_EQUAL, arch, 0, 5),
            BPF_STMT(LOAD, offset_of!(libc::seccomp_data, nr) as u32),
            BPF_JUMP(IF_EQUAL, libc::SYS_kill as u32, 0, 3),
            // The low half of the first argument, which is all of a pid.
            BPF_STMT(LOAD, offset_of!(libc::seccomp_data, args) as u32),
            BPF_JUMP(IF_EQUAL, -1_i32 as u32, 0, 1),
            BPF_STMT(RETURN, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
            BPF_STMT(RETURN, libc::SECCOMP_RET_ALLOW),
        ];
        let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
        // SPEC_ALLOW: before Linux 5.16 a filter otherwise slows down all that runs under it.
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            || libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_SPEC_ALLOW,
                &program,
            ) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(crate) async fn launch(ctx: &Ctx) -> Result<(Child, String)> {
    let path = agent_path(ctx)?;
    let mut command = Command::new(&ctx.tau);
    without_provider_keys(&mut command);
    command
        .arg("serve")
        .arg("--state")
        .arg(ctx.home.join(JOURNAL))
        .env("AEON_HOME", &ctx.home)
        .env(AGENT_ENV, "bus")
        .env("AEON_PATH", &path)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let on = cfg!(target_os = "linux") && ctx.store.setting("signal_guard")? == "on";
    let guard = Arc::new(AtomicBool::new(on));
    // SAFETY: only async-signal-safe system calls between fork and exec.
    #[cfg(target_os = "linux")]
    unsafe {
        command.args(["--cleanup", "tree"]);
        let parent = std::process::id() as i32;
        let guard = guard.clone();
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            if guard.load(Ordering::Relaxed) {
                refuse_broadcast_signals()?;
            }
            Ok(())
        });
    }
    let requirement = if cfg!(target_os = "linux") {
        "Aeon requires Tau 2cdefcd or later for `serve --state FILE --cleanup tree`"
    } else {
        "check that Tau v0.1.0 or later is on PATH"
    };
    let (child, url) = loop {
        let guarded = guard.load(Ordering::Relaxed);
        let problem = match command.spawn().context("could not start tau serve") {
            Ok(mut child) => {
                let mut lines = BufReader::new(child.stdout.take().expect("piped bus URL")).lines();
                if let Some(url) = lines.next_line().await? {
                    break (child, url);
                }
                // Some systems kill whoever installs a filter instead of refusing it.
                let killed = guarded
                    && matches!(tokio::time::timeout(STOP_GRACE, child.wait()).await,
                        Ok(Ok(status)) if status.signal() == Some(libc::SIGSYS));
                ensure!(killed, "tau serve exited without a URL; {requirement}");
                anyhow!("killed by SIGSYS")
            }
            Err(err) if guarded => err,
            Err(err) => return Err(err),
        };
        // A fresh process: the failed one may have no_new_privs, which cannot be undone.
        eprintln!("aeon: no Tau with signal_guard on ({problem:#}); starting it without the guard");
        guard.store(false, Ordering::Relaxed);
    };
    ensure!(
        url.starts_with("http://127.0.0.1:") && bus_credential(&url).is_some(),
        "invalid Tau URL"
    );
    ctx.store.redactor.set_bus(&url);
    register_orchestrator(&url).await.context("could not register the orchestrator inbox")?;
    Ok((child, url))
}

pub(crate) async fn supervise(
    ctx: Arc<Ctx>,
    (mut child, mut url): (Child, String),
    mut stop: oneshot::Receiver<()>,
) -> Result<()> {
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                if let Some(pid) = child.id() {
                    signal(pid as i32, libc::SIGTERM);
                }
                let status = match tokio::time::timeout(STOP_GRACE, child.wait()).await {
                    Ok(status) => status?,
                    Err(_) => {
                        child.kill().await.context("could not kill tau serve")?;
                        bail!("tau serve did not shut down after SIGTERM");
                    }
                };
                if !status.success() && status.code().is_some() {
                    bail!("tau serve stopped with {status}");
                }
                return Ok(());
            }
            status = child.wait() => {
                eprintln!("aeon: tau serve exited ({}), restarting", status?);
                ctx.bus.lock().unwrap().url = None;
            }
            Err(err) = follow(&ctx, &url) => {
                ctx.bus.lock().unwrap().url = None;
                eprintln!("aeon: bus subscription failed: {err:#}");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        }
        loop {
            tokio::select! {
                _ = &mut stop => return Ok(()),
                result = launch(&ctx) => match result {
                    Ok(restarted) => {
                        (child, url) = restarted;
                        break;
                    }
                    Err(err) => eprintln!("aeon: bus restart failed: {err:#}"),
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}
