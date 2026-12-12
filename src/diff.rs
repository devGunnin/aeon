//! What an item changed since the commit it started from, as a unified diff.

use std::path::Path;

use anyhow::{Result, ensure};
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
        let mut patch = git_diff(&ctx.shell, dir, &[&from]).await?;
        append_new_files(&ctx.shell, dir, &mut patch).await?;
        return Ok(finished(patch, from, "worktree".into()));
    }
    let repo = ctx.store.repo(&item.repo)?;
    let dir = Path::new(&repo.path);
    let Some((to, rev)) = committed_end(&ctx.shell, dir, &item).await? else {
        return Ok(Diff { from: Some(from), ..Diff::default() });
    };
    let patch = git_diff(&ctx.shell, dir, &[&from, &rev]).await?;
    Ok(finished(patch, from, to))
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

/// A diff as far as it was read: at most `MAX_BYTES`, and whether anything is missing.
struct Patch {
    text: Vec<u8>,
    incomplete: bool,
}

const DIFF_FLAGS: [&str; 5] =
    ["--no-optional-locks", "diff", "--no-color", "--no-ext-diff", "--no-textconv"];

async fn git_diff(shell: &Shell, dir: &Path, revs: &[&str]) -> Result<Patch> {
    assert!(revs.iter().all(|rev| !rev.starts_with('-')), "a revision is no option: {revs:?}");
    // No optional locks: reading the diff must not get in the way of a working agent's git.
    let args = [&DIFF_FLAGS[..], revs, &["--"]].concat();
    let read = shell.git_capped(dir, &args, MAX_BYTES).await?;
    ensure!(read.cut || read.code == Some(0), "`git diff` failed: {}", read.stderr);
    Ok(Patch { text: read.stdout, incomplete: read.cut })
}

/// The files the agent created and has not added yet, which `git diff` leaves out: at
/// most `MAX_NEW_FILES` names, and whether the list goes on.
async fn new_files(shell: &Shell, dir: &Path) -> Result<(Vec<Vec<u8>>, bool)> {
    let list = ["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "-z"];
    let read = shell.git_capped(dir, &list, MAX_BYTES).await?;
    ensure!(read.cut || read.code == Some(0), "`git ls-files` failed: {}", read.stderr);
    let mut names: Vec<&[u8]> = read.stdout.split(|byte| *byte == 0).collect();
    // What follows the last NUL is empty, or a name the limit cut in two.
    names.pop();
    let more = read.cut || names.len() > MAX_NEW_FILES;
    names.truncate(MAX_NEW_FILES);
    Ok((names.into_iter().map(<[u8]>::to_vec).collect(), more))
}

/// Adds the new files to `patch` while there is room. One that cannot be shown marks the
/// patch incomplete: a link, a nested repository, a name that is not UTF-8, an unreadable file.
async fn append_new_files(shell: &Shell, dir: &Path, patch: &mut Patch) -> Result<()> {
    let (names, more) = new_files(shell, dir).await?;
    patch.incomplete |= more;
    for name in names {
        assert!(patch.text.len() <= MAX_BYTES, "every read was given only the room left");
        let room = MAX_BYTES - patch.text.len();
        if room == 0 {
            patch.incomplete = true;
            return Ok(());
        }
        // Not following a link: `git diff --no-index` would read what it points at.
        let shown = match std::str::from_utf8(&name) {
            Ok(name) if is_regular_file(&dir.join(name)).await => name,
            _ => {
                patch.incomplete = true;
                continue;
            }
        };
        // A bare `-` would make git read its standard input.
        let path = if shown == "-" { "./-" } else { shown };
        let args = [&DIFF_FLAGS[..], &["--no-index", "--", "/dev/null", path]].concat();
        let read = shell.git_capped(dir, &args, room).await?;
        // Exit status 1 says the two sides differ, and it then prints how.
        let answered = read.cut || (matches!(read.code, Some(0 | 1)) && !read.stdout.is_empty());
        patch.incomplete |= read.cut || !answered;
        patch.text.extend_from_slice(&read.stdout);
    }
    Ok(())
}

async fn is_regular_file(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path).await.is_ok_and(|found| found.is_file())
}

fn finished(patch: Patch, from: String, to: String) -> Diff {
    assert!(
        patch.text.len() <= MAX_BYTES,
        "a patch of {} bytes passed the limit",
        patch.text.len()
    );
    let text = String::from_utf8_lossy(&patch.text).into_owned();
    let (diff, truncated) = cut(text, patch.incomplete);
    // Redacting after the cut is safe (no token spans lines) and never makes text longer.
    let diff = redact(&diff);
    assert!(diff.len() <= MAX_BYTES, "a diff of {} bytes passed the cut", diff.len());
    Diff { diff, from: Some(from), to: Some(to), truncated: truncated || patch.incomplete }
}

/// At most `MAX_BYTES` of whole lines, and whether anything was left out. `partial`: the
/// text may end in the middle of a line, where its reader stopped.
fn cut(mut text: String, partial: bool) -> (String, bool) {
    let whole = text.len() <= MAX_BYTES && (!partial || text.is_empty() || text.ends_with('\n'));
    if whole {
        return (text, false);
    }
    let end = text.len().min(MAX_BYTES);
    let newline = text.as_bytes()[..end].iter().rposition(|byte| *byte == b'\n');
    text.truncate(newline.map_or(0, |newline| newline + 1));
    (text, true)
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, cut};

    #[test]
    fn a_long_diff_is_cut_at_a_line_end() {
        assert_eq!(cut("+a\n".into(), false), ("+a\n".into(), false));
        let (kept, truncated) = cut("+é line\n".repeat(MAX_BYTES / 4), false);
        assert!(truncated && kept.len() <= MAX_BYTES && kept.ends_with("line\n"));
        assert_eq!(cut("x".repeat(MAX_BYTES + 1), false), (String::new(), true));
        assert_eq!(cut("+a\n+b".into(), true), ("+a\n".into(), true));
        assert_eq!(cut("+a\n+b\n".into(), true), ("+a\n+b\n".into(), false));
    }
}
