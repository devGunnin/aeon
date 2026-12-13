//! Operator Markdown and the approval flow shared by chat, CLI and the web app.

mod files;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::json;

use crate::model::ChatMessage;
use crate::store::{Store, append_event, setting};

pub(crate) use files::budget_note;
pub(crate) const MODE: &str = "profile_updates";

#[derive(Debug, Serialize)]
pub struct Suggestion {
    pub id: i64,
    pub repo: Option<String>,
    pub diff: String,
}

impl Store {
    pub fn profile(&self, repo: Option<&str>) -> Result<String> {
        self.read(|conn| {
            registered(conn, repo)?;
            self.read_profile_file(repo)
        })
    }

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
            if text != base {
                self.save_profile(tx, repo, &text)?;
            }
            Ok(())
        })
    }

    pub fn profile_suggestions(&self) -> Result<Vec<Suggestion>> {
        self.read(|conn| {
            let mut query =
                conn.prepare("SELECT id, repo, base, text FROM profile_suggestions ORDER BY id")?;
            let rows = query.query_map([], |row| {
                let (id, repo, base, text): (i64, Option<String>, String, String) =
                    (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
                let diff = files::diff(repo.as_deref(), &base, &text);
                Ok(Suggestion { id, repo, diff })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn suggest_profile(&self, repo: Option<&str>, text: &str) -> Result<String> {
        let text = self.redactor.redact(text);
        self.write(|tx| {
            registered(tx, repo)?;
            let base = self.read_profile_file(repo)?;
            if base == text {
                return Ok("Profile already up to date.".into());
            }
            if setting(tx, MODE)? == "auto" {
                self.save_profile(tx, repo, &text)?;
                let note = format!("Updated {}.", name(repo));
                self.insert_chat(tx, "system", &note, true)?;
                return Ok(note);
            }
            self.post_suggestion(tx, repo, &base, &text)
        })
    }

    fn post_suggestion(
        &self,
        tx: &Transaction,
        repo: Option<&str>,
        base: &str,
        text: &str,
    ) -> Result<String> {
        assert_ne!(base, text, "a suggestion needs a change");
        let sql = "INSERT INTO profile_suggestions (repo, base, text) VALUES (?1, ?2, ?3)";
        tx.execute(sql, params![repo, base, text])?;
        let id = tx.last_insert_rowid();
        assert!(id > 0, "the pending suggestion has an id");
        let diff = files::diff(repo, base, text);
        let note = format!(
            "Profile suggestion #{id} for {}\n\n{diff}\nReply yes if this is the only pending suggestion, or review it in Profile.",
            name(repo)
        );
        let announcement = self.insert_chat(tx, "system", &note, true)?;
        let updated = tx.execute(
            "UPDATE profile_suggestions SET announcement = ?2 WHERE id = ?1",
            params![id, announcement.id],
        )?;
        assert_eq!(updated, 1);
        profile_event(tx, repo)?;
        Ok(format!("Posted profile suggestion #{id} for approval."))
    }

    pub fn resolve_profile(&self, id: i64, approve: bool) -> Result<()> {
        self.write(|tx| self.decide_profile(tx, id, approve))?;
        Ok(())
    }

    fn decide_profile(&self, tx: &Transaction, id: i64, approve: bool) -> Result<ChatMessage> {
        let sql = "SELECT repo, base, text FROM profile_suggestions WHERE id = ?1";
        let (repo, base, text): (Option<String>, String, String) = tx
            .query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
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
            format!("Updated {}.", name(repo))
        } else {
            format!("Rejected profile suggestion #{id} for {}.", name(repo))
        };
        let deleted = tx.execute("DELETE FROM profile_suggestions WHERE id = ?1", [id])?;
        assert_eq!(deleted, 1, "a decided suggestion is consumed once");
        profile_event(tx, repo)?;
        self.insert_chat(tx, "system", &note, true)
    }

    /// Treat yes as approval just after the announcement of a sole pending suggestion.
    pub(crate) fn profile_chat(&self, text: &str) -> Result<Option<Vec<ChatMessage>>> {
        if !text.trim_end_matches(['.', '!']).eq_ignore_ascii_case("yes") {
            return Ok(None);
        }
        self.write(|tx| {
            let sql = "SELECT id FROM profile_suggestions
                         WHERE announcement > COALESCE((SELECT MAX(id) FROM chat WHERE role = 'operator'), 0)
                         AND (SELECT COUNT(*) FROM profile_suggestions) = 1";
            let id = tx.query_row(sql, [], |row| row.get(0)).optional()?;
            let Some(id) = id else { return Ok(None) };
            let said = self.insert_profile_reply(tx, text)?;
            let reply = self.decide_profile(tx, id, true)?;
            assert!(said.id < reply.id, "the reply follows the operator's approval");
            Ok(Some(vec![said, reply]))
        })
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
            .with_context(|| format!("no repo named `{repo}`; see `agora repos`"))?;
    }
    Ok(())
}

fn profile_event(tx: &Transaction, repo: Option<&str>) -> Result<()> {
    append_event(tx, "profile", None, json!({ "repo": repo }))
}

fn name(repo: Option<&str>) -> String {
    repo.map_or_else(|| "global profile".into(), |repo| format!("`{repo}` profile"))
}
