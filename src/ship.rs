//! Shipping: commit worktree changes when needed, check identities, push and open
//! the pull request. Merging happens only on the operator's word.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::items::{PrDelivery, clip, named_items};
use crate::model::{Delivery, Item, ItemState, PullRequestTarget, Repo};
use crate::shell::Shell;
use crate::store::Store;

mod changes;
mod commit;
mod rebase;

pub(crate) use changes::compiler_output;

const PR_BODY_CHARS: usize = 6000;
const MIN_QUOTE_CHARS: usize = 8;

#[derive(Debug, Default, PartialEq)]
pub struct Shipped {
    /// `git rev-parse HEAD` of what was shipped; `None` when there was nothing to ship.
    pub commit: Option<String>,
    pub pr_url: Option<String>,
    /// Non-ignored changes still present after delivery.
    pub uncommitted: usize,
    outputs: usize,
    status_error: Option<String>,
}

impl Shipped {
    fn new(commit: Option<String>, pr_url: Option<String>, changes: changes::Changes) -> Self {
        assert!(pr_url.is_none() || commit.is_some());
        assert!(changes.outputs <= changes.files);
        Self {
            commit,
            pr_url,
            uncommitted: changes.files,
            outputs: changes.outputs,
            status_error: None,
        }
    }

    pub(crate) fn summary(&self) -> String {
        let shipped = match &self.commit {
            Some(sha) => format!("Shipped {sha}."),
            None => "No new commit shipped.".to_owned(),
        };
        if self.status_error.is_some() {
            return format!("{shipped} Could not verify remaining changes.");
        }
        match self.uncommitted {
            0 => format!("{shipped} Git reports no uncommitted changes (ignored files excluded)."),
            1 if self.outputs == 1 => {
                format!("{shipped} Excluded 1 untracked build or cache file.")
            }
            n if self.outputs == n => {
                format!("{shipped} Excluded {n} untracked build or cache files.")
            }
            1 => format!("{shipped} 1 uncommitted file remains."),
            n if self.outputs > 0 => format!(
                "{shipped} {n} uncommitted files remain ({} excluded as build or cache files).",
                self.outputs
            ),
            n => format!("{shipped} {n} uncommitted files remain."),
        }
    }

    pub(crate) fn can_clean_up(&self) -> bool {
        self.status_error.is_none() && self.uncommitted == 0
    }

    pub(crate) fn report(&self, notes: &str, worktree: Option<&str>) -> String {
        let mut text = self.summary();
        if !self.can_clean_up()
            && let Some(dir) = worktree
        {
            if let Some(error) = &self.status_error {
                text.push_str(&format!(" Cleanup skipped for {dir}. {error}"));
            } else {
                text.push_str(&format!(" Worktree kept at {dir}."));
            }
        }
        if !notes.trim().is_empty() {
            text.push_str("\n\n### Worker notes before shipping\n\n");
            text.push_str(notes);
        }
        text
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedPullRequest {
    url: String,
    state: String,
    base_ref_name: String,
    head_ref_name: String,
    is_cross_repository: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestStatus {
    state: String,
    head_ref_oid: String,
    base_ref_name: String,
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

    fn check_target(&self, target: &PullRequestTarget, branch: &str) -> Result<()> {
        self.check_repository()?;
        ensure!(
            self.number == target.number && self.url == target.url,
            "expected pull request {}, found {}",
            target.url,
            self.url
        );
        ensure!(
            self.head_ref_name == branch,
            "pull request {} has head `{}`, expected `{branch}`",
            target.url,
            self.head_ref_name
        );
        ensure!(
            self.status.base_ref_name == target.base,
            "pull request {} targets `{}`, expected `{}`",
            target.url,
            self.status.base_ref_name,
            target.base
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

/// Ships the item's worktree as its repo's delivery setting says.
pub async fn ship(
    store: &Store,
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    report: &str,
) -> Result<Shipped> {
    let dir = Path::new(item.worktree.as_deref().context("the item has no worktree")?);
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let start = item.delivery_start().context("the item has no start commit")?;
    let known_pr = item.onto_pr.is_some() || item.pr_url.is_some();
    let follow_up = store.follow_up(item.id)?.is_some();
    let saved = store.pr_delivery(item.id)?;
    let checkout = Path::new(&repo.path);
    let (locked, git_dir, common) = lock_worktree(shell, dir, checkout).await?;
    ensure!(branch != repo.base, "work on the base branch `{branch}` would land without a merge");
    check_branch(&locked, dir, branch).await?;
    let mut head = locked.git(dir, &["rev-parse", "HEAD"]).await?;
    ensure!(saved.head.as_ref().is_none_or(|sha| sha == &head), "the worktree moved after review");
    let pending = if head == start {
        let changes = changes::inspect(&locked, dir).await?;
        if !changes.needs_commit() {
            if follow_up && known_pr {
                check_follow_up_pr(shell, repo, item, branch).await?;
            }
            return Ok(Shipped::new(None, None, changes));
        }
        Some(changes)
    } else {
        None
    };
    let identities = &git_identities(shell, checkout).await?;
    if let Some(changes) = pending {
        head =
            commit::worktree(&locked, dir, &git_dir, &common, item, identities, &changes).await?;
    }
    drop(locked);
    let rewritten = shell.git(dir, &["merge-base", start, &head]).await? != start;
    ensure!(
        !rewritten || (known_pr && repo.delivery != Delivery::Local),
        "the branch no longer contains its start commit {start}"
    );
    if repo.delivery == Delivery::Local {
        return ship_local(shell, dir, item, follow_up, head, identities).await;
    }
    let remote = origin_push_url(shell, dir).await?;
    let base = item.base_ref.as_deref();
    let published = advertised_history(shell, dir, &remote, head.len(), base).await?;
    check_identity(shell, dir, start, &head, Some(&published.exclusions), identities).await?;
    let update =
        Update { remote: &remote, head: &head, base: published.base.as_deref(), rewritten, saved };
    let pr_url = push(store, shell, dir, item, update).await?;
    after_push(shell, repo, item, report, head, pr_url, &remote).await
}

async fn after_push(
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    report: &str,
    head: String,
    pr_url: Option<String>,
    remote: &str,
) -> Result<Shipped> {
    let dir = Path::new(item.worktree.as_deref().expect("pushed from a worktree"));
    let branch = item.branch.as_deref().expect("pushed to a branch");
    // A pre-push hook can change the worktree. A failed inspection cannot undo the push.
    let mut shipped = match changes::inspect(shell, dir).await {
        Ok(changes) => Shipped::new(Some(head), pr_url, changes),
        Err(err) => Shipped {
            commit: Some(head),
            pr_url,
            status_error: Some(format!("{err:#}")),
            ..Default::default()
        },
    };
    if shipped.pr_url.is_none() && repo.delivery == Delivery::Pr {
        let body = shipped.report(report, None);
        let checkout = Path::new(&repo.path);
        let head = shipped.commit.as_deref().expect("a push has a commit");
        let url = pull_request(shell, checkout, repo, item, branch, &body, remote)
            .await
            .with_context(|| format!("pushed {head}, but pull request delivery failed"))?;
        shipped.pr_url = Some(url);
    }
    Ok(shipped)
}

async fn ship_local(
    shell: &Shell,
    dir: &Path,
    item: &Item,
    follow_up: bool,
    head: String,
    identities: &[String; 2],
) -> Result<Shipped> {
    let start = item.delivery_start().expect("delivery has a start commit");
    ensure!(
        item.pr_url.is_none() && (!follow_up || item.onto_pr.is_none()),
        "local delivery cannot update the item's pull request"
    );
    check_identity(shell, dir, start, &head, None, identities).await?;
    let changes = changes::inspect(shell, dir).await?;
    Ok(Shipped::new(Some(head), None, changes))
}

async fn lock_worktree(
    shell: &Shell,
    dir: &Path,
    checkout: &Path,
) -> Result<(Shell, PathBuf, PathBuf)> {
    let common = check_worktree(shell, dir, checkout).await?;
    let git_dir = shell.git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    let locked = shell.with_git_lock(Path::new(&git_dir).join("agora-delivery.lock")).await?;
    let current_git_dir = locked.git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    ensure!(current_git_dir == git_dir, "the worktree's Git directory changed");
    Ok((locked, git_dir.into(), common))
}

struct Update<'a> {
    remote: &'a str,
    head: &'a str,
    base: Option<&'a str>,
    rewritten: bool,
    saved: PrDelivery,
}

async fn push(
    store: &Store,
    shell: &Shell,
    dir: &Path,
    item: &Item,
    update: Update<'_>,
) -> Result<Option<String>> {
    let Update { remote, head, base, rewritten, ref saved } = update;
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let start = item.delivery_start().context("the item has no start commit")?;
    let expected = item.commit_sha.as_deref().or(saved.remote_start.as_deref()).unwrap_or(start);
    let pr = check_pr_for_push(shell, dir, item, branch, remote, expected, head).await?;
    if item.stack_on.is_some() && pr.is_none() {
        let parent = base.context("stack parent branch is missing on origin")?;
        ensure!(
            shell.git(dir, &["merge-base", start, parent]).await? == start,
            "stack parent no longer contains {start}"
        );
    }
    if rewritten {
        let pr = pr.as_ref().context("a rebase requires a pull request")?;
        let tip = &pr.status.head_ref_oid;
        // Recovery may find an already delivered head after the base advanced again.
        if !saved.verified || tip != head {
            ensure!(
                shell.git(dir, &["merge-base", expected, start]).await? == expected,
                "the worktree did not start from the selected pull request"
            );
            rebase::check(shell, dir, branch, start, head, base).await?;
            store.verify_delivery(item.id, head, head)?;
        }
        check_push_rewrites(shell, dir, remote).await?;
    } else if saved.head.as_deref() == Some(start) {
        // An automatic commit advanced the checkout after the worker finished.
        store.verify_delivery(item.id, start, head)?;
    }
    let tip = pr.as_ref().map(|pr| pr.status.head_ref_oid.as_str()).or(item.commit_sha.as_deref());
    push_head(shell, dir, &update, branch, start, tip).await?;
    Ok(pr.map(|pr| pr.url))
}

async fn push_head(
    shell: &Shell,
    dir: &Path,
    update: &Update<'_>,
    branch: &str,
    start: &str,
    tip: Option<&str>,
) -> Result<()> {
    let Update { remote, head, rewritten, .. } = *update;
    ensure!(!rewritten || tip.is_some(), "a rewritten branch needs a verified remote head");
    let refspec = format!("{head}:refs/heads/{branch}");
    let mut args = vec!["push", "--no-follow-tags"];
    let lease;
    if let Some(tip) = tip {
        // A lease also rejects deletion or reset between validation and a fast-forward.
        if !rewritten && tip != head && tip != start {
            ensure!(
                shell.git(dir, &["merge-base", tip, head]).await? == tip,
                "refusing a non-fast-forward push to {branch}"
            );
        }
        lease = format!("--force-with-lease=refs/heads/{branch}:{tip}");
        args.push(&lease);
    }
    ensure!(
        origin_push_url(shell, dir).await? == remote,
        "identity refusal: origin's push URL changed before delivery"
    );
    let destination = if rewritten { remote } else { "origin" };
    args.extend(["--", destination, &refspec]);
    shell.git(dir, &args).await?;
    Ok(())
}

// A direct URL pins the leased push even if another worktree changes origin.
// Git can apply pushInsteadOf to that URL a second time.
async fn check_push_rewrites(shell: &Shell, dir: &Path, remote: &str) -> Result<()> {
    let args = ["config", "--null", "--get-regexp", r"^url\..*\.pushinsteadof$"];
    let rules = shell.git_capped(dir, &args, 64 * 1024).await?;
    ensure!(
        !rules.cut && matches!(rules.code, Some(0 | 1)),
        "cannot verify Git push rewrites: {}",
        rules.stderr
    );
    for entry in std::str::from_utf8(&rules.stdout)?.split_terminator('\0') {
        let (_, prefix) = entry.split_once('\n').context("invalid Git push rewrite")?;
        ensure!(!remote.starts_with(prefix), "the verified URL would be rewritten on push");
    }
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

pub(crate) async fn check_follow_up(
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    new_request: bool,
) -> Result<()> {
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let start = item.delivery_start().context("the item has no start commit")?;
    ensure!(branch != repo.base, "cannot follow up on the base branch `{branch}`");
    let checkout = Path::new(&repo.path);
    if item.pr_url.is_some() || item.onto_pr.is_some() {
        check_follow_up_pr(shell, repo, item, branch).await?;
    }
    if new_request {
        let tip = shell
            .git(checkout, &["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .await?;
        ensure!(tip == start, "branch `{branch}` moved, use `agora queue --onto`");
    }
    let path = item.worktree.as_deref().context("the item has no recorded worktree")?;
    let dir = Path::new(path);
    if dir.try_exists()? {
        // The previous delivery may finish removing the worktree during these checks.
        let checked = async {
            if !crate::worktree::is_released(shell, dir, checkout, branch).await? {
                check_attached_tree(shell, dir, checkout, branch).await?;
            }
            check_request_changes(shell, dir, new_request).await
        }
        .await;
        if dir.try_exists()? {
            checked?;
        }
    }
    Ok(())
}

async fn check_follow_up_pr(shell: &Shell, repo: &Repo, item: &Item, branch: &str) -> Result<()> {
    ensure!(repo.delivery != Delivery::Local, "local delivery cannot update a pull request");
    let checkout = Path::new(&repo.path);
    let remote = origin_push_url(shell, checkout).await?;
    let start = item.delivery_start().context("missing delivery start")?;
    check_pr_for_push(shell, checkout, item, branch, &remote, start, start)
        .await
        .context("cannot resume this pull request, use `agora queue --onto` for a new target")?
        .context("the item has no pull request")?;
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

pub(crate) async fn check_request_changes(
    shell: &Shell,
    dir: &Path,
    new_request: bool,
) -> Result<()> {
    // Continuing an interrupted request may require its own partial edits.
    ensure!(
        !new_request || !changes::inspect(shell, dir).await?.needs_commit(),
        "resolve leftover changes in {} first",
        dir.display()
    );
    Ok(())
}

async fn check_pr_for_push(
    shell: &Shell,
    dir: &Path,
    item: &Item,
    branch: &str,
    remote: &str,
    expected: &str,
    head: &str,
) -> Result<Option<SelectedPullRequest>> {
    let target = if let Some(url) = &item.pr_url {
        let (_, number) = url.rsplit_once("/pull/").context("invalid shipped pull request URL")?;
        PullRequestTarget {
            number: number.parse().context("invalid shipped pull request number")?,
            base: item.base_ref.clone().context("the item has no pull request base")?,
            url: url.clone(),
        }
    } else if let Some(target) = &item.onto_pr {
        ensure!(
            item.onto.as_deref() == Some(branch)
                && item.base_ref.as_deref() == Some(target.base.as_str()),
            "the worktree does not match selected pull request #{}",
            target.number
        );
        target.clone()
    } else {
        return Ok(None);
    };
    let pr = open_pull_request_by_number(shell, dir, target.number, remote).await?;
    pr.check_target(&target, branch)?;
    // A restarted delivery may already have pushed this exact commit.
    let tip = pr.status.head_ref_oid.as_str();
    ensure!(tip == expected || tip == head, "pull request {} moved since delivery", pr.url);
    Ok(Some(pr))
}

async fn origin_push_url(shell: &Shell, dir: &Path) -> Result<String> {
    let remote = shell.git(dir, &["remote", "get-url", "--push", "--all", "origin"]).await?;
    ensure!(remote.lines().count() == 1, "identity refusal: delivery requires one origin push URL");
    Ok(remote)
}

struct PublishedHistory {
    exclusions: String,
    base: Option<String>,
}

async fn advertised_history(
    shell: &Shell,
    dir: &Path,
    remote: &str,
    hash_len: usize,
    base: Option<&str>,
) -> Result<PublishedHistory> {
    let read_url = shell.git(dir, &["ls-remote", "--get-url", "--", remote]).await?;
    ensure!(read_url == remote, "identity refusal: the push URL resolves elsewhere for ls-remote");
    let refs = shell
        .git(dir, &["ls-remote", "--refs", "--", remote])
        .await
        .context("identity refusal: could not verify the origin push destination")?;
    let base_ref = base.map(|name| format!("refs/heads/{name}"));
    let mut base = None;
    let mut tips = Vec::new();
    for line in refs.lines() {
        let (sha, name) = line.split_once('\t').context("invalid ref advertised by origin")?;
        ensure!(
            sha.len() == hash_len
                && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
                && name.starts_with("refs/"),
            "invalid ref advertised by origin"
        );
        if Some(name) == base_ref.as_deref() {
            base = Some(sha.to_owned());
        }
        tips.push(sha);
    }
    tips.sort_unstable();
    tips.dedup();
    fetch_missing_tips(shell, dir, remote, &tips).await?;

    let mut exclusions = String::new();
    for tip in tips {
        writeln!(exclusions, "^{tip}^{{commit}}").expect("writing to a String cannot fail");
    }
    Ok(PublishedHistory { exclusions, base })
}

async fn fetch_missing_tips(shell: &Shell, dir: &Path, remote: &str, tips: &[&str]) -> Result<()> {
    if tips.is_empty() {
        return Ok(());
    }
    let revisions = format!("{}\n", tips.join("\n"));
    let args = ["cat-file", "--batch-check=%(objectname)"];
    let objects = shell.git_with_input(dir, &args, &revisions).await?;
    let lines = objects.lines();
    ensure!(lines.clone().count() == tips.len(), "Git did not report every advertised tip");
    let mut missing = String::new();
    for (tip, object) in tips.iter().zip(lines) {
        if let Some(sha) = object.strip_suffix(" missing") {
            ensure!(sha == *tip, "Git reported an unexpected missing tip");
            writeln!(missing, "{sha}").expect("writing to a String cannot fail");
        } else {
            ensure!(object == *tip, "Git reported an unexpected advertised tip");
        }
    }
    if !missing.is_empty() {
        // Fetch these exact objects without updating any local or remote-tracking refs.
        let args = [
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--refmap=",
            "--stdin",
            "--",
            remote,
        ];
        shell.git_with_input(dir, &args, &missing).await.context(
            "identity refusal: could not fetch advertised tips from the origin push destination",
        )?;
    }
    Ok(())
}

async fn git_identities(shell: &Shell, dir: &Path) -> Result<[String; 2]> {
    let author = git_identity(shell, dir, "GIT_AUTHOR_IDENT").await?;
    let committer = git_identity(shell, dir, "GIT_COMMITTER_IDENT").await?;
    Ok([author, committer])
}

/// Resolve identity with Git's guessing disabled.
async fn git_identity(shell: &Shell, dir: &Path, variable: &str) -> Result<String> {
    let args = ["-c", "user.useConfigOnly=true", "var", variable];
    let Some(ident) = shell.ask("git", dir, &args).await? else {
        bail!(
            "identity refusal: Git has no configured identity for {}; set it with \
             `git config user.name ...` and `git config user.email ...`",
            dir.display()
        );
    };
    let (identity, date) = ident.rsplit_once("> ").context("Git returned an invalid identity")?;
    ensure!(identity.contains(" <"), "Git returned an invalid identity");
    ensure!(date.split_whitespace().count() == 2, "Git returned an invalid identity date");
    Ok(format!("{identity}>"))
}

/// Refuses commits whose author or committer differs from the registered checkout's identity.
async fn check_identity(
    shell: &Shell,
    dir: &Path,
    start: &str,
    head: &str,
    exclusions: Option<&str>,
    [expected_author, expected_committer]: &[String; 2],
) -> Result<()> {
    let format = "--format=%H%x1f%an <%ae>%x1f%cn <%ce>";
    let log = if let Some(exclusions) = exclusions {
        // Advertised refs may also point at non-commit objects, such as a tag on a blob.
        shell
            .git_with_input(dir, &["log", format, "--ignore-missing", head, "--stdin"], exclusions)
            .await?
    } else {
        let range = format!("{start}..{head}");
        shell.git(dir, &["log", format, &range, "--not", "--remotes=origin"]).await?
    };
    for line in log.lines() {
        let fields: Vec<&str> = line.split('\u{1f}').collect();
        ensure!(fields.len() == 3, "unexpected git log line: {line}");
        for (role, who, expected) in
            [("authored", fields[1], expected_author), ("committed", fields[2], expected_committer)]
        {
            if who != expected {
                bail!(
                    "identity refusal: commit {} was {role} by {who}, not by the \
                     repository's identity {expected}; nothing was pushed",
                    &fields[0][..12.min(fields[0].len())]
                );
            }
        }
    }
    Ok(())
}

/// The URL of the branch's pull request: the open one if it has one, else a new one.
async fn pull_request(
    shell: &Shell,
    dir: &Path,
    repo: &Repo,
    item: &Item,
    branch: &str,
    report: &str,
    remote: &str,
) -> Result<String> {
    let base = item.base_ref.as_deref().unwrap_or(&repo.base);
    let origin = gh_repository(shell, dir, remote).await?;
    ensure!(!origin.is_empty(), "origin has no repository URL");
    if let Some(url) = open_pull_request(shell, dir, &origin, base, branch).await? {
        return Ok(url);
    }
    let body = clip(&shell.redactor.redact(report), PR_BODY_CHARS);
    let args = [
        "pr",
        "create",
        "--head",
        branch,
        "--base",
        base,
        "--title",
        &item.title,
        "--body",
        &body,
        "--repo",
        &origin,
    ];
    let created = shell.run("gh", dir, &args).await?;
    let url = created
        .lines()
        .rev()
        .find(|line| line.starts_with("https://") || line.starts_with("http://"));
    Ok(url.with_context(|| format!("gh printed no pull request URL: {created}"))?.to_string())
}

async fn open_pull_request(
    shell: &Shell,
    dir: &Path,
    origin: &str,
    base: &str,
    branch: &str,
) -> Result<Option<String>> {
    let list = [
        "pr",
        "list",
        "--repo",
        origin,
        "--state",
        "open",
        "--base",
        base,
        "--head",
        branch,
        "--json",
        "url,state,baseRefName,headRefName,isCrossRepository",
    ];
    let output = shell.run("gh", dir, &list).await?;
    let existing: Vec<ListedPullRequest> =
        serde_json::from_str(&output).context("could not read pull requests from gh")?;
    let found = existing.into_iter().find(|pr| {
        pr.state == "OPEN"
            && pr.base_ref_name == base
            && pr.head_ref_name == branch
            && !pr.is_cross_repository
    });
    let Some(pr) = found else { return Ok(None) };
    ensure!(
        pr.url.starts_with("https://") || pr.url.starts_with("http://"),
        "gh returned an invalid pull request URL"
    );
    Ok(Some(pr.url))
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

/// Merges a shipped item, only when `asked` is something the operator said.
pub async fn merge(store: &Store, shell: &Shell, id: i64, asked: &str) -> Result<String> {
    let item = store.item(id)?;
    ensure!(item.state == ItemState::Succeeded, "item #{id} is {}", item.state.as_str());
    ensure!(item.merged_at.is_none(), "item #{id} is already merged");
    // Words older than the item's own request, or already answered by a merge before it
    // existed, are not about this item. A directive counts only with words said in chat.
    let recent = store.operator_words_about(id)?;
    let standing: Vec<String> = store.directives()?.into_iter().map(|d| d.text).collect();
    let standing_ok = || -> Result<bool> {
        let ever = store.operator_words()?;
        Ok(operator_said(asked, id, &standing) && operator_said(asked, id, &ever))
    };
    ensure!(
        operator_said(asked, id, &recent) || standing_ok()?,
        "merge refused: --asked must quote the operator asking for this merge, word for \
         word, from a chat message no older than the request item #{id} came from, or from \
         words of theirs that stand as a directive; words that name other items do not count"
    );
    let repo = store.repo(&item.repo)?;
    let merged = match &item.pr_url {
        Some(url) => merge_pr(store, shell, &repo, &item, url).await?,
        None if item.onto_pr.is_some() => {
            bail!("item #{id} did not ship to its selected pull request")
        }
        None => {
            check_local_base(store, &repo, &item)?;
            merge_local(shell, &repo, &item, store.follow_up(id)?.is_some()).await?
        }
    };
    store.set_merged(id, asked)?;
    Ok(merged)
}

async fn merge_pr(
    store: &Store,
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    url: &str,
) -> Result<String> {
    let dir = Path::new(&repo.path);
    let shipped = item.commit_sha.as_deref().context("the item shipped no commit")?;
    let base = item.base_ref.as_deref().context("the item has no recorded pull request base")?;
    // A force-push back to a superseded SHA must not revive the old item's approval.
    let latest = store.shipped_pr_head(url)?;
    ensure!(
        latest.as_deref().is_none_or(|sha| sha == shipped),
        "pull request {url} moved since the item shipped"
    );
    let state = checked_pr_state(shell, dir, item, url, shipped, base).await?;
    if state == "MERGED" {
        return Ok(format!("merged {url}"));
    }
    ensure!(state == "OPEN", "merge refused: pull request {url} is {state}");
    let method = format!("--{}", store.setting("merge_method")?);
    let args = ["pr", "merge", url, &method, "--match-head-commit", shipped];
    shell.run("gh", dir, &args).await?;
    let state = checked_pr_state(shell, dir, item, url, shipped, base).await?;
    ensure!(state == "MERGED", "pull request {url} is still {state} after gh merge");
    Ok(format!("merged {url}"))
}

async fn checked_pr_state(
    shell: &Shell,
    dir: &Path,
    item: &Item,
    url: &str,
    shipped: &str,
    base: &str,
) -> Result<String> {
    let pr: PullRequestStatus = if let Some(target) = &item.onto_pr {
        ensure!(url == target.url, "item #{} shipped to an unexpected pull request", item.id);
        let branch = item.branch.as_deref().context("the item has no branch")?;
        let pr = view_selected_pull_request(shell, dir, url, None).await?;
        pr.check_target(target, branch)?;
        pr.status
    } else {
        let view = ["pr", "view", url, "--json", "state,headRefOid,baseRefName"];
        let output = shell.run("gh", dir, &view).await?;
        serde_json::from_str(&output).context("could not read pull request status from gh")?
    };
    ensure!(!pr.head_ref_oid.is_empty(), "pull request {url} has no reported head commit");
    ensure!(pr.head_ref_oid == shipped, "pull request {url} moved since the item shipped");
    ensure!(
        pr.base_ref_name == base,
        "merge refused: pull request {url} targets `{}`, expected `{base}`",
        pr.base_ref_name
    );
    Ok(pr.state)
}

fn check_local_base(store: &Store, repo: &Repo, item: &Item) -> Result<()> {
    // A stacked item's immediate base is its parent's branch. The root names the merge target.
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
            "{branch} moved since item #{} shipped",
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
    use super::{named_items, operator_said, without_url_user_info};

    #[test]
    fn gh_receives_clone_urls_without_user_info() {
        let url = "https://fixture-user:fixture-token@example.test/owner/repo.git";
        assert_eq!(without_url_user_info(url), "https://example.test/owner/repo.git");
        assert_eq!(without_url_user_info("https://example.test/r"), "https://example.test/r");
    }

    #[test]
    fn a_merge_needs_the_operators_own_words() {
        let said = vec!["Looks good.  Please MERGE item 4 now".to_string(), "ok".to_string()];
        assert!(operator_said("please merge item 4", 4, &said));
        assert!(operator_said("ok", 4, &said));
        assert!(operator_said("Looks good. Please merge item 4 now", 4, &said));
        assert!(!operator_said("merge", 4, &said), "too short to be a quote");
        assert!(!operator_said("please merge item 5", 4, &said));
        assert!(!operator_said("", 4, &said));
        assert!(!operator_said("please merge item 4", 4, &[]));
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
