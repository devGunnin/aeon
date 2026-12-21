//! Hand off a branch between item worktrees while the daemon's preparation lock is held.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::daemon::Ctx;
use crate::model::{Item, ItemState};
use crate::shell::Shell;
use crate::{ship, worker};

mod cleanup;
#[cfg(target_os = "linux")]
mod ignored;
pub(crate) use cleanup::{remove, remove_if_disposable};

/// Only the recorded worktree of an inactive item in this Aeon home can be released.
pub(crate) async fn make_available(
    ctx: &Ctx,
    item: &Item,
    checkout: &Path,
    branch: &str,
) -> Result<()> {
    let args = ["worktree", "list", "--porcelain", "-z"];
    let list = ctx.shell.git_bytes(checkout, &args, None).await?;
    let Some((dir, locked)) = holder(&list, branch)? else { return Ok(()) };
    ensure!(!locked, "Git has locked the worktree at {}", dir.display());
    let previous = previous_owner(ctx, item, checkout, dir, branch)?;
    if !exists(dir)? {
        return forget_deleted(ctx, &previous, checkout, dir).await;
    }
    ship::check_attached_tree(&ctx.shell, dir, checkout, branch).await?;
    let head = ctx.shell.git(dir, &["rev-parse", "HEAD"]).await?;
    if previous.state == ItemState::Succeeded && Some(head.as_str()) == previous.delivery_start() {
        match remove_if_disposable(&ctx.shell, checkout, dir).await {
            Ok(None) => return Ok(()),
            Ok(Some(why)) => {
                let note = format!("Kept item #{} worktree {}: {why}", previous.id, dir.display());
                if let Err(err) = ctx.store.append_warning(item.id, &note) {
                    eprintln!("aeon: {note} (could not record the warning: {err:#})");
                }
            }
            Err(err) => ctx.store.append_log(
                previous.id,
                "note",
                &format!("Could not clean up {}: {err:#}", dir.display()),
            )?,
        }
    }
    ship::check_attached_tree(&ctx.shell, dir, checkout, branch).await?;
    let git_dir = ctx.shell.git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    ensure!(!Path::new(&git_dir).join("locked").try_exists()?, "Git locked {}", dir.display());
    // Change only HEAD and a worktree-private ref, together. The old index and files stay intact.
    let marker = released_ref(branch);
    let transaction =
        format!("option no-deref\nupdate HEAD {head} {head}\nupdate {marker} {head}\n");
    ctx.shell.git_with_input(dir, &["update-ref", "--stdin"], &transaction).await?;
    let note = format!(
        "Kept {} at {head} and released branch `{branch}` for item #{}.",
        dir.display(),
        item.id
    );
    ctx.store.append_log(previous.id, "note", &note)
}

fn previous_owner(
    ctx: &Ctx,
    item: &Item,
    checkout: &Path,
    dir: &Path,
    branch: &str,
) -> Result<Item> {
    let occupied = || format!("branch `{branch}` is already used by worktree at {}", dir.display());
    ensure!(dir != checkout, "{}", occupied());
    let id = dir.file_name().and_then(OsStr::to_str).and_then(|s| s.parse::<i64>().ok());
    let id = id.filter(|&id| id > 0 && id != item.id).with_context(occupied)?;
    let expected = worker::worktree_dir(&ctx.home, &item.repo, id);
    let canonical = !exists(dir)? || dir.canonicalize()? == expected;
    ensure!(dir == expected && canonical, "{}", occupied());
    let previous = ctx.store.item(id).with_context(occupied)?;
    ensure!(
        previous.repo == item.repo
            && !previous.state.is_active()
            && previous.worktree.as_deref().map(Path::new) == Some(dir)
            && previous.branch.as_deref() == Some(branch),
        "{}",
        occupied()
    );
    Ok(previous)
}

fn exists(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("could not inspect {}", dir.display())),
    }
}

/// Git keeps a branch reserved for a deleted worktree until its metadata is pruned.
/// Remove only this unlocked entry; Git refuses if the directory has reappeared with changes.
async fn forget_deleted(ctx: &Ctx, previous: &Item, checkout: &Path, dir: &Path) -> Result<()> {
    let path = dir.to_str().context("the worktree path is not UTF-8")?;
    ctx.shell.git(checkout, &["worktree", "remove", path]).await?;
    ensure!(!exists(dir)?, "Git left {} on disk", dir.display());
    let note = format!("Pruned the metadata of deleted worktree {}.", dir.display());
    ctx.store.append_log(previous.id, "note", &note)
}

fn holder<'a>(list: &'a [u8], branch: &str) -> Result<Option<(&'a Path, bool)>> {
    let reference = format!("branch refs/heads/{branch}");
    let mut fields = list.split(|&b| b == 0);
    let mut found = None;
    while let Some(first) = fields.next().filter(|f| !f.is_empty()) {
        let path = first.strip_prefix(b"worktree ").context("invalid Git worktree record")?;
        let dir = Path::new(OsStr::from_bytes(path));
        ensure!(dir.is_absolute(), "Git returned a relative worktree path");
        let mut matches = false;
        let mut locked = false;
        for field in fields.by_ref().take_while(|f| !f.is_empty()) {
            matches |= field == reference.as_bytes();
            locked |= field == b"locked" || field.starts_with(b"locked ");
        }
        if matches {
            ensure!(found.is_none(), "branch `{branch}` is checked out in multiple worktrees");
            found = Some((dir, locked));
        }
    }
    Ok(found)
}

fn released_ref(branch: &str) -> String {
    format!("refs/worktree/aeon-released/{branch}")
}

/// A detached checkout is resumable only when Aeon released it and both tips still agree.
pub(crate) async fn is_released(
    shell: &Shell,
    dir: &Path,
    checkout: &Path,
    branch: &str,
) -> Result<bool> {
    let marker = released_ref(branch);
    let Some(saved) = shell.ask("git", dir, &["rev-parse", "--verify", "-q", &marker]).await?
    else {
        return Ok(false);
    };
    ensure!(dir.join(".git").is_file(), "the saved path is not a Git worktree");
    ship::check_worktree(shell, dir, checkout).await?;
    if shell.git(dir, &["rev-parse", "--symbolic-full-name", "HEAD"]).await? != "HEAD" {
        return Ok(false);
    }
    let tip = shell.git(dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).await?;
    let head = shell.git(dir, &["rev-parse", "HEAD"]).await?;
    ensure!(
        head == saved && head == tip,
        "branch `{branch}` or its kept worktree moved; reconcile the work at {} before retrying",
        dir.display()
    );
    Ok(true)
}

pub(crate) async fn restore(ctx: &Ctx, item: &Item, checkout: &Path) -> Result<()> {
    let (Some(path), Some(branch)) = (&item.worktree, &item.branch) else { return Ok(()) };
    let dir = Path::new(path);
    if !dir.join(".git").is_file() || !is_released(&ctx.shell, dir, checkout, branch).await? {
        return Ok(());
    }
    ensure!(
        dir.canonicalize()? == worker::worktree_dir(&ctx.home, &item.repo, item.id),
        "the released worktree moved"
    );
    make_available(ctx, item, checkout, branch).await?;
    // Rebase and bisect can reserve a branch while its worktree lists a detached HEAD.
    // A dry-run local fetch asks Git whether this ref is available without changing it.
    let reference = format!("refs/heads/{branch}");
    let refspec = format!("{reference}:{reference}");
    ensure!(
        ctx.shell.git(checkout, &["ls-remote", "--get-url", "."]).await? == ".",
        "Git redirected the local repository"
    );
    let probe = [
        "fetch",
        "--dry-run",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "--no-tags",
        "--",
        ".",
        &refspec,
    ];
    ctx.shell.git(checkout, &probe).await?;
    ensure!(is_released(&ctx.shell, dir, checkout, branch).await?, "the kept worktree changed");
    // Reattaching at the same commit also preserves an unresolved merge and its index stages.
    ctx.shell.git(dir, &["symbolic-ref", "HEAD", &reference]).await?;
    ctx.shell.git(dir, &["update-ref", "-d", &released_ref(branch)]).await?;
    Ok(())
}
