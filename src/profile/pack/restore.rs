//! The one restore point an import leaves: everything as it was before, kept until the operator
//! keeps the changes or imports again. Undo puts back exactly what the import changed.

use std::cell::RefCell;
use std::path::PathBuf;

use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Doc, MemoryRow, Mode, Sums, put_back, put_setting};
use crate::cards::PREFERENCES_EVENT;
use crate::profile::files::remove_markdown;
use crate::profile::{profile_event, write_markdown};
use crate::store::{Store, append_event, now};

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct DocChange {
    pub doc: Doc,
    /// `None`: there was no such file.
    pub before: Option<String>,
    pub after: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct SettingChange {
    pub key: String,
    /// As stored: `None` was the default.
    pub before: Option<String>,
    pub after: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Proposal {
    pub repo: String,
    pub card: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Point {
    pub name: String,
    pub mode: Mode,
    pub docs: Vec<DocChange>,
    pub settings: Vec<SettingChange>,
    pub proposals: Vec<Proposal>,
    pub memories_added: Vec<i64>,
    pub memories_removed: Vec<MemoryRow>,
    pub sums: Sums,
}

/// What the Profile page says about the last import.
#[derive(Debug, Serialize)]
pub(crate) struct Restore {
    pub at: i64,
    pub name: String,
    pub mode: Mode,
    pub sums: Sums,
    pub proposals: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Undone {
    pub undone: bool,
    /// When the profile was as it is again.
    pub at: i64,
    /// What changed since the import, which undoing would also take back.
    pub conflicts: Vec<String>,
}

pub(super) fn save(tx: &Transaction, point: &Point) -> Result<Restore> {
    let at = now();
    let sql = "INSERT INTO profile_restore (id, at, point) VALUES (1, ?1, ?2)
               ON CONFLICT(id) DO UPDATE SET at = excluded.at, point = excluded.point";
    tx.execute(sql, params![at, serde_json::to_string(point)?])?;
    Ok(view(at, point))
}

pub(super) fn clear(tx: &Transaction) -> Result<bool> {
    Ok(tx.execute("DELETE FROM profile_restore", [])? > 0)
}

fn load(tx: &rusqlite::Connection) -> Result<Option<(i64, Point)>> {
    let sql = "SELECT at, point FROM profile_restore WHERE id = 1";
    let row: Option<(i64, String)> =
        tx.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    row.map(|(at, point)| {
        let point = serde_json::from_str(&point).context("the restore point cannot be read")?;
        Ok((at, point))
    })
    .transpose()
}

fn view(at: i64, point: &Point) -> Restore {
    Restore {
        at,
        name: point.name.clone(),
        mode: point.mode,
        sums: point.sums.clone(),
        proposals: point.proposals.iter().map(|proposal| proposal.repo.clone()).collect(),
    }
}

impl Store {
    pub(crate) fn restore_point(&self) -> Result<Option<Restore>> {
        self.read(|conn| Ok(load(conn)?.map(|(at, point)| view(at, &point))))
    }

    /// Ends the restore point: the import stays as it is.
    pub(crate) fn keep_import(&self) -> Result<()> {
        self.write(|tx| {
            if clear(tx)? {
                append_event(tx, "profile", None, json!({ "repo": null, "import": "kept" }))?;
            }
            Ok(())
        })
    }

    /// Puts back what the last import changed. Anything changed since is named and left alone,
    /// unless `force`, which takes it back too.
    pub(crate) fn undo_import(&self, force: bool) -> Result<Undone> {
        let written = RefCell::new(Vec::new());
        let undone = self.write(|tx| self.undo_in(tx, force, &written));
        undone.map_err(|err| put_back(err, written.into_inner()))
    }

    fn undo_in(
        &self,
        tx: &Transaction,
        force: bool,
        written: &RefCell<Vec<(PathBuf, Option<String>)>>,
    ) -> Result<Undone> {
        let (at, point) = load(tx)?.context("there is no import to undo")?;
        let mut conflicts = Vec::new();
        for change in &point.docs {
            if self.read_markdown(&self.doc_path(&change.doc))? != change.after {
                conflicts.push(format!("{} changed after the import", change.doc.label()));
            }
        }
        for change in &point.settings {
            let sql = "SELECT value FROM settings WHERE key = ?1";
            let now: Option<String> =
                tx.query_row(sql, [&change.key], |row| row.get(0)).optional()?;
            if now.as_deref() != Some(change.after.as_str()) {
                conflicts.push(format!("`{}` changed after the import", change.key));
            }
        }
        for proposal in &point.proposals {
            let sql = "SELECT state FROM cards WHERE id = ?1";
            let state: Option<String> =
                tx.query_row(sql, [proposal.card], |row| row.get(0)).optional()?;
            if state.as_deref() == Some("resolved") {
                conflicts.push(format!(
                    "the Vision proposal for `{}` was answered; undo leaves that answer as it is",
                    proposal.repo
                ));
            }
        }
        if !conflicts.is_empty() && !force {
            return Ok(Undone { undone: false, at, conflicts });
        }

        for change in &point.settings {
            put_setting(tx, &change.key, change.before.as_deref())?;
        }
        for &id in &point.memories_added {
            if tx.execute("DELETE FROM memories WHERE id = ?1", [id])? == 1 {
                append_event(tx, "memory", None, json!({ "what": "forgotten", "id": id }))?;
            }
        }
        for memory in &point.memories_removed {
            let sql = "INSERT OR IGNORE INTO memories (id, text, created_at) VALUES (?1, ?2, ?3)";
            if tx.execute(sql, params![memory.id, memory.text, memory.created_at])? == 1 {
                let data = json!({ "what": "remembered", "id": memory.id });
                append_event(tx, "memory", None, data)?;
            }
        }
        for proposal in &point.proposals {
            let why = "The import that proposed it was undone.";
            self.withdraw_open_card(tx, proposal.card, why)?;
        }
        let mut files = Vec::new();
        for change in &point.docs {
            match &change.doc {
                Doc::Global => profile_event(tx, None)?,
                Doc::Repo(repo) => profile_event(tx, Some(repo))?,
                Doc::Cards => append_event(tx, PREFERENCES_EVENT, None, json!({}))?,
            }
            let path = self.doc_path(&change.doc);
            let now = std::fs::symlink_metadata(&path)
                .is_ok()
                .then(|| self.read_markdown(&path))
                .transpose()?;
            files.push((path, change.before.as_deref(), now));
        }
        clear(tx)?;
        append_event(tx, "profile", None, json!({ "repo": null, "import": "undone" }))?;
        // Last, so that a failure before them leaves every file as it was.
        for (path, before, now) in files {
            written.borrow_mut().push((path.clone(), now));
            match before {
                Some(text) => write_markdown(&path, text)?,
                None => remove_markdown(&path)?,
            }
        }
        Ok(Undone { undone: true, at, conflicts })
    }
}
