//! What an item changed since the commit it started from, as a unified diff.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::daemon::Ctx;
use crate::model::{Item, ItemState, Repo};
use crate::new_file::{DiffKind, new_file, open_worktree};
use crate::redact::Redactor;
use crate::shell::Shell;
use crate::worker::worktree_dir;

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
    if let Some(path) = shown_worktree(ctx, &item)?
        && let Some(root) = open_worktree(&path)?
    {
        let patch = worktree_patch(&ctx.shell, root, &from).await?;
        return Ok(finished(patch, from, "worktree".into(), &ctx.store.redactor));
    }
    let repo = ctx.store.repo(&item.repo)?;
    let dir = Path::new(&repo.path);
    let Some((to, rev)) = committed_end(&ctx.shell, dir, &item).await? else {
        return Ok(Diff { from: Some(from), ..Diff::default() });
    };
    let patch = git_diff(&ctx.shell, &File::open(dir)?, &[&from, &rev]).await?;
    Ok(finished(patch, from, to, &ctx.store.redactor))
}

/// The commits the item delivered, without what its worktree holds beside them.
pub(crate) async fn committed_diff(ctx: &Ctx, item: &Item) -> Result<Diff> {
    let commit = item.commit_sha.clone().context("the item recorded no commit")?;
    let Some(from) = item.start_sha.clone() else { return Ok(Diff::default()) };
    let repo = ctx.store.repo(&item.repo)?;
    let dir = File::open(&repo.path).with_context(|| format!("could not open {}", repo.path))?;
    let patch = git_diff(&ctx.shell, &dir, &[&from, &commit]).await?;
    Ok(finished(patch, from, commit, &ctx.store.redactor))
}

/// A pull request's diff as GitHub has it, for work that is no item of ours.
pub(crate) async fn pull_request_diff(ctx: &Ctx, repo: &Repo, url: &str) -> Result<Diff> {
    let dir = Path::new(&repo.path);
    let text = ctx.shell.run_untrimmed("gh", dir, &["pr", "diff", url, "--color=never"]).await?;
    let mut text = text.into_bytes();
    let incomplete = text.len() > MAX_BYTES;
    text.truncate(MAX_BYTES);
    let patch = Patch { text, incomplete };
    Ok(finished(patch, repo.base.clone(), url.into(), &ctx.store.redactor))
}

/// Where the item's worktree is, if it may be read: a run still preparing one owns it. An
/// older fresh retry forgot the path and could leave the worktree behind, changes and all.
fn shown_worktree(ctx: &Ctx, item: &Item) -> Result<Option<PathBuf>> {
    assert!(item.start_sha.is_some(), "a worktree is diffed from the item's start commit");
    let running = item.state == ItemState::Running;
    let Some(path) = &item.worktree else {
        return Ok((!running).then(|| worktree_dir(&ctx.home, &item.repo, item.id)));
    };
    // A fresh retry keeps its path while the run checks the worktree or makes it again.
    let preparing = running && ctx.store.fresh_retry(item.id)?;
    Ok((!preparing).then(|| PathBuf::from(path)))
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

async fn git_diff(shell: &Shell, dir: &File, revs: &[&str]) -> Result<Patch> {
    assert!(revs.iter().all(|rev| !rev.starts_with('-')), "a revision is no option: {revs:?}");
    // No optional locks: reading the diff must not get in the way of a working agent's git.
    let args = [&DIFF_FLAGS[..], revs, &["--"]].concat();
    let read = shell.git_capped(dir, &args, MAX_BYTES).await?;
    ensure!(read.cut || read.code == Some(0), "`git diff` failed: {}", read.stderr);
    Ok(Patch { text: read.stdout, incomplete: read.cut })
}

/// The files the agent created and has not added yet, which `git diff` leaves out: at
/// most `MAX_NEW_FILES` names, and whether the list goes on.
async fn new_files(shell: &Shell, dir: &File) -> Result<(Vec<String>, bool)> {
    let list = ["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "-z"];
    let read = shell.git_capped(dir, &list, MAX_BYTES).await?;
    ensure!(read.cut || read.code == Some(0), "`git ls-files` failed: {}", read.stderr);
    let mut names: Vec<&[u8]> = read.stdout.split(|byte| *byte == 0).collect();
    // What follows the last NUL is empty, or a name the limit cut in two.
    names.pop();
    let count = names.len();
    names.truncate(MAX_NEW_FILES);
    let names: Vec<String> = names
        .into_iter()
        .filter_map(|name| std::str::from_utf8(name).ok().map(str::to_owned))
        .collect();
    let missing = read.cut || names.len() < count;
    Ok((names, missing))
}

async fn diff_kinds(shell: &Shell, dir: &File, names: &[String]) -> Result<Vec<DiffKind>> {
    assert!(!names.is_empty() && names.len() <= MAX_NEW_FILES);
    let mut args = vec!["--no-optional-locks", "check-attr", "-z", "diff", "--"];
    args.extend(names.iter().map(String::as_str));
    let read = shell.git_capped(dir, &args, MAX_BYTES).await?;
    ensure!(!read.cut && read.code == Some(0), "`git check-attr` failed: {}", read.stderr);
    let output = read.stdout.strip_suffix(b"\0").context("incomplete `git check-attr` output")?;
    let mut fields = output.split(|byte| *byte == 0);
    let mut values = Vec::with_capacity(names.len());
    for name in names {
        ensure!(
            fields.next() == Some(name.as_bytes()) && fields.next() == Some(b"diff"),
            "unexpected field in `git check-attr` output"
        );
        values.push(fields.next().context("missing value in `git check-attr` output")?);
    }
    ensure!(fields.next().is_none(), "extra fields in `git check-attr` output");
    let has_driver =
        values.iter().any(|value| !matches!(*value, b"set" | b"unset" | b"unspecified"));
    let drivers = if has_driver { diff_drivers(shell, dir).await? } else { HashMap::new() };
    let kinds: Vec<_> = values
        .into_iter()
        .map(|value| match value {
            b"set" => DiffKind::Text,
            b"unset" => DiffKind::Binary,
            b"unspecified" => DiffKind::Auto,
            driver => drivers.get(driver).copied().unwrap_or(DiffKind::Auto),
        })
        .collect();
    assert_eq!(kinds.len(), names.len(), "every new file has a diff kind");
    Ok(kinds)
}

async fn diff_drivers(shell: &Shell, dir: &File) -> Result<HashMap<Vec<u8>, DiffKind>> {
    let args = ["config", "--type=bool", "--null", "--get-regexp", r"^diff\..*\.binary$"];
    let read = shell.git_capped(dir, &args, MAX_BYTES).await?;
    // Git exits 1 when no config keys match.
    if read.code == Some(1) && read.stdout.is_empty() && read.stderr.is_empty() {
        return Ok(HashMap::new());
    }
    ensure!(!read.cut && read.code == Some(0), "`git config` failed: {}", read.stderr);
    let output = read.stdout.strip_suffix(b"\0").context("incomplete `git config` output")?;
    let mut drivers = HashMap::new();
    for entry in output.split(|byte| *byte == 0) {
        let mut fields = entry.rsplitn(2, |byte| *byte == b'\n');
        let kind = match fields.next() {
            Some(b"true") => DiffKind::Binary,
            Some(b"false") => DiffKind::Text,
            _ => anyhow::bail!("expected a boolean diff driver setting from git"),
        };
        let driver = fields
            .next()
            .and_then(|key| key.strip_prefix(b"diff.")?.strip_suffix(b".binary"))
            .context("expected a diff driver name from git")?;
        drivers.insert(driver.to_vec(), kind);
    }
    Ok(drivers)
}

async fn worktree_patch(shell: &Shell, root: File, from: &str) -> Result<Patch> {
    let mut patch = git_diff(shell, &root, &[from]).await?;
    if patch.incomplete {
        assert_eq!(patch.text.len(), MAX_BYTES, "Git filled the patch before it was stopped");
        return Ok(patch);
    }
    let (names, more) = new_files(shell, &root).await?;
    patch.incomplete |= more;
    if names.is_empty() {
        return Ok(patch);
    }
    let kinds = diff_kinds(shell, &root, &names).await?;
    let read = move || {
        append_new_files(&root, &names, &kinds, &mut patch);
        patch
    };
    tokio::task::spawn_blocking(read).await.context("reading the new files stopped")
}

/// Adds the new files to `patch` while there is room. One that cannot be shown marks the
/// patch incomplete: a link, a nested repository, a name that is not UTF-8, an unreadable file.
fn append_new_files(root: &File, names: &[String], kinds: &[DiffKind], patch: &mut Patch) {
    assert_eq!(names.len(), kinds.len(), "every name has a diff kind");
    for (name, &kind) in names.iter().zip(kinds) {
        assert!(patch.text.len() <= MAX_BYTES, "every read was given only the room left");
        let room = MAX_BYTES - patch.text.len();
        if room == 0 {
            patch.incomplete = true;
            return;
        }
        // Expected while an agent works in the tree: the diff then says it is not whole.
        let Ok(file) = new_file(root, name, room, kind) else {
            patch.incomplete = true;
            continue;
        };
        patch.incomplete |= file.cut;
        patch.text.extend_from_slice(&file.patch);
    }
}

fn finished(patch: Patch, from: String, to: String, redactor: &Redactor) -> Diff {
    assert!(
        patch.text.len() <= MAX_BYTES,
        "a patch of {} bytes passed the limit",
        patch.text.len()
    );
    let text = String::from_utf8_lossy(&patch.text).into_owned();
    let (diff, truncated) = cut(text, patch.incomplete);
    // The raw byte cap drops incomplete lines before masking.
    let (diff, grew) = cut(redactor.redact(&diff), false);
    assert!(diff.len() <= MAX_BYTES, "a diff of {} bytes passed the cut", diff.len());
    Diff { diff, from: Some(from), to: Some(to), truncated: truncated || patch.incomplete || grew }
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
