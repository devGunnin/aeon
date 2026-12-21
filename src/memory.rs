//! Long-term memory: memories the orchestrator saves, and the operator's temporary
//! directives. Both are plain rows; `context` turns them into the start of a session.

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;

use crate::context::DIRECTIVES_BUDGET_TOKENS;
use crate::model::{Directive, Memory};
use crate::store::{Store, append_event, now};

pub(crate) const MEMORY_MAX_CHARS: usize = 4000;

impl Store {
    /// Saves a memory. `replaces` supersedes an older one, which then leaves the index.
    pub fn remember(&self, text: &str, replaces: Option<i64>) -> Result<Memory> {
        let text = self.redactor.redact(text.trim());
        ensure!(!text.is_empty(), "a memory needs text");
        ensure!(text.chars().count() <= MEMORY_MAX_CHARS, "a memory holds at most 4000 characters");
        self.write(|tx| {
            if let Some(old) = replaces {
                let sql = "SELECT COUNT(*) FROM memories WHERE id = ?1 AND superseded_by IS NULL";
                let current: i64 = tx.query_row(sql, [old], |row| row.get(0))?;
                ensure!(current == 1, "no current memory m{old} to replace");
            }
            let created_at = now();
            let sql = "INSERT INTO memories (text, created_at) VALUES (?1, ?2)";
            tx.execute(sql, params![text, created_at])?;
            let id = tx.last_insert_rowid();
            if let Some(old) = replaces {
                let sql = "UPDATE memories SET superseded_by = ?2
                           WHERE id = ?1 AND superseded_by IS NULL";
                assert!(old != id, "a new memory cannot replace itself");
                ensure!(tx.execute(sql, [old, id])? == 1, "no current memory m{old} to replace");
            }
            append_event(
                tx,
                "memory",
                None,
                json!({ "what": "remembered", "id": id, "replaces": replaces }),
            )?;
            Ok(Memory { id, text, created_at })
        })
    }

    pub fn forget(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            ensure!(
                tx.execute("DELETE FROM memories WHERE id = ?1", [id])? == 1,
                "no memory m{id}"
            );
            append_event(tx, "memory", None, json!({ "what": "forgotten", "id": id }))
        })
    }

    /// Current memories, newest first.
    pub fn memories(&self) -> Result<Vec<Memory>> {
        self.read(|conn| memory_rows(conn, None))
    }

    /// Current memories matching `query`: `m12` or `12` is that memory, anything else
    /// must have every word in its text. No query recalls everything.
    pub fn recall(&self, query: &str) -> Result<Vec<Memory>> {
        let query = query.trim();
        if let Ok(id) = query.trim_start_matches('m').parse::<i64>() {
            return self.read(|conn| memory_rows(conn, Some(id)));
        }
        let memories = self.memories()?;
        if query.is_empty() {
            return Ok(memories);
        }
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let matches = |memory: &Memory| {
            let text = memory.text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        Ok(memories.into_iter().filter(matches).collect())
    }

    /// Saves a directive in the operator's words. All directives are shown in
    /// full at every session start, so together they must fit their budget.
    pub fn set_directive(&self, text: &str, replaces: Option<i64>) -> Result<Directive> {
        let text = self.redactor.redact(text.trim());
        ensure!(!text.is_empty(), "a directive needs text");
        self.write(|tx| {
            if let Some(old) = replaces {
                let removed = tx.execute("DELETE FROM directives WHERE id = ?1", [old])?;
                ensure!(removed == 1, "no directive d{old} to replace");
            }
            let kept: i64 = tx.query_row(
                "SELECT COALESCE(SUM(LENGTH(text) + 10), 0) FROM directives",
                [],
                |row| row.get(0),
            )?;
            // Ten characters a directive cover its `[d12] ` label and line end in the session start.
            let tokens = (text.chars().count() + 10 + kept as usize).div_ceil(4);
            ensure!(
                tokens <= DIRECTIVES_BUDGET_TOKENS,
                "directives would take about {tokens} tokens of the {DIRECTIVES_BUDGET_TOKENS} \
                 shown at every session start: shorten this one, or replace or clear another"
            );
            let created_at = now();
            let sql = "INSERT INTO directives (text, created_at) VALUES (?1, ?2)";
            tx.execute(sql, params![text, created_at])?;
            let id = tx.last_insert_rowid();
            append_event(tx, "directive", None, json!({ "what": "set", "id": id, "text": text }))?;
            Ok(Directive { id, text, created_at })
        })
    }

    pub fn clear_directive(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            let removed = tx.execute("DELETE FROM directives WHERE id = ?1", [id])?;
            ensure!(removed == 1, "no directive d{id}");
            append_event(tx, "directive", None, json!({ "what": "cleared", "id": id }))
        })
    }

    pub fn directives(&self) -> Result<Vec<Directive>> {
        self.read(|conn| {
            let mut query =
                conn.prepare("SELECT id, text, created_at FROM directives ORDER BY id")?;
            let rows = query.query_map([], |row| {
                Ok(Directive { id: row.get(0)?, text: row.get(1)?, created_at: row.get(2)? })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}

fn memory_rows(conn: &Connection, id: Option<i64>) -> Result<Vec<Memory>> {
    let sql = if id.is_some() {
        "SELECT id, text, created_at FROM memories WHERE superseded_by IS NULL AND id = ?1"
    } else {
        "SELECT id, text, created_at FROM memories WHERE superseded_by IS NULL ORDER BY id DESC"
    };
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map(rusqlite::params_from_iter(id), |row| {
        Ok(Memory { id: row.get(0)?, text: row.get(1)?, created_at: row.get(2)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
