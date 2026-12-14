use std::os::unix::fs::symlink;
use std::path::Path;
use std::{fs, io};

use anyhow::{Context, Result, ensure};

use crate::model::Item;
use crate::shell::Shell;

use super::{changes, check_branch, git_identities};

pub(super) async fn worktree(
    shell: &Shell,
    dir: &Path,
    git_dir: &Path,
    common: &Path,
    item: &Item,
    identities: &[String; 2],
    changes: &changes::Changes,
) -> Result<String> {
    let branch = item.branch.as_deref().expect("delivery has a branch");
    let start = item.delivery_start().expect("delivery has a start commit");
    check_index(shell, dir, git_dir).await?;
    let detached = detached_shell(shell, dir, git_dir, common, start).await?;
    check_config(shell, &detached, dir).await?;
    ensure!(
        &git_identities(&detached, dir).await? == identities,
        "identity refusal: the commit would use a different identity from the registered repository"
    );
    if !has_staged_changes(shell, dir).await? {
        changes.stage(shell, dir).await.context("could not stage the worker's changes")?;
    }
    check_branch(shell, dir, branch).await?;
    let message = format!("chore: {}", item.title);
    detached
        .git(dir, &["-c", "user.useConfigOnly=true", "commit", "-m", &message])
        .await
        .context("could not commit the worker's changes")?;
    let commit = detached.git(dir, &["rev-parse", "HEAD"]).await?;
    let parent = detached.git(dir, &["rev-parse", "HEAD^"]).await?;
    ensure!(parent == start, "the worktree commit must build on its start commit");
    check_branch(shell, dir, branch).await?;
    let reference = format!("refs/heads/{branch}");
    shell
        .git(dir, &["update-ref", "--no-deref", "-m", &message, &reference, &commit, start])
        .await
        .context("could not advance the item's branch after committing")?;
    Ok(commit)
}

async fn has_staged_changes(shell: &Shell, dir: &Path) -> Result<bool> {
    let diff = [
        "diff",
        "--cached",
        "--quiet",
        "--no-renames",
        "--no-ext-diff",
        "--ignore-submodules=none",
        "--",
    ];
    let staged = shell.git_capped(dir, &diff, 0).await?;
    ensure!(
        !staged.cut && matches!(staged.code, Some(0 | 1)),
        "could not check the worker's staged changes: {}",
        staged.stderr
    );
    Ok(staged.code == Some(1))
}

async fn check_config(shell: &Shell, detached: &Shell, dir: &Path) -> Result<()> {
    let config = ["config", "--null", "--list", "--includes"];
    let hooks = ["rev-parse", "--path-format=absolute", "--git-path", "hooks"];
    ensure!(
        shell.git(dir, &config).await? == detached.git(dir, &config).await?
            && shell.git(dir, &hooks).await? == detached.git(dir, &hooks).await?,
        "cannot commit automatically: Git configuration or hooks differ in the detached commit. \
         Commit the changes in the item worktree before retrying delivery"
    );
    Ok(())
}

async fn check_index(shell: &Shell, dir: &Path, git_dir: &Path) -> Result<()> {
    for operation in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        ensure!(
            !git_dir.join(operation).try_exists()?,
            "cannot commit the worker's changes with a Git operation in progress ({operation})"
        );
    }
    let conflicts = shell.git(dir, &["ls-files", "--unmerged"]).await?;
    ensure!(conflicts.is_empty(), "cannot commit the worker's changes with unresolved conflicts");
    Ok(())
}

/// Use the live index and worktree with a private detached HEAD until the commit
/// can be applied to the intended branch using Git's compare-and-swap update.
async fn detached_shell(
    shell: &Shell,
    dir: &Path,
    git_dir: &Path,
    common: &Path,
    start: &str,
) -> Result<Shell> {
    assert!(git_dir.is_absolute() && common.is_absolute(), "Git paths must be absolute");
    let private = git_dir.join("agora-delivery");
    fs::create_dir_all(&private).context("could not prepare a detached commit directory")?;
    fs::write(private.join("HEAD"), format!("{start}\n"))?;
    let common = common.to_str().context("the common Git directory path is not UTF-8")?;
    fs::write(private.join("commondir"), format!("{common}\n"))?;
    let config = private.join("config.worktree");
    let target = Path::new("../config.worktree");
    match symlink(target, &config) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            ensure!(config.read_link()? == target, "unexpected detached Git configuration");
        }
        Err(err) => return Err(err).context("could not link the worktree's Git configuration"),
    }
    let index =
        shell.git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).await?;
    Ok(shell.with_git_context(private, index.into()))
}
