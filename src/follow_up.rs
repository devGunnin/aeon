//! After a successful run the orchestrator follows up with the worker, in the worker's own
//! session, until it declares the item delivered or the limit is reached.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::json;

use crate::context::{follow_up_opening, follow_up_reply, follow_up_system, profile_for_prompt};
use crate::daemon::Ctx;
use crate::items::{Live, clip};
use crate::model::{FollowUp, Item, Repo};
use crate::orchestrator::review_name;
use crate::pneuma::{self, Cancel, Done, Event, RunSpec};
use crate::worker::{self, Stop};

/// Runaway guards: a hung follow-up must not keep a finished item from shipping.
const ORCHESTRATOR_TIME_LIMIT_SECS: i64 = 600;
const WORKER_TIME_LIMIT_SECS: i64 = 1800;
/// Leaves room under the stored report's limit for the harness's own notes.
const REPORT_CHARS: usize = 7500;
const DELIVERED: &str = "DELIVERED";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Spend {
    pub tokens: i64,
    pub cost_usd: Option<f64>,
}

impl Spend {
    pub(crate) fn plus(self, other: Spend) -> Spend {
        let cost_usd = match (self.cost_usd, other.cost_usd) {
            (Some(one), Some(two)) => Some(one + two),
            (one, two) => one.or(two),
        };
        Spend { tokens: self.tokens + other.tokens, cost_usd }
    }
}

/// What a resumed run used by itself. A resumed Claude Code session reports the totals of
/// the whole session: then `session` (the totals before this run) is taken off.
/// `streamed` is what the run's own messages added up to while it ran.
fn own_spend(engine: &str, done: &Done, session: &mut Spend, streamed: i64) -> Spend {
    assert!(session.tokens >= 0 && streamed >= 0, "token counts are never negative");
    let cumulative = engine == "claude-code" && done.tokens.total() >= session.tokens + streamed;
    // A run that died without a result only has what its messages added up to.
    let reported = Spend { tokens: done.usage().max(streamed), cost_usd: done.cost() };
    if !cumulative {
        let tokens = done.tokens.total().max(streamed);
        *session = session.plus(Spend { tokens, cost_usd: done.cost_usd });
        return reported;
    }
    let before = *session;
    *session = Spend { tokens: done.tokens.total(), cost_usd: done.cost_usd.or(before.cost_usd) };
    let cost_usd = reported.cost_usd.map(|cost| (cost - before.cost_usd.unwrap_or(0.0)).max(0.0));
    Spend { tokens: reported.tokens - before.tokens, cost_usd }
}

fn add(tokens: &mut i64, cost_usd: &mut Option<f64>, spent: Spend) {
    let total = Spend { tokens: *tokens, cost_usd: *cost_usd }.plus(spent);
    (*tokens, *cost_usd) = (total.tokens, total.cost_usd);
}

/// Whether the orchestrator's reply declares the item delivered.
fn declares_delivered(reply: &str) -> bool {
    let bare = |word: &str| word.trim_matches(|c: char| !c.is_alphanumeric()) == DELIVERED;
    let mut lines = reply.lines().filter(|line| !line.trim().is_empty());
    let first = lines.next().unwrap_or_default();
    first.split_whitespace().next().is_some_and(bare) || lines.next_back().is_some_and(bare)
}

enum Step {
    Continue,
    /// Ship what there is, with a note when the conversation did not end by itself.
    Deliver(Option<String>),
    /// The item was cancelled or requeued meanwhile: there is nothing left to ship.
    Stopped,
}

struct Talk<'a> {
    ctx: &'a Ctx,
    item: Item,
    repo: &'a Repo,
    worker: RunSpec,
    cancel: &'a Cancel<Stop>,
    record: FollowUp,
    report: String,
    worker_session: Spend,
    orchestrator_session: Spend,
    orchestrator_resume: Option<String>,
}

/// Records what the first turn used, however it ended: all the item has counted so far.
pub(crate) fn record_first_turn(ctx: &Ctx, id: i64) -> Result<()> {
    let item = ctx.store.item(id)?;
    let mut record = item.follow_up.context("the run has no follow-up record")?;
    assert!(record.exchanges == 0, "the first turn comes before any follow-up");
    record.first_tokens = item.tokens;
    record.first_cost_usd = item.cost_usd;
    assert!(record.first_tokens >= 0, "token counts are never negative");
    ctx.store.set_follow_up(id, &record)
}

/// Runs the conversation that follows a successful first run. Returns the item's report,
/// or `None` when the item was stopped meanwhile.
pub(crate) async fn converse(
    ctx: &Ctx,
    id: i64,
    repo: &Repo,
    first_run: &RunSpec,
    first: &Done,
    cancel: &Cancel<Stop>,
) -> Result<Option<String>> {
    let item = ctx.store.item(id)?;
    let record = item.follow_up.clone().context("the run has no follow-up record")?;
    if record.limit == 0 {
        return Ok(Some(first.final_text.clone()));
    }
    let Some(session) = first.session.clone() else {
        let why = "no follow-up: the worker's run reported no session";
        return Ok(Some(with_note(&first.final_text, why)));
    };
    let mut talk = Talk {
        ctx,
        item,
        repo,
        worker: RunSpec { resume: Some(session), ..first_run.clone() },
        cancel,
        record,
        report: first.final_text.clone(),
        worker_session: Spend { tokens: first.tokens.total(), cost_usd: first.cost_usd },
        orchestrator_session: Spend::default(),
        orchestrator_resume: None,
    };
    loop {
        match talk.exchange().await? {
            Step::Continue => {}
            Step::Deliver(None) => return Ok(Some(talk.report)),
            Step::Deliver(Some(note)) => return Ok(Some(with_note(&talk.report, &note))),
            Step::Stopped => return Ok(None),
        }
    }
}

fn with_note(report: &str, note: &str) -> String {
    format!("{}\n\n[agora] {note}", clip(report, REPORT_CHARS))
}

impl Talk<'_> {
    /// One orchestrator message and the worker's answer to it.
    async fn exchange(&mut self) -> Result<Step> {
        let (exchanges, limit) = (self.record.exchanges, self.record.limit);
        assert!(exchanges <= limit, "the follow-up limit holds");
        if exchanges == limit {
            let note = format!("delivered after the follow-up limit of {limit} exchange(s)");
            return Ok(Step::Deliver(Some(note)));
        }
        let Some(url) = worker::wait_for_bus(self.ctx, self.item.id, self.cancel).await? else {
            return Ok(Step::Stopped);
        };
        let message = match self.ask_orchestrator(url.clone()).await? {
            Ok(message) => message,
            Err(end) => return Ok(end),
        };
        if declares_delivered(&message) {
            if exchanges > 0 {
                self.note("the orchestrator declared the item delivered")?;
            }
            return Ok(Step::Deliver(None));
        }
        self.ask_worker(url, message).await
    }

    fn note(&self, text: &str) -> Result<()> {
        self.ctx.store.append_log(self.item.id, "note", text)
    }

    async fn git_state(&self) -> String {
        let (Some(dir), Some(start)) = (&self.item.worktree, &self.item.start_sha) else {
            return "unknown: no worktree is recorded".into();
        };
        let (dir, range) = (Path::new(dir), format!("{start}..HEAD"));
        let commits = self.ctx.shell.git(dir, &["log", "--format=- %s", &range]).await;
        let changes = self.ctx.shell.git(dir, &["status", "--porcelain"]).await;
        match (commits, changes) {
            (Ok(commits), Ok(changes)) => format!(
                "New commits since the start: {}\n{}\nUncommitted files: {}",
                commits.lines().count(),
                clip(&commits, 500),
                changes.lines().count()
            ),
            (Err(err), _) | (_, Err(err)) => format!("unknown: {err:#}"),
        }
    }

    async fn orchestrator_spec(&self, url: String) -> Result<RunSpec> {
        let store = &self.ctx.store;
        let engine = store.setting("orchestrator_engine")?;
        let git_state = self.git_state().await;
        let resume = self.orchestrator_resume.clone();
        let prompt = match resume {
            Some(_) => follow_up_reply(&self.report, &git_state),
            None => follow_up_opening(store, &self.item, self.repo, &self.report, &git_state)?,
        };
        // Codex has no system prompt: Pneuma puts this text in front of a session's first prompt.
        let needs_system = resume.is_none() || engine == "claude-code";
        let cwd = self.ctx.home.join("orchestrator");
        std::fs::create_dir_all(&cwd).context("could not create the orchestrator's directory")?;
        Ok(RunSpec {
            engine,
            model: store.setting("orchestrator_model")?,
            effort: store.setting("orchestrator_effort")?,
            cwd,
            resume,
            time_limit_secs: Some(ORCHESTRATOR_TIME_LIMIT_SECS),
            extra_system: needs_system.then(|| follow_up_system(&profile_for_prompt(store, None))),
            prompt,
            env: self.ctx.agent_env(review_name(self.item.id), url)?,
        })
    }

    /// The orchestrator's next message to the worker, or how the conversation ends.
    async fn ask_orchestrator(&mut self, url: String) -> Result<std::result::Result<String, Step>> {
        let spec = self.orchestrator_spec(url).await?;
        self.save(Some("the orchestrator is reading the worker's reply"))?;
        let mut streamed = 0;
        let mut unrecorded = None;
        let done = pneuma::run(&self.ctx.pneuma, &spec, self.cancel, |event| match event {
            // A restart finds the process to stop by the item's pid.
            Event::Spawned { pid } => {
                unrecorded = self.save_live(None, Some(i64::from(*pid))).err();
            }
            Event::Usage { tokens, cost_usd: None } => streamed = tokens.total(),
            _ => {}
        })
        .await;
        if let Some(err) = unrecorded {
            return Err(err.context("could not record the orchestrator's process"));
        }
        let own = own_spend(&spec.engine, &done, &mut self.orchestrator_session, streamed);
        let record = &mut self.record;
        add(&mut record.orchestrator_tokens, &mut record.orchestrator_cost_usd, own);
        self.save(None)?;
        if let Some(end) = self.ended_by("the orchestrator's follow-up", &done)? {
            return Ok(Err(end));
        }
        if done.final_text.trim().is_empty() {
            let note = "the orchestrator's follow-up had no reply".to_string();
            return Ok(Err(Step::Deliver(Some(note))));
        }
        self.orchestrator_resume = done.session;
        Ok(Ok(done.final_text))
    }

    /// Sends the message into the worker's session and takes its answer as the report.
    async fn ask_worker(&mut self, url: String, message: String) -> Result<Step> {
        assert!(self.worker.resume.is_some(), "a follow-up resumes the worker's session");
        self.record.exchanges += 1;
        let (number, limit) = (self.record.exchanges, self.record.limit);
        self.note(&format!("follow-up {number} of {limit}, orchestrator: {message}"))?;
        self.save(Some("answering the orchestrator"))?;
        let limit = self.item.time_limit_secs.unwrap_or(WORKER_TIME_LIMIT_SECS);
        let spec = RunSpec {
            prompt: message,
            time_limit_secs: Some(limit.min(WORKER_TIME_LIMIT_SECS)),
            env: self.ctx.agent_env(format!("item-{}", self.item.id), url)?,
            ..self.worker.clone()
        };
        let base = self.spent();
        let (done, streamed) =
            worker::run_agent(self.ctx, &self.item, &spec, self.cancel, Some(base)).await?;
        let own = own_spend(&spec.engine, &done, &mut self.worker_session, streamed);
        add(&mut self.record.worker_tokens, &mut self.record.worker_cost_usd, own);
        self.save(None)?;
        if done.status == "ok" && !done.final_text.trim().is_empty() {
            self.report = done.final_text.clone();
        }
        if let Some(end) = self.ended_by("the follow-up run", &done)? {
            return Ok(end);
        }
        self.worker.resume = done.session.or(self.worker.resume.take());
        Ok(Step::Continue)
    }

    /// Everything the run has spent: the first turn and both sides of the conversation.
    fn spent(&self) -> Spend {
        let record = &self.record;
        let first = Spend { tokens: record.first_tokens, cost_usd: record.first_cost_usd };
        let worker = Spend { tokens: record.worker_tokens, cost_usd: record.worker_cost_usd };
        let orchestrator =
            Spend { tokens: record.orchestrator_tokens, cost_usd: record.orchestrator_cost_usd };
        first.plus(worker).plus(orchestrator)
    }

    /// Records the conversation so far and the item's totals.
    fn save(&self, activity: Option<&str>) -> Result<()> {
        self.ctx.store.set_follow_up(self.item.id, &self.record)?;
        self.save_live(activity, None)
    }

    /// The item's row as it is now; `pid` is kept when `None`.
    fn save_live(&self, activity: Option<&str>, pid: Option<i64>) -> Result<()> {
        let spent = self.spent();
        let live = Live {
            activity: activity.map(str::to_owned),
            tokens: spent.tokens,
            cost_usd: spent.cost_usd,
            session: self.worker.resume.clone(),
            pid,
        };
        self.ctx.store.set_live(self.item.id, &live)
    }

    /// Whether this run ends the conversation: a stop, a limit or a failure.
    fn ended_by(&self, what: &str, done: &Done) -> Result<Option<Step>> {
        let id = self.item.id;
        if worker::stop_preparing(self.ctx, id, self.cancel)? {
            return Ok(Some(Step::Stopped));
        }
        let spent = self.spent();
        let over = worker::over_spend(&self.item, spent.cost_usd);
        let tripped = over.is_some() || done.status == "timed_out";
        let why = match (over, done.status.as_str()) {
            (Some(why), _) => why,
            (None, "ok") => return Ok(None),
            (None, "timed_out") => format!("{what} reached its time limit"),
            (None, status) => {
                format!("{what} {status}: {}", done.error.as_deref().unwrap_or("no reason given"))
            }
        };
        if tripped {
            let data = json!({ "limit": why, "tokens": spent.tokens });
            self.ctx.store.log_event("limit", Some(id), data)?;
        }
        Ok(Some(Step::Deliver(Some(why))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pneuma::Tokens;

    fn done(tokens: i64, cost: f64) -> Done {
        let tokens = Tokens { input: tokens, ..Tokens::default() };
        Done { status: "ok".into(), tokens, cost_usd: Some(cost), ..Done::default() }
    }

    #[test]
    fn a_resumed_claude_session_is_charged_for_its_own_run_only() {
        let mut session = Spend { tokens: 1000, cost_usd: Some(0.5) };
        let own = own_spend("claude-code", &done(1300, 0.625), &mut session, 300);
        assert_eq!(own, Spend { tokens: 300, cost_usd: Some(0.125) });
        assert_eq!(session, Spend { tokens: 1300, cost_usd: Some(0.625) });
    }

    #[test]
    fn totals_of_the_run_alone_are_taken_as_reported() {
        for engine in ["claude-code", "codex"] {
            let mut session = Spend { tokens: 1000, cost_usd: Some(0.5) };
            let own = own_spend(engine, &done(300, 0.125), &mut session, 300);
            assert_eq!(own, Spend { tokens: 300, cost_usd: Some(0.125) }, "{engine}");
            assert_eq!(session, Spend { tokens: 1300, cost_usd: Some(0.625) }, "{engine}");
        }
    }

    #[test]
    fn a_cumulative_total_with_nothing_new_is_not_charged_again() {
        let mut session = Spend { tokens: 1000, cost_usd: Some(0.5) };
        let own = own_spend("claude-code", &done(1000, 0.5), &mut session, 0);
        assert_eq!(own, Spend { tokens: 0, cost_usd: Some(0.0) });
        assert_eq!(session, Spend { tokens: 1000, cost_usd: Some(0.5) });

        let mut session = Spend { tokens: 1000, cost_usd: None };
        let unpriced = Done { cost_usd: None, ..done(1000, 0.0) };
        let own = own_spend("claude-code", &unpriced, &mut session, 0);
        assert_eq!(own, Spend { tokens: 0, cost_usd: None });
    }

    #[test]
    fn a_run_without_a_result_is_charged_for_what_it_streamed() {
        for engine in ["claude-code", "codex"] {
            let mut session = Spend { tokens: 1000, cost_usd: Some(0.5) };
            let lost = Done { status: "failed".into(), ..Done::default() };
            let own = own_spend(engine, &lost, &mut session, 300);
            assert_eq!(own, Spend { tokens: 300, cost_usd: None }, "{engine}");
        }
    }

    #[test]
    fn only_a_bare_verdict_declares_delivery() {
        for reply in ["DELIVERED", "**DELIVERED**", "DELIVERED.", "All there.\n\nDELIVERED\n"] {
            assert!(declares_delivered(reply), "{reply}");
        }
        for reply in ["", "Please commit first.", "Not DELIVERED yet: commit it."] {
            assert!(!declares_delivered(reply), "{reply}");
        }
    }
}
