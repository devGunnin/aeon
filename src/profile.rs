//! Operator Markdown and the approval flow shared by chat, CLI and the web app.

pub(crate) mod authority;
mod files;
pub(crate) mod pack;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::Serialize;
use serde_json::json;

use crate::model::ChatMessage;
use crate::store::{Store, append_event, setting};

pub(crate) use files::{budget_note, markdown_diff, write_markdown};
pub(crate) const MODE: &str = "profile_updates";

#[derive(Debug, Serialize)]
pub struct Suggestion {
    pub id: i64,
    pub repo: Option<String>,
    pub diff: String,
}

struct Draft {
    id: i64,
    repo: Option<String>,
    base: String,
    text: String,
}

fn draft(row: &Row<'_>) -> rusqlite::Result<Draft> {
    Ok(Draft { id: row.get(0)?, repo: row.get(1)?, base: row.get(2)?, text: row.get(3)? })
}

impl Store {
    pub fn profile(&self, repo: Option<&str>) -> Result<String> {
        self.read(|conn| {
            registered(conn, repo)?;
            self.read_profile_file(repo)
        })
    }

    /// Saves what the operator wrote. Agents suggest instead: see [`Store::suggest_profile`].
    pub fn set_profile(
        &self,
        repo: Option<&str>,
        text: &str,
        expected: Option<&str>,
    ) -> Result<()> {
        let text = self.redactor.redact(text);
        self.write(|tx| {
            registered(tx, repo)?;
            let base = self.read_profile_file(repo)?;
            ensure!(
                expected.is_none_or(|expected| expected == base),
                "profile changed; reload it before saving"
            );
            // A grant that was in the file already may be one the operator did not notice.
            let grant = authority::granted(&text);
            if grant.is_none() || grant != authority::granted(&base) {
                authority::approve(tx, repo, &text)?;
            }
            if text != base {
                self.save_profile(tx, repo, &text)?;
            }
            Ok(())
        })
    }

    pub fn profile_suggestions(&self) -> Result<Vec<Suggestion>> {
        self.read(|conn| {
            let sql = "SELECT id, repo, base, text FROM profile_suggestions
                       WHERE announcement IS NOT NULL ORDER BY id";
            let mut query = conn.prepare(sql)?;
            let drafts = query.query_map([], draft)?.collect::<rusqlite::Result<Vec<_>>>()?;
            let show = |Draft { id, repo, base, text }| {
                // The same text is put up only for its approval, so all of it is news.
                let base = if base == text { "" } else { &base };
                let diff = files::diff(repo.as_deref(), base, &text);
                Ok(Suggestion { id, repo, diff })
            };
            drafts.into_iter().map(show).collect()
        })
    }

    pub(crate) fn suggest_profile(
        &self,
        repo: Option<&str>,
        text: &str,
        announce_now: bool,
    ) -> Result<String> {
        let text = self.redactor.redact(text);
        self.write(|tx| {
            registered(tx, repo)?;
            self.drop_pending(tx, repo)?;
            let base = self.read_profile_file(repo)?;
            let grants_merges = authority::needs_approval(tx, repo, &base, &text)?;
            if base == text && !grants_merges {
                return Ok("Profile already up to date.".into());
            }
            if setting(tx, MODE)? == "auto" && !grants_merges {
                self.save_profile(tx, repo, &text)?;
                let note = format!("Updated {}.", name(repo));
                self.insert_chat(tx, "system", &note, true)?;
                return Ok(note);
            }
            let sql = "INSERT INTO profile_suggestions (repo, base, text) VALUES (?1, ?2, ?3)";
            tx.execute(sql, params![repo, base, text])?;
            let id = tx.last_insert_rowid();
            assert!(id > 0, "the pending suggestion has an id");
            if announce_now {
                let draft = Draft { id, repo: repo.map(str::to_owned), base, text };
                self.announce_suggestion(tx, &draft)?;
                return Ok(format!("Posted profile suggestion #{id} for approval."));
            }
            Ok(format!("Profile suggestion #{id} will be posted for approval after this turn."))
        })
    }

    pub(crate) fn withdraw_profile(&self, repo: Option<&str>) -> Result<String> {
        self.write(|tx| {
            registered(tx, repo)?;
            let dropped = self.drop_pending(tx, repo)?;
            ensure!(dropped > 0, "no pending profile suggestion for {}", name(repo));
            Ok(format!("Withdrew the pending suggestion for {}.", name(repo)))
        })
    }

    /// Remove a profile's pending suggestion, telling the operator if they had seen it.
    fn drop_pending(&self, tx: &Transaction, repo: Option<&str>) -> Result<usize> {
        let sql = "DELETE FROM profile_suggestions WHERE repo IS ?1
                   RETURNING id, announcement IS NOT NULL";
        let mut query = tx.prepare(sql)?;
        let dropped = query
            .query_map([repo], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for &(id, announced) in &dropped {
            assert!(id > 0, "a dropped suggestion has an id");
            if announced {
                self.settle_profile_card(tx, id, None)?;
                let note = format!("Withdrew profile suggestion #{id} for {}.", name(repo));
                self.insert_chat(tx, "system", &note, true)?;
            }
        }
        if !dropped.is_empty() {
            profile_event(tx, repo)?;
        }
        Ok(dropped.len())
    }

    pub(crate) fn announce_profile_suggestions(&self, tx: &Transaction) -> Result<()> {
        let sql = "SELECT id, repo, base, text FROM profile_suggestions
                   WHERE announcement IS NULL ORDER BY id";
        let mut query = tx.prepare(sql)?;
        let drafts = query.query_map([], draft)?.collect::<rusqlite::Result<Vec<_>>>()?;
        for draft in drafts {
            self.announce_suggestion(tx, &draft)?;
        }
        Ok(())
    }

    fn announce_suggestion(&self, tx: &Transaction, draft: &Draft) -> Result<()> {
        let id = draft.id;
        let repo = draft.repo.as_deref();
        let note = format!("Profile suggestion #{id} for {} is in the Inbox.", name(repo));
        let announcement = self.insert_chat(tx, "system", &note, true)?;
        let updated = tx.execute(
            "UPDATE profile_suggestions SET announcement = ?2 WHERE id = ?1 AND announcement IS NULL",
            params![id, announcement.id],
        )?;
        assert_eq!(updated, 1, "announce a suggestion just once");
        self.raise_profile_cards(tx)?;
        profile_event(tx, repo)
    }

    pub fn resolve_profile(&self, id: i64, approve: bool) -> Result<()> {
        self.write(|tx| self.decide_profile(tx, id, approve))?;
        Ok(())
    }

    /// The merge authority a pending suggestion carries, in full.
    pub(crate) fn suggested_authority(&self, conn: &Connection, id: i64) -> Result<Option<String>> {
        let sql = "SELECT text FROM profile_suggestions WHERE id = ?1 AND repo IS NOT NULL";
        let text: Option<String> = conn.query_row(sql, [id], |row| row.get(0)).optional()?;
        Ok(text.as_deref().and_then(authority::granted))
    }

    /// Whether the profile is no longer what the suggestion was written for.
    pub(crate) fn suggested_profile_moved(&self, conn: &Connection, id: i64) -> Result<bool> {
        let sql = "SELECT id, repo, base, text FROM profile_suggestions WHERE id = ?1";
        let Some(Draft { repo, base, text, .. }) = conn.query_row(sql, [id], draft).optional()?
        else {
            return Ok(false);
        };
        let current = self.read_profile_file(repo.as_deref())?;
        Ok(current != base && current != text)
    }

    pub(crate) fn decide_profile(
        &self,
        tx: &Transaction,
        id: i64,
        approve: bool,
    ) -> Result<ChatMessage> {
        let sql = "SELECT id, repo, base, text FROM profile_suggestions
                   WHERE id = ?1 AND announcement IS NOT NULL";
        let Draft { repo, base, text, .. } = tx
            .query_row(sql, [id], draft)
            .optional()?
            .with_context(|| format!("no pending profile suggestion #{id}"))?;
        let repo = repo.as_deref();
        let note = if approve {
            registered(tx, repo)?;
            let current = self.read_profile_file(repo)?;
            ensure!(
                current == base || current == text,
                "{} changed since suggestion #{id}; review a new diff",
                name(repo)
            );
            if current != text {
                self.write_profile_file(repo, &text)?;
            }
            authority::approve(tx, repo, &text)?;
            format!("Updated {}.", name(repo))
        } else {
            format!("Rejected profile suggestion #{id} for {}.", name(repo))
        };
        let deleted = tx.execute("DELETE FROM profile_suggestions WHERE id = ?1", [id])?;
        assert_eq!(deleted, 1, "a decided suggestion is consumed once");
        self.settle_profile_card(tx, id, Some(approve))?;
        profile_event(tx, repo)?;
        self.insert_chat(tx, "system", &note, true)
    }

    fn save_profile(&self, tx: &Transaction, repo: Option<&str>, text: &str) -> Result<()> {
        profile_event(tx, repo)?;
        self.write_profile_file(repo, text)
    }
}

fn registered(conn: &Connection, repo: Option<&str>) -> Result<()> {
    if let Some(repo) = repo {
        let sql = "SELECT 1 FROM repos WHERE name = ?1";
        conn.query_row(sql, [repo], |_| Ok(()))
            .optional()?
            .with_context(|| format!("no repo named `{repo}`; see `aeon repos`"))?;
    }
    Ok(())
}

fn profile_event(tx: &Transaction, repo: Option<&str>) -> Result<()> {
    append_event(tx, "profile", None, json!({ "repo": repo }))
}

fn name(repo: Option<&str>) -> String {
    repo.map_or_else(|| "global profile".into(), |repo| format!("`{repo}` profile"))
}
