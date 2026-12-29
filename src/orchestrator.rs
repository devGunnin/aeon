//! The orchestrator: one agent in one conversation with the operator. The harness owns
//! its sessions, and starts each from saved state so nothing depends on its context.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::assets::{self, Owner};
use crate::context::{
    ContextParts, SILENT_REPLY, may_stay_silent, profile_change, profile_for_prompt, session_start,
    system_prompt, turn_prompt, turn_repo_profiles, turn_start, worker_models,
};
use crate::daemon::Ctx;
use crate::engines::{self, Catalog};
use crate::items::clip;
use crate::log::output_line;
use crate::model::{AgentView, ChatMessage, StreamPart};
use crate::redact::Redactor;
use crate::store::now;
use crate::store::{Store, setting};
use crate::tau::{self, Cancel, Done, Event, RunSpec};
use crate::usage::{Reading, SessionUsage, Usage};
use crate::worker::Stop;

mod standby;

const ACTIVITY_CHARS: usize = 200;
const PART_CHARS: usize = 4000;
const MAX_PARTS: usize = 50;
/// Set for every agent Aeon starts: the `aeon` command reads it to know who calls.
pub const AGENT_ENV: &str = "AEON_AGENT";
/// What [`AGENT_ENV`] holds in the run of the setup assistant, which Aeon starts without Tau.
/// It is an agent to the API and has no `aeon` command: it only answers.
pub(crate) const SETUP_ROLE: &str = "setup";
/// Holds the pid of the orchestrator's run, so a restarted daemon can stop a stale one.
pub const PID_FILE: &str = "orchestrator.pid";

/// Who an agent of ours is to the `aeon` command, by the name of its run.
pub(crate) fn role_of(run: &str) -> &'static str {
    match run {
        "orchestrator" => "orchestrator",
        run if run.starts_with(crate::cards::NAME_PREFIX) => "card",
        _ => "worker",
    }
}

/// The conversation as the harness tracks it. It lives in memory only: after a restart
/// the next turn starts a new session from saved state.
#[derive(Debug, Default)]
pub struct Session {
    pub id: Option<String>,
    pub turns: u32,
    global_profile: String,
    delivered: Delivered,
    catalog: Catalog,
    catalog_probe: JoinSet<Result<Catalog, String>>,
    engine: String,
    /// What the running turn was started with; settings changed since apply from the next turn.
    running: Option<Choice>,
    /// Set while another engine runs the turns because the selected one cannot.
    standby: Option<standby::Standby>,
    own_usage: SessionUsage,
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

/// Context already sent to this session. A fresh session needs it all again.
#[derive(Debug, Default)]
struct Delivered {
    vision_cards: BTreeSet<i64>,
    worker_models: BTreeSet<(&'static str, String)>,
    /// The global profile changed since the resumed session's last turn.
    new_profile: bool,
}

/// The engine, model and effort one turn runs with.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub engine: String,
    pub model: String,
    pub effort: String,
}

impl Session {
    /// Keep the last successful catalog across session changes. Never wait for a probe.
    fn latest_catalog(&mut self) -> &Catalog {
        if let Some(Ok(Ok(catalog))) = self.catalog_probe.try_join_next() {
            self.catalog = catalog;
        }
        &self.catalog
    }

    fn refresh_catalog(&mut self, tau: &Path) {
        // A late result stays in the set until a turn collects it.
        if self.catalog_probe.is_empty() {
            let tau = tau.to_owned();
            self.catalog_probe.spawn(async move { engines::catalog(&tau).await });
        }
    }

    /// `selected` is what the settings say now; a running turn shows what it started with.
    pub fn view(&self, selected: Choice) -> AgentView {
        let busy = self.turn_started_at.is_some();
        let Choice { engine, model, effort } = match &self.running {
            Some(running) if busy => running.clone(),
            _ => match &self.standby {
                Some(standby) if standby.for_engine == selected.engine => standby.choice.clone(),
                _ => selected,
            },
        };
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

    /// Why the next turn with `engine` starts a fresh session; `None` when it resumes this one.
    /// Only the engine decides this among the choices: a new model or effort resumes.
    fn fresh_because(&self, engine: &str, profile: &str, max_turns: u32) -> Option<&'static str> {
        let profile_changed = engine != "claude-code" && self.global_profile != profile;
        if self.id.is_none() {
            Some("no conversation is open")
        } else if self.engine != engine {
            Some("the engine changed")
        } else if self.turns >= max_turns {
            Some("the session reached its turn limit")
        } else if profile_changed {
            Some("the profile changed")
        } else {
            None
        }
    }

    fn prepare(&mut self, engine: &str, profile: &str, max_turns: u32) {
        self.begin_run();
        if self.fresh_because(engine, profile, max_turns).is_some() {
            self.id = None;
            self.turns = 0;
            self.delivered = Delivered::default();
            self.own_usage = SessionUsage::default();
        }
        // Only a Claude Code session is resumed across a change. It ignores a changed system
        // prompt until it compacts, so the turn has to say it.
        self.delivered.new_profile = self.id.is_some() && self.global_profile != profile;
        engine.clone_into(&mut self.engine);
        profile.clone_into(&mut self.global_profile);
    }

    /// Returns what the turn used so far. On failure the last valid reading stays.
    fn record_usage(&mut self, before: Usage, reading: Result<Reading>) -> Result<Usage> {
        let reading = reading?;
        let total = before.plus(reading.run)?;
        self.tokens = total.tokens;
        self.cost_usd = total.cost_usd;
        self.own_usage = reading.session;
        Ok(reading.run)
    }

    /// Forgets what an earlier run wrote.
    fn begin_run(&mut self) {
        self.parts.clear();
        self.last_output_at = None;
    }

    fn end_turn(&mut self) {
        self.begin_run();
        self.running = None;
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

/// The choices the settings hold now.
pub fn selected(store: &Store) -> Result<Choice> {
    store.read(|conn| {
        let snapshot = conn.unchecked_transaction()?;
        let choice = Choice {
            engine: setting(&snapshot, "orchestrator_engine")?,
            model: setting(&snapshot, "orchestrator_model")?,
            effort: setting(&snapshot, "orchestrator_effort")?,
        };
        snapshot.commit()?;
        Ok(choice)
    })
}

/// Describes what the next turn does with the selected engine.
pub fn takes_effect(ctx: &Ctx, engine: &str, max_turns: u32) -> Value {
    let profile = profile_for_prompt(&ctx.store, None);
    let session = ctx.session.lock().expect("session lock");
    let standby = session.standby.as_ref().filter(|standby| standby.for_engine == engine);
    let next_engine = standby.map_or(engine, |standby| &standby.choice.engine);
    json!({
        "busy": session.turn_started_at.is_some(),
        "running": session.running,
        "standby": standby.map(|standby| {
            let Choice { engine, model, effort } = &standby.choice;
            json!({ "for": standby.for_engine, "engine": engine, "model": model, "effort": effort })
        }),
        "turns": session.turns,
        "max_turns": max_turns,
        "fresh_because": session.fresh_because(next_engine, &profile, max_turns),
    })
}

/// Answers everything waiting in the orchestrator's inbox with one turn.
pub async fn turn(ctx: Arc<Ctx>, cancel: Cancel<Stop>) {
    let result = answer_inbox(&ctx, &cancel).await;
    ctx.session.lock().expect("session lock").end_turn();
    if let Err(err) = result {
        eprintln!("aeon: orchestrator turn failed: {err:#}");
        let mut stopped = ctx.stopped.clone();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = stopped.wait_for(|stop| *stop) => {}
        }
    }
}

async fn answer_inbox(ctx: &Ctx, cancel: &Cancel<Stop>) -> Result<()> {
    // A fast catalog lookup can reach even the first prompt during the inbox window.
    ctx.session.lock().expect("session lock").refresh_catalog(&ctx.tau);
    // Collect a burst across a queue tick boundary without extending the wait on each arrival.
    tokio::time::sleep(Duration::from_millis(100)).await;
    if cancel.reason().is_some() {
        return Ok(());
    }
    let (acted_through, interrupted) = ctx.store.chat_turn_cursors()?;
    if let Some(last) = interrupted {
        ctx.session.lock().expect("session lock").id = None;
        return ctx.store.defer_event_chat(last, true, "interrupted during tool use");
    }
    let mut inbox = ctx.store.undelivered_chat()?;
    let Some(last) = inbox.last().map(|message| message.id) else { return Ok(()) };
    ctx.store.begin_chat_turn(last)?;
    let has_events = inbox.iter().any(|m| m.role == "event");
    if acted_through > 0 {
        flag_prior_actions(&mut inbox, acted_through);
    }
    let turn = match attempt_turn(ctx, &inbox, cancel, has_events.then_some(last)).await {
        Ok(turn) => turn,
        Err(err) => Turn {
            done: tau::failed(format!("{err:#}")),
            resumed: false,
            acted: false,
            may_be_silent: false,
        },
    };
    let done = turn.done;
    // Interrupted engines can exit without a final result, which Tau reports as failed.
    if done.status != "ok" {
        if cancel.reason() == Some(Stop::Shutdown) && !(has_events && turn.acted) {
            return Ok(());
        }
        let why = done.error.filter(|text| !text.trim().is_empty()).unwrap_or(done.status);
        let why = clip(&ctx.store.redactor.redact(&why), 400);
        ctx.session.lock().expect("session lock").id = None;
        if has_events {
            return ctx.store.defer_event_chat(last, turn.acted, &why);
        }
        let text = format!(
            "The orchestrator could not answer ({why}). Your last message was not handled: \
             send it again once this is fixed."
        );
        return ctx.store.answer_chat(last, "system", Some(&text));
    }
    {
        let mut session = ctx.session.lock().expect("session lock");
        session.id = done.session;
        session.turns += 1;
    }
    let reply = posted(&done.final_text, turn.may_be_silent);
    ctx.store.answer_chat(last, "orchestrator", Some(&reply))
}

/// What a turn's text shows. Where the turn may be silent, marker lines before and after
/// the text say nothing and are dropped. Lines within it, such as in a code block, and
/// every line of any other turn are kept.
fn posted(text: &str, may_be_silent: bool) -> String {
    if !may_be_silent {
        return text.to_owned();
    }
    let lines: Vec<&str> = text.lines().collect();
    let says = |line: &&str| !matches!(line.trim_end(), "" | SILENT_REPLY);
    let Some(first) = lines.iter().position(says) else { return String::new() };
    let end = lines.iter().rposition(says).map_or(lines.len(), |last| last + 1);
    lines[first..end].join("\n")
}

fn flag_prior_actions(inbox: &mut [ChatMessage], acted_through: i64) {
    assert!(!inbox.is_empty());
    assert!(acted_through > 0);
    let mut last = None;
    for message in inbox {
        if message.role == "event" && message.id <= acted_through {
            // Quote multiline input when returning a failed action for review.
            message.text = message.text.replace('\n', "\n> ");
            last = Some(message);
        }
    }
    if let Some(event) = last {
        event.text.push_str(
            "\n[system] A previous turn used tools while handling the events above. \
             Check existing work before repeating any action.",
        );
    }
}

/// One turn's outcome: whether it resumed an earlier session and whether it used a tool.
struct Turn {
    done: Done,
    resumed: bool,
    acted: bool,
    /// Its prompt offered `SILENT_REPLY`.
    may_be_silent: bool,
}

async fn attempt_turn(
    ctx: &Ctx,
    inbox: &[ChatMessage],
    cancel: &Cancel<Stop>,
    event_batch: Option<i64>,
) -> Result<Turn> {
    // A lost session may require a second run, but it is still the same turn.
    let selected = selected(&ctx.store)?;
    {
        let mut session = ctx.session.lock().expect("session lock");
        session.running = Some(selected.clone());
        session.turn_started_at = Some(now());
    }
    let mut choice = standby::before_turn(ctx, &selected).await;
    ctx.session.lock().expect("session lock").running = Some(choice.clone());
    tokio::time::timeout(Duration::from_secs(6), crate::bus::consume_before_turn(ctx))
        .await
        .context("timed out draining the orchestrator inbox")??;
    let mut turn = run_turn(ctx, inbox, cancel, event_batch, choice.clone()).await?;
    // Only retry before any tool could have acted.
    let retry =
        |turn: &Turn| turn.done.status == "failed" && !turn.acted && cancel.reason().is_none();
    if retry(&turn) && turn.resumed {
        // The session may be gone.
        ctx.session.lock().expect("session lock").id = None;
        turn = run_turn(ctx, inbox, cancel, event_batch, choice.clone()).await?;
    }
    // An engine that is signed out or missing hands the turn to another, and that one
    // to the next. Only to an engine not yet tried in this turn, so it runs on each engine
    // at most once, however often a login comes and goes meanwhile.
    let mut tried = vec![choice.engine.clone()];
    while retry(&turn) {
        let other = standby::after_failure(ctx, &selected, &choice, &tried, &mut turn.done).await;
        let Some(other) = other.filter(|_| cancel.reason().is_none()) else { break };
        tried.push(other.engine.clone());
        choice = other;
        ctx.session.lock().expect("session lock").running = Some(choice.clone());
        turn = run_turn(ctx, inbox, cancel, event_batch, choice.clone()).await?;
    }
    Ok(turn)
}

async fn run_turn(
    ctx: &Ctx,
    inbox: &[ChatMessage],
    cancel: &Cancel<Stop>,
    event_batch: Option<i64>,
    choice: Choice,
) -> Result<Turn> {
    let max_turns = ctx.store.setting_number("max_session_turns")? as u32;
    let global_profile = profile_for_prompt(&ctx.store, None);
    let (resume, before, mut prior, mut delivered) = {
        let mut session = ctx.session.lock().expect("session lock");
        session.prepare(&choice.engine, &global_profile, max_turns.max(1));
        let before = Usage { tokens: session.tokens, cost_usd: session.cost_usd };
        (session.id.clone(), before, session.own_usage, std::mem::take(&mut session.delivered))
    };
    let resumed = resume.is_some();
    assert!(resumed || delivered.vision_cards.is_empty(), "a fresh session has no prior Vision");
    let calm = ctx.store.calm()?;
    let may_be_silent = may_stay_silent(calm, inbox);
    let spec = turn_spec(ctx, inbox, calm, resume, choice, &global_profile, &mut delivered)?;
    let mut acted = false;
    let mut done = tau::run(&ctx.tau, &spec, cancel, |event| {
        if !acted && matches!(event, Event::Tool { .. }) {
            acted = true;
            if let Some(last) = event_batch {
                checkpoint_tool_use(ctx, last);
            }
        }
        let mut session = ctx.session.lock().expect("session lock");
        if let Some((kind, line)) = output_line(event) {
            let line = posted(&line, may_be_silent);
            if !line.is_empty() {
                session.record(&ctx.store.redactor, kind, &line);
            }
        }
        match event {
            Event::Spawned { pid } => {
                if let Err(err) = std::fs::write(ctx.home.join(PID_FILE), pid.to_string()) {
                    eprintln!("aeon: could not record the orchestrator's pid: {err}");
                }
            }
            Event::Session { id } if spec.resume.as_ref() != Some(id) => {
                prior = SessionUsage::default();
            }
            Event::Usage { tokens, cost_usd } => {
                let streamed = session.tokens - before.tokens;
                let reading = prior.live(&spec.engine, *tokens, *cost_usd, streamed);
                if let Err(err) = session.record_usage(before, reading) {
                    // Only a stale live figure: the final reading below replaces it.
                    eprintln!("aeon: could not reconcile live orchestrator usage: {err:#}");
                }
            }
            _ => {}
        }
    })
    .await;
    finish_usage(ctx, &spec, before, prior, &mut done);
    if done.status == "ok" && (!resumed || done.session == spec.resume) {
        ctx.session.lock().expect("session lock").delivered = delivered;
    }
    Ok(Turn { done, resumed, acted, may_be_silent })
}

fn finish_usage(
    ctx: &Ctx,
    spec: &RunSpec,
    before: Usage,
    mut prior: SessionUsage,
    done: &mut Done,
) {
    let counted = {
        let mut session = ctx.session.lock().expect("session lock");
        if done.session.is_some() && done.session != spec.resume {
            prior = SessionUsage::default();
        }
        let streamed = session.tokens - before.tokens;
        session.record_usage(before, prior.finish(&spec.engine, done, streamed))
    };
    let spent = match counted {
        Ok(spent) => spent,
        Err(err) => {
            // Keep the reply, but drop the resume ID so this usage cannot be counted again.
            done.session = None;
            return tell_operator(
                ctx,
                &format!(
                    "Aeon could not count the orchestrator's usage for this turn ({err:#}), so its \
                     shown tokens and cost may be wrong. Its next run starts a fresh session."
                ),
            );
        }
    };
    let unused = spent.tokens == 0 && spent.cost_usd.unwrap_or_default() == 0.0;
    if !unused && let Err(err) = ctx.store.record_orchestrator_spend(&spec.engine, spent) {
        tell_operator(
            ctx,
            &format!(
                "Aeon could not save what the orchestrator's last turn cost ({err:#}), so the \
                 Usage tab shows less than was spent."
            ),
        );
    }
}

fn checkpoint_tool_use(ctx: &Ctx, last: i64) {
    if let Err(err) = ctx.store.mark_chat_action(last) {
        tell_operator(
            ctx,
            &format!(
                "Aeon could not record that the orchestrator started using tools on pending \
                 events ({err:#}). If Aeon restarts before this turn ends, those events go to \
                 the orchestrator again and its actions may repeat."
            ),
        );
    }
}

/// Puts a problem in the operator's chat. Stderr is left only when the store fails too.
fn tell_operator(ctx: &Ctx, text: &str) {
    if let Err(err) = ctx.store.post_chat("system", text, true) {
        let _ =
            writeln!(std::io::stderr(), "aeon: {text} Could not post this to the chat: {err:#}");
    }
}

/// What Tau is asked to run for this turn; every turn starts from the saved state.
fn turn_spec(
    ctx: &Ctx,
    inbox: &[ChatMessage],
    calm: bool,
    resume: Option<String>,
    choice: Choice,
    global_profile: &str,
    delivered: &mut Delivered,
) -> Result<RunSpec> {
    let Choice { engine, model, effort } = choice;
    let parts = ContextParts::for_turn(&ctx.store, resume.is_none())?;
    let mut saved_state = if resume.is_some() { turn_start(&parts) } else { session_start(&parts) };
    {
        let mut session = ctx.session.lock().expect("session lock");
        saved_state
            .push_str(&worker_models(&mut delivered.worker_models, session.latest_catalog()));
    }
    saved_state.push_str(&turn_repo_profiles(&ctx.store, inbox, &mut delivered.vision_cards)?);
    if delivered.new_profile {
        saved_state.push_str(&profile_change(global_profile));
    }
    let cwd = ctx.home.join("orchestrator");
    std::fs::create_dir_all(&cwd).context("could not create the orchestrator's directory")?;
    if let Err(err) = assets::attach(&ctx.home, Owner::Orchestrator, &cwd) {
        eprintln!("aeon: the orchestrator has no asset shelf: {err:#}");
    }
    // Codex and agy have no system prompt: Tau puts this text before a session's first prompt.
    let needs_system = resume.is_none() || engine == "claude-code";
    let url = ctx.bus.lock().unwrap().url()?.to_owned();
    Ok(RunSpec {
        engine,
        model,
        effort,
        cwd,
        resume,
        extra_system: needs_system.then(|| system_prompt(global_profile)),
        prompt: turn_prompt(&ctx.home, &saved_state, calm, inbox),
        env: ctx.agent_env("orchestrator".into(), url)?,
        ..RunSpec::default()
    })
}

/// Engines inherit the server's PATH. Make both tools available to helpers too.
pub(crate) fn agent_path(ctx: &Ctx) -> Result<OsString> {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let base = ctx.shell.path.clone().unwrap_or(inherited);
    let tau = ctx.tau.parent().filter(|p| p.is_absolute());
    let dirs = std::iter::once(ctx.aeon_dir.clone())
        .chain(tau.map(std::path::Path::to_path_buf))
        .chain(std::env::split_paths(&base));
    std::env::join_paths(dirs).context("a PATH entry contains a separator")
}

#[cfg(test)]
mod tests {
    use super::{MAX_PARTS, PART_CHARS, Redactor, Session, posted};

    #[test]
    fn only_marker_lines_around_a_silent_turns_text_are_dropped() {
        assert_eq!(posted("[silent]", true), "");
        assert_eq!(posted(" \n[silent] \n\n[silent]\n", true), "");
        assert_eq!(posted("[silent]\n\n#1 succeeded.\n[silent]", true), "#1 succeeded.");
        for literal in [
            "Here it is:\n```\n[silent]\n```",
            "```\n[silent]\n```",
            "#1 blocker: [silent] is not a whole line here.",
            "    [silent]",
        ] {
            assert_eq!(posted(literal, true), literal);
        }
        for reply in ["[silent]", "[silent]\n#1 succeeded."] {
            assert_eq!(posted(reply, false), reply);
        }
    }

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
