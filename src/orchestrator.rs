//! The orchestrator: one agent in one conversation with the operator. The harness owns
//! its sessions, and starts each from saved state so nothing depends on its context.

use std::ffi::OsString;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::json;

use crate::context::{
    ContextParts, profile_for_prompt, session_start, system_prompt, turn_prompt,
    turn_repo_profiles, turn_start,
};
use crate::daemon::Ctx;
use crate::items::clip;
use crate::log::output_line;
use crate::model::{AgentView, ChatMessage, StreamPart};
use crate::pneuma::{self, Cancel, Done, Event, RunSpec};
use crate::redact::Redactor;
use crate::store::now;
use crate::worker::Stop;

const ACTIVITY_CHARS: usize = 200;
const PART_CHARS: usize = 4000;
const MAX_PARTS: usize = 50;
/// Set for every agent Agora starts: the `agora` command reads it to know who calls.
pub const AGENT_ENV: &str = "AGORA_AGENT";
/// Holds the pid of the orchestrator's run, so a restarted daemon can stop a stale one.
pub const PID_FILE: &str = "orchestrator.pid";

/// The bus name of the orchestrator's follow-up run on an item.
pub(crate) fn review_name(item: i64) -> String {
    assert!(item > 0, "item ids start at 1");
    format!("review-{item}")
}

/// Whether the run of this name is the orchestrator: in chat, or following up on an item.
pub(crate) fn is_orchestrator(name: &str) -> bool {
    name == "orchestrator" || name.starts_with("review-")
}

/// The conversation as the harness tracks it. It lives in memory only: after a restart
/// the next turn starts a new session from saved state.
#[derive(Debug, Default)]
pub struct Session {
    pub id: Option<String>,
    pub turns: u32,
    global_profile: String,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub turn_started_at: Option<i64>,
    pub activity: Option<String>,
    pub last_output_at: Option<i64>,
    /// What the current run wrote and did so far, at most the last `MAX_PARTS`.
    pub parts: Vec<StreamPart>,
    /// The parts the WebSocket clients were last sent.
    pub sent_parts: Vec<StreamPart>,
}

impl Session {
    pub fn view(&self, engine: String, model: String, effort: String) -> AgentView {
        let busy = self.turn_started_at.is_some();
        let phase = match self.parts.last() {
            _ if !busy => "idle",
            Some(part) if part.kind == "tool" => "tool",
            _ => "thinking",
        };
        let quiet_since = self.last_output_at.or(self.turn_started_at);
        AgentView {
            id: "orchestrator".into(),
            kind: "orchestrator".into(),
            title: "Orchestrator".into(),
            engine,
            model,
            effort,
            state: if busy { "working" } else { "idle" }.into(),
            started_at: self.turn_started_at,
            elapsed_secs: self.turn_started_at.map_or(0, |at| now() - at),
            tokens: self.tokens,
            cost_usd: self.cost_usd,
            activity: self.activity.clone(),
            item_id: None,
            repo: None,
            phase: phase.into(),
            quiet_secs: quiet_since.filter(|_| busy).map_or(0, |at| (now() - at).max(0)),
        }
    }

    /// Forgets what an earlier run wrote.
    fn begin_run(&mut self) {
        self.parts.clear();
        self.last_output_at = None;
    }

    fn end_turn(&mut self) {
        self.begin_run();
        self.turn_started_at = None;
        self.activity = None;
    }

    fn record(&mut self, redactor: &Redactor, kind: &'static str, line: &str) {
        let line = redactor.redact(line);
        self.activity = Some(clip(&line, ACTIVITY_CHARS));
        self.parts.push(StreamPart { kind, text: clip(&line, PART_CHARS) });
        if self.parts.len() > MAX_PARTS {
            self.parts.remove(0);
        }
        assert!(self.parts.len() <= MAX_PARTS, "one part is added at a time");
        self.last_output_at = Some(now());
    }
}

/// The WebSocket message that carries a turn's parts.
pub fn stream_message(parts: &[StreamPart]) -> String {
    json!({ "type": "stream", "parts": parts }).to_string()
}

/// Answers everything waiting in the orchestrator's inbox with one turn.
pub async fn turn(ctx: Arc<Ctx>, cancel: Cancel<Stop>) {
    let result = answer_inbox(&ctx, &cancel).await;
    ctx.session.lock().expect("session lock").end_turn();
    if let Err(err) = result {
        eprintln!("agora: orchestrator turn failed: {err:#}");
    }
}

async fn answer_inbox(ctx: &Ctx, cancel: &Cancel<Stop>) -> Result<()> {
    crate::bus::consume_before_turn(ctx).await?;
    let inbox = ctx.store.undelivered_chat()?;
    let Some(last) = inbox.last().map(|message| message.id) else { return Ok(()) };
    ctx.session.lock().expect("session lock").turn_started_at = Some(now());
    let mut turn = run_turn(ctx, &inbox, cancel).await?;
    if turn.done.status == "failed" && turn.resumed && !turn.acted {
        // The session may be gone on the engine's side: start a new one from saved state.
        // Not after a tool call: a second run would do the same thing twice.
        ctx.session.lock().expect("session lock").id = None;
        turn = run_turn(ctx, &inbox, cancel).await?;
    }
    let done = turn.done;
    if done.status == "cancelled" && cancel.reason() == Some(Stop::Shutdown) {
        return Ok(());
    }
    if done.status != "ok" {
        let why = done.error.unwrap_or_else(|| done.status.clone());
        ctx.session.lock().expect("session lock").id = None;
        let text = format!(
            "The orchestrator could not answer ({}). Your last message was not handled: \
             send it again once this is fixed.",
            clip(&ctx.store.redactor.redact(&why), 400)
        );
        return ctx.store.answer_chat(last, "system", Some(&text));
    }
    {
        let mut session = ctx.session.lock().expect("session lock");
        session.id = done.session.clone();
        session.turns += 1;
    }
    ctx.store.answer_chat(last, "orchestrator", Some(&done.final_text))
}

/// One turn's outcome: whether it resumed an earlier session and whether it used a tool.
struct Turn {
    done: Done,
    resumed: bool,
    acted: bool,
}

async fn run_turn(ctx: &Ctx, inbox: &[ChatMessage], cancel: &Cancel<Stop>) -> Result<Turn> {
    let max_turns = ctx.store.setting_number("max_session_turns")? as u32;
    let engine = ctx.store.setting("orchestrator_engine")?;
    let global_profile = profile_for_prompt(&ctx.store, None);
    let (resume, tokens_before, cost_before) = {
        let mut session = ctx.session.lock().expect("session lock");
        session.begin_run();
        let must_refresh = engine == "codex" && session.global_profile != global_profile;
        if session.turns >= max_turns.max(1) || must_refresh {
            session.id = None;
            session.turns = 0;
        }
        session.global_profile.clone_from(&global_profile);
        (session.id.clone(), session.tokens, session.cost_usd)
    };
    let resumed = resume.is_some();
    let spec = turn_spec(ctx, inbox, resume, engine, &global_profile)?;
    let total_cost = |run: Option<f64>| match (cost_before, run) {
        (Some(before), Some(run)) => Some(before + run),
        (before, run) => run.or(before),
    };
    let mut acted = false;
    let done = pneuma::run(&ctx.pneuma, &spec, cancel, |event| {
        acted |= matches!(event, Event::Tool { .. });
        let mut session = ctx.session.lock().expect("session lock");
        if let Some((kind, line)) = output_line(event) {
            session.record(&ctx.store.redactor, kind, &line);
        }
        match event {
            Event::Spawned { pid } => {
                if let Err(err) = std::fs::write(ctx.home.join(PID_FILE), pid.to_string()) {
                    eprintln!("agora: could not record the orchestrator's pid: {err}");
                }
            }
            Event::Usage { tokens, cost_usd } => {
                session.tokens = tokens_before + tokens.total();
                session.cost_usd = total_cost(*cost_usd);
            }
            _ => {}
        }
    })
    .await;
    let mut session = ctx.session.lock().expect("session lock");
    session.tokens = tokens_before + done.usage();
    session.cost_usd = total_cost(done.cost());
    Ok(Turn { done, resumed, acted })
}

/// What Pneuma is asked to run for this turn; every turn starts from the saved state.
fn turn_spec(
    ctx: &Ctx,
    inbox: &[ChatMessage],
    resume: Option<String>,
    engine: String,
    global_profile: &str,
) -> Result<RunSpec> {
    let parts = ContextParts::load(&ctx.store)?;
    let mut saved_state = if resume.is_some() { turn_start(&parts) } else { session_start(&parts) };
    saved_state.push_str(&turn_repo_profiles(&ctx.store, inbox)?);
    let cwd = ctx.home.join("orchestrator");
    std::fs::create_dir_all(&cwd).context("could not create the orchestrator's directory")?;
    // Codex has no system prompt: Pneuma puts this text in front of a session's first prompt.
    let needs_system = resume.is_none() || engine == "claude-code";
    let url = ctx.bus.lock().unwrap().url()?.to_owned();
    Ok(RunSpec {
        engine,
        model: ctx.store.setting("orchestrator_model")?,
        effort: ctx.store.setting("orchestrator_effort")?,
        cwd,
        resume,
        extra_system: needs_system.then(|| system_prompt(global_profile)),
        prompt: turn_prompt(&saved_state, ctx.store.calm()?, inbox),
        env: ctx.agent_env("orchestrator".into(), url)?,
        ..RunSpec::default()
    })
}

/// Engines inherit the server's PATH. Make both tools available to helpers too.
pub(crate) fn agent_path(ctx: &Ctx) -> Result<OsString> {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let base = ctx.shell.path.clone().unwrap_or(inherited);
    let pneuma = ctx.pneuma.parent().filter(|p| p.is_absolute());
    let dirs = std::iter::once(ctx.agora_dir.clone())
        .chain(pneuma.map(std::path::Path::to_path_buf))
        .chain(std::env::split_paths(&base));
    std::env::join_paths(dirs).context("a PATH entry contains a separator")
}

#[cfg(test)]
mod tests {
    use super::{MAX_PARTS, PART_CHARS, Redactor, Session};

    #[test]
    fn a_turn_keeps_its_latest_parts_redacted_and_clipped() {
        let mut session = Session { turn_started_at: Some(1), ..Session::default() };
        let redactor = Redactor::default();
        for number in 0..MAX_PARTS + 3 {
            session.record(&redactor, "tool", &format!("Bash: command {number}"));
        }
        assert_eq!(session.parts.len(), MAX_PARTS);
        assert_eq!(session.parts[0].text, "Bash: command 3");
        let line = format!("ghp_{} {}", "a".repeat(30), "x".repeat(PART_CHARS));
        session.record(&redactor, "text", &line);
        let last = &session.parts[MAX_PARTS - 1];
        assert!(last.text.starts_with("[redacted] x"), "{}", last.text);
        assert_eq!(last.text.chars().count(), PART_CHARS);
        session.end_turn();
        assert!(session.parts.is_empty() && session.last_output_at.is_none());
    }
}
