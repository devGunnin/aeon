//! What an item changed since the commit it started from, as a unified diff.

use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::daemon::Ctx;
use crate::model::Item;
use crate::redact::redact;
use crate::shell::Shell;

const MAX_BYTES: usize = 512 * 1024;
const MAX_NEW_FILES: usize = 100;

#[derive(Debug, Default, Serialize)]
pub struct Diff {
    pub diff: String,
    pub from: Option<String>,
    /// `worktree`, a commit or a branch.
    pub to: Option<String>,
    pub truncated: bool,
}

/// From the item's worktree while it exists, else from the commits left in its repository.
pub async fn item_diff(ctx: &Ctx, id: i64) -> Result<Diff> {
    let item = ctx.store.item(id)?;
    let Some(from) = item.start_sha.clone() else { return Ok(Diff::default()) };
    let worktree = item.worktree.as_deref().map(Path::new).filter(|dir| dir.is_dir());
    if let Some(dir) = worktree {
        let mut diff = git_diff(&ctx.shell, dir, &[&from]).await?;
        let more_files = append_new_files(&ctx.shell, dir, &mut diff).await?;
        let mut shown = finished(diff, from, "worktree".into());
        shown.truncated |= more_files;
        return Ok(shown);
    }
    let repo = ctx.store.repo(&item.repo)?;
    let dir = Path::new(&repo.path);
    let Some((to, rev)) = committed_end(&ctx.shell, dir, &item).await? else {
        return Ok(Diff { from: Some(from), ..Diff::default() });
    };
    let diff = git_diff(&ctx.shell, dir, &[&from, &rev]).await?;
    Ok(finished(diff, from, to))
}

/// The shipped commit, else the item's branch: its name to show and the revision to diff.
async fn committed_end(shell: &Shell, dir: &Path, item: &Item) -> Result<Option<(String, String)>> {
    let commit = item.commit_sha.as_ref().map(|sha| (sha.clone(), sha.clone()));
    let branch = item.branch.as_ref().map(|name| (name.clone(), format!("refs/heads/{name}")));
    for (shown, rev) in commit.into_iter().chain(branch) {
        let verify = ["rev-parse", "--verify", "-q", &format!("{rev}^{{commit}}")];
        if shell.ask("git", dir, &verify).await?.is_some() {
            return Ok(Some((shown, rev)));
        }
    }
    Ok(None)
}

async fn git_diff(shell: &Shell, dir: &Path, revs: &[&str]) -> Result<String> {
    assert!(revs.iter().all(|rev| !rev.starts_with('-')), "a revision is no option: {revs:?}");
    // No optional locks: reading the diff must not get in the way of a working agent's git.
    let flags = ["--no-optional-locks", "diff", "--no-color", "--no-ext-diff", "--no-textconv"];
    let args = [&flags[..], revs, &["--"]].concat();
    shell.run_untrimmed("git", dir, &args).await
}

/// Adds the files the agent created and has not added yet, which `git diff` leaves out.
/// True when some were left out: past `MAX_NEW_FILES`, or the diff is already too long.
async fn append_new_files(shell: &Shell, dir: &Path, diff: &mut String) -> Result<bool> {
    let list = ["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "-z"];
    let listed = shell.run_untrimmed("git", dir, &list).await?;
    let files: Vec<&str> = listed.split('\0').filter(|name| !name.is_empty()).collect();
    for (index, file) in files.iter().enumerate() {
        if index == MAX_NEW_FILES || diff.len() > MAX_BYTES {
            return Ok(true);
        }
        let flags = ["--no-optional-locks", "diff", "--no-color", "--no-ext-diff", "--no-textconv"];
        let ends = ["--no-index", "--", "/dev/null", file];
        diff.push_str(&shell.diff_no_index(dir, &[&flags[..], &ends[..]].concat()).await?);
    }
    Ok(false)
}

fn finished(diff: String, from: String, to: String) -> Diff {
    let (diff, truncated) = cut(diff);
    // Redacting after the cut is safe (no token spans lines) and never makes text longer.
    let diff = redact(&diff);
    assert!(diff.len() <= MAX_BYTES, "a diff of {} bytes passed the cut", diff.len());
    Diff { diff, from: Some(from), to: Some(to), truncated }
}

/// At most `MAX_BYTES` of whole lines, and whether anything was left out.
fn cut(mut text: String) -> (String, bool) {
    if text.len() <= MAX_BYTES {
        return (text, false);
    }
    let end = text.as_bytes()[..MAX_BYTES].iter().rposition(|byte| *byte == b'\n');
    text.truncate(end.map_or(0, |newline| newline + 1));
    (text, true)
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, cut};

    #[test]
    fn a_long_diff_is_cut_at_a_line_end() {
        assert_eq!(cut("+a\n".into()), ("+a\n".into(), false));
        let (kept, truncated) = cut("+é line\n".repeat(MAX_BYTES / 4));
        assert!(truncated && kept.len() <= MAX_BYTES && kept.ends_with("line\n"));
        assert_eq!(cut("x".repeat(MAX_BYTES + 1)), (String::new(), true));
    }
}
