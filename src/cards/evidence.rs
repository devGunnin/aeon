//! The diff a card was written from. It is kept beside the card, so that a facet still points
//! at the line it cites after the worker goes on.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::params;

use super::facets::{self, Reading};
use super::patch::Patch;
use super::record::{Pinned, Record};
use super::{Kind, card_dir};
use crate::daemon::Ctx;
use crate::diff::{self, Diff};
use crate::model::ItemState;
use crate::store::Store;

pub(super) const FILE: &str = "evidence.patch";

fn file(home: &Path, id: i64) -> PathBuf {
    card_dir(home, id).join(FILE)
}

/// The kept diff, if the card has one.
pub(super) fn pinned(home: &Path, record: &Record) -> Result<Option<Diff>> {
    let Some(Pinned { from, to, truncated }) = record.evidence.clone() else { return Ok(None) };
    let diff = fs::read_to_string(file(home, record.id))
        .with_context(|| format!("could not read the diff kept for card c{}", record.id))?;
    Ok(Some(Diff { diff, from, to, truncated }))
}

/// The diff behind a card, for the web app.
pub(crate) fn evidence(ctx: &Ctx, id: i64) -> Result<Diff> {
    let record = ctx.store.read(|conn| Record::find(conn, id))?;
    let record = record.with_context(|| format!("no card c{id}"))?;
    if let Some(diff) = pinned(&ctx.home, &record)? {
        return Ok(diff);
    }
    Ok(match record.suggestion_id {
        Some(suggestion) => suggested(&ctx.store, suggestion)?.unwrap_or_default(),
        None => Diff::default(),
    })
}

/// Reads the diff as it is now and keeps it. `None`: the card is about no change.
pub(super) async fn pin(ctx: &Ctx, record: &Record) -> Result<Option<Diff>> {
    let diff = read(ctx, record).await?.filter(|diff| !diff.diff.is_empty());
    // A kept diff that cannot be read is replaced like an older one.
    if let (Some(now), Ok(Some(kept))) = (&diff, pinned(&ctx.home, record))
        && (&now.diff, now.truncated) == (&kept.diff, kept.truncated)
    {
        return Ok(diff);
    }
    let pinned = diff.as_ref().map(|diff| Pinned {
        from: diff.from.clone(),
        to: diff.to.clone(),
        truncated: diff.truncated,
    });
    let patch = diff.as_ref().map(|diff| Patch::parse(&diff.diff, !diff.truncated));
    // A profile is text of the operator's own: the facets of a code change say nothing of it.
    let reach = patch.filter(|_| record.kind != Kind::Profile).map(|patch| facets::measure(&patch));
    ctx.store.keep_evidence(record.id, pinned.as_ref(), reach.as_ref())?;
    if let Some(diff) = &diff {
        save(&ctx.home, record.id, &diff.diff)?;
    }
    Ok(diff)
}

fn save(home: &Path, id: i64, text: &str) -> Result<()> {
    let path = file(home, id);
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
        // What would be merged, without anything a worker left uncommitted.
        let shipped = item.state == ItemState::Succeeded && item.commit_sha.is_some();
        let diff = match shipped {
            true => diff::committed_diff(ctx, &item).await?,
            false => diff::item_diff(ctx, id).await?,
        };
        return Ok(Some(diff));
    }
    if let (Some(repo), Some(url)) = (&record.repo, &record.pr_url) {
        return diff::pull_request_diff(ctx, &ctx.store.repo(repo)?, url).await.map(Some);
    }
    Ok(None)
}

fn suggested(store: &Store, id: i64) -> Result<Option<Diff>> {
    let found = store.profile_suggestions()?.into_iter().find(|pending| pending.id == id);
    Ok(found.map(|pending| Diff { diff: pending.diff, ..Diff::default() }))
}

impl Store {
    /// Facets cite lines of the diff before this one, so they are unread again.
    fn keep_evidence(
        &self,
        id: i64,
        pinned: Option<&Pinned>,
        reach: Option<&Reading>,
    ) -> Result<()> {
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            let pinned = pinned.map(serde_json::to_string).transpose()?;
            let reach = reach.map(serde_json::to_string).transpose()?;
            let sql = "UPDATE cards SET evidence = ?2, reach = ?3 WHERE id = ?1";
            tx.execute(sql, params![id, pinned, reach])?;
            if let Some(mut body) = record.body.filter(|body| !body.facets.is_empty()) {
                body.facets.clear();
                let sql = "UPDATE cards SET body = ?2, revision = revision + 1 WHERE id = ?1";
                tx.execute(sql, params![id, serde_json::to_string(&body)?])?;
            }
            self.card_changed(tx, id).map(|_| ())
        })
    }
}
