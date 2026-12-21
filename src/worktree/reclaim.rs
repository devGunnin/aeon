//! Reclaim explicitly disposable caches from old, retained worktrees.

use std::path::Path;
use std::time::Duration;

use anyhow::{Result, ensure};

use crate::daemon::Ctx;
use crate::model::Item;
use crate::shell::Shell;
use crate::{ship, store, worker};

use super::ignored::has_cache_tag;

pub(crate) const INTERVAL: Duration = Duration::from_secs(60 * 60);
const GRACE: i64 = 24 * 60 * 60;

fn eligible(item: &Item) -> bool {
    !item.state.is_open() && item.finished_at.is_some_and(|at| at <= store::now() - GRACE)
}

pub(crate) async fn sweep(ctx: &Ctx, busy: Vec<i64>) -> Result<()> {
    for item in ctx.store.items(true)? {
        if *ctx.stopped.borrow() {
            break;
        }
        if !eligible(&item) || busy.contains(&item.id) || item.worktree.is_none() {
            continue;
        }
        if let Err(err) = reclaim(ctx, item.id).await {
            eprintln!("aeon: item #{} could not reclaim build output: {err:#}", item.id);
        }
    }
    Ok(())
}

async fn reclaim(ctx: &Ctx, id: i64) -> Result<()> {
    // Serialize with preparation, branch handoffs and ordinary worktree removal.
    // Skip this pass if a worker is already preparing a checkout.
    let Ok(_guard) = ctx.worktrees.try_lock() else { return Ok(()) };
    let item = ctx.store.item(id)?;
    if !eligible(&item) || ctx.store.follow_up(id)?.is_some() {
        return Ok(());
    }
    let Some(path) = &item.worktree else { return Ok(()) };
    let dir = Path::new(path);
    if !dir.try_exists()? {
        return Ok(());
    }
    ensure!(
        dir.canonicalize()? == worker::worktree_dir(&ctx.home, &item.repo, id),
        "unexpected worktree path"
    );
    ensure!(dir.join(".git").is_file(), "not a linked worktree");
    let repo = ctx.store.repo(&item.repo)?;
    ship::check_worktree(&ctx.shell, dir, Path::new(&repo.path)).await?;
    let git_dir = ctx.shell.git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    if Path::new(&git_dir).join("locked").try_exists()? {
        return Ok(());
    }
    super::cleanup::check_operation(Path::new(&git_dir))?;
    reclaim_caches(&ctx.shell, dir).await
}

pub(super) async fn reclaim_caches(shell: &Shell, dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        // Keep hidden directories (in particular .aeon) and asset directories intact.
        if name.starts_with('.') || name == "assets" || !entry.file_type()?.is_dir() {
            continue;
        }
        if !has_cache_tag(&entry.path().join("CACHEDIR.TAG"))? {
            continue;
        }
        let pathspec = format!(":(literal){name}/");
        let status = shell
            .git_bytes(
                dir,
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--no-renames",
                    "--untracked-files=normal",
                    "--ignored=matching",
                    "--",
                    &pathspec,
                ],
                None,
            )
            .await?;
        // Require the entire directory to be ignored, with no staged or unstaged edits.
        if status != format!("!! {name}/\0").as_bytes() {
            continue;
        }
        let tracked = shell.git_bytes(dir, &["ls-files", "-z", "--", &pathspec], None).await?;
        if !tracked.is_empty() {
            continue;
        }
        // Git rechecks the ignore rules and index and refuses to remove nested repositories.
        shell.git(dir, &["clean", "-q", "-fdX", "--", &pathspec]).await?;
    }
    Ok(())
}
