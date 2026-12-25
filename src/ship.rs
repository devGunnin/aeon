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
    let reference = number.to_string();
    let known = match SshRemote::parse(remote)? {
        None => without_url_user_info(remote),
        Some(ssh) => match git_ssh_host(shell, dir, &ssh.destination).await {
            Ok(host) => ssh.on(&host),
            Err(err) => {
                let guessed = guessed_pull_request(shell, dir, &reference, &ssh).await;
                return guessed.map_err(|why| err.context(why));
            }
        },
    };
    let pr = view_selected_pull_request(shell, dir, &reference, Some(&known)).await?;
    ensure!(pr.status.state == "OPEN", "pull request #{} is {}", pr.number, pr.status.state);
    Ok(pr)
}

/// The open pull request on a guessed host whose commit Git finds on origin's branch.
async fn guessed_pull_request(
    shell: &Shell,
    dir: &Path,
    reference: &str,
    ssh: &SshRemote<'_>,
) -> Result<SelectedPullRequest> {
    let mut failures = Failures::default();
    for origin in ssh.guesses(shell, dir).await.0 {
        let pr = match view_selected_pull_request(shell, dir, reference, Some(&origin)).await {
            Ok(pr) if pr.status.state == "OPEN" => pr,
            Ok(_) => continue,
            Err(err) => {
                failures.add(&err);
                continue;
            }
        };
        let head = format!("refs/heads/{}", pr.head_ref_name);
        let listed = shell.git(dir, &["ls-remote", "origin", &head]).await?;
        if listed.split_whitespace().next() == Some(&pr.status.head_ref_oid) {
            return Ok(pr);
        }
    }
    failures.check()?;
    bail!("found no open pull request #{reference} at a commit that origin has on its branch")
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
///
/// `host` is what [`origin_host`] said before the worker ran.
pub async fn ship(
    shell: &Shell,
    repo: &Repo,
    item: &Item,
    host: Option<&OriginHost>,
) -> Result<Shipped> {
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
    let known_pr = item.onto_pr.is_some() || item.pr_url.is_some();
    if head == start && !known_pr {
        return Ok(shipped);
    }
    let current = shell.ask("git", dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await?;
    if current.as_deref() != Some(branch) {
        let on = current.map_or("a detached HEAD".to_owned(), |name| format!("`{name}`"));
        shipped.note(format!("The worktree is on {on}, not on the item's branch `{branch}`."));
    }
    shipped.commit = Some(head.clone());
    let checked = match delivery(repo, item) {
        Delivery::Local => Ok(()),
        Delivery::Push => check_pushed(shell, dir, branch, &head, &mut shipped).await,
        Delivery::Pr => find_pull_request(shell, dir, branch, &head, host, &mut shipped).await,
    };
    if let Err(err) = checked {
        shipped.note(format!("Could not check origin: {err:#}."));
        shipped.note(format!(
            "Once that works, `aeon retry {} --message TEXT` checks it again.",
            item.id
        ));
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
    head_ref_oid: String,
}

async fn open_pull_requests(
    shell: &Shell,
    dir: &Path,
    origin: &str,
    branch: &str,
) -> Result<Vec<ListedPullRequest>> {
    let list = ["pr", "list", "--repo", origin, "--state", "open", "--head", branch];
    let output = shell.run("gh", dir, &[&list[..], &["--json", "url,headRefOid"]].concat()).await?;
    let open: Vec<ListedPullRequest> =
        serde_json::from_str(&output).context("could not read pull requests from gh")?;
    for pr in &open {
        ensure!(
            pr.url.starts_with("https://") || pr.url.starts_with("http://"),
            "gh returned an invalid pull request URL"
        );
        ensure!(!pr.head_ref_oid.is_empty(), "gh reported no head commit for {}", pr.url);
    }
    Ok(open)
}

/// The errors of lookups on several hosts, each said once.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn add(&mut self, err: &anyhow::Error) {
        let text = format!("{err:#}");
        if !self.0.contains(&text) {
            self.0.push(text);
        }
    }

    fn check(&self) -> Result<()> {
        ensure!(self.0.is_empty(), "{}", self.0.join("; "));
        Ok(())
    }
}

/// Looks on hosts that may be origin's. Any can be the wrong one, so only a pull request at the
/// worker's very commit counts.
async fn find_by_commit(
    shell: &Shell,
    dir: &Path,
    ssh: &SshRemote<'_>,
    branch: &str,
    head: &str,
    shipped: &mut Shipped,
) -> Result<()> {
    let (origins, unresolved) = ssh.guesses(shell, dir).await;
    let mut failures = Failures::default();
    for origin in origins {
        match open_pull_requests(shell, dir, &origin, branch).await {
            Ok(open) => {
                if let Some(pr) = open.into_iter().find(|pr| pr.head_ref_oid == head) {
                    shipped.pr_url = Some(pr.url);
                    return Ok(());
                }
            }
            Err(err) => failures.add(&err),
        }
    }
    failures.check()?;
    shipped.note(format!(
        "No open pull request for `{branch}` is at {head}. Push that commit: Aeon could not \
         confirm origin's host, so it records no other."
    ));
    if let Some(err) = unresolved {
        shipped.note(format!("{err:#}."));
    }
    Ok(())
}

async fn find_pull_request(
    shell: &Shell,
    dir: &Path,
    branch: &str,
    head: &str,
    host: Option<&OriginHost>,
    shipped: &mut Shipped,
) -> Result<()> {
    let remote = shell.git(dir, &["remote", "get-url", "origin"]).await?;
    let origin = match SshRemote::parse(&remote)? {
        None => without_url_user_info(&remote),
        Some(ssh) => match host.filter(|known| known.spelled == ssh.host) {
            Some(known) => ssh.on(&known.host),
            None => return find_by_commit(shell, dir, &ssh, branch, head, shipped).await,
        },
    };
    let open = open_pull_requests(shell, dir, &origin, branch).await?;
    let Some(pr) = open.into_iter().next() else {
        shipped.note(format!("No open pull request for `{branch}`."));
        return Ok(());
    };
    if pr.head_ref_oid != head {
        let url = &pr.url;
        shipped
            .note(format!("Not pushed: pull request {url} is at {}, not {head}.", pr.head_ref_oid));
    }
    shipped.pr_url = Some(pr.url);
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

/// The host that an SSH origin reaches.
#[derive(Debug, Clone, PartialEq)]
pub struct OriginHost {
    /// As the remote spells it, which can be an alias.
    pub spelled: String,
    pub host: String,
}

/// Asks Git's SSH command for origin's host. This runs a command out of the repository's
/// configuration, which a worker can write: ask before the worker runs, where Git fetches.
/// `None` for an origin that is not reached over SSH.
pub async fn origin_host(shell: &Shell, dir: &Path) -> Result<Option<OriginHost>> {
    let remote = shell.git(dir, &["remote", "get-url", "origin"]).await?;
    let Some(ssh) = SshRemote::parse(&remote)? else { return Ok(None) };
    let host = git_ssh_host(shell, dir, &ssh.destination).await?;
    Ok(Some(OriginHost { spelled: ssh.host.to_owned(), host }))
}

struct SshRemote<'a> {
    destination: String,
    /// The host as the remote spells it, which can be an alias.
    host: &'a str,
    /// `owner/name`.
    repo: &'a str,
}

impl SshRemote<'_> {
    /// `None` for a remote that is not reached over SSH.
    fn parse(remote: &str) -> Result<Option<SshRemote<'_>>> {
        let (destination, authority, path) = match remote.split_once("://") {
            Some(("ssh" | "git+ssh" | "ssh+git", address)) => {
                let Some((authority, path)) = address.split_once('/') else { return Ok(None) };
                (format!("ssh://{authority}"), authority, path)
            }
            Some(_) => return Ok(None),
            None => match remote.split_once(':') {
                Some((authority, path)) if !authority.contains('/') => {
                    (authority.to_owned(), authority, path)
                }
                _ => return Ok(None),
            },
        };
        let path = path.trim_matches('/');
        let repo = path.strip_suffix(".git").unwrap_or(path);
        let (owner, name) = repo.split_once('/').context("origin has no owner and repository")?;
        ensure!(
            !owner.is_empty() && !name.is_empty() && !name.contains('/'),
            "origin must name a GitHub repository as owner/repo"
        );
        let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        let host = host.split_once(':').map_or(host, |(host, _port)| host);
        Ok(Some(SshRemote { destination, host, repo }))
    }

    /// The repository on `host`, as `gh` takes it.
    fn on(&self, host: &str) -> String {
        let host = if host == "ssh.github.com" { "github.com" } else { host };
        format!("{host}/{}", self.repo)
    }

    /// Where the repository may be when Git's SSH command does not tell: on the host that plain
    /// `ssh` names, else as the remote spells it, and on gh's default host. With `ssh`'s error.
    async fn guesses(&self, shell: &Shell, dir: &Path) -> ([String; 2], Option<anyhow::Error>) {
        let (host, err) = match plain_ssh_host(shell, dir, &self.destination).await {
            Ok(host) => (host, None),
            Err(err) => (self.host.to_owned(), Some(err)),
        };
        ([self.on(&host), self.repo.to_owned()], err)
    }
}

/// Asks the SSH command that Git reaches `destination` with. Its options can name another
/// configuration than plain `ssh` reads, so plain `ssh` cannot stand in for it.
async fn git_ssh_host(shell: &Shell, dir: &Path, destination: &str) -> Result<String> {
    let set = |name| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
    let mut command = set("GIT_SSH_COMMAND");
    if command.is_none() {
        let config = shell.ask("git", dir, &["config", "--get", "core.sshCommand"]).await?;
        command = config.filter(|value| !value.is_empty());
    }
    let command = command.or_else(|| set("GIT_SSH").map(|_| "\"$GIT_SSH\"".into()));
    let Some(command) = command else { return plain_ssh_host(shell, dir, destination).await };
    // Git has a shell read it too.
    let script = format!("{command} \"$@\"");
    let config = shell.ask("sh", dir, &["-c", &script, "ssh", "-G", "--", destination]).await?;
    // The command is the operator's own text: name the settings, not what they hold.
    config.as_deref().and_then(hostname).context(
        "Git's SSH command (GIT_SSH_COMMAND, core.sshCommand or GIT_SSH) did not tell \
         origin's host when asked with -G",
    )
}

async fn plain_ssh_host(shell: &Shell, dir: &Path, destination: &str) -> Result<String> {
    let config = shell.run("ssh", dir, &["-G", "--", destination]).await?;
    hostname(&config).context("ssh did not report the origin's hostname")
}

fn hostname(ssh_config: &str) -> Option<String> {
    let host = ssh_config.lines().find_map(|line| line.strip_prefix("hostname "))?;
    (!host.is_empty()).then(|| host.to_owned())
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
        let url =
            item.pr_url.as_deref().context("--reviewed-by requires a recorded pull request")?;
        let pr = read_pr_status(shell, Path::new(&repo.path), url).await?;
        let head = pr.head_ref_oid;
        let review = store.item(review_id).with_context(|| {
            format!("merge refused: cannot read review item #{review_id}; queue a review of {head}")
        })?;
        // A recorded commit vouches only when the review recorded it on this PR. On its own
        // branch, a follow-up records the worktree's unchanged HEAD again, whatever it said.
        let matched = if review.commit_sha.as_deref() == Some(head.as_str())
            && review.pr_url == item.pr_url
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
        Some(MergeVerdict::Granted { card, shown }) => {
            let quote = format!("inbox card c{card}, answered Merge");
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
            "merge refused: no merge card for the reviewed commit of item #{id} was approved, and {no_standing}; obtain the operator's approval and quote it with --asked"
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
         Queue a review onto the PR to record its current head, or merge the item that already recorded it",
        item.id
    );
    let pr = pr_status(shell, &dir, item.id, url, shipped).await?;
    let mut merged = format!("merged {url}");
    if let Some(base) = item.base_ref.as_deref().filter(|base| *base != pr.base_ref_name) {
        merged.push_str(&format!(" into `{}` (the item started from `{base}`)", pr.base_ref_name));
    }
    if pr.state == "MERGED" {
        return Ok(merged);
    }
    ensure!(pr.state == "OPEN", "merge refused: pull request {url} is {}", pr.state);
    if consent.shown.is_some() {
        let tip = origin_tip(shell, &dir, &pr.base_ref_name).await?;
        let target = Target { branch: pr.base_ref_name.clone(), tip };
        consent.check_shown(shell, &repo, item, &target).await?;
    }
    let method = format!("--{}", store.setting("merge_method")?);
    let args = ["pr", "merge", url, &method, "--match-head-commit", shipped];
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
    Ok(merged)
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
        "pull request {url} is at {}, not the recorded {shipped}; queue a review of {} and pass its item ID with --reviewed-by, or have the worker push and record its \
         head again with `aeon retry {id} --message TEXT`",
        pr.head_ref_oid,
        pr.head_ref_oid
    );
    Ok(pr)
}

async fn read_pr_status(shell: &Shell, dir: &Path, url: &str) -> Result<PullRequestStatus> {
    let view = ["pr", "view", url, "--json", "state,headRefOid,baseRefName"];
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
