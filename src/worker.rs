//! One item's run: a worktree on its own branch, one worker agent, then the ship.

pub(crate) mod recovery;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::json;

use crate::assets::{self, Owner};
use crate::cards::Handed;
use crate::context::{CLAUDE_WORKER_PROMPT, SHELF_NOTE, delivery_note, worker_resume_prompt};
use crate::daemon::Ctx;
use crate::items::{FollowUp, Live, Outcome, RETRY_NOTE, clip};
use crate::log::{output_line, run_started};
use crate::model::{Delivery, Item, ItemState, Repo};
use crate::redact::Redactor;
use crate::shell::Shell;
use crate::tau::{self, Cancel, Done, Event, RunSpec};
use crate::usage::{Reading, SessionUsage};
use crate::{ship, transcript, worktree};

const ACTIVITY_CHARS: usize = 200;

/// Why the harness stopped a worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Operator,
    Shutdown,
    SpendLimit(String),
}

/// Runs a claimed item to a settled state. Every failure ends in the item's `error`.
pub async fn run_item(ctx: Arc<Ctx>, id: i64, cancel: Cancel<Stop>) {
    let settled = match work(&ctx, id, &cancel).await {
        Ok(()) => Ok(()),
        Err(err) => fail(&ctx, id, format!("{err:#}")),
    };
    if let Err(err) = settled {
        eprintln!("aeon: item #{id} could not be settled: {err:#}");
    }
}

fn fail(ctx: &Ctx, id: i64, error: String) -> Result<()> {
    let outcome = Outcome { error: Some(error), ..Outcome::default() };
    ctx.store.finish_item(id, ItemState::Failed, &outcome).map(|_| ())
}

async fn work(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<()> {
    let item = ctx.store.item(id)?;
    let repo = ctx.store.repo(&item.repo)?;
    if item.state == ItemState::Shipping {
        return ship_item(ctx, id, &repo).await;
    }
    ensure!(item.state == ItemState::Running, "item #{id} was not claimed");
    // Older fresh retries and interrupted branch resets keep only the generated branch.
    let resetting = item.onto.is_none() && item.branch.is_some() && item.start_sha.is_none();
    let fresh = resetting || ctx.store.fresh_retry(id)?;
    let follow_up = ctx.store.follow_up(id)?;
    let prepared = {
        let _one_at_a_time = ctx.worktrees.lock().await;
        if stop_preparing(ctx, id, cancel)? {
            return Ok(());
        }
        prepare_claimed(ctx, &item, &repo, follow_up.as_ref(), fresh).await
    };
    if stop_preparing(ctx, id, cancel)? {
        return Ok(());
    }
    let cwd = prepared?;
    let has_shelf = attach_shelf(ctx, id, &cwd);
    let resume = item.session.as_ref().filter(|_| !fresh);
    let resuming_delivery = follow_up.is_some();
    let message = match follow_up {
        Some(request) => request.message,
        None if resume.is_some() => ctx.store.retry_message(id)?,
        None => None,
    };
    let prompt = match (resume, &message) {
        (Some(_), Some(text)) if resuming_delivery => format!("Follow-up on this item:\n{text}"),
        (Some(_), Some(text)) => format!("{}\n{text}", worker_resume_prompt(&item)),
        (Some(_), None) => worker_resume_prompt(&item),
        (None, Some(_)) => anyhow::bail!("item #{id} lost its session, use `aeon queue --onto`"),
        (None, None) => fresh_prompt(ctx, &item, &repo, has_shelf)?,
    };
    let Some(url) = wait_for_bus(ctx, id, cancel).await? else {
        return Ok(());
    };
    // Last, so that an answer given meanwhile still goes along.
    let answers = ctx.store.take_answers(id, resume.is_none())?;
    let (prompt, answers) = match answers {
        Some(Handed { cards, text }) => (format!("{prompt}\n\n{text}"), cards),
        None => (prompt, Vec::new()),
    };
    let news = News { message: message.is_some(), answers };
    let env = ctx.agent_env(format!("item-{id}"), url)?;
    #[cfg(target_os = "linux")]
    let env = {
        let mut env = env;
        match crate::build_cache::should_prepare(&ctx.shell, &cwd).await.and_then(|enabled| {
            enabled.then(|| crate::build_cache::prepare(&ctx.home, id)).transpose()
        }) {
            Ok(Some(path)) => env.push((
                "CARGO_BUILD_BUILD_DIR".into(),
                path.join("{workspace-path-hash}").into_os_string(),
            )),
            Ok(None) => {}
            Err(err) => worker_warning(
                ctx,
                id,
                &format!("Cargo cache unavailable; using Cargo defaults: {err:#}"),
            ),
        }
        env
    };
    let spec = RunSpec {
        engine: item.engine.clone(),
        model: item.model.clone(),
        effort: item.effort.clone(),
        cwd,
        resume: resume.cloned(),
        time_limit_secs: item.time_limit_secs,
        extra_system: (item.engine == "claude-code").then(|| CLAUDE_WORKER_PROMPT.into()),
        prompt,
        env,
    };
    let done = run_agent(ctx, &item, &spec, cancel, resuming_delivery, news).await;
    detach_shelf(ctx, id, &spec.cwd);
    let done = done?;
    if resuming_delivery
        && done.status == "failed"
        && let Err(err) = release_unchanged_tree(ctx, &item, Path::new(&repo.path), &spec.cwd).await
    {
        ctx.store.append_warning(id, &format!("kept the follow-up worktree: {err:#}"))?;
    }
    settle(ctx, &item, &repo, done, cancel.reason()).await
}

/// A shelf is for showing work: without one the work itself still goes on.
fn attach_shelf(ctx: &Ctx, id: i64, dir: &Path) -> bool {
    if let Err(err) = assets::attach(&ctx.home, Owner::Item(id), dir) {
        worker_warning(ctx, id, &format!("no asset shelf for this run: {err:#}"));
        return false;
    }
    true
}

fn detach_shelf(ctx: &Ctx, id: i64, dir: &Path) {
    if let Err(err) = assets::detach(&ctx.home, Owner::Item(id), dir) {
        worker_warning(ctx, id, &format!("could not clean up the asset link: {err:#}"));
    }
}

fn worker_warning(ctx: &Ctx, id: i64, warning: &str) {
    if let Err(err) = ctx.store.append_warning(id, warning) {
        eprintln!("aeon: item #{id}: {warning} (could not record the warning: {err:#})");
    }
}

/// A new worker's brief, followed by how this repo wants the work delivered.
fn fresh_prompt(ctx: &Ctx, item: &Item, repo: &Repo, has_shelf: bool) -> Result<String> {
    let ready = ctx.store.item(item.id)?;
    let branch = ready.branch.as_deref().context("the prepared item has no branch")?;
    let base = ready.base_ref.as_deref().unwrap_or(&repo.base);
    ensure!(ready.worktree.is_some(), "item #{} has no prepared worktree", item.id);
    let delivery = ship::delivery(repo, item);
    let mut prompt = format!("{}\n\n{}", item.brief, delivery_note(delivery, branch, base));
    if has_shelf {
        prompt.push_str(&format!("\n\n{SHELF_NOTE}"));
    }
    Ok(prompt)
}

async fn prepare_claimed(
    ctx: &Ctx,
    item: &Item,
    repo: &Repo,
    follow_up: Option<&FollowUp>,
    fresh: bool,
) -> Result<PathBuf> {
    // A daemon that was killed left the link behind; the checks below would take it for work.
    if let Some(dir) = &item.worktree {
        detach_shelf(ctx, item.id, Path::new(dir));
    }
    if let Some(branch) = &item.branch {
        ensure!(branch != &repo.base, "{}", on_base(branch));
        worktree::restore(ctx, item, Path::new(&repo.path)).await?;
    }
    if follow_up.is_some() {
        ensure!(item.session.is_some() && !fresh, "follow-up needs its original session");
        return prepare_follow_up(ctx, item, repo).await;
    }
    prepare(ctx, item, repo, fresh).await
}

async fn release_unchanged_tree(ctx: &Ctx, item: &Item, checkout: &Path, dir: &Path) -> Result<()> {
    let _guard = ctx.worktrees.lock().await;
    let branch = item.branch.as_deref().context("the item has no branch")?;
    ship::check_attached_tree(&ctx.shell, dir, checkout, branch).await?;
    let head = ctx.shell.git(dir, &["rev-parse", "HEAD"]).await?;
    ensure!(Some(head.as_str()) == item.delivery_start(), "worktree HEAD moved to {head}");
    if let Some(why) = worktree::remove_if_disposable(&ctx.shell, checkout, dir).await? {
        anyhow::bail!("worktree {} {why}", dir.display());
    }
    Ok(())
}

async fn wait_for_bus(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<Option<String>> {
    loop {
        if stop_preparing(ctx, id, cancel)? {
            return Ok(None);
        }
        let url = ctx.bus.lock().unwrap().url().map(str::to_owned);
        if let Ok(url) = url {
            return Ok(Some(url));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn stop_preparing(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<bool> {
    if cancel.reason() == Some(Stop::Shutdown) {
        ctx.store.requeue_item(id, "the daemon stopped; resumes when it is back")?;
        return Ok(true);
    }
    // The request can reach SQLite before the queue signals the worker.
    let item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Running, "item #{id} is no longer running");
    if item.cancel_requested || cancel.reason() == Some(Stop::Operator) {
        ctx.store.finish_item(id, ItemState::Cancelled, &Outcome::default())?;
        return Ok(true);
    }
    Ok(false)
}

/// What the agent does right now, for its row. Masked before the cut: the start of a
/// token that the cut left behind would be too short to recognise afterwards.
fn activity_line(redactor: &Redactor, text: &str) -> String {
    clip(&redactor.redact(text), ACTIVITY_CHARS)
}

/// Runs the agent, mirroring what it does into the item's row and log as it happens.
async fn run_agent(
    ctx: &Ctx,
    item: &Item,
    spec: &RunSpec,
    cancel: &Cancel<Stop>,
    resuming_delivery: bool,
    news: News,
) -> Result<Done> {
    let mut run = WorkerRun {
        live: Live { activity: Some("starting the agent".into()), ..Live::default() },
        expected: spec.resume.as_deref().filter(|_| resuming_delivery || news.message),
        news,
        ..WorkerRun::default()
    };
    if let Some(session) = &spec.resume {
        run.prior = match ctx.store.session_usage(item, session)? {
            Some(prior) => prior,
            None => legacy_usage(ctx, item, session).await?,
        };
    }
    ctx.store.append_log(item.id, "note", &run_started(item.attempt))?;
    let mut write_error = None;
    let mut has_shelf = assets::is_attached(&spec.cwd);
    let mut done = tau::run(&ctx.tau, spec, cancel, |event| {
        if let Err(err) = run.observe(ctx, item, cancel, event) {
            write_error.get_or_insert(err);
        }
        // After `git clean -x` the next file would otherwise land in the tree, not on the shelf.
        let can_heal = has_shelf && matches!(event, Event::Tool { .. });
        if can_heal && !assets::is_attached(&spec.cwd) {
            has_shelf = attach_shelf(ctx, item.id, &spec.cwd);
        }
    })
    .await;
    if !run.received_result {
        check_stop(ctx, item.id, cancel, &mut done)?;
        if done.total_tokens.is_some() {
            // The bus recovered a result the foreground stream never delivered.
            run.observe(ctx, item, cancel, &Event::Done(done.clone()))?;
        }
    }
    done.total_tokens = Some(run.live.tokens);
    done.total_cost_usd = run.live.cost_usd;
    if let Some(expected) = run.expected {
        check_session(&mut done, expected, run.session_changed);
    }
    ctx.store.append_log(item.id, "note", &ending(&done))?;
    if let Some(err) = write_error {
        return Err(err.context("could not record the agent's progress"));
    }
    Ok(done)
}

/// What a prompt says that the worker has not heard before.
#[derive(Default)]
struct News {
    /// The text of `aeon retry`.
    message: bool,
    /// Cards whose answers are in it.
    answers: Vec<i64>,
}

#[derive(Default)]
struct WorkerRun<'a> {
    live: Live,
    expected: Option<&'a str>,
    /// Until the worker's first words show that it has read its prompt.
    news: News,
    session_changed: bool,
    received_result: bool,
    prior: SessionUsage,
}

impl WorkerRun<'_> {
    fn observe(
        &mut self,
        ctx: &Ctx,
        item: &Item,
        cancel: &Cancel<Stop>,
        event: &Event,
    ) -> Result<()> {
        let mut session_usage = None;
        let mut started = false;
        match event {
            Event::Spawned { pid } => self.live.pid = Some(i64::from(*pid)),
            Event::Session { id } => {
                self.session(item, id);
                started = !self.session_changed;
                session_usage = started.then_some(self.prior);
            }
            Event::Usage { tokens, cost_usd } => {
                let reading =
                    self.prior.live(&item.engine, *tokens, *cost_usd, self.live.tokens)?;
                session_usage = self.record(reading);
                check_spend(item, self.live.cost_usd, cancel);
            }
            Event::Done(done) => {
                self.received_result = true;
                if let Some(warning) = done.item_warning(item.id) {
                    ctx.store.append_warning(item.id, &warning)?;
                }
                if let Some(id) = &done.session {
                    self.session(item, id);
                }
                session_usage = self.final_usage(ctx, item, done)?;
            }
            Event::Unknown => return Ok(()),
            Event::Text { .. } | Event::Tool { .. } => {
                if self.news.message && self.live.session.is_some() && !self.session_changed {
                    ctx.store.worker_message_received(item.id)?;
                    self.news.message = false;
                }
                if !self.news.answers.is_empty() {
                    ctx.store.answers_read(item.id, &std::mem::take(&mut self.news.answers))?;
                }
            }
        }
        if let Some((kind, text)) = output_line(event) {
            self.live.activity = Some(activity_line(&ctx.store.redactor, &text));
            ctx.store.append_log(item.id, kind, &text)?;
        }
        ctx.store.set_live(item, &self.live, session_usage, self.prior, started)?;
        Ok(())
    }

    fn session(&mut self, item: &Item, id: &str) {
        self.session_changed |= self.expected.is_some_and(|expected| expected != id);
        if item.session.as_deref() != Some(id) {
            self.prior = SessionUsage::default();
        }
        self.live.session = Some(self.expected.unwrap_or(id).to_owned());
    }

    fn record(&mut self, reading: Reading) -> Option<SessionUsage> {
        self.live.tokens = reading.run.tokens;
        self.live.cost_usd = reading.run.cost_usd.or(self.live.cost_usd);
        (!self.session_changed && self.live.session.is_some()).then_some(reading.session)
    }

    fn final_usage(&mut self, ctx: &Ctx, item: &Item, done: &Done) -> Result<Option<SessionUsage>> {
        let reading = self.prior.finish(&item.engine, done, self.live.tokens)?;
        if done.total_tokens.is_none() && done.tokens.total() == 0 {
            self.live.cost_usd = reading.run.cost_usd.or(self.live.cost_usd);
            return Ok(None);
        }
        let priced = done.cost_usd.or(self.live.cost_usd).is_some();
        let stopped = item.engine == "claude-code" && done.status != "ok";
        let reading = if stopped && !priced && reading.run.tokens > 0 {
            self.add_saved_cost(ctx, item, reading)?
        } else {
            reading
        };
        Ok(self.record(reading))
    }

    /// Prices a run that was stopped before its result, or notes that its cost is unknown.
    fn add_saved_cost(&self, ctx: &Ctx, item: &Item, reading: Reading) -> Result<Reading> {
        let session = self.live.session.as_deref().context("a run with usage has no session")?;
        let saved = ctx.claude_dir().and_then(|dir| transcript::saved_cost(&dir, session));
        let why = match saved {
            Ok(Some(total)) => match self.prior.with_saved_cost(reading, total)? {
                Some(priced) => return Ok(priced),
                None => "Claude Code saved no new total".into(),
            },
            Ok(None) => "Claude Code saved no total".into(),
            Err(err) => format!("{err:#}"),
        };
        let note = format!("the stopped run's cost is unknown and not counted: {why}");
        ctx.store.append_log(item.id, "note", &note)?;
        Ok(reading)
    }
}

/// Pre-tracking databases have only item totals, which may include helpers or other sessions.
async fn legacy_usage(ctx: &Ctx, item: &Item, session: &str) -> Result<SessionUsage> {
    let mut latest = None;
    if item.engine == "claude-code" {
        let url = ctx.bus.lock().unwrap().url().map(str::to_owned);
        let id = format!("item-{}", item.id);
        if let Ok(url) = url
            && let Ok(done) = crate::bus::completed_run(&url, &id, session).await
        {
            let own = SessionUsage::default().finish(&item.engine, &done, 0)?.session;
            let counted = own.counted;
            if counted.tokens <= item.tokens && counted.cost_usd <= item.cost_usd {
                // After multiple runs a smaller token report can be turn-local.
                let full_tokens = item.attempt == 2 || counted.tokens == item.tokens;
                let full_cost = counted.cost_usd.is_some() || item.cost_usd.is_none();
                if full_tokens && full_cost && (done.cost_usd.is_some() || done.status == "ok") {
                    return Ok(own);
                }
                latest = Some(own);
            }
        }
    }
    recovery::journal_baseline(ctx, item, session, recovery::History::BeforeLaunch(latest)).await
}

fn check_session(done: &mut Done, expected: &str, changed: bool) {
    if !changed && done.session.as_deref().is_none_or(|actual| actual == expected) {
        return;
    }
    done.session = Some(expected.to_owned());
    if done.status == "ok" {
        done.status = "failed".into();
        done.error = Some("Tau started a different session, refusing delivery".into());
    }
}

/// A stop can race a lost result. Check SQLite too, in case the queue has yet to signal it.
fn check_stop(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>, done: &mut Done) -> Result<()> {
    if done.status != "failed" {
        return Ok(());
    }
    if cancel.reason().is_some() || ctx.store.item(id)?.cancel_requested {
        done.status = "cancelled".into();
    }
    Ok(())
}

/// The note that closes a run in the item's log.
fn ending(done: &Done) -> String {
    match done.status.as_str() {
        "ok" => "the agent finished".into(),
        "cancelled" => "cancelled".into(),
        "timed_out" => "timed out".into(),
        _ => format!("the agent failed: {}", done.error.as_deref().unwrap_or("no reason given")),
    }
}

/// Why a run that cost this much is over the item's spend limit, if it is.
fn over_spend(item: &Item, cost_usd: Option<f64>) -> Option<String> {
    let (limit, cost) = (item.spend_limit_usd?, cost_usd?);
    // Subtracting two session prices can round an exact trip just below the limit.
    let roundoff = f64::EPSILON * item.cost_usd.unwrap_or_default().max(cost);
    let reached = cost >= limit || (cost > 0.0 && limit - cost <= roundoff);
    reached.then(|| format!("spend limit ${limit:.2} reached at ${cost:.2}"))
}

fn check_spend(item: &Item, cost_usd: Option<f64>, cancel: &Cancel<Stop>) {
    if let Some(why) = over_spend(item, cost_usd) {
        cancel.cancel(Stop::SpendLimit(why));
    }
}

async fn settle(ctx: &Ctx, item: &Item, repo: &Repo, done: Done, stop: Option<Stop>) -> Result<()> {
    let id = item.id;
    let failed = |error: String| Outcome { error: Some(error), ..Outcome::default() };
    let limit = |what: &str| json!({ "limit": what, "tokens": done.usage() });
    if done.status != "ok" {
        let notes = Some(done.final_text.clone()).filter(|text| !text.trim().is_empty());
        let (state, outcome) = match (done.status.as_str(), stop) {
            ("cancelled", Some(Stop::Shutdown)) => {
                return ctx.store.requeue_item(id, "the daemon stopped; resumes when it is back");
            }
            ("cancelled", Some(Stop::SpendLimit(why))) => {
                ctx.store.log_event("limit", Some(id), limit(&why))?;
                (ItemState::Failed, Outcome { result: notes, ..failed(why) })
            }
            ("cancelled", _) => (ItemState::Cancelled, Outcome::default()),
            ("timed_out", _) => {
                let secs = item.time_limit_secs.unwrap_or_default();
                ensure!(secs > 0, "item #{id} timed out without a time limit");
                let why = format!("time limit of {secs} s reached");
                ctx.store.log_event("limit", Some(id), limit(&why))?;
                let kept = format!("{why}; {RETRY_NOTE}");
                (ItemState::Failed, Outcome { result: notes, ..failed(kept) })
            }
            _ => {
                // A failed run that also went over its limit is still a trip on record.
                if let Some(why) = over_spend(item, done.cost()) {
                    ctx.store.log_event("limit", Some(id), limit(&why))?;
                }
                let error = done.error.unwrap_or_else(|| "the agent failed".into());
                (ItemState::Failed, Outcome { result: notes, ..failed(error) })
            }
        };
        return ctx.store.finish_item(id, state, &outcome).map(|_| ());
    }
    if !begin_shipping(ctx, item, &done, stop).await? {
        return Ok(());
    }
    ship_item(ctx, id, repo).await
}

/// Moves a completed run to `shipping` unless cancelled. A spend notice goes with its outcome.
pub(super) async fn begin_shipping(
    ctx: &Ctx,
    item: &Item,
    done: &Done,
    stop: Option<Stop>,
) -> Result<bool> {
    assert_eq!(done.status, "ok", "only a completed run ships");
    let id = item.id;
    // A run can end well in the moment it trips the limit, or report its cost only at the end.
    let notice = over_spend(item, done.cost()).or_else(|| match stop {
        Some(Stop::SpendLimit(why)) => Some(why),
        _ => (item.spend_limit_usd.is_some() && done.cost().is_none())
            .then(|| "spend limit not checked: the engine reported no cost".into()),
    });
    if let Some(why) = notice {
        ctx.store.log_event("limit", Some(id), json!({ "limit": why, "tokens": done.usage() }))?;
        ctx.store.append_warning(id, &why)?;
    }
    ctx.store.set_shipping(id, &done.final_text)
}

/// Records a `shipping` item's delivery and settles it. Also the restart path.
pub async fn ship_item(ctx: &Ctx, id: i64, repo: &Repo) -> Result<()> {
    let mut item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Shipping, "item #{id} is not shipping");
    if let Some(dir) = &item.worktree {
        detach_shelf(ctx, id, Path::new(dir));
    }
    let report = item.result.take().unwrap_or_default();
    let host = ctx.store.origin_host(id)?;
    let shipped = match ship::ship(&ctx.shell, repo, &item, host.as_ref()).await {
        Ok(shipped) => shipped,
        Err(err) => {
            let outcome = Outcome {
                error: Some(format!("{err:#}")),
                result: Some(report),
                ..Outcome::default()
            };
            return ctx.store.finish_item(id, ItemState::Failed, &outcome).map(|_| ());
        }
    };
    let dir = item.worktree.as_deref().context("the item has no worktree")?;
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let left = shipped.uncommitted();
    let clean = shipped.can_clean_up();
    let mut summary = shipped.summary(branch);
    if !clean {
        summary.push_str(&format!(
            " Kept worktree ({}).",
            retained_worktree_size(&ctx.shell, Path::new(dir)).await
        ));
    }
    let result = shipped.report(&summary, &report, dir);
    if left > 0 && ship::delivery(repo, &item) == Delivery::Local {
        summary.push_str(&format!(
            " Edits are kept in the worktree outside the branch tip. Inspect with `aeon show {id}`."
        ));
        if item.session.as_deref().is_some_and(|id| !id.trim().is_empty()) {
            summary.push_str(&format!(
                " If a commit is needed, use `aeon retry {id} --message TEXT` to ask the same worker."
            ));
        }
    }
    let outcome = Outcome {
        commit_sha: shipped.commit,
        pr_url: shipped.pr_url,
        result: Some(result),
        error: None,
    };
    let cleanup_repo = clean.then_some(repo.path.as_str());
    ctx.store.finish_item_with_cleanup(
        id,
        ItemState::Succeeded,
        &outcome,
        cleanup_repo,
        Some((&summary, &report)),
    )?;
    if !clean && left == 0 {
        return ctx.store.log_event(
            "worktree",
            Some(id),
            json!({ "kept": dir, "status": "unknown" }),
        );
    }
    if left > 0 {
        return ctx.store.log_event("worktree", Some(id), json!({ "kept": dir, "files": left }));
    }
    if let Err(err) = clean_worktree(ctx, id, &repo.path, dir).await {
        eprintln!("aeon: item #{id} could not finish worktree cleanup: {err:#}");
    }
    Ok(())
}

pub(crate) async fn clean_worktree(ctx: &Ctx, id: i64, repo_path: &str, dir: &str) -> Result<()> {
    assert!(Path::new(repo_path).is_absolute());
    assert!(Path::new(dir).is_absolute());
    let item = ctx.store.item(id)?;
    ensure!(item.worktree.as_deref() == Some(dir), "worktree changed for item #{id}");
    let removed = release_unchanged_tree(ctx, &item, Path::new(repo_path), Path::new(dir)).await;
    if let Err(err) = removed
        && Path::new(dir)
            .try_exists()
            .with_context(|| format!("could not check {dir} after {err}"))?
    {
        let size = retained_worktree_size(&ctx.shell, Path::new(dir)).await;
        return ctx.store.finish_worktree_cleanup(id, Some((dir, &format!("{size}; {err:#}"))));
    }
    ctx.store.finish_worktree_cleanup(id, None)
}

/// Report allocated worktree storage once at shipping; sizing is best effort.
async fn retained_worktree_size(shell: &Shell, dir: &Path) -> String {
    let size = tokio::time::timeout(Duration::from_secs(5), shell.run("du", dir, &["-sk", "."]))
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|output| output.split_whitespace().next()?.parse::<u64>().ok());
    size.map_or_else(
        || "size unavailable".into(),
        |kib| format!("{:.1} MiB on disk", kib as f64 / 1024.0),
    )
}

async fn remove_clean_worktree(shell: &Shell, checkout: &Path, dir: &str) -> Result<()> {
    // Git's worktree removal silently discards ignored files.
    let status = ["status", "--porcelain", "--untracked-files=normal", "--ignored"];
    let changes = shell.git(Path::new(dir), &status).await?;
    ensure!(changes.is_empty(), "worktree {dir} contains local files or changes");
    worktree::remove(shell, checkout, Path::new(dir)).await
}

pub(crate) fn default_branch(id: i64, title: &str) -> String {
    format!("aeon/{id}-{}", slug(title))
}

fn slug(title: &str) -> String {
    let mapped =
        title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' });
    let text: String = mapped.collect();
    let words: Vec<&str> = text.split('-').filter(|word| !word.is_empty()).collect();
    clip(&words.join("-"), 40).trim_end_matches(['…', '-']).to_string()
}

/// Successful cleanup removes the worktree but leaves the item's branch intact.
async fn prepare_follow_up(ctx: &Ctx, item: &Item, repo: &Repo) -> Result<PathBuf> {
    let shell = &ctx.shell;
    let branch = item.branch.as_deref().context("the item has no branch")?;
    ensure!(branch != repo.base, "{}", on_base(branch));
    let path = item.worktree.as_deref().context("the item has no recorded worktree")?;
    let dir = Path::new(path);
    let checkout = Path::new(&repo.path);
    if !dir.try_exists()? {
        worktree::make_available(ctx, item, checkout, branch).await?;
        shell.git(checkout, &["worktree", "add", path, branch]).await?;
    }
    ship::check_attached_tree(shell, dir, checkout, branch).await?;
    Ok(dir.into())
}

/// The item's worktree: the one it already has, or a new one from the fetched base.
async fn prepare(ctx: &Ctx, item: &Item, repo: &Repo, fresh: bool) -> Result<PathBuf> {
    let repo_dir = Path::new(&repo.path);
    if !fresh
        && let (Some(dir), Some(branch)) = (&item.worktree, &item.branch)
        && item.base_ref.is_some()
        && Path::new(dir).join(".git").exists()
    {
        ensure!(*branch != repo.base, "{}", on_base(branch));
        ship::check_attached_tree(&ctx.shell, Path::new(dir), repo_dir, branch).await?;
        return Ok(dir.into());
    }
    ensure!(repo_dir.join(".git").exists(), "{} is not a git repository", repo.path);
    let own_branch = default_branch(item.id, &item.title);
    let target_branch = item.onto.as_deref().unwrap_or(&own_branch);
    ensure!(target_branch != repo.base, "{}", on_base(target_branch));
    let shell = &ctx.shell;
    let pr_head = item.onto_pr.as_ref().map(|_| target_branch);
    let has_origin = fetch_origin(shell, repo_dir, pr_head).await?;
    // Delivery works without it, from the worker's exact commit.
    if has_origin && let Ok(Some(host)) = ship::origin_host(shell, repo_dir).await {
        ctx.store.set_origin_host(item.id, &host)?;
    }
    let remote = |branch: &str| {
        if has_origin { format!("refs/remotes/origin/{branch}") } else { branch.into() }
    };
    let dir = worktree_dir(&ctx.home, &repo.name, item.id);
    if let Some(branch) = &item.onto
        && item.branch.is_some()
        && (fresh || item.worktree.is_none())
        && let Some(workspace) = prepare_onto_retry(ctx, item, repo, branch, &dir, fresh).await?
    {
        return Ok(workspace);
    }
    let dir_text = dir.to_str().context("the worktree path is not UTF-8")?;
    let (branch, base, start) = if let Some(id) = item.stack_on {
        let parent = ctx.store.item(id)?;
        ensure!(parent.repo == item.repo, "stack parent #{id} is from a different repository");
        // The branch can also contain commits from an unsuccessful follow-up.
        let start = parent.delivery_start().context("stack parent has no start commit")?.to_owned();
        let base = if parent.commit_sha.is_none() {
            parent.onto.or(parent.base_ref)
        } else {
            parent.branch
        };
        (own_branch, base.unwrap_or_else(|| repo.base.clone()), start)
    } else if let Some(onto) = &item.onto {
        let start = onto_start(ctx, repo_dir, onto, &remote(onto)).await?;
        let base = item.onto_pr.as_ref().map_or(&repo.base, |pr| &pr.base);
        (onto.clone(), base.clone(), start)
    } else {
        let start = item.onto_commit.clone().unwrap_or_else(|| remote(&repo.base));
        (own_branch, repo.base.clone(), start)
    };
    add_worktree(ctx, repo_dir, item, dir_text, &branch, &start, fresh).await?;
    let sha = match &item.start_sha {
        Some(recorded) if !fresh => recorded.clone(),
        _ => shell.git(&dir, &["rev-parse", "HEAD"]).await?,
    };
    ctx.store.set_workspace(item.id, &branch, &base, &sha, dir_text)?;
    Ok(dir)
}

/// Where an item's worktree is made: one directory per item, by its repository's name.
pub fn worktree_dir(home: &Path, repo: &str, id: i64) -> PathBuf {
    assert!(id > 0, "item ids start at 1");
    assert!(!repo.is_empty() && !repo.contains('/'), "`{repo}` is no repository name");
    home.join("worktrees").join(repo).join(id.to_string())
}

async fn fetch_origin(shell: &Shell, repo_dir: &Path, pr_head: Option<&str>) -> Result<bool> {
    let has_origin = shell.ask("git", repo_dir, &["remote", "get-url", "origin"]).await?.is_some();
    if !has_origin {
        ensure!(pr_head.is_none(), "a selected pull request requires the origin remote");
        return Ok(false);
    }
    shell.git(repo_dir, &["fetch", "origin", "--prune"]).await?;
    if let Some(head) = pr_head {
        fetch_branch(shell, repo_dir, head).await?;
    }
    Ok(true)
}

async fn fetch_branch(shell: &Shell, repo_dir: &Path, branch: &str) -> Result<()> {
    let head = format!("refs/heads/{branch}");
    shell.git(repo_dir, &["check-ref-format", &head]).await?;
    let refspec = format!("+{head}:refs/remotes/origin/{branch}");
    shell.git(repo_dir, &["fetch", "origin", &refspec]).await?;
    Ok(())
}

async fn prepare_onto_retry(
    ctx: &Ctx,
    item: &Item,
    repo: &Repo,
    branch: &str,
    default_dir: &Path,
    fresh: bool,
) -> Result<Option<PathBuf>> {
    let dir = item.worktree.as_deref().map_or(default_dir, Path::new);
    let dir_text = dir.to_str().context("the worktree path is not UTF-8")?;
    let refused =
        || format!("fresh retry refused for --onto branch `{branch}` (worktree `{dir_text}`)");
    let start = item.start_sha.as_deref().context("the original start commit was not recorded");
    let start = if fresh { start.with_context(refused)? } else { start? };

    if fresh {
        fresh_onto_worktree(ctx, item, repo, branch, start, dir_text)
            .await
            .with_context(refused)?;
    } else if dir.exists() {
        // Older retries could clear the recorded path while keeping this worktree.
        ship::check_attached_tree(&ctx.shell, dir, Path::new(&repo.path), branch).await?;
    } else {
        return Ok(None);
    }
    let base = item.onto_pr.as_ref().map_or(&repo.base, |pr| &pr.base);
    ctx.store.set_workspace(item.id, branch, base, start, dir_text)?;
    Ok(Some(dir.into()))
}

fn on_base(branch: &str) -> String {
    format!("work on the base branch `{branch}` would land without a merge")
}

async fn fresh_onto_worktree(
    ctx: &Ctx,
    item: &Item,
    repo: &Repo,
    branch: &str,
    start: &str,
    dir: &str,
) -> Result<()> {
    let repo_dir = Path::new(&repo.path);
    let shell = &ctx.shell;
    let local_ref = format!("refs/heads/{branch}");
    let local = shell.ask("git", repo_dir, &["rev-parse", "--verify", "-q", &local_ref]).await?;
    ensure!(
        local.as_deref().is_none_or(|tip| tip == start),
        "the local branch moved from its original start commit {start}; reconcile its work first"
    );
    if repo.delivery != Delivery::Local {
        let remote_ref = format!("refs/remotes/origin/{branch}");
        let remote =
            shell.ask("git", repo_dir, &["rev-parse", "--verify", "-q", &remote_ref]).await?;
        ensure!(
            remote.as_deref().is_none_or(|tip| tip == start),
            "the remote branch differs from its original start commit {start}"
        );
        let unpublished = shell
            .git(repo_dir, &["rev-list", "--count", start, "--not", "--remotes=origin"])
            .await?;
        ensure!(unpublished == "0", "starting again would publish pre-existing local commits");
    }

    let worktree = Path::new(dir);
    if worktree.exists() {
        ship::check_attached_tree(shell, worktree, repo_dir, branch).await?;
        let status = ["status", "--porcelain", "--untracked-files=normal", "--ignored"];
        let changes = shell.git(worktree, &status).await?;
        ensure!(changes.is_empty(), "the saved worktree contains local files or changes");
    } else if local.is_some() {
        worktree::make_available(ctx, item, repo_dir, branch).await?;
        shell.git(repo_dir, &["worktree", "add", dir, branch]).await?;
    } else {
        shell.git(repo_dir, &["worktree", "add", "-b", branch, dir, start]).await?;
    }
    let head = shell.git(worktree, &["rev-parse", "HEAD"]).await?;
    ensure!(head == start, "the worktree moved from its original start commit {start}");
    Ok(())
}

/// Creates the worktree at `dir` on `branch`: started from `start`, or continuing the
/// branch when it is the one to work onto or this item's own from an earlier attempt.
async fn add_worktree(
    ctx: &Ctx,
    repo_dir: &Path,
    item: &Item,
    dir: &str,
    branch: &str,
    start: &str,
    fresh: bool,
) -> Result<()> {
    let shell = &ctx.shell;
    let path = Path::new(dir);
    let recorded = item.branch.as_deref() == Some(branch);
    if path.try_exists()? {
        ship::check_attached_tree(shell, path, repo_dir, branch).await?;
        if !fresh || !recorded {
            ensure!(item.attempt > 1, "worktree {dir} already exists");
            recover_checkout(shell, path, start).await?;
            return Ok(());
        }
        remove_clean_worktree(shell, repo_dir, dir).await.context("fresh retry refused")?;
    }
    if fresh && recorded {
        ctx.store.begin_branch_reset(item)?;
    }
    let verify = ["show-ref", "--verify", "--hash", &format!("refs/heads/{branch}")];
    let continuing = recorded && !fresh && shell.ask("git", repo_dir, &verify).await?.is_some();
    if item.onto.is_some() || continuing {
        worktree::make_available(ctx, item, repo_dir, branch).await?;
    }
    let add = if start == branch || continuing {
        shell.git(repo_dir, &["worktree", "add", dir, branch]).await
    } else {
        let flag = if item.onto.is_some() || (fresh && recorded) { "-B" } else { "-b" };
        shell.git(repo_dir, &["worktree", "add", flag, branch, dir, start]).await
    };
    add.with_context(|| format!("could not create the worktree from `{start}`"))?;
    Ok(())
}

/// The daemon stopped between creating the tree and recording it. A fetched base can advance.
async fn recover_checkout(shell: &Shell, path: &Path, start: &str) -> Result<()> {
    let changes = ship::uncommitted_files(shell, path).await?;
    ensure!(changes == 0, "unrecorded worktree {} has local changes", path.display());
    let expected = shell.git(path, &["rev-parse", "--verify", start]).await?;
    let head = shell.git(path, &["rev-parse", "HEAD"]).await?;
    if head != expected {
        shell.git(path, &["merge", "--ff-only", "--no-overwrite-ignore", &expected]).await?;
        let tip = shell.git(path, &["rev-parse", "HEAD"]).await?;
        ensure!(tip == expected, "unrecorded worktree {} has moved past {start}", path.display());
    }
    Ok(())
}

/// Where work onto an existing branch starts: the fetched remote when it only adds to the
/// local branch, else the local branch. Diverged histories are the worker's to reconcile.
async fn onto_start(ctx: &Ctx, repo_dir: &Path, branch: &str, remote: &str) -> Result<String> {
    let shell = &ctx.shell;
    let exists = async |name: &str| -> Result<bool> {
        let verify = ["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")];
        Ok(shell.ask("git", repo_dir, &verify).await?.is_some())
    };
    let contains = async |tip: &str, other: &str| -> Result<bool> {
        let args = ["merge-base", "--is-ancestor", other, tip];
        Ok(shell.ask("git", repo_dir, &args).await?.is_some())
    };
    let local = format!("refs/heads/{branch}");
    let (has_local, has_remote) =
        (exists(&local).await?, remote != branch && exists(remote).await?);
    if !has_local && !has_remote {
        ensure!(remote != branch, "there is no branch `{branch}` to work onto");
        // A narrow fetch refspec may omit the branch that origin advertised at queue time.
        fetch_branch(shell, repo_dir, branch)
            .await
            .with_context(|| format!("there is no branch `{branch}` to work onto"))?;
        return Ok(remote.to_string());
    }
    if !has_local {
        return Ok(remote.to_string());
    }
    if !has_remote || contains(&local, remote).await? || !contains(remote, &local).await? {
        return Ok(branch.to_string());
    }
    Ok(remote.to_string())
}

#[cfg(test)]
mod tests {
    use super::{ACTIVITY_CHARS, Done, Redactor, activity_line, check_session, slug};

    #[test]
    fn a_different_session_cannot_replace_the_worker_or_ship_its_work() {
        let mut done =
            Done { status: "ok".into(), session: Some("other".into()), ..Done::default() };
        check_session(&mut done, "original", false);
        assert_eq!(done.status, "failed");
        assert_eq!(done.session.as_deref(), Some("original"));
        assert!(done.error.unwrap().contains("different session"));
    }

    #[test]
    fn an_activity_line_is_masked_before_it_is_cut() {
        let token = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        let line = format!("{} {token}", "x".repeat(ACTIVITY_CHARS - 16));
        let shown = activity_line(&Redactor::default(), &line);
        assert!(shown.chars().count() <= ACTIVITY_CHARS, "{shown}");
        assert!(!shown.contains("ghp_abc"), "{shown}");
    }

    #[test]
    fn a_slug_is_a_short_branch_safe_name() {
        assert_eq!(slug("Add login: OAuth & tokens!"), "add-login-oauth-tokens");
        assert_eq!(slug("  ..  "), "");
        let long = slug(&"word ".repeat(30));
        assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
    }
}
