//! Each card owns one immutable proposal. Approval gives it a revision number in the
//! same transaction as the Inbox answer. The approved rows are the complete history.

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Card, Effect, Kind, Record, State, now, settle};
use crate::profile::markdown_diff;
use crate::store::Store;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pub path: String,
    pub base: i64,
    pub text: Option<String>,
    pub restore: Option<i64>,
    pub rationale: String,
    pub tradeoffs: String,
}

#[derive(Serialize)]
pub(crate) struct Document {
    pub repo: String,
    pub path: String,
    pub version: i64,
    pub text: String,
    history: Vec<Decision>,
}

#[derive(Serialize)]
struct Decision {
    card: i64,
    version: Option<i64>,
    restore: Option<i64>,
    author: String,
    rationale: String,
    tradeoffs: String,
    state: String,
    created_at: i64,
    settled_at: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct Change {
    pub repo: String,
    path: String,
    base: i64,
    pub text: String,
    author: String,
    pub rationale: String,
    pub tradeoffs: String,
    pub diff: String,
}

fn registered(conn: &Connection, repo: &str) -> Result<String> {
    conn.query_row("SELECT path FROM repos WHERE name = ?1", [repo], |r| r.get(0))
        .optional()?
        .with_context(|| format!("no repo named `{repo}`"))
}

fn version(conn: &Connection, repo: &str, path: &str) -> Result<i64> {
    let sql =
        "SELECT COALESCE(MAX(approved), 0) FROM vision_proposals WHERE repo = ?1 AND path = ?2";
    Ok(conn.query_row(sql, [repo, path], |r| r.get(0))?)
}

fn snapshot(conn: &Connection, repo: &str, path: &str, number: i64) -> Result<String> {
    if number == 0 {
        return Ok(String::new());
    }
    let sql = "SELECT text FROM vision_proposals WHERE repo = ?1 AND path = ?2 AND approved = ?3";
    conn.query_row(sql, params![repo, path, number], |r| r.get(0))
        .optional()?
        .with_context(|| format!("no approved Vision v{number} for {repo}"))
}

/// A registered repository's checkout, approved Vision version and text; `None` if not registered.
pub(crate) fn approved(conn: &Connection, repo: &str) -> Result<Option<(String, i64, String)>> {
    let sql = "SELECT path FROM repos WHERE name = ?1";
    let Some(path) = conn.query_row(sql, [repo], |r| r.get::<_, String>(0)).optional()? else {
        return Ok(None);
    };
    let version = version(conn, repo, &path)?;
    let text = snapshot(conn, repo, &path, version)?;
    Ok(Some((path, version, text)))
}

pub(crate) struct Revision {
    pub repo: String,
    pub card: i64,
    version: i64,
}

impl Revision {
    pub fn label(&self) -> String {
        format!("{}@{}/c{}", self.repo, self.version, self.card)
    }

    pub fn text(&self, store: &Store) -> Result<String> {
        assert!(self.version > 0 && self.card > 0, "only approved revisions are indexed");
        // Read the immutable snapshot we indexed even if a newer approval arrived since.
        store.read(|conn| {
            let sql = "SELECT text FROM vision_proposals
                       WHERE card_id = ?1 AND repo = ?2 AND approved = ?3";
            let args = params![self.card, self.repo, self.version];
            let text: String = conn
                .query_row(sql, args, |row| row.get(0))
                .with_context(|| format!("could not load approved Vision {}", self.label()))?;
            ensure!(!text.trim().is_empty(), "empty approved Vision {}", self.label());
            Ok(text)
        })
    }
}

impl Store {
    pub(crate) fn vision_index(&self) -> Result<Vec<Revision>> {
        self.read(|conn| {
            // Version numbers are local to a checkout. The approving card identifies the snapshot
            // even when a repository name moves between two checkouts at the same version.
            let sql = "SELECT r.name, v.approved, v.card_id FROM repos r
                       JOIN vision_proposals v ON v.card_id = (
                           SELECT card_id FROM vision_proposals
                           WHERE repo = r.name AND path = r.path AND approved IS NOT NULL
                           ORDER BY approved DESC LIMIT 1
                       ) ORDER BY r.name";
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([], |r| {
                Ok(Revision { repo: r.get(0)?, version: r.get(1)?, card: r.get(2)? })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn vision(&self, repo: &str, history: bool) -> Result<Document> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let path = registered(&tx, repo)?;
            let version = version(&tx, repo, &path)?;
            let text = snapshot(&tx, repo, &path, version)?;
            assert_eq!(version == 0, text.is_empty(), "only an unadopted Vision is empty");
            assert!(version >= 0, "approved versions start at one");
            let history = if history { decisions(&tx, repo, &path)? } else { Vec::new() };
            tx.commit()?;
            Ok(Document { repo: repo.into(), path, version, text, history })
        })
    }

    pub(crate) fn vision_change(&self, id: i64) -> Result<Change> {
        self.read(|conn| {
            let sql = "SELECT repo, path, base, text, author, rationale, tradeoffs
                       FROM vision_proposals WHERE card_id = ?1";
            let mut change = conn
                .query_row(sql, [id], |r| {
                    Ok(Change {
                        repo: r.get(0)?,
                        path: r.get(1)?,
                        base: r.get(2)?,
                        text: r.get(3)?,
                        author: r.get(4)?,
                        rationale: r.get(5)?,
                        tradeoffs: r.get(6)?,
                        diff: String::new(),
                    })
                })
                .optional()?
                .with_context(|| format!("no Vision proposal for c{id}"))?;
            let before = snapshot(conn, &change.repo, &change.path, change.base)?;
            let name = format!("vision/{}.md", change.repo);
            change.diff = markdown_diff(&name, &before, &change.text);
            Ok(change)
        })
    }

    pub(crate) fn propose_vision(&self, repo: &str, draft: Draft, author: &str) -> Result<Card> {
        self.write(|tx| self.propose_vision_in(tx, repo, draft, author))
    }

    /// As [`Store::propose_vision`], in the caller's transaction.
    pub(crate) fn propose_vision_in(
        &self,
        tx: &Transaction,
        repo: &str,
        draft: Draft,
        author: &str,
    ) -> Result<Card> {
        assert!(matches!(author, "operator" | "orchestrator"));
        let Draft { path, base, text, restore, rationale, tradeoffs } = draft;
        let rationale = self.redactor.redact(rationale.trim());
        let tradeoffs = self.redactor.redact(tradeoffs.trim());
        ensure!(
            !rationale.is_empty() && !tradeoffs.is_empty(),
            "explain the rationale and tradeoffs"
        );
        {
            ensure!(path == registered(tx, repo)?, "repository changed, reopen Vision");
            ensure!(base == version(tx, repo, &path)?, "Vision changed, review the latest version");
            let (action, text) = match (text, restore) {
                (Some(text), None) => {
                    let action = if base == 0 { "Create" } else { "Update" };
                    (action.to_owned(), self.redactor.redact(&text))
                }
                (None, Some(v)) if v > 0 => {
                    (format!("Restore v{v} of"), snapshot(tx, repo, &path, v)?)
                }
                _ => anyhow::bail!("provide Markdown or an approved version to restore"),
            };
            ensure!(!text.trim().is_empty(), "Vision needs Markdown");
            ensure!(text != snapshot(tx, repo, &path, base)?, "Vision is unchanged");
            let question = format!("{action} the Vision for {repo}?");
            let sql = "INSERT INTO cards (kind, repo, question, created_at, compose, revision)
                       VALUES ('vision', ?1, ?2, ?3, 0, 1)";
            tx.execute(sql, params![repo, question, now()])?;
            let id = tx.last_insert_rowid();
            let sql = "INSERT INTO vision_proposals
                       (card_id, repo, path, base, text, restore, author, rationale, tradeoffs)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
            tx.execute(
                sql,
                params![id, repo, path, base, text, restore, author, rationale, tradeoffs],
            )?;
            self.card_changed(tx, id)
        }
    }

    pub(super) fn decide_vision(
        &self,
        tx: &Transaction,
        card: &Record,
        repo: &str,
        base: i64,
        effect: Effect,
    ) -> Result<()> {
        assert_eq!(card.kind, Kind::Vision);
        assert!(matches!(effect, Effect::Approve | Effect::Reject));
        ensure!(card.repo.as_deref() == Some(repo), "wrong Vision repository");
        let path = registered(tx, repo)?;
        ensure!(base == version(tx, repo, &path)?, "Vision changed, review a new diff");
        if effect == Effect::Reject {
            return Ok(());
        }
        let sql = "UPDATE vision_proposals SET approved = base + 1
                   WHERE card_id = ?1 AND repo = ?2 AND path = ?3 AND base = ?4 AND approved IS NULL";
        let changed = tx.execute(sql, params![card.id, repo, path, base])?;
        ensure!(changed == 1, "Vision proposal does not match this repository and base");
        self.retire_vision_cards(tx, repo, None)
    }

    /// A new approval or a changed registration invalidates every other open base.
    pub(crate) fn retire_vision_cards(
        &self,
        tx: &Transaction,
        repo: &str,
        keep_path: Option<&str>,
    ) -> Result<()> {
        let filter = "kind = 'vision' AND state = 'open' AND repo = ?1 AND id IN
                      (SELECT card_id FROM vision_proposals WHERE repo = ?1 AND path IS NOT ?2)";
        for card in Record::select(tx, filter, params![repo, keep_path])? {
            let why = "The repository or Vision changed. Revisit this draft in Vision history.";
            settle(tx, card.id, State::Overtaken, None, Some(why))?;
            self.card_changed(tx, card.id)?;
        }
        Ok(())
    }
}

fn decisions(conn: &Connection, repo: &str, path: &str) -> Result<Vec<Decision>> {
    let sql = "SELECT card_id, approved, restore, author, rationale, tradeoffs, state, c.created_at, settled_at
               FROM vision_proposals v JOIN cards c ON c.id = card_id
               WHERE v.repo = ?1 AND v.path = ?2 ORDER BY card_id DESC";
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map([repo, path], |r| {
        Ok(Decision {
            card: r.get(0)?,
            version: r.get(1)?,
            restore: r.get(2)?,
            author: r.get(3)?,
            rationale: r.get(4)?,
            tradeoffs: r.get(5)?,
            state: r.get(6)?,
            created_at: r.get(7)?,
            settled_at: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
