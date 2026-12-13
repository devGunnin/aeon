//! Shipping, done by the harness and never by an agent: check who authored the commits,
//! push, open the pull request. Merging happens only on the operator's word.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use crate::items::clip;
use crate::model::{Delivery, Item, ItemState, Repo};
use crate::redact::redact;
use crate::shell::Shell;
use crate::store::Store;

const PR_BODY_CHARS: usize = 6000;
const MIN_QUOTE_CHARS: usize = 8;

#[derive(Debug, Default, PartialEq)]
pub struct Shipped {
    /// `git rev-parse HEAD` of what was shipped; `None` when there was nothing to ship.
    pub commit: Option<String>,
    pub pr_url: Option<String>,
    /// Changed or new files the worker left uncommitted beside its commits.
    pub uncommitted: usize,
}

/// Ships the item's worktree as its repo's delivery setting says.
pub async fn ship(shell: &Shell, repo: &Repo, item: &Item, report: &str) -> Result<Shipped> {
    let dir = item.worktree.as_deref().context("the item has no worktree")?;
    let dir = Path::new(dir);
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let start = item.start_sha.as_deref().context("the item has no start commit")?;
    let head = shell.git(dir, &["rev-parse", "HEAD"]).await?;
    let uncommitted = shell.git(dir, &["status", "--porcelain"]).await?.lines().count();
    if head == start {
        ensure!(
            uncommitted == 0,
            "the worker finished without committing ({uncommitted} changed files left)"
        );
        return Ok(Shipped::default());
    }
    let on_branch = shell.git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    ensure!(on_branch == branch, "the worktree is on `{on_branch}`, not on `{branch}`");
    ensure!(branch != repo.base, "work on the base branch `{branch}` would land without a merge");
    let grown = shell.ask("git", dir, &["merge-base", "--is-ancestor", start, "HEAD"]).await?;
    ensure!(grown.is_some(), "the branch no longer contains its start commit {start}");
    check_identity(shell, repo, dir, start, &head).await?;

    if repo.delivery == Delivery::Local {
        return Ok(Shipped { commit: Some(head), pr_url: None, uncommitted });
    }
    // The commit that was checked, even if the branch moved on meanwhile.
    shell.git(dir, &["push", "origin", &format!("{head}:refs/heads/{branch}")]).await?;
    let pr_url = match repo.delivery {
        Delivery::Pr => Some(pull_request(shell, dir, repo, item, branch, report).await?),
        _ => None,
    };
    Ok(Shipped { commit: Some(head), pr_url, uncommitted })
}

/// Refuses unless every commit this ship would publish was authored and committed by
/// the identity in the repository's own config: not a global one, not a worktree's.
async fn check_identity(
    shell: &Shell,
    repo: &Repo,
    dir: &Path,
    start: &str,
    head: &str,
) -> Result<()> {
    let own = Path::new(&repo.path);
    let name = shell.ask("git", own, &["config", "--local", "user.name"]).await?;
    let email = shell.ask("git", own, &["config", "--local", "user.email"]).await?;
    let (name, email) = (name.unwrap_or_default(), email.unwrap_or_default());
    ensure!(
        !name.is_empty() && !email.is_empty(),
        "identity refusal: the repository has no user.name and user.email of its own (set \
         them with `git config user.name ...` and `git config user.email ...` in {})",
        repo.path
    );
    // A push publishes everything `origin` lacks, commits from before this run included;
    // a local delivery adds only the run's own.
    let local = repo.delivery == Delivery::Local;
    let range = if local { format!("{start}..{head}") } else { head.to_string() };
    let format = "--format=%H%x1f%an%x1f%ae%x1f%cn%x1f%ce";
    let log = shell.git(dir, &["log", format, &range, "--not", "--remotes=origin"]).await?;
    for line in log.lines() {
        let fields: Vec<&str> = line.split('\u{1f}').collect();
        ensure!(fields.len() == 5, "unexpected git log line: {line}");
        let (author, committer) = ((fields[1], fields[2]), (fields[3], fields[4]));
        for (role, who) in [("authored", author), ("committed", committer)] {
            if who != (name.as_str(), email.as_str()) {
                bail!(
                    "identity refusal: commit {} was {role} by {} <{}>, not by the \
                     repository's identity {name} <{email}>; nothing was pushed",
                    &fields[0][..12.min(fields[0].len())],
                    who.0,
                    who.1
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
) -> Result<String> {
    let view = ["pr", "view", branch, "--json", "url", "--jq", ".url"];
    let existing = shell.ask("gh", dir, &view).await?;
    if let Some(url) = existing.filter(|url| url.starts_with("http")) {
        return Ok(url);
    }
    let base = item.base_ref.as_deref().unwrap_or(&repo.base);
    let body = if report.trim().is_empty() { item.title.clone() } else { redact(report) };
    let body = clip(&body, PR_BODY_CHARS);
    let args =
        ["pr", "create", "--head", branch, "--base", base, "--title", &item.title, "--body", &body];
    let created = shell.run("gh", dir, &args).await?;
    let url = created.lines().rev().find(|line| line.starts_with("http"));
    Ok(url.with_context(|| format!("gh printed no pull request URL: {created}"))?.to_string())
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The item numbers a message names, written `#4` or `item 4`.
fn named_items(text: &str) -> Vec<i64> {
    let number = |word: &str| -> Option<i64> {
        let end = word.find(|c: char| !c.is_ascii_digit()).unwrap_or(word.len());
        word[..end].parse().ok()
    };
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let after_item =
        |index: usize| index > 0 && matches!(words[index - 1].as_str(), "item" | "items");
    let named = |(index, word): (usize, &String)| {
        let word = word.trim_start_matches(|c: char| {
            (c.is_ascii_punctuation() && !matches!(c, '#' | '/')) || matches!(c, '“' | '‘')
        });
        let digits = word.strip_prefix('#').or_else(|| after_item(index).then_some(word))?;
        number(digits)
    };
    words.iter().enumerate().filter_map(named).collect()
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
    let merged = match (&item.pr_url, repo.delivery) {
        (Some(url), Delivery::Pr) => {
            let method = format!("--{}", store.setting("merge_method")?);
            let shipped = item.commit_sha.as_deref().context("the item shipped no commit")?;
            // gh refuses when the pull request has moved on from the commit that was shipped.
            let args = ["pr", "merge", url, &method, "--match-head-commit", shipped];
            shell.run("gh", Path::new(&repo.path), &args).await?;
            format!("merged {url}")
        }
        _ => merge_local(shell, &repo, &item).await?,
    };
    store.set_merged(id, asked)?;
    Ok(merged)
}

/// Fast-forwards the repo's base branch to the item's branch in the local repository.
/// A stacked item brings its parent's commits along.
async fn merge_local(shell: &Shell, repo: &Repo, item: &Item) -> Result<String> {
    let branch = item.branch.as_deref().context("the item has no branch")?;
    let shipped = item.commit_sha.as_deref();
    ensure!(shipped.is_some(), "item #{} shipped no commit", item.id);
    let base = repo.base.as_str();
    let dir = Path::new(&repo.path);
    let tip = shell.git(dir, &["rev-parse", branch]).await?;
    ensure!(Some(tip.as_str()) == shipped, "{branch} moved since item #{} shipped", item.id);
    let head_args = ["symbolic-ref", "--short", "-q", "HEAD"];
    let checked_out = shell.ask("git", dir, &head_args).await?;
    if checked_out.as_deref() == Some(base) {
        shell.git(dir, &["merge", "--ff-only", branch]).await?;
    } else {
        // Without `+` the fetch refuses anything but a fast-forward.
        shell.git(dir, &["fetch", ".", &format!("{branch}:{base}")]).await?;
    }
    if repo.delivery == Delivery::Push {
        shell.git(dir, &["push", "origin", base]).await?;
    }
    Ok(format!("fast-forwarded {base} to {branch}"))
}

#[cfg(test)]
mod tests {
    use super::{named_items, operator_said};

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
