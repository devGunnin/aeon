use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use crate::shell::Shell;

const NOT_RETAINED: &str =
    "cannot verify that the rewritten branch retained the pull request changes";

pub(super) async fn check(
    shell: &Shell,
    dir: &Path,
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
    check_replay(shell, dir, base, start, head).await
}

// Any rewrite method is accepted if a commit on top of the base holds the pull
// request's changes exactly, apart from paths Git reports as conflicted.
async fn check_replay(
    shell: &Shell,
    dir: &Path,
    base: &str,
    start: &str,
    head: &str,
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
    let range = format!("{base}..{head}");
    let trees = shell.git(dir, &["log", "--first-parent", "--format=%T", &range]).await?;
    let upstream = shell.git(dir, &["rev-parse", &format!("{base}^{{tree}}")]).await?;
    if merge.code == Some(0) {
        ensure!(tree != upstream, "the base already contains the pull request changes");
        ensure!(trees.lines().any(|t| t == tree), NOT_RETAINED);
        return Ok(());
    }

    let conflicts: HashSet<_> = lines.collect();
    ensure!(!conflicts.is_empty(), "git merge-tree reported a conflict without paths");
    for actual in trees.lines().filter(|t| *t != upstream) {
        let args = ["diff-tree", "-r", "--no-renames", "--name-only", tree, actual, "--"];
        let changes = shell.run_untrimmed("git", dir, &args).await?;
        if !changes.is_empty() && changes.lines().all(|path| conflicts.contains(path)) {
            return Ok(());
        }
    }
    bail!(NOT_RETAINED)
}
