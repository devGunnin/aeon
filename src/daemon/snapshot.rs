//! A queue tick needs scheduling fields and the states of settled dependencies.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use rusqlite::{Connection, Row};

use crate::cards;
use crate::model::ItemState;
use crate::planner::PlanItem;
use crate::store::Store;

#[derive(Default)]
pub(super) struct Snapshot {
    pub items: Vec<PlanItem>,
    pub waiting: HashMap<i64, String>,
    pub cancellations: Vec<i64>,
}

impl Snapshot {
    pub fn load(store: &Store) -> Result<Self> {
        store.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let mut snapshot = Self::open_items(&tx)?;
            snapshot.add_dependencies(&tx)?;
            snapshot.add_holds(&tx)?;
            tx.commit()?;
            Ok(snapshot)
        })
    }

    fn open_items(conn: &Connection) -> Result<Self> {
        // Commit targets also store their SHA in onto for older daemons. Only a branch
        // target selects an existing destination; commit targets reserve their own branch.
        let mut query = conn.prepare_cached(
            "SELECT id, state, priority, depends_on, heavy, repo,
                    COALESCE(CASE WHEN onto_commit IS NULL THEN onto END, branch),
                    waiting, cancel_requested, title
             FROM items LEFT JOIN onto_commits USING (id)
             WHERE state IN ('queued', 'blocked', 'running', 'shipping')",
        )?;
        let mut rows = query.query([])?;
        let mut snapshot = Self::default();
        while let Some(row) = rows.next()? {
            let item = plan_item(row)?;
            assert!(item.state.is_open());
            if let Some(reason) = row.get(7)? {
                snapshot.waiting.insert(item.id, reason);
            }
            if row.get(8)? {
                assert_eq!(item.state, ItemState::Running);
                snapshot.cancellations.push(item.id);
            }
            snapshot.items.push(item);
        }
        Ok(snapshot)
    }

    fn add_holds(&mut self, conn: &Connection) -> Result<()> {
        if !self.items.iter().any(|item| item.state == ItemState::Queued) {
            return Ok(());
        }
        let held = cards::holds(conn)?;
        for item in &mut self.items {
            item.held_by = held.get(&item.id).copied();
        }
        Ok(())
    }

    fn add_dependencies(&mut self, conn: &Connection) -> Result<()> {
        let mut known: HashSet<_> = self.items.iter().map(|item| item.id).collect();
        let mut settled = Vec::new();
        let mut lookup = conn.prepare_cached("SELECT state FROM items WHERE id = ?1")?;
        for item in self.items.iter().filter(|item| !item.state.is_active()) {
            for &id in &item.depends_on {
                if !known.insert(id) {
                    continue;
                }
                let state: String = lookup
                    .query_row([id], |row| row.get(0))
                    .with_context(|| format!("missing dependency #{id}"))?;
                let state = ItemState::parse(&state).context("unknown dependency state")?;
                assert!(!state.is_open(), "all open dependencies were loaded together");
                settled.push(PlanItem {
                    id,
                    state,
                    priority: 0,
                    depends_on: vec![],
                    heavy: false,
                    lock: None,
                    held_by: None,
                });
            }
        }
        assert_eq!(known.len(), self.items.len() + settled.len());
        self.items.extend(settled);
        Ok(())
    }
}

fn plan_item(row: &Row) -> Result<PlanItem> {
    let id = row.get(0)?;
    let title: String = row.get(9)?;
    let state: String = row.get(1)?;
    let depends_on: String = row.get(3)?;
    let repo: String = row.get(5)?;
    let branch: Option<String> = row.get(6)?;
    Ok(PlanItem {
        id,
        state: ItemState::parse(&state).with_context(|| format!("unknown item state {state}"))?,
        priority: row.get(2)?,
        depends_on: serde_json::from_str(&depends_on).context("depends_on is not a JSON list")?,
        heavy: row.get(4)?,
        lock: Some(crate::planner::branch_lock(id, &repo, &title, branch.as_deref())),
        held_by: None,
    })
}
