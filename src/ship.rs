//! Delivery: record what the worker committed, pushed and opened. Merging happens only
//! on the operator's word.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::cards::{MergeVerdict, Shown};
use crate::context::repo_words;
use crate::items::{clip, named_items};
use crate::model::{Delivery, Item, ItemState, PullRequestTarget, Repo};
use crate::profile::authority::{GRANT, MergeAuthority};
use crate::shell::Shell;
use crate::store::Store;

const NOTE_CHARS: usize = 300;
const MIN_QUOTE_CHARS: usize = 8;
const WORKER_REPORT_SEPARATOR: &str = "\n\n### Worker report\n\n";

/// What the worker left when its run ended. Missing delivery steps are notes, not failures.
#[derive(Debug, Default, PartialEq)]
pub struct Shipped {
    /// The worktree's HEAD; `None` while the branch is where the item started and there is
    /// no pull request. Later runs record and check it again even without a new commit.
    pub commit: Option<String>,
    pub pr_url: Option<String>,
    /// The checked-out branch, when it is the one `pr_url` is on.
    pub(crate) branch: Option<String>,
    /// Uncommitted files, ignored files excluded. `None` when Git could not tell.
    uncommitted: Option<usize>,
    /// Steps the worker still has to take, one line each, for the orchestrator.
    notes: Vec<String>,
}

impl Shipped {
    fn note(&mut self, text: String) {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(!line.is_empty(), "a delivery note needs text");
        self.notes.push(clip(&line, NOTE_CHARS));
    }

    /// One line for the outcome event: what was recorded and what is still missing.
    pub fn summary(&self, branch: &str) -> String {
        let branch = self.branch.as_deref().unwrap_or(branch);
        let mut text = match &self.commit {
            Some(sha) => format!("Recorded {sha} on `{branch}`."),
            None => format!("No new commit. Branch `{branch}`."),
        };
        if let Some(url) = &self.pr_url {
            text.push_str(&format!(" Pull request {url}."));
        }
        match self.uncommitted {
            Some(0) => {}
            Some(1) => text.push_str(" 1 uncommitted file remains."),
            Some(n) => text.push_str(&format!(" {n} uncommitted files remain.")),
            None => {}
        }
        for note in &self.notes {
            text.push(' ');
            text.push_str(note);
        }
        if !self.notes.is_empty() {
            text.push_str(" The work is kept.");
        }
        assert_eq!(text.lines().count(), 1, "the summary goes into a one-line event");
        text
    }

    pub fn can_clean_up(&self) -> bool {
        self.uncommitted == Some(0)
    }

    pub(crate) fn uncommitted(&self) -> usize {
        self.uncommitted.unwrap_or_default()
    }

    pub(crate) fn report(&self, summary: &str, notes: &str, worktree: &str) -> String {
        let mut text = summary.to_owned();
        if !self.can_clean_up() {
            text.push_str(&format!(" Worktree kept at {worktree}."));
        }
        if !notes.trim().is_empty() {
            text.push_str(WORKER_REPORT_SEPARATOR);
            text.push_str(notes);
        }
        text
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestStatus {
    state: String,
    head_ref_oid: String,
    base_ref_name: String,
    // Asked for only at a merge, see `read_pr_status`.
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    merged_by: Option<Account>,
    merge_commit: Option<Commit>,
    #[serde(default)]
    commits: Vec<PullRequestCommit>,
}

#[derive(Deserialize)]
struct PullRequestCommit {
    /// The author first, then the commit's co-authors.
    authors: Vec<Author>,
}

#[derive(Deserialize)]
struct Author {
    name: String,
    email: String,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

#[derive(Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectedPullRequest {
    number: i64,
    url: String,
    head_ref_name: String,
    is_cross_repository: bool,
    #[serde(flatten)]
    status: PullRequestStatus,
}

impl SelectedPullRequest {
    fn check_repository(&self) -> Result<()> {
        ensure!(
            !self.is_cross_repository,
            "pull request #{} is from a fork; --onto supports only same-repository pull requests",
            self.number
        );
        Ok(())
    }
}

pub(crate) async fn select_pull_request(
    shell: &Shell,
    dir: &Path,
    number: i64,
) -> Result<(String, PullRequestTarget)> {
    let remote = shell.git(dir, &["remote", "get-url", "origin"]).await?;
    let pr = open_pull_request_by_number(shell, dir, number, &remote).await?;
    pr.check_repository()?;
    ensure!(pr.number == number, "expected pull request #{number}, found #{}", pr.number);
    ensure!(
        pr.url.starts_with("https://") || pr.url.starts_with("http://"),
        "gh returned an invalid pull request URL"
    );
    let target = PullRequestTarget { number, base: pr.status.base_ref_name, url: pr.url };
    Ok((pr.head_ref_name, target))
}

async fn open_pull_request_by_number(
    shell: &Shell,
    dir: &Path,
    number: i64,
    remote: &str,
) -> Result<SelectedPullRequest> {
    let origin = gh_repository(shell, dir, remote).await?;
    let pr = view_selected_pull_request(shell, dir, &number.to_string(), Some(&origin)).await?;
    ensure!(pr.status.state == "OPEN", "pull request #{} is {}", pr.number, pr.status.state);
    Ok(pr)
}

async fn view_selected_pull_request(
    shell: &Shell,
    dir: &Path,
    reference: &str,
    origin: Option<&str>,
) -> Result<SelectedPullRequest> {
    let fields = "number,url,state,baseRefName,headRefName,headRefOid,isCrossRepository";
    let mut view = vec!["pr", "view", reference, "--json", fields];
    if let Some(origin) = origin {
        view.extend(["--repo", origin]);
    }
    let output = shell.run("gh", dir, &view).await?;
    serde_json::from_str(&output).context("could not read selected pull request from gh")
}

/// Records what the worker delivered: the worktree's HEAD and, as the repo's delivery
/// setting asks, whether origin has it and its open pull request. The worker commits,
/// pushes and opens the pull request itself; a missing step becomes a note.
pub async fn ship(shell: &Shell, repo: &Repo, item: &Item) -> Result<Shipped> {
    let dir = Path::new(item.worktree.as_deref().context("the item has no worktree")?);
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let start = item.start_sha.as_deref().context("the item has no start commit")?;
    let head = shell.git(dir, &["rev-parse", "HEAD"]).await?;
    ensure!(
        matches!(head.len(), 40 | 64) && head.bytes().all(|c| c.is_ascii_hexdigit()),
        "git rev-parse HEAD returned `{head}`"
    );
    let mut shipped = Shipped::default();
    match uncommitted_files(shell, dir).await {
        Ok(count) => shipped.uncommitted = Some(count),
        Err(err) => shipped.note(format!("Could not check for uncommitted changes: {err:#}.")),
    }
    let mode = delivery(repo, item);
    let known_pr = item.onto_pr.is_some() || item.pr_url.is_some();
    // A worker can publish the commit it was given without adding a commit.
    // Ordinary report-only runs on generated branches need no GitHub call.
    let targeted = item.onto_commit.is_some() || item.onto.is_some();
    if head == start && !known_pr && !(targeted && mode == Delivery::Pr) {
        return Ok(shipped);
    }
    let reference = shell.ask("git", dir, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    let current = reference.as_deref().and_then(|name| name.strip_prefix("refs/heads/"));
    let checked = match mode {
        Delivery::Local => Ok(()),
        Delivery::Push => check_pushed(shell, dir, branch, &head, &mut shipped).await,
        Delivery::Pr => find_pull_request(shell, dir, item, current, &head, &mut shipped).await,
    };
    if head != start || known_pr || shipped.pr_url.is_some() {
        shipped.commit = Some(head);
    }
    let branch = shipped.branch.as_deref().unwrap_or(branch);
    if shipped.commit.is_some() && current != Some(branch) {
        let on = current.map_or("a detached HEAD".to_owned(), |name| format!("`{name}`"));
        shipped.note(format!("The worktree is on {on}, not on the item's branch `{branch}`."));
    }
    if let Err(err) = checked {
        shipped.note(format!("Could not check origin: {err:#}."));
    }
    if shipped.pr_url.is_none()
        && let Some(url) = &item.pr_url
    {
        shipped.note(format!("Previously recorded pull request: {url}."));
    }
    Ok(shipped)
}

/// Work on a pull request is merged through it, so it delivers there whatever the repo says.
pub(crate) fn delivery(repo: &Repo, item: &Item) -> Delivery {
    if item.onto_pr.is_some() || item.pr_url.is_some() { Delivery::Pr } else { repo.delivery }
}

async fn check_pushed(
    shell: &Shell,
    dir: &Path,
    branch: &str,
    head: &str,
    shipped: &mut Shipped,
) -> Result<()> {
    let reference = format!("refs/heads/{branch}");
    let listed = shell.git(dir, &["ls-remote", "origin", &reference]).await?;
    let remote = listed.split_whitespace().next();
    ensure!(
        remote.is_none_or(|sha| sha.len() == head.len()),
        "unexpected `git ls-remote` output: {listed}"
    );
    if remote != Some(head) {
        let at = remote.map_or("missing".to_owned(), |sha| format!("at {sha}"));
        shipped.note(format!("Not pushed: origin's `{branch}` is {at}, not {head}."));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedPullRequest {
    url: String,
    head_ref_name: String,
    head_ref_oid: String,
}

/// Records the open pull request that ends at the worktree's `head`: the one on the checked-out
/// branch, else on the item's. Work onto an existing branch can also leave that branch checked
/// out and push its commit to a new one, so there a unique PR with that commit can be it.
async fn find_pull_request(
    shell: &Shell,
    dir: &Path,
    item: &Item,
    current: Option<&str>,
    head: &str,
    shipped: &mut Shipped,
) -> Result<()> {
    let remote = shell.git(dir, &["remote", "get-url", "origin"]).await?;
    let origin = gh_repository(shell, dir, &remote).await?;
    let list = ["pr", "list", "--repo", &origin, "--state", "open", "--limit", "1000"];
    let fields = ["--json", "url,headRefName,headRefOid"];
    let output = shell.run("gh", dir, &[&list[..], &fields].concat()).await?;
    let open: Vec<ListedPullRequest> =
        serde_json::from_str(&output).context("could not read pull requests from gh")?;
    let committed = item.start_sha.as_deref() != Some(head);
    let recorded = item.pr_url.as_deref();
    let preferred = recorded.or_else(|| item.onto_pr.as_ref().map(|pr| pr.url.as_str()));
    let unchanged = recorded.is_some() && item.commit_sha.as_deref() == Some(head);
    let on = |pr: &ListedPullRequest, name: Option<&str>| Some(pr.head_ref_name.as_str()) == name;
    let rank = |pr: &ListedPullRequest| {
        let known = Some(pr.url.as_str()) == preferred;
        let branch = if unchanged {
            // A follow-up about the same commit must not redirect an existing delivery.
            if !known {
                return None;
            }
            0
        } else if on(pr, current) {
            0
        } else if on(pr, item.branch.as_deref()) {
            1
        } else if item.onto.is_some() && committed {
            2
        } else {
            return None;
        };
        Some((branch, !known))
    };
    let candidates = || {
        open.iter()
            .filter(|pr| pr.head_ref_oid == head)
            .filter_map(|pr| rank(pr).map(|rank| (rank, pr)))
    };
    if let Some((best, pr)) = candidates().min_by_key(|(rank, _)| *rank) {
        if candidates().filter(|(rank, _)| *rank == best).count() > 1 {
            shipped.note(format!(
                "Several open pull requests carry {head}; queue onto the intended PR with `--onto #N` to record its head."
            ));
            return Ok(());
        }
        ensure!(
            pr.url.starts_with("https://") || pr.url.starts_with("http://"),
            "gh returned an invalid pull request URL"
        );
        shipped.pr_url = Some(pr.url.clone());
        shipped.branch = current.filter(|name| on(pr, Some(name))).map(str::to_owned);
        return Ok(());
    }
    if let Some(url) = recorded.filter(|_| unchanged) {
        shipped.note(match open.iter().find(|pr| pr.url == url) {
            Some(pr) => format!(
                "Recorded pull request {url} is at {}, not {head}; queue a review onto that PR to confirm its current head.",
                pr.head_ref_oid
            ),
            None => format!(
                "Recorded pull request {url} is no longer listed as open; queue onto the intended open PR to record its head."
            ),
        });
        return Ok(());
    }
    if !committed && item.onto_pr.is_none() && item.pr_url.is_none() {
        // A report about the given commit misses no delivery step.
        return Ok(());
    }
    let Some(branch) = current.or(item.branch.as_deref()) else { return Ok(()) };
    shipped.note(match open.iter().find(|pr| on(pr, Some(branch))) {
        Some(pr) => {
            format!("Not pushed: pull request {} is at {}, not {head}.", pr.url, pr.head_ref_oid)
        }
        None => format!("No open pull request for `{branch}`."),
    });
    Ok(())
}

pub(crate) async fn uncommitted_files(shell: &Shell, dir: &Path) -> Result<usize> {
    let status = shell.git(dir, &["status", "--porcelain", "--untracked-files=all"]).await?;
    Ok(status.lines().count())
}

pub(crate) async fn check_worktree(shell: &Shell, dir: &Path, checkout: &Path) -> Result<PathBuf> {
    let root = shell.git(dir, &["rev-parse", "--show-toplevel"]).await?;
    ensure!(Path::new(&root) == dir.canonicalize()?, "the saved path is not the Git worktree root");
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = shell.git(dir, &args).await?;
    let registered = shell.git(checkout, &args).await?;
    let common = Path::new(&common).canonicalize()?;
    ensure!(
        common == Path::new(&registered).canonicalize()?,
        "the saved worktree does not belong to the registered repository"
    );
    Ok(common)
}

async fn check_branch(shell: &Shell, dir: &Path, branch: &str) -> Result<()> {
    let reference = shell.git(dir, &["symbolic-ref", "--no-recurse", "HEAD"]).await?;
    ensure!(
        reference == format!("refs/heads/{branch}"),
        "expected branch `{branch}`, found `{reference}`"
    );
    Ok(())
}

pub(crate) async fn check_attached_tree(
    shell: &Shell,
    dir: &Path,
    checkout: &Path,
    branch: &str,
) -> Result<()> {
    ensure!(dir.join(".git").is_file(), "the saved path is not a Git worktree");
    check_worktree(shell, dir, checkout).await?;
    check_branch(shell, dir, branch).await
}

async fn gh_repository(shell: &Shell, dir: &Path, remote: &str) -> Result<String> {
    let ssh = match remote.split_once("://") {
        Some(("ssh" | "git+ssh" | "ssh+git", address)) => {
            address.split_once('/').map(|(authority, path)| (format!("ssh://{authority}"), path))
        }
        None => remote
            .split_once(':')
            .filter(|(destination, _)| !destination.contains('/'))
            .map(|(destination, path)| (destination.to_string(), path)),
        _ => None,
    };
    let Some((destination, path)) = ssh else { return Ok(without_url_user_info(remote)) };
    let path = path.trim_matches('/');
    let repo = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = repo.split_once('/').context("origin has no owner and repository")?;
    ensure!(
        !owner.is_empty() && !name.is_empty() && !name.contains('/'),
        "origin must name a GitHub repository as owner/repo"
    );
    let config = shell.run("ssh", dir, &["-G", "--", &destination]).await?;
    let host = config
        .lines()
        .find_map(|line| line.strip_prefix("hostname "))
        .filter(|host| !host.is_empty())
        .context("ssh did not report the origin's hostname")?;
    let host = if host == "ssh.github.com" { "github.com" } else { host };
    Ok(format!("{host}/{repo}"))
}

fn without_url_user_info(remote: &str) -> String {
    if let Some((scheme, address)) = remote.split_once("://")
        && let Some((authority, path)) = address.split_once('/')
        && let Some((_, host)) = authority.rsplit_once('@')
    {
        return format!("{scheme}://{host}/{path}");
    }
    remote.to_string()
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// True when `asked` quotes the operator about item `id`: one of their messages, or a few
/// words out of one, that names no item or names this one.
pub fn operator_said(asked: &str, id: i64, operator_texts: &[String]) -> bool {
    let quote = normalized(asked);
    if quote.is_empty() {
        return false;
    }
    let long_enough = quote.chars().count() >= MIN_QUOTE_CHARS;
    operator_texts.iter().any(|text| {
        let said = normalized(text);
        let named = named_items(text);
        let quoted = said == quote || (long_enough && said.contains(&quote));
        quoted && (named.is_empty() || named.contains(&id))
    })
}

/// How an item's work gets into its base branch.
pub(crate) enum Route<'a> {
    PullRequest(&'a str),
    Local,
}

/// Fails for work that should have a pull request and has none: nothing could merge it.
pub(crate) fn route<'a>(repo: &Repo, item: &'a Item) -> Result<Route<'a>> {
    let id = item.id;
    match &item.pr_url {
        Some(url) => Ok(Route::PullRequest(url)),
        None if delivery(repo, item) == Delivery::Pr => bail!(
            "item #{id} has no open pull request on record; have its worker push and open \
             one with `aeon retry {id} --message TEXT`, then merge"
        ),
        None => Ok(Route::Local),
    }
}

/// The branch a merge goes into, and the commit it is at.
pub(crate) struct Target {
    pub branch: String,
    pub tip: String,
}

/// Where [`merge`] would put the item now.
pub(crate) async fn merge_target(
    store: &Store,
    shell: &Shell,
    repo: &Repo,
    item: &Item,
) -> Result<Target> {
    let dir = Path::new(&repo.path);
    match route(repo, item)? {
        Route::PullRequest(url) => {
            let shipped = item.commit_sha.as_deref().context("the item recorded no commit")?;
            let branch = pr_status(shell, dir, item.id, url, shipped).await?.base_ref_name;
            Ok(Target { tip: origin_tip(shell, dir, &branch).await?, branch })
        }
        Route::Local => {
            check_local_base(store, repo, item)?;
            Ok(Target { tip: local_tip(shell, dir, &repo.base).await?, branch: repo.base.clone() })
        }
    }
}

async fn local_tip(shell: &Shell, dir: &Path, branch: &str) -> Result<String> {
    let reference = format!("refs/heads/{branch}");
    shell.git(dir, &["show-ref", "--verify", "--hash", &reference]).await
}

/// The commit origin's branch is at, with its history fetched. Writes no ref: agents fetch into
/// the same ones, and Git fails the second of two at once.
async fn origin_tip(shell: &Shell, dir: &Path, branch: &str) -> Result<String> {
    let reference = format!("refs/heads/{branch}");
    let listed = shell.git(dir, &["ls-remote", "origin", &reference]).await?;
    let tip = listed.split_whitespace().next();
    let tip = tip.with_context(|| format!("origin has no branch `{branch}`"))?.to_owned();
    let verify = ["rev-parse", "--verify", "-q", &format!("{tip}^{{commit}}")];
    if shell.ask("git", dir, &verify).await?.is_none() {
        let quiet = ["fetch", "--no-tags", "--no-write-fetch-head", "--refmap=", "origin"];
        shell.git(dir, &[&quiet[..], &[&reference]].concat()).await?;
        shell.git(dir, &verify).await.context("origin moved meanwhile; try again")?;
    }
    Ok(tip)
}

/// How a pull request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullEnd {
    Merged,
    Closed,
}

impl PullEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            PullEnd::Merged => "merged",
            PullEnd::Closed => "closed",
        }
    }
}

/// `None` while the pull request is open.
pub(crate) async fn pull_end(shell: &Shell, dir: &Path, url: &str) -> Result<Option<PullEnd>> {
    #[derive(Deserialize)]
    struct Seen {
        state: String,
    }
    let output = shell.run("gh", dir, &["pr", "view", url, "--json", "state"]).await?;
    let seen: Seen = serde_json::from_str(&output).context("could not read a pull request")?;
    match seen.state.as_str() {
        "OPEN" => Ok(None),
        "MERGED" => Ok(Some(PullEnd::Merged)),
        "CLOSED" => Ok(Some(PullEnd::Closed)),
        other => bail!("pull request {url} has the unknown state `{other}`"),
    }
}

/// The worker's own words in an item's result, without Aeon's delivery summary, whose notes
/// can name a pull request head the worker never saw.
fn worker_report(result: &str) -> Option<&str> {
    result.split_once(WORKER_REPORT_SEPARATOR).map(|(_, report)| report)
}

/// Merges a shipped item, only when the operator authorized it.
pub async fn merge(
    store: &Store,
    shell: &Shell,
    id: i64,
    asked: Option<&str>,
    reviewed_by: Option<i64>,
) -> Result<String> {
    let mut item = store.item(id)?;
    ensure!(item.state == ItemState::Succeeded, "item #{id} is {}", item.state.as_str());
    ensure!(item.merged_at.is_none(), "item #{id} is already merged");
    let repo = store.repo(&item.repo)?;
    let authored_head = item.commit_sha.clone();
    let mut evidence = None;
    if let Some(review_id) = reviewed_by {
        let Route::PullRequest(url) = route(&repo, &item)? else {
            bail!("--reviewed-by requires a recorded pull request")
        };
        let pr = read_pr_status(shell, Path::new(&repo.path), url).await?;
        let head = pr.head_ref_oid;
        let review = store.item(review_id).with_context(|| {
            format!("merge refused: cannot read review item #{review_id}; queue a review of {head}")
        })?;
        // A recorded commit vouches only when the review recorded it on this PR, as its latest
        // head. A follow-up records the worktree's unchanged HEAD again, whatever it said.
        let latest = store.shipped_pr_head(url)?;
        let matched = if review.commit_sha.as_deref() == Some(head.as_str())
            && review.pr_url == item.pr_url
            && latest.is_none_or(|sha| sha == head)
        {
            Some(format!("recorded commit {head}"))
        } else {
            review
                .result
                .as_deref()
                .and_then(worker_report)
                .and_then(|report| {
                    report.lines().find(|line| {
                        line.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == head)
                    })
                })
                .map(|line| format!("worker report: {line}"))
        };
        ensure!(
            review.id != id
                && review.repo == item.repo
                && review.state == ItemState::Succeeded
                && matched.is_some(),
            "merge refused: item #{review_id} is not a succeeded independent review in this repo naming the full head {head}; queue a review of {head}"
        );
        // A review that finished before the author's latest delivery predates what superseded
        // the head it names, as when the PR is force-pushed back to an earlier head.
        ensure!(
            item.commit_sha.as_deref() == Some(head.as_str())
                || store.succeeded_after(review_id, id)?,
            "merge refused: item #{review_id} finished before item #{id} last recorded its \
             delivery, so it cannot vouch for {head}; queue a review of {head}"
        );
        evidence = matched
            .map(|matched| format!("head {head}, review item #{review_id} matched {matched}"));
        item.commit_sha = Some(head);
    }
    let changed = item.commit_sha != authored_head;
    let consent = consent(store, &item, asked, changed)?;
    let mut merged = match route(&repo, &item)? {
        Route::PullRequest(url) => {
            merge_pr(store, shell, &item, url, &consent, authored_head.as_deref()).await?
        }
        Route::Local => {
            check_local_base(store, &repo, &item)?;
            let tip = local_tip(shell, Path::new(&repo.path), &repo.base).await?;
            let target = Target { branch: repo.base.clone(), tip };
            consent.check_shown(shell, &repo, &item, &target).await?;
            merge_local(shell, &repo, &item, store.follow_up(id)?.is_some()).await?
        }
    };
    store.set_merged(id, &consent.quote, reviewed_by.zip(item.commit_sha.as_deref()))?;
    if let Some(evidence) = evidence {
        merged.push_str(&format!("\n{evidence}"));
    }
    Ok(merged)
}

/// What authorizes a merge.
struct Consent {
    /// Recorded with the merge.
    quote: String,
    /// The merge that a card showed. `None`: the operator's own words, which say no more than
    /// that the item be merged.
    shown: Option<Shown>,
}

impl Consent {
    /// A card authorizes the merge it showed: into that branch, and no more than it brought then.
    /// A base that was reset since would take more.
    async fn check_shown(
        &self,
        shell: &Shell,
        repo: &Repo,
        item: &Item,
        target: &Target,
    ) -> Result<()> {
        let Some(Shown { into, from }) = &self.shown else { return Ok(()) };
        ensure!(
            *into == target.branch,
            "merge refused: it would now go into `{}`, and the operator was shown `{into}` ({}); \
             ask again with `aeon ask --merge --item {}`",
            target.branch,
            self.quote,
            item.id
        );
        let holds = ["merge-base", "--is-ancestor", from, &target.tip];
        ensure!(
            shell.ask("git", Path::new(&repo.path), &holds).await?.is_some(),
            "merge refused: the branch it goes into changed, so this merge would bring more than \
             the operator was shown ({}); ask again with `aeon ask --merge --item {}`",
            self.quote,
            item.id
        );
        Ok(())
    }
}

/// The operator's answer to a card about this very commit, else words in `asked` that they said,
/// else the repo's standing authority. The last answered card wins over everything before it.
fn consent(store: &Store, item: &Item, asked: Option<&str>, changed: bool) -> Result<Consent> {
    let id = item.id;
    let refused = match store.merge_verdict(item)? {
        Some(MergeVerdict::Granted { card, label, shown }) => {
            let quote = format!("inbox card c{card}, answered {label}");
            return Ok(Consent { quote, shown: Some(shown) });
        }
        Some(MergeVerdict::Refused(refusal)) => Some(refusal),
        None => None,
    };
    let standing_refusal = refused.as_ref().filter(|no| no.this_commit || changed);
    // Words older than the item's own request, or already answered by a merge before it
    // existed, are not about this item.
    let mut recent = store.operator_words_about(id, refused.as_ref().map_or(0, |no| no.after))?;
    let repos = store.repos()?;
    recent.retain(|text| !speaks_for_others(text, item, &repos));
    let quote = |asked: &str| Consent { quote: asked.to_string(), shown: None };
    if let Some(asked) = asked.filter(|asked| operator_said(asked, id, &recent)) {
        return Ok(quote(asked));
    }
    if let Some(no) = standing_refusal {
        if changed {
            bail!(
                "merge refused: card c{} was answered \"{}\"; quote the operator's subsequent approval with --asked",
                no.card,
                no.said
            );
        }
        bail!(
            "merge refused: card c{} asked about this commit and was answered \"{}\"; only words \
             the operator said since, or a new card (`aeon ask --merge --item {id}`), overrule it",
            no.card,
            no.said
        );
    }
    let no_standing = match standing_authority(store, item)? {
        Ok(authority) => return Ok(quote(&authority)),
        Err(why) => why,
    };
    if changed {
        bail!(
            "merge refused: no merge card for the reviewed commit of item #{id} was approved, and \
             {no_standing}. The head changed. Ask for a fresh tap on the item that recorded the \
             new head (queue a review with `--onto '#N'` if needed), or quote a new approval with --asked"
        );
    }
    match asked {
        Some(_) => bail!(
            "merge refused: --asked must quote the operator asking for this merge, word for \
             word, from a chat message no older than the request item #{id} came from; words \
             that name other items or repos do not count, nor does a directive. No quote is \
             needed under standing merge authority, but {no_standing}"
        ),
        None => bail!(
            "merge refused: no merge card for the recorded commit of item #{id} was approved, and \
             {no_standing}; quote the operator with --asked, or ask with \
             `aeon ask --merge --item {id}`"
        ),
    }
}

/// Whether a message is about other repositories: it names one and not this item. Naming this
/// repo too changes nothing, as it may say that this one is left out.
fn speaks_for_others(text: &str, item: &Item, repos: &[Repo]) -> bool {
    let other = |word: &str| {
        repos.iter().any(|repo| repo.name != item.repo && word.eq_ignore_ascii_case(&repo.name))
    };
    repo_words(text).any(other) && !named_items(text).contains(&item.id)
}

/// What in the repo's profile authorizes the merge of any of its items, or why nothing does.
fn standing_authority(store: &Store, item: &Item) -> Result<Result<String, String>> {
    let repo = &item.repo;
    let section = format!("\"Standing merge authority\" section of the {repo} profile");
    Ok(match store.merge_authority(item)? {
        MergeAuthority::Approved(text) if named_items(&text).is_empty() => {
            Ok(format!("the approved {section}"))
        }
        MergeAuthority::Approved(_) => {
            Err(format!("the {section} names items, and it can only cover all of the repo or none"))
        }
        MergeAuthority::Elsewhere => {
            Err(format!("item #{} is older than the checkout that {repo} now stands for", item.id))
        }
        MergeAuthority::Unapproved => Err(format!(
            "the operator has not approved the {section} as it reads now, for the checkout {repo} \
             stands for (put it to them with `aeon profile show --repo {repo} | aeon profile \
             suggest --repo {repo} -`)"
        )),
        MergeAuthority::Absent => Err(format!(
            "the {repo} profile grants no standing merge authority: that takes one heading \
             \"Standing merge authority\" with the line `{GRANT}` first under it, approved by the \
             operator"
        )),
    })
}

async fn merge_pr(
    store: &Store,
    shell: &Shell,
    item: &Item,
    url: &str,
    consent: &Consent,
    authored_head: Option<&str>,
) -> Result<String> {
    let repo = store.repo(&item.repo)?;
    let dir = Path::new(&repo.path).to_owned();
    let shipped = item.commit_sha.as_deref().context("the item recorded no commit")?;
    // A force-push back to a superseded SHA must not revive an implicit delivery.
    // A review may have pushed the new head outside the author's worktree,
    // leaving shipping at the authored head. A third recorded head needs reconciliation.
    let latest = store.shipped_pr_head(url)?;
    ensure!(
        latest.as_deref().is_none_or(
            |sha| sha == shipped || Some(sha) == authored_head && consent.shown.is_none()
        ),
        "pull request {url} has a superseding recorded delivery; item #{} cannot merge {shipped}. \
         Use the item that recorded the new head, or queue a review onto the PR to record it \
         first. Get a fresh tap for that head unless standing merge authority applies",
        item.id
    );
    let pr = pr_status(shell, &dir, item.id, url, shipped).await?;
    let mut merged = format!("merged {url}");
    if let Some(base) = item.base_ref.as_deref().filter(|base| *base != pr.base_ref_name) {
        merged.push_str(&format!(" into `{}` (the item started from `{base}`)", pr.base_ref_name));
    }
    if pr.state == "MERGED" {
        // Its message is not from this command: say so, or the caller takes it for Aeon's.
        let by = pr.merged_by.map(|account| format!(" by {}", account.login)).unwrap_or_default();
        let commit = pr.merge_commit.map(|commit| format!(" as {}", commit.oid));
        merged.push_str(&format!(
            "; it was already merged on GitHub{by}{}, so Aeon only recorded it and did not write \
             its commit message",
            commit.unwrap_or_default()
        ));
        return Ok(merged);
    }
    ensure!(pr.state == "OPEN", "merge refused: pull request {url} is {}", pr.state);
    if consent.shown.is_some() {
        let tip = origin_tip(shell, &dir, &pr.base_ref_name).await?;
        let target = Target { branch: pr.base_ref_name.clone(), tip };
        consent.check_shown(shell, &repo, item, &target).await?;
    }
    let method = format!("--{}", store.setting("merge_method")?);
    let mut args = vec!["pr", "merge", url, &method, "--match-head-commit", shipped];
    // Left to itself, GitHub may write a squash from the commit messages, not from the pull
    // request as it reads now.
    let (subject, body);
    let mut defused = false;
    if method == "--squash" {
        let number = url.rsplit('/').next().unwrap_or_default();
        subject = format!("{} (#{number})", pr.title);
        let authors = pr.commits.iter().flat_map(|commit| &commit.authors);
        (body, defused) = squash_body(&pr.title, &with_co_authors(&pr.body, authors));
        args.extend(["--subject", &subject, "--body", &body]);
    }
    shell.run("gh", &dir, &args).await?;
    let after = pr_status(shell, &dir, item.id, url, shipped).await?;
    let state = after.state;
    ensure!(state == "MERGED", "pull request {url} is still {state} after gh merge");
    // gh can hold a merge to a head commit, not to a base branch.
    if after.base_ref_name != pr.base_ref_name {
        merged.push_str(&format!(
            "; WARNING: it was pointed at another branch meanwhile and went into `{}`, not `{}`",
            after.base_ref_name, pr.base_ref_name
        ));
    }
    if defused {
        merged.push_str(
            "; the body mentions a skip-CI marker that the title does not carry, so the squash \
             message has it without its brackets or colon and CI runs",
        );
    }
    Ok(merged)
}

/// The body with a `Co-authored-by` trailer for each commit author it does not credit yet: GitHub
/// adds them to a squash message it writes itself, not to one it is given.
fn with_co_authors<'a>(body: &str, authors: impl Iterator<Item = &'a Author>) -> String {
    let body = body.replace("\r\n", "\n");
    let mut written = body.trim_end().to_owned();
    // GitHub credits only the trailers in the last paragraph.
    let last = written.rsplit("\n\n").next().unwrap_or_default();
    let is_trailer = |line: &str| {
        line.split_once(": ").is_some_and(|(key, _)| {
            !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
    };
    let mut in_block = !last.is_empty() && last.lines().all(is_trailer);
    let mut credited: Vec<String> = last
        .lines()
        .filter(|_| in_block)
        .map(str::to_ascii_lowercase)
        .filter(|line| line.starts_with("co-authored-by:"))
        .filter_map(|line| Some(line.split_once('<')?.1.split_once('>')?.0.to_owned()))
        .collect();
    for Author { name, email } in authors {
        let key = email.to_ascii_lowercase();
        if email.is_empty() || credited.contains(&key) {
            continue;
        }
        if !written.is_empty() {
            written.push_str(if in_block { "\n" } else { "\n\n" });
        }
        written.push_str(&format!("Co-authored-by: {name} <{email}>"));
        credited.push(key);
        in_block = true;
    }
    written
}

/// What GitHub reads anywhere in a commit message as "run no workflows", and what to write
/// instead. The last two are trailers.
const SKIP_CI: [(&str, &str); 7] = [
    ("[skip ci]", "(skip ci)"),
    ("[ci skip]", "(ci skip)"),
    ("[no ci]", "(no ci)"),
    ("[skip actions]", "(skip actions)"),
    ("[actions skip]", "(actions skip)"),
    ("skip-checks:true", "skip-checks=true"),
    ("skip-checks: true", "skip-checks=true"),
];

/// The squash message's body, and whether it had to be changed. The title says whether CI is
/// skipped: a body that only explains or quotes a marker must not skip it.
fn squash_body(title: &str, body: &str) -> (String, bool) {
    let title = title.to_ascii_lowercase();
    let mut written = body.to_owned();
    if SKIP_CI.iter().any(|(marker, _)| title.contains(marker)) {
        return (written, false);
    }
    for (marker, instead) in SKIP_CI {
        // ASCII lowercasing keeps every byte where it was.
        while let Some(at) = written.to_ascii_lowercase().find(marker) {
            written.replace_range(at..at + marker.len(), instead);
        }
    }
    let changed = written != body;
    (written, changed)
}

/// The pull request's state, only while it still ends at the recorded commit.
async fn pr_status(
    shell: &Shell,
    dir: &Path,
    id: i64,
    url: &str,
    shipped: &str,
) -> Result<PullRequestStatus> {
    let pr = read_pr_status(shell, dir, url).await?;
    ensure!(
        pr.head_ref_oid == shipped,
        "pull request {url} is at {}, not the recorded {shipped} for item #{id}. A card for the \
         old head cannot approve this one. Check the PR state, queue a review of {} with \
         `--onto '#N'` if still open, then ask for a fresh tap with `aeon ask --merge --item ID` \
         on the item that recorded that head. If standing merge authority applies, pass the \
         review's item ID with --reviewed-by instead",
        pr.head_ref_oid,
        pr.head_ref_oid
    );
    Ok(pr)
}

async fn read_pr_status(shell: &Shell, dir: &Path, url: &str) -> Result<PullRequestStatus> {
    let fields = "state,headRefOid,baseRefName,title,body,mergedBy,mergeCommit,commits";
    let view = ["pr", "view", url, "--json", fields];
    let output = shell.run("gh", dir, &view).await?;
    let pr: PullRequestStatus =
        serde_json::from_str(&output).context("could not read pull request status from gh")?;
    ensure!(
        !pr.head_ref_oid.is_empty(),
        "pull request {url} has no reported head commit; check the PR on GitHub"
    );
    Ok(pr)
}

fn check_local_base(store: &Store, repo: &Repo, item: &Item) -> Result<()> {
    // The root of the stack names the merge target.
    let mut current = item;
    let mut parent;
    while let Some(id) = current.stack_on {
        ensure!(id < current.id, "invalid stack parent #{id}");
        parent = store.item(id)?;
        ensure!(parent.repo == repo.name, "stack parent #{id} belongs to another repository");
        current = &parent;
    }
    let base = current.base_ref.as_deref().context("missing recorded merge base")?;
    ensure!(
        base == repo.base,
        "merge refused: repository base changed from `{base}` to `{}`",
        repo.base
    );
    Ok(())
}

/// Fast-forwards the repo's base branch to the item's branch in the local repository.
/// A stacked item brings its parent's commits along.
async fn merge_local(
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    failed_follow_up: bool,
) -> Result<String> {
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let shipped = item.commit_sha.as_deref().context("the item shipped no commit")?;
    let base = repo.base.as_str();
    let dir = Path::new(&repo.path);
    let branch_ref = format!("refs/heads/{branch}");
    let tip = shell.git(dir, &["show-ref", "--verify", "--hash", &branch_ref]).await?;
    if tip != shipped {
        // A failed follow-up can leave unpublished commits. Merge only the recorded SHA.
        let contains = ["merge-base", "--is-ancestor", shipped, &tip];
        ensure!(
            failed_follow_up && shell.ask("git", dir, &contains).await?.is_some(),
            "{branch} moved since item #{} shipped {shipped}. Review and record {tip}, then ask \
             for a fresh tap with `aeon ask --merge --item ID` on that delivery",
            item.id
        );
    }
    let base_ref = format!("refs/heads/{base}");
    let head_args = ["symbolic-ref", "-q", "HEAD"];
    let checked_out = shell.ask("git", dir, &head_args).await?;
    if checked_out.as_deref() == Some(base_ref.as_str()) {
        shell.git(dir, &["merge", "--ff-only", "--no-overwrite-ignore", shipped]).await?;
    } else if shell
        .ask("git", dir, &["merge-base", "--is-ancestor", shipped, &base_ref])
        .await?
        .is_none()
    {
        // Without `+` the fetch refuses anything but a fast-forward.
        shell.git(dir, &["fetch", ".", &format!("{shipped}:{base_ref}")]).await?;
    }
    if repo.delivery == Delivery::Push {
        shell
            .git(dir, &["push", "--no-follow-tags", "origin", &format!("{shipped}:{base_ref}")])
            .await?;
    }
    Ok(format!("fast-forwarded {base} to {branch}"))
}

#[cfg(test)]
mod tests {
    use super::{
        Author, named_items, operator_said, squash_body, with_co_authors, without_url_user_info,
    };

    #[test]
    fn each_commit_author_is_credited_once() {
        let author = |name: &str, email: &str| Author { name: name.into(), email: email.into() };
        let authors = [
            author("Ann", "ann@x.test"),
            author("Bot", "bot@x.test"),
            author("Ann B", "ANN@x.test"),
            author("No address", ""),
        ];
        let written = |body| with_co_authors(body, authors.iter());
        let both = "Co-authored-by: Ann <ann@x.test>\nCo-authored-by: Bot <bot@x.test>";
        assert_eq!(written(""), both);
        assert_eq!(written("Why.\r\n"), format!("Why.\n\n{both}"));
        assert_eq!(
            written("Why.\n\nCo-Authored-By: B <BOT@x.test>"),
            "Why.\n\nCo-Authored-By: B <BOT@x.test>\nCo-authored-by: Ann <ann@x.test>"
        );
        // Quoted further up is not a trailer.
        let quoted = "Co-authored-by: Bot <bot@x.test>\n\nWhy.";
        assert_eq!(written(quoted), format!("{quoted}\n\n{both}"));
        assert_eq!(with_co_authors("As it was.", [].iter()), "As it was.");
    }

    #[test]
    fn only_the_title_skips_ci() {
        let body = "hence `[skip ci]`.\n[CI Skip] é [no ci]\n\n\nskip-checks: true";
        let (written, changed) = squash_body("Retitled", body);
        let expected = "hence `(skip ci)`.\n(ci skip) é (no ci)\n\n\nskip-checks=true";
        assert_eq!((written.as_str(), changed), (expected, true));
        assert_eq!(squash_body("Docs [skip ci]", body), (body.to_owned(), false));
        assert_eq!(squash_body("Retitled", "skips CI"), ("skips CI".to_owned(), false));
    }

    #[test]
    fn gh_receives_clone_urls_without_user_info() {
        let url = "https://fixture-user:fixture-token@example.test/owner/repo.git";
        assert_eq!(without_url_user_info(url), "https://example.test/owner/repo.git");
        assert_eq!(without_url_user_info("https://example.test/r"), "https://example.test/r");
    }

    #[test]
    fn a_merge_needs_the_operators_own_words() {
        let said = vec!["Looks good.  Please MERGE item 4 now".to_string(), "ok".to_string()];
        assert!(operator_said("Looks good. Please merge item 4 now", 4, &said));
        assert!(operator_said("please merge item 4", 4, &said), "a quote out of a message");
        assert!(operator_said("ok", 4, &said));
        assert!(!operator_said("merge", 4, &said), "too short to quote out of a message");
        assert!(!operator_said("please merge item 5", 4, &said));
        assert!(!operator_said("Looks good. Please merge item 4 now", 5, &said));
        assert!(!operator_said("", 4, &said));
        assert!(!operator_said("ok", 4, &[]));
    }

    #[test]
    fn words_that_name_an_item_speak_for_that_item_only() {
        let said = vec!["Please merge only item #1 (Documentation).".to_string()];
        assert!(operator_said("Please merge only item #1", 1, &said));
        assert!(!operator_said("Please merge only item #1", 2, &said));
        assert!(!operator_said("Please merge", 2, &said), "a shorter quote changes nothing");
        assert_eq!(named_items("merge #3, item 4 and Items 12."), [3, 4, 12]);
        assert!(named_items("merge it, C# is fine, 2 of them").is_empty());
    }

    #[test]
    fn a_url_fragment_does_not_name_a_merge_item() {
        let message = "Please merge only item #1. Notes: https://example.test/v2#changes";
        let said = [message.to_string()];
        assert!(operator_said(message, 1, &said));
        assert!(!operator_said(message, 2, &said), "the link must not authorize item #2");
        assert_eq!(
            named_items("merge (#1), with notes in v2#3 and item https://example.test/#4"),
            [1]
        );
    }
}
