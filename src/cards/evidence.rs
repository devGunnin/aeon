//! The diff a card was written from. It is kept beside the card, so that a facet still points
//! at the line it cites after the worker goes on.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rusqlite::params;

use super::facets::{self, Drawn, Reading};
use super::patch::Patch;
use super::record::{Pinned, Record};
use super::{Frontend, Kind, Lands, card_dir};
use crate::daemon::Ctx;
use crate::diff::{self, Diff};
use crate::model::ItemState;
use crate::ship;
use crate::store::Store;

pub(super) const FILE: &str = "evidence.patch";

fn file(home: &Path, id: i64) -> PathBuf {
    card_dir(home, id).join(FILE)
}

/// The kept diff, if the card has one.
pub(super) fn pinned(home: &Path, record: &Record) -> Result<Option<Diff>> {
    let Some(Pinned { from, to, truncated, .. }) = record.evidence.clone() else { return Ok(None) };
    let diff = fs::read_to_string(file(home, record.id))
        .with_context(|| format!("could not read the diff kept for card c{}", record.id))?;
    Ok(Some(Diff { diff, from, to, truncated }))
}

/// The diff behind a card, for the web app.
pub(crate) fn evidence(ctx: &Ctx, id: i64) -> Result<Diff> {
    let record = ctx.store.read(|conn| Record::find(conn, id))?;
    let record = record.with_context(|| format!("no card c{id}"))?;
    if record.kind == Kind::Vision {
        return Ok(Diff { diff: ctx.store.vision_change(id)?.diff, ..Diff::default() });
    }
    if let Some(diff) = pinned(&ctx.home, &record)? {
        return Ok(diff);
    }
    Ok(match record.suggestion_id {
        Some(suggestion) => suggested(&ctx.store, suggestion)?.unwrap_or_default(),
        None => Diff::default(),
    })
}

/// Reads the diff as it is now and keeps it, with what a merge card's merge would bring.
/// `None`: the card is about no change. A merge always is, even one without a changed line.
pub(super) async fn pin(ctx: &Ctx, record: &Record) -> Result<Option<(Diff, Pinned)>> {
    let (diff, lands, frontend) = match record.kind {
        Kind::Merge => {
            let (diff, lands, frontend) = landing(ctx, record).await?;
            (Some(diff), Some(lands), frontend)
        }
        _ => (read(ctx, record).await?.filter(|diff| !diff.diff.is_empty()), None, None),
    };
    let Some(diff) = diff else {
        ctx.store.keep_evidence(&ctx.home, record.id, None)?;
        return Ok(None);
    };
    let now = Pinned {
        from: diff.from.clone(),
        to: diff.to.clone(),
        truncated: diff.truncated,
        empty: diff.diff.is_empty(),
        lands,
        frontend,
    };
    // A kept diff that cannot be read is replaced like an older one.
    let same = record.evidence.as_ref() == Some(&now)
        && matches!(pinned(&ctx.home, record), Ok(Some(kept)) if kept.diff == diff.diff);
    if !same {
        let patch = Patch::parse(&diff.diff, !diff.truncated);
        // A profile is the operator's own text: the facets of a code change say nothing of it.
        let reach = (record.kind != Kind::Profile).then(|| facets::measure(&patch));
        let kept = Kept { pinned: &now, reach: reach.as_ref(), diff: &diff.diff };
        ctx.store.keep_evidence(&ctx.home, record.id, Some(kept))?;
    }
    Ok(Some((diff, now)))
}

/// Writes a file into the card's directory, whole or not at all.
pub(super) fn keep(home: &Path, id: i64, name: &str, text: &str) -> Result<()> {
    let path = card_dir(home, id).join(name);
    let next = path.with_extension("next");
    let write = || {
        fs::create_dir_all(card_dir(home, id))?;
        fs::write(&next, text)?;
        fs::rename(&next, &path)
    };
    write().with_context(|| format!("could not write {}", path.display()))
}

async fn read(ctx: &Ctx, record: &Record) -> Result<Option<Diff>> {
    if let Some(suggestion) = record.suggestion_id {
        return suggested(&ctx.store, suggestion);
    }
    if let Some(id) = record.item_id {
        let item = ctx.store.item(id)?;
        let diff = match (&item.start_sha, &item.commit_sha) {
            // What the item delivered, without anything a worker left uncommitted.
            (Some(from), Some(to)) if item.state == ItemState::Succeeded => {
                let repo = ctx.store.repo(&item.repo)?;
                diff::committed_diff(ctx, &repo, from.clone(), to.clone()).await?
            }
            _ => diff::item_diff(ctx, id).await?,
        };
        return Ok(Some(diff));
    }
    if let (Some(repo), Some(url)) = (&record.repo, &record.pr_url) {
        return diff::pull_request_diff(ctx, &ctx.store.repo(repo)?, url).await.map(Some);
    }
    Ok(None)
}

/// Everything that merging the item puts into its base branch: the diff from where the two
/// part, which for work built on other work starts before the item did.
async fn landing(ctx: &Ctx, record: &Record) -> Result<(Diff, Lands, Option<Frontend>)> {
    let item = ctx.store.item(record.item_id.context("a merge card is about an item")?)?;
    let commit = record.commit_sha.clone().context("a merge card is about a commit")?;
    let repo = ctx.store.repo(&item.repo)?;
    let (shell, dir) = (&ctx.shell, Path::new(&repo.path));
    let target = ship::merge_target(&ctx.store, shell, &repo, &item).await?;
    let base = shell.ask("git", dir, &["merge-base", &target.tip, &commit]).await?;
    let base = base.with_context(|| format!("it shares no commit with `{}`", target.branch))?;
    let count = async |revs: &[&str]| -> Result<usize> {
        let args = [&["rev-list", "--count", "--end-of-options"], revs].concat();
        let count = shell.git(dir, &args).await?;
        count.parse().with_context(|| format!("`git rev-list` counted `{count}`"))
    };
    let without = format!("^{}", target.tip);
    let commits = count(&[&commit, &without]).await?;
    let own = match &item.start_sha {
        Some(start) => count(&[&commit, &without, &format!("^{start}")]).await?,
        None => commits,
    };
    let mut with = Vec::new();
    let mut below = item.stack_on;
    while let Some(id) = below {
        let parent = ctx.store.item(id)?;
        let ships = parent.commit_sha.as_deref().filter(|_| parent.merged_at.is_none());
        if ships.is_some() {
            with.push(id);
        }
        ensure!(parent.stack_on.is_none_or(|next| next < id), "invalid stack parent of #{id}");
        below = parent.stack_on;
    }
    let lands = Lands { into: target.branch, commits, earlier: commits.saturating_sub(own), with };
    // The diff can be cut short; the names are all there.
    let names = ["diff", "--name-only", "--no-renames", "-z", &base, &commit, "--"];
    let names = shell.run_untrimmed("git", dir, &names).await?;
    let frontend = Frontend::among(names.split('\0').filter(|name| !name.is_empty()));
    Ok((diff::committed_diff(ctx, &repo, base, commit).await?, lands, frontend))
}

fn suggested(store: &Store, id: i64) -> Result<Option<Diff>> {
    let found = store.profile_suggestions()?.into_iter().find(|pending| pending.id == id);
    Ok(found.map(|pending| Diff { diff: pending.diff, ..Diff::default() }))
}

/// A change that the card shows from here on.
pub(super) struct Kept<'a> {
    pub pinned: &'a Pinned,
    pub reach: Option<&'a Reading>,
    pub diff: &'a str,
}

impl Store {
    /// The card shows another change now, so it has another revision: an answer given to what
    /// it showed before is none to this. Facets cite lines of that diff and are unread again.
    pub(super) fn keep_evidence(&self, home: &Path, id: i64, kept: Option<Kept>) -> Result<()> {
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            if kept.is_none() && record.evidence.is_none() {
                return Ok(());
            }
            let pinned =
                kept.as_ref().map(|kept| serde_json::to_string(kept.pinned)).transpose()?;
            let reach = kept.as_ref().and_then(|kept| kept.reach);
            let reach = reach.map(serde_json::to_string).transpose()?;
            let mut body = record.body;
            let facets = body.as_mut().and_then(|body| body.facets.as_mut());
            facets.into_iter().for_each(Drawn::forget_lines);
            let body = body.map(|body| serde_json::to_string(&body)).transpose()?;
            let sql = "UPDATE cards SET evidence = ?2, reach = ?3, body = ?4,
                         revision = revision + 1 WHERE id = ?1";
            tx.execute(sql, params![id, pinned, reach, body])?;
            self.card_changed(tx, id)?;
            // Last, so that nothing is written beside a card that stays as it was.
            kept.map_or(Ok(()), |kept| keep(home, id, FILE, kept.diff))
        })
    }
}
