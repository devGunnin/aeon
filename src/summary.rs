//! Read only the queue fields shown in status and saved context.

use std::collections::HashMap;

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::items::clip;
use crate::model::ItemState;
use crate::store::{Store, setting};

pub(crate) struct Summary {
    pub counts: HashMap<ItemState, i64>,
    pub calm: bool,
    pub text: String,
}

pub(crate) fn status(store: &Store) -> Result<Summary> {
    store.read(|conn| {
        let tx = conn.unchecked_transaction()?;
        let calm = setting(&tx, "calm")? == "on";
        let mut counts: HashMap<_, _> = ItemState::ALL.map(|state| (state, 0)).into();
        let sql = "SELECT state, COUNT(*) FROM items GROUP BY state";
        {
            let mut query = tx.prepare_cached(sql)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let state: String = row.get(0)?;
                let state = ItemState::parse(&state).context("unknown queue state")?;
                counts.insert(state, row.get(1)?);
            }
        }
        let lines = open_lines(&tx, 100)?;
        tx.commit()?;
        let totals: Vec<_> = ItemState::ALL
            .into_iter()
            .filter(|state| counts[state] > 0)
            .map(|state| format!("{} {}", counts[&state], state.as_str()))
            .collect();
        let queue = if totals.is_empty() { "no items".into() } else { totals.join(", ") };
        let mode = if calm { "on" } else { "off" };
        let mut text = format!("Queue: {queue}. Calm mode {mode}.");
        for line in lines {
            text.push('\n');
            text.push_str(&line);
        }
        Ok(Summary { counts, calm, text })
    })
}

pub(crate) fn open_lines(conn: &Connection, note_chars: usize) -> Result<Vec<String>> {
    let sql = "SELECT id, state, repo, title, COALESCE(waiting, activity) FROM items
               WHERE state IN ('queued', 'blocked', 'running', 'shipping')
               ORDER BY priority DESC, id";
    let mut query = conn.prepare_cached(sql)?;
    let mut rows = query.query([])?;
    let mut lines = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let state: String = row.get(1)?;
        let repo: String = row.get(2)?;
        let title: String = row.get(3)?;
        let mut line = format!("#{id} {state} {repo} \"{title}\"");
        if let Some(note) = row.get::<_, Option<String>>(4)? {
            line.push_str(&format!(" ({})", clip(&note, note_chars)));
        }
        lines.push(line);
    }
    Ok(lines)
}
