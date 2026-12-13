use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::shell::Shell;

pub(super) async fn check(
    shell: &Shell,
    dir: &Path,
    branch: &str,
    start: &str,
    head: &str,
    base: Option<&str>,
) -> Result<()> {
    let base = base.context("the current pull request base is missing on origin")?;
    let fork = shell.git(dir, &["merge-base", start, base]).await?;
    ensure!(fork != base, "the pull request base has not advanced since the start commit");
    ensure!(
        head != base && shell.git(dir, &["merge-base", head, base]).await? == base,
        "the rewritten branch must build on the current pull request base {base}"
    );

    // Equal trees alone cannot distinguish a rebase from a reset to somebody else's push.
    let reference = format!("refs/heads/{branch}");
    let log = shell.git(dir, &["reflog", "show", "--format=%H %gs", &reference]).await?;
    let (before, after) = rebase_tips(&log, &reference, base, start, head)
        .context("cannot verify that the rewritten branch retained the pull request changes")?;
    ensure!(
        shell.git(dir, &["merge-base", start, before]).await? == start,
        "the branch had already lost its start commit before the rebase"
    );
    ensure!(
        after != base && shell.git(dir, &["merge-base", head, after]).await? == after,
        "the branch no longer contains the rebased pull request"
    );
    check_replay(shell, dir, base, start, before, after).await
}

fn rebase_tips<'a>(
    log: &'a str,
    reference: &str,
    base: &str,
    start: &str,
    head: &str,
) -> Option<(&'a str, &'a str)> {
    let finish = format!("rebase (finish): {reference} onto {base}");
    let mut entries = log.lines();
    let (mut sha, mut action) = entries.next()?.split_once(' ')?;
    if sha != head {
        return None;
    }
    for entry in entries {
        let previous = entry.split_once(' ')?;
        if sha == start {
            return None;
        }
        if action == finish {
            return Some((previous.0, sha));
        }
        if !action.starts_with("commit") && !action.starts_with("cherry-pick:") {
            return None;
        }
        (sha, action) = previous;
    }
    None
}

async fn check_replay(
    shell: &Shell,
    dir: &Path,
    base: &str,
    start: &str,
    before: &str,
    after: &str,
) -> Result<()> {
    let args = ["merge-tree", "--write-tree", "--name-only", "--no-messages", base, start];
    let merge = shell.git_capped(dir, &args, 1024 * 1024).await?;
    ensure!(
        !merge.cut && matches!(merge.code, Some(0 | 1)),
        "cannot verify the rebase with git merge-tree: {}",
        merge.stderr
    );
    let output = std::str::from_utf8(&merge.stdout)?;
    let mut lines = output.lines();
    let tree = lines.next().context("git merge-tree returned no tree")?;
    ensure!(
        tree.len() == base.len() && tree.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid merge tree"
    );
    let range = format!("{base}..{after}");
    let trees = shell.git(dir, &["log", "--first-parent", "--format=%T", &range]).await?;
    let upstream = shell.git(dir, &["rev-parse", &format!("{base}^{{tree}}")]).await?;
    if merge.code == Some(0) {
        ensure!(tree != upstream, "the base already contains the pull request changes");
        ensure!(
            trees.lines().any(|t| t == tree),
            "the rebase did not retain the pull request changes"
        );
        return Ok(());
    }

    // Exclude review fixes added before rebasing. Otherwise --onto could drop the
    // entire conflicted PR and leave just those fixes.
    let fixes = shell.git(dir, &["rev-list", "--count", &format!("{start}..{before}")]).await?;
    let actual =
        trees.lines().nth(fixes.parse()?).context("the rebase skipped the pull request")?;
    ensure!(actual != upstream, "the rebase left no changes on the pull request base");
    let conflicts: HashSet<_> = lines.collect();
    let args = ["diff-tree", "-r", "--no-renames", "--name-only", tree, actual, "--"];
    let changes = shell.run_untrimmed("git", dir, &args).await?;
    ensure!(
        !changes.is_empty() && changes.lines().all(|path| conflicts.contains(path)),
        "the rebase changed files outside the reported conflicts"
    );
    Ok(())
}
