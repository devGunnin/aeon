//! One item's run: a worktree on its own branch, one worker agent, then the ship.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::json;

use crate::context::worker_resume_prompt;
use crate::daemon::Ctx;
use crate::follow_up::{self, Spend};
use crate::items::{Live, Outcome, clip};
use crate::log::{output_line, run_started};
use crate::model::{Delivery, FollowUp, Item, ItemState, Repo};
use crate::pneuma::{self, Cancel, Done, Event, RunSpec};
use crate::redact::Redactor;
use crate::shell::Shell;
use crate::ship;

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
        eprintln!("agora: item #{id} could not be settled: {err:#}");
    }
}

fn fail(ctx: &Ctx, id: i64, error: String) -> Result<()> {
    let outcome = Outcome { error: Some(error), ..Outcome::default() };
    ctx.store.finish_item(id, ItemState::Failed, &outcome).map(|_| ())
}

async fn work(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<()> {
    // Recorded first, so every run says which mode it ran in, however it ends.
    let limit = ctx.store.setting_number("follow_up_limit")? as i64;
    ctx.store.set_follow_up(id, &FollowUp { limit, ..FollowUp::default() })?;
    let item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Running, "item #{id} was not claimed");
    let repo = ctx.store.repo(&item.repo)?;
    let fresh_onto = item.onto.is_some() && ctx.store.fresh_onto_retry(id)?;
    let prepared = {
        let _one_at_a_time = ctx.worktrees.lock().await;
        if stop_preparing(ctx, id, cancel)? {
            return Ok(());
        }
        prepare(ctx, &item, &repo, fresh_onto).await
    };
    if stop_preparing(ctx, id, cancel)? {
        return Ok(());
    }
    let cwd = prepared?;
    let resume = item.session.as_ref().filter(|_| !fresh_onto);
    let prompt = match resume {
        Some(_) => worker_resume_prompt(&item),
        None => item.brief.clone(),
    };
    let Some(url) = wait_for_bus(ctx, id, cancel).await? else {
        return Ok(());
    };
    let spec = RunSpec {
        engine: item.engine.clone(),
        model: item.model.clone(),
        effort: item.effort.clone(),
        cwd,
        resume: resume.cloned(),
        time_limit_secs: item.time_limit_secs,
        prompt,
        env: ctx.agent_env(format!("item-{id}"), url)?,
        ..RunSpec::default()
    };
    let (done, _) = run_agent(ctx, &item, &spec, cancel, None).await?;
    follow_up::record_first_turn(ctx, id, &done)?;
    let stop = cancel.reason();
    if done.status != "ok" {
        return settle_failure(ctx, &item, done, stop);
    }
    if fail_over_spend(ctx, &item, &done, stop)? {
        return Ok(());
    }
    let report = follow_up::converse(ctx, id, &repo, &spec, &done, cancel).await?;
    let Some(report) = report else { return Ok(()) };
    if !ctx.store.set_shipping(id, &report)? {
        return Ok(());
    }
    ship_item(ctx, id, &repo).await
}

pub(crate) async fn wait_for_bus(
    ctx: &Ctx,
    id: i64,
    cancel: &Cancel<Stop>,
) -> Result<Option<String>> {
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

pub(crate) fn stop_preparing(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<bool> {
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

/// What a run has shown so far, and the first failure to record it.
#[derive(Default)]
struct Mirror {
    live: Live,
    write_error: Option<anyhow::Error>,
    received_result: bool,
    streamed: i64,
}

impl Mirror {
    fn see(
        &mut self,
        ctx: &Ctx,
        item: &Item,
        base: Option<Spend>,
        cancel: &Cancel<Stop>,
        event: &Event,
    ) {
        assert!(item.id > 0, "item ids start at 1");
        let line = output_line(event);
        if let Some((_, text)) = &line {
            self.live.activity = Some(activity_line(&ctx.store.redactor, text));
        }
        match event {
            Event::Spawned { pid } => self.live.pid = Some(i64::from(*pid)),
            Event::Session { id } => self.live.session = Some(id.clone()),
            Event::Usage { tokens, cost_usd } => {
                if cost_usd.is_none() {
                    self.streamed = tokens.total();
                }
                self.live.tokens = base.unwrap_or_default().tokens + tokens.total();
                // A resumed session's cost arrives at the end, and counts its earlier runs.
                if base.is_none() {
                    self.live.cost_usd = *cost_usd;
                    check_spend(item, *cost_usd, cancel);
                }
            }
            Event::Done(_) => {
                self.received_result = true;
                return;
            }
            Event::Unknown => return,
            Event::Text { .. } | Event::Tool { .. } => {}
        }
        let logged = line.map_or(Ok(()), |(kind, text)| ctx.store.append_log(item.id, kind, &text));
        let stored = ctx.store.set_live(item.id, &self.live);
        self.write_error = self.write_error.take().or(logged.err()).or(stored.err());
    }
}

/// Runs the agent, mirroring what it does into the item's row and log as it happens.
/// `base` is what a follow-up run adds to; its caller then records its exact totals.
/// Also returns what the run's own messages added up to.
pub(crate) async fn run_agent(
    ctx: &Ctx,
    item: &Item,
    spec: &RunSpec,
    cancel: &Cancel<Stop>,
    base: Option<Spend>,
) -> Result<(Done, i64)> {
    let so_far = base.unwrap_or_default();
    let mut mirror = Mirror {
        live: Live {
            activity: Some("starting the agent".into()),
            tokens: so_far.tokens,
            cost_usd: so_far.cost_usd,
            ..Live::default()
        },
        ..Mirror::default()
    };
    if base.is_none() {
        ctx.store.append_log(item.id, "note", &run_started(item.attempt))?;
    }
    let mut done =
        pneuma::run(&ctx.pneuma, spec, cancel, |event| mirror.see(ctx, item, base, cancel, event))
            .await;
    let Mirror { live, write_error, received_result, streamed } = mirror;
    // Corrected before the closing note, so the log names a stopped run as cancelled too.
    let stopped = if received_result { Ok(false) } else { stop_requested(ctx, item.id, cancel) };
    if matches!(stopped, Ok(true)) {
        debug_assert_eq!(done.status, "failed", "Pneuma synthesizes a failure without a result");
        done.status = "cancelled".into();
    }
    let ended = ctx.store.append_log(item.id, "note", &ending(&done));
    if let Some(err) = write_error.or(stopped.err()).or(ended.err()) {
        return Err(err.context("could not record the agent's progress"));
    }
    if base.is_none() {
        record_final_usage(ctx, item.id, live, &done)?;
    }
    Ok((done, streamed))
}

fn record_final_usage(ctx: &Ctx, id: i64, mut live: Live, done: &Done) -> Result<()> {
    assert!(id > 0, "item ids start at 1");
    live.tokens = done.total_tokens.unwrap_or_else(|| live.tokens.max(done.tokens.total()));
    live.cost_usd = done.cost().or(live.cost_usd);
    live.session = done.session.clone().or(live.session);
    ctx.store.set_live(id, &live)
}

/// Whether the harness or the operator asked this run to stop.
fn stop_requested(ctx: &Ctx, id: i64, cancel: &Cancel<Stop>) -> Result<bool> {
    if cancel.reason().is_some() {
        return Ok(true);
    }
    // The request can reach SQLite before the queue signals the worker.
    Ok(ctx.store.item(id)?.cancel_requested)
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
pub(crate) fn over_spend(item: &Item, cost_usd: Option<f64>) -> Option<String> {
    let (limit, cost) = (item.spend_limit_usd?, cost_usd?);
    (cost >= limit).then(|| format!("spend limit ${limit:.2} reached at ${cost:.2}"))
}

fn check_spend(item: &Item, cost_usd: Option<f64>, cancel: &Cancel<Stop>) {
    if let Some(why) = over_spend(item, cost_usd) {
        cancel.cancel(Stop::SpendLimit(why));
    }
}

/// Settles a run that did not succeed. No follow-up turn comes after it.
fn settle_failure(ctx: &Ctx, item: &Item, done: Done, stop: Option<Stop>) -> Result<()> {
    assert!(done.status != "ok", "a successful run is shipped, not settled here");
    let id = item.id;
    let limit = |what: &str| json!({ "limit": what, "tokens": done.usage() });
    let (state, outcome) = match (done.status.as_str(), stop) {
        ("cancelled", Some(Stop::Shutdown)) => {
            return ctx.store.requeue_item(id, "the daemon stopped; resumes when it is back");
        }
        ("cancelled", Some(Stop::SpendLimit(why))) => {
            ctx.store.log_event("limit", Some(id), limit(&why))?;
            (ItemState::Failed, failed(why))
        }
        ("cancelled", _) => (ItemState::Cancelled, Outcome::default()),
        ("timed_out", _) => {
            let secs = item.time_limit_secs.unwrap_or_default();
            let why = format!("time limit of {secs} s reached");
            ctx.store.log_event("limit", Some(id), limit(&why))?;
            (ItemState::Failed, failed(why))
        }
        _ => {
            // A failed run that also went over its limit is still a trip on record.
            if let Some(why) = over_spend(item, done.cost()) {
                ctx.store.log_event("limit", Some(id), limit(&why))?;
            }
            (ItemState::Failed, failed(done.error.unwrap_or_else(|| "the agent failed".into())))
        }
    };
    ctx.store.finish_item(id, state, &outcome).map(|_| ())
}

fn failed(error: String) -> Outcome {
    Outcome { error: Some(error), ..Outcome::default() }
}

/// Fails a successful run that is over its spend limit; `true` when it did.
/// A run can end well in the moment it trips the limit, or report its cost only at the end.
fn fail_over_spend(ctx: &Ctx, item: &Item, done: &Done, stop: Option<Stop>) -> Result<bool> {
    assert!(done.status == "ok", "failed runs are settled by their status");
    let id = item.id;
    let limit = |what: &str| json!({ "limit": what, "tokens": done.usage() });
    let over = match stop {
        Some(Stop::SpendLimit(why)) => Some(why),
        _ => over_spend(item, done.cost()),
    };
    if let Some(why) = over {
        ctx.store.log_event("limit", Some(id), limit(&why))?;
        ctx.store.finish_item(id, ItemState::Failed, &failed(why))?;
        return Ok(true);
    }
    if item.spend_limit_usd.is_some() && done.cost().is_none() {
        let unchecked = "spend limit not checked: the engine reported no cost";
        ctx.store.log_event("limit", Some(id), limit(unchecked))?;
    }
    Ok(false)
}

/// Ships a `shipping` item and settles it. Also the restart path for an interrupted ship.
pub async fn ship_item(ctx: &Ctx, id: i64, repo: &Repo) -> Result<()> {
    let mut item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Shipping, "item #{id} is not shipping");
    let report = item.result.take().unwrap_or_default();
    let shipped = match ship::ship(&ctx.shell, repo, &item, &report).await {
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
    let left = shipped.uncommitted;
    let result = match left {
        0 => report,
        _ => format!("{report}\n\n[agora] {left} uncommitted file(s) are kept in {dir}"),
    };
    let outcome = Outcome {
        commit_sha: shipped.commit,
        pr_url: shipped.pr_url,
        result: Some(result),
        error: None,
    };
    let cleanup_repo = (left == 0).then_some(repo.path.as_str());
    ctx.store.finish_item_with_cleanup(id, ItemState::Succeeded, &outcome, cleanup_repo)?;
    if left > 0 {
        return ctx.store.log_event("worktree", Some(id), json!({ "kept": dir, "files": left }));
    }
    if let Err(err) = clean_worktree(ctx, id, &repo.path, dir).await {
        eprintln!("agora: item #{id} could not finish worktree cleanup: {err:#}");
    }
    Ok(())
}

pub(crate) async fn clean_worktree(ctx: &Ctx, id: i64, repo_path: &str, dir: &str) -> Result<()> {
    assert!(Path::new(repo_path).is_absolute());
    assert!(Path::new(dir).is_absolute());
    // Git's final check must also see untracked files created after shipping's status check.
    let _one_at_a_time = ctx.worktrees.lock().await;
    let remove = ["-c", "status.showUntrackedFiles=normal", "worktree", "remove", dir];
    let removed = ctx.shell.git(Path::new(repo_path), &remove).await;
    if let Err(err) = removed
        && Path::new(dir)
            .try_exists()
            .with_context(|| format!("could not check {dir} after {err}"))?
    {
        return ctx.store.finish_worktree_cleanup(id, Some((dir, &format!("{err:#}"))));
    }
    ctx.store.finish_worktree_cleanup(id, None)
}

fn slug(title: &str) -> String {
    let mapped =
        title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' });
    let text: String = mapped.collect();
    let words: Vec<&str> = text.split('-').filter(|word| !word.is_empty()).collect();
    clip(&words.join("-"), 40).trim_end_matches(['…', '-']).to_string()
}

/// The item's worktree: the one it already has, or a new one from the fetched base.
async fn prepare(ctx: &Ctx, item: &Item, repo: &Repo, fresh_onto: bool) -> Result<PathBuf> {
    if !fresh_onto
        && let (Some(dir), Some(branch)) = (&item.worktree, &item.branch)
        && item.base_ref.is_some()
        && Path::new(dir).join(".git").exists()
    {
        ensure!(*branch != repo.base, "{}", on_base(branch));
        return Ok(dir.into());
    }
    let repo_dir = Path::new(&repo.path);
    ensure!(repo_dir.join(".git").exists(), "{} is not a git repository", repo.path);
    let own_branch = format!("agora/{}-{}", item.id, slug(&item.title));
    let target_branch = item.onto.as_deref().unwrap_or(&own_branch);
    ensure!(target_branch != repo.base, "{}", on_base(target_branch));
    let shell = &ctx.shell;
    let pr_head = item.onto_pr.as_ref().map(|_| target_branch);
    let has_origin = fetch_origin(shell, repo_dir, pr_head).await?;
    let remote = |branch: &str| {
        if has_origin { format!("refs/remotes/origin/{branch}") } else { branch.into() }
    };
    let dir = worktree_dir(&ctx.home, &repo.name, item.id);
    if let Some(branch) = &item.onto
        && item.branch.is_some()
        && (fresh_onto || item.worktree.is_none())
        && let Some(workspace) =
            prepare_onto_retry(ctx, item, repo, branch, &dir, fresh_onto).await?
    {
        return Ok(workspace);
    }
    let dir_text = dir.to_str().context("the worktree path is not UTF-8")?;
    let (branch, base, start, flag) = if let Some(parent) = item.stack_on {
        let parent = ctx.store.item(parent)?;
        ensure!(
            parent.repo == item.repo,
            "stack parent #{} is from a different repository",
            parent.id
        );
        let on = parent.branch.with_context(|| format!("parent #{} has no branch", parent.id))?;
        (own_branch, on.clone(), on, "-b")
    } else if let Some(onto) = &item.onto {
        let start = onto_start(shell, repo_dir, onto, &remote(onto)).await?;
        let base = item.onto_pr.as_ref().map_or(&repo.base, |pr| &pr.base);
        (onto.clone(), base.clone(), start, "-B")
    } else {
        (own_branch, repo.base.clone(), remote(&repo.base), "-b")
    };
    add_worktree(shell, repo_dir, item, dir_text, (&branch, &start, flag)).await?;
    let sha = match &item.start_sha {
        Some(recorded) => recorded.clone(),
        None => shell.git(&dir, &["rev-parse", "HEAD"]).await?,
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
        let head_ref = format!("refs/heads/{head}");
        shell.git(repo_dir, &["check-ref-format", &head_ref]).await?;
        let refspec = format!("+{head_ref}:refs/remotes/origin/{head}");
        shell.git(repo_dir, &["fetch", "origin", &refspec]).await?;
    }
    Ok(true)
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
        fresh_onto_worktree(&ctx.shell, repo, branch, start, dir_text)
            .await
            .with_context(refused)?;
    } else if dir.exists() {
        // Older retries could clear the recorded path while keeping this worktree.
        check_worktree_branch(&ctx.shell, dir, branch).await?;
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
    shell: &Shell,
    repo: &Repo,
    branch: &str,
    start: &str,
    dir: &str,
) -> Result<()> {
    let repo_dir = Path::new(&repo.path);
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
        check_worktree_branch(shell, worktree, branch).await?;
        let status = ["status", "--porcelain", "--untracked-files=normal", "--ignored"];
        let changes = shell.git(worktree, &status).await?;
        ensure!(changes.is_empty(), "the saved worktree contains local files or changes");
    } else if local.is_some() {
        shell.git(repo_dir, &["worktree", "add", dir, branch]).await?;
    } else {
        shell.git(repo_dir, &["worktree", "add", "-b", branch, dir, start]).await?;
    }
    let head = shell.git(worktree, &["rev-parse", "HEAD"]).await?;
    ensure!(head == start, "the worktree moved from its original start commit {start}");
    Ok(())
}

async fn check_worktree_branch(shell: &Shell, worktree: &Path, branch: &str) -> Result<()> {
    ensure!(worktree.join(".git").is_file(), "the saved path is not a Git worktree");
    let on_branch = shell.git(worktree, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    ensure!(on_branch == branch, "the saved worktree is on `{on_branch}`");
    Ok(())
}

/// Creates the worktree at `dir` on `branch`: started from `start`, or continuing the
/// branch when it is the one to work onto or this item's own from an earlier attempt.
async fn add_worktree(
    shell: &Shell,
    repo_dir: &Path,
    item: &Item,
    dir: &str,
    (branch, start, flag): (&str, &str, &str),
) -> Result<()> {
    assert!(matches!(flag, "-b" | "-B"), "unknown branch flag {flag}");
    let leftover = item.worktree.is_none() && Path::new(dir).exists();
    if leftover {
        // Of a fresh retry, or of a run that died before recording it: not to be continued.
        shell.git(repo_dir, &["worktree", "remove", "--force", dir]).await?;
    }
    let verify = ["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")];
    let exists = shell.ask("git", repo_dir, &verify).await?.is_some();
    let recorded_branch = item.branch.as_deref() == Some(branch) && exists;
    let continues = start == branch || (recorded_branch && item.worktree.is_some());
    let flag = if leftover || recorded_branch { "-B" } else { flag };
    let add = if continues {
        shell.git(repo_dir, &["worktree", "add", dir, branch]).await
    } else {
        shell.git(repo_dir, &["worktree", "add", flag, branch, dir, start]).await
    };
    add.with_context(|| format!("could not create the worktree from `{start}`"))?;
    Ok(())
}

/// Where work onto an existing branch starts: whichever of the local branch and its
/// fetched remote has the other's commits. Nothing that exists on one side only is dropped.
async fn onto_start(shell: &Shell, repo_dir: &Path, branch: &str, remote: &str) -> Result<String> {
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
    ensure!(has_local || has_remote, "there is no branch `{branch}` to work onto");
    if !has_remote || (has_local && contains(&local, remote).await?) {
        return Ok(branch.to_string());
    }
    ensure!(
        !has_local || contains(remote, &local).await?,
        "local `{branch}` and `{remote}` have diverged; bring them together first"
    );
    Ok(remote.to_string())
}

#[cfg(test)]
mod tests {
    use super::{ACTIVITY_CHARS, Redactor, activity_line, slug};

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
