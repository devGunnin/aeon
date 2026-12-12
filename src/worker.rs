//! One item's run: a worktree on its own branch, one worker agent, then the ship.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde_json::json;

use crate::context::{worker_prompt, worker_resume_prompt};
use crate::daemon::Ctx;
use crate::items::{Live, Outcome, clip};
use crate::model::{Item, ItemState, Repo};
use crate::orchestrator::AGENT_ENV;
use crate::pneuma::{self, Cancel, Done, Event, RunSpec};
use crate::ship;

const LIVE_WRITE_EVERY: Duration = Duration::from_secs(1);
const ACTIVITY_CHARS: usize = 200;

/// Why the harness stopped a worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Operator,
    Shutdown,
    SpendLimit(String),
}

struct Workspace {
    dir: PathBuf,
    branch: String,
    base: String,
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
    let item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Running, "item #{id} was not claimed");
    let repo = ctx.store.repo(&item.repo)?;
    let workspace = {
        let _one_at_a_time = ctx.worktrees.lock().await;
        prepare(ctx, &item, &repo).await?
    };
    let prompt = match &item.session {
        Some(_) => worker_resume_prompt(&item),
        None => worker_prompt(&item, &workspace.branch, &workspace.base),
    };
    let spec = RunSpec {
        engine: item.engine.clone(),
        model: item.model.clone(),
        effort: item.effort.clone(),
        cwd: workspace.dir.clone(),
        resume: item.session.clone(),
        time_limit_secs: item.time_limit_secs,
        prompt,
        env: worker_env(ctx),
        ..RunSpec::default()
    };
    let done = run_agent(ctx, &item, &spec, cancel).await?;
    settle(ctx, &item, &repo, done, cancel.reason()).await
}

fn worker_env(ctx: &Ctx) -> Vec<(String, std::ffi::OsString)> {
    let mut env = vec![(AGENT_ENV.to_string(), "worker".into())];
    env.extend(ctx.shell.path.iter().map(|path| ("PATH".to_string(), path.clone())));
    env
}

/// Runs the agent, mirroring what it does into the item's row about once a second.
async fn run_agent(ctx: &Ctx, item: &Item, spec: &RunSpec, cancel: &Cancel<Stop>) -> Result<Done> {
    let mut live = Live { activity: Some("starting the agent".into()), ..Live::default() };
    let mut written = Instant::now() - LIVE_WRITE_EVERY;
    let mut write_error = None;
    let done = pneuma::run(&ctx.pneuma, spec, cancel, |event| {
        let urgent = matches!(event, Event::Spawned { .. } | Event::Session { .. });
        match event {
            Event::Spawned { pid } => live.pid = Some(i64::from(*pid)),
            Event::Session { id } => live.session = Some(id.clone()),
            Event::Text { text } => live.activity = Some(clip(text.trim(), ACTIVITY_CHARS)),
            Event::Tool { name, summary } => {
                live.activity = Some(clip(&format!("{name}: {summary}"), ACTIVITY_CHARS))
            }
            Event::Usage { tokens, cost_usd } => {
                live.tokens = tokens.total();
                live.cost_usd = *cost_usd;
                check_spend(item, *cost_usd, cancel);
            }
            Event::Done(_) | Event::Unknown => return,
        }
        if urgent || written.elapsed() >= LIVE_WRITE_EVERY {
            written = Instant::now();
            write_error = ctx.store.set_live(item.id, &live).err().or(write_error.take());
        }
    })
    .await;
    if let Some(err) = write_error {
        return Err(err.context("could not record the agent's progress"));
    }
    live.tokens = live.tokens.max(done.tokens.total());
    live.cost_usd = done.cost_usd.or(live.cost_usd);
    live.session = done.session.clone().or(live.session);
    ctx.store.set_live(item.id, &live)?;
    Ok(done)
}

fn check_spend(item: &Item, cost_usd: Option<f64>, cancel: &Cancel<Stop>) {
    let (Some(limit), Some(cost)) = (item.spend_limit_usd, cost_usd) else { return };
    if cost >= limit {
        cancel.cancel(Stop::SpendLimit(format!("spend limit ${limit:.2} reached at ${cost:.2}")));
    }
}

async fn settle(ctx: &Ctx, item: &Item, repo: &Repo, done: Done, stop: Option<Stop>) -> Result<()> {
    let id = item.id;
    let failed = |error: String| Outcome { error: Some(error), ..Outcome::default() };
    let limit = |what: &str| json!({ "limit": what, "tokens": done.tokens.total() });
    if done.status != "ok" {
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
                (ItemState::Failed, failed(done.error.unwrap_or_else(|| "the agent failed".into())))
            }
        };
        return ctx.store.finish_item(id, state, &outcome).map(|_| ());
    }
    ctx.store.set_shipping(id)?;
    ship_item(ctx, id, repo, &done.final_text).await
}

/// Ships a `shipping` item and settles it. Also the restart path for an interrupted ship.
pub async fn ship_item(ctx: &Ctx, id: i64, repo: &Repo, report: &str) -> Result<()> {
    let item = ctx.store.item(id)?;
    ensure!(item.state == ItemState::Shipping, "item #{id} is not shipping");
    let report =
        if report.is_empty() { item.result.clone().unwrap_or_default() } else { report.into() };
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
    let outcome = Outcome {
        commit_sha: shipped.commit,
        pr_url: shipped.pr_url,
        result: Some(report),
        error: None,
    };
    ctx.store.finish_item(id, ItemState::Succeeded, &outcome)?;
    remove_worktree(ctx, repo, &item).await
}

/// The branch stays; the worktree is only needed while the item can still change.
async fn remove_worktree(ctx: &Ctx, repo: &Repo, item: &Item) -> Result<()> {
    let Some(dir) = &item.worktree else { return Ok(()) };
    let args = ["worktree", "remove", "--force", dir];
    let _one_at_a_time = ctx.worktrees.lock().await;
    ctx.shell.git(Path::new(&repo.path), &args).await.map(|_| ())
}

fn slug(title: &str) -> String {
    let mapped =
        title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' });
    let text: String = mapped.collect();
    let words: Vec<&str> = text.split('-').filter(|word| !word.is_empty()).collect();
    clip(&words.join("-"), 40).trim_end_matches(['…', '-']).to_string()
}

/// The item's worktree: the one it already has, or a new one from the fetched base.
async fn prepare(ctx: &Ctx, item: &Item, repo: &Repo) -> Result<Workspace> {
    if let (Some(dir), Some(branch), Some(base)) = (&item.worktree, &item.branch, &item.base_ref)
        && Path::new(dir).join(".git").exists()
    {
        return Ok(Workspace { dir: dir.into(), branch: branch.clone(), base: base.clone() });
    }
    let repo_dir = Path::new(&repo.path);
    ensure!(repo_dir.join(".git").exists(), "{} is not a git repository", repo.path);
    let shell = &ctx.shell;
    let has_origin = shell.ask("git", repo_dir, &["remote", "get-url", "origin"]).await?.is_some();
    if has_origin {
        shell.git(repo_dir, &["fetch", "origin", "--prune"]).await?;
    }
    let remote = |branch: &str| if has_origin { format!("origin/{branch}") } else { branch.into() };
    let dir = ctx.home.join("worktrees").join(&repo.name).join(item.id.to_string());
    let dir_text = dir.to_str().context("the worktree path is not UTF-8")?;
    let own_branch = format!("agora/{}-{}", item.id, slug(&item.title));
    let (branch, base, start, flag) = if let Some(parent) = item.stack_on {
        let parent = ctx.store.item(parent)?;
        let on = parent.branch.with_context(|| format!("parent #{} has no branch", parent.id))?;
        (own_branch, on.clone(), on, "-b")
    } else if let Some(onto) = &item.onto {
        let branch = existing_branch(ctx, repo_dir, onto).await?;
        let verify = ["rev-parse", "--verify", "-q", &remote(&branch)];
        let on_remote = shell.ask("git", repo_dir, &verify).await?.is_some();
        let start = if on_remote { remote(&branch) } else { branch.clone() };
        (branch, repo.base.clone(), start, "-B")
    } else {
        (own_branch, repo.base.clone(), remote(&repo.base), "-b")
    };
    let add = if start == branch {
        shell.git(repo_dir, &["worktree", "add", dir_text, &branch]).await
    } else {
        shell.git(repo_dir, &["worktree", "add", flag, &branch, dir_text, &start]).await
    };
    add.with_context(|| format!("could not create the worktree from `{start}`"))?;
    let sha = shell.git(&dir, &["rev-parse", "HEAD"]).await?;
    ctx.store.set_workspace(item.id, &branch, &base, &sha, dir_text)?;
    Ok(Workspace { dir, branch, base })
}

/// `--onto` names a branch, or a pull request by number, whose branch `gh` knows.
async fn existing_branch(ctx: &Ctx, repo_dir: &Path, onto: &str) -> Result<String> {
    let number = onto.trim_start_matches('#');
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return Ok(onto.to_string());
    }
    let args = ["pr", "view", number, "--json", "headRefName", "--jq", ".headRefName"];
    let branch = ctx.shell.run("gh", repo_dir, &args).await?;
    ensure!(!branch.is_empty(), "gh knows no branch for pull request #{number}");
    Ok(branch)
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn a_slug_is_a_short_branch_safe_name() {
        assert_eq!(slug("Add login: OAuth & tokens!"), "add-login-oauth-tokens");
        assert_eq!(slug("  ..  "), "");
        let long = slug(&"word ".repeat(30));
        assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
    }
}
