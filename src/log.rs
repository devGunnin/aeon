//! The item log: what each worker run said and did, as the web app shows it.

use std::collections::HashMap;

use anyhow::{Result, ensure};
use rusqlite::{Connection, Transaction, params};

use crate::items::clip;
use crate::model::LogEntry;
use crate::store::{Store, now};
use crate::tau::Event;

const TEXT_CHARS: usize = 8000;

/// What an agent's event says it wrote (`text`) or did (`tool`), if it says either.
pub fn output_line(event: &Event) -> Option<(&'static str, String)> {
    match event {
        Event::Text { text } if !text.trim().is_empty() => Some(("text", text.trim().into())),
        Event::Tool { name, summary } => Some(("tool", format!("{name}: {summary}"))),
        _ => None,
    }
}

/// An item's newest output in its current run; `kind` is `note` while it has none yet.
#[derive(Debug, Clone)]
pub struct LastOutput {
    pub kind: String,
    pub at: i64,
}

/// The note that opens a run; `last_outputs` finds the current run by it.
pub fn run_started(attempt: i64) -> String {
    assert!(attempt > 0, "a run is counted when the item is claimed");
    format!("run {attempt} started")
}

impl Store {
    pub fn append_log(&self, item_id: i64, kind: &str, text: &str) -> Result<()> {
        self.write(|tx| self.insert_log(tx, item_id, kind, text))
    }

    /// Keep the redacted note for the next outcome, even if shipping restarts.
    pub(crate) fn append_warning(&self, id: i64, warning: &str) -> Result<()> {
        if warning.trim().is_empty() {
            return Ok(());
        }
        self.write(|tx| {
            self.insert_log(tx, id, "note", warning)?;
            let sql = "INSERT INTO pending_warnings (item_id, log_id) VALUES (?1, ?2)";
            let added = tx.execute(sql, params![id, tx.last_insert_rowid()])?;
            ensure!(added == 1, "could not save the warning for item #{id}");
            Ok(())
        })
    }

    pub(crate) fn insert_log(
        &self,
        tx: &Transaction,
        item_id: i64,
        kind: &str,
        text: &str,
    ) -> Result<()> {
        assert!(item_id > 0, "item ids start at 1");
        assert!(matches!(kind, "note" | "text" | "tool"), "unknown log kind {kind}");
        let text = clip(&self.redactor.redact(text), TEXT_CHARS);
        let sql = "INSERT INTO item_log (item_id, at, kind, text) VALUES (?1, ?2, ?3, ?4)";
        tx.execute(sql, params![item_id, now(), kind, text])?;
        Ok(())
    }

    pub(crate) fn run_notes(&self, item_id: i64) -> Result<Vec<String>> {
        self.read(|conn| {
            let sql = "SELECT text FROM item_log WHERE item_id = ?1 AND kind = 'note' ORDER BY id";
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([item_id], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// An item's rows after `after`, oldest first; without `after` its latest `limit`.
    pub fn item_log(&self, item_id: i64, after: Option<i64>, limit: i64) -> Result<Vec<LogEntry>> {
        ensure!(limit > 0, "limit must be positive");
        ensure!(after.is_none_or(|after| after >= 0), "after must not be negative");
        let latest = "SELECT id, item_id, at, kind, text FROM (
                        SELECT * FROM item_log WHERE item_id = ?1 AND id > ?2
                        ORDER BY id DESC LIMIT ?3) ORDER BY id";
        let forward = "SELECT id, item_id, at, kind, text FROM item_log
                       WHERE item_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3";
        let sql = if after.is_some() { forward } else { latest };
        self.read(|conn| log_rows(conn, sql, &[item_id, after.unwrap_or(0), limit]))
    }

    /// Every item's rows after `after`, oldest first: what the live stream sends.
    pub fn log_after(&self, after: i64, limit: i64) -> Result<Vec<LogEntry>> {
        ensure!(limit > 0, "limit must be positive");
        let sql = "SELECT id, item_id, at, kind, text FROM item_log
                   WHERE id > ?1 ORDER BY id LIMIT ?2";
        self.read(|conn| log_rows(conn, sql, &[after, limit]))
    }

    pub fn last_log_id(&self) -> Result<i64> {
        self.read(|conn| {
            let sql = "SELECT COALESCE(MAX(id), 0) FROM item_log";
            Ok(conn.query_row(sql, [], |row| row.get(0))?)
        })
    }

    /// The newest output of every active item whose run has opened, by item id.
    pub fn last_outputs(&self) -> Result<HashMap<i64, LastOutput>> {
        // `id >= NULL` matches nothing: a run without its opening note has no output yet.
        let sql = "SELECT i.id, l.kind, l.at FROM items i JOIN item_log l ON l.id = (
                     SELECT MAX(o.id) FROM item_log o WHERE o.item_id = i.id
                       AND (o.kind IN ('text', 'tool')
                         OR o.text = 'run ' || i.attempt || ' started')
                       AND o.id >= (SELECT MAX(s.id) FROM item_log s WHERE s.item_id = i.id
                         AND s.kind = 'note' AND s.text = 'run ' || i.attempt || ' started'))
                   WHERE i.state IN ('running', 'shipping')";
        self.read(|conn| {
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([], |row| {
                Ok((row.get(0)?, LastOutput { kind: row.get(1)?, at: row.get(2)? }))
            })?;
            Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
        })
    }
}

fn log_rows(conn: &Connection, sql: &str, args: &[i64]) -> Result<Vec<LogEntry>> {
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map(rusqlite::params_from_iter(args), |row| {
        let (id, item_id, at) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok(LogEntry { id, item_id, at, kind: row.get(3)?, text: row.get(4)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
