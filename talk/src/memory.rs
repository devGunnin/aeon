//! Local, text-only dialogue memory. IDs identify a dialogue or a turn across restarts.
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result, anyhow, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub struct Memory {
    db: Mutex<Connection>,
}

const SCHEMA: &str = "
    PRAGMA foreign_keys = ON;
    BEGIN IMMEDIATE;
    CREATE TABLE IF NOT EXISTS dialogues (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        title TEXT,
        at INTEGER NOT NULL DEFAULT (unixepoch())
    );
    CREATE TABLE IF NOT EXISTS turns (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        dialogue INTEGER NOT NULL REFERENCES dialogues(id) ON DELETE CASCADE,
        role TEXT NOT NULL CHECK (role IN ('captain','talk','activity','note')),
        text TEXT NOT NULL,
        at INTEGER NOT NULL DEFAULT (unixepoch())
    );
    CREATE TABLE IF NOT EXISTS cancelled (
        turn INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE
    );
    CREATE TABLE IF NOT EXISTS unanswered (
        turn INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE
    );
    CREATE INDEX IF NOT EXISTS turns_by_dialogue ON turns(dialogue, id);
    CREATE TABLE IF NOT EXISTS keywords (
        dialogue INTEGER NOT NULL REFERENCES dialogues(id) ON DELETE CASCADE,
        term TEXT NOT NULL,
        hits INTEGER NOT NULL,
        PRIMARY KEY (dialogue, term)
    ) WITHOUT ROWID;
    CREATE VIRTUAL TABLE IF NOT EXISTS turn_fts USING fts5(
        text, content='turns', content_rowid='id'
    );
    CREATE TRIGGER IF NOT EXISTS turns_insert AFTER INSERT ON turns BEGIN
        INSERT INTO turn_fts(rowid,text) VALUES (new.id,new.text);
    END;
    CREATE TRIGGER IF NOT EXISTS turns_delete AFTER DELETE ON turns BEGIN
        INSERT INTO turn_fts(turn_fts,rowid,text) VALUES ('delete',old.id,old.text);
    END;
    COMMIT;
";

const STOP_WORDS: &str = "a about again all am an and any are as ask at be been but by can could \
    did do does for from had has have he hello her here him his how i if in into is it its just \
    know like me more my of ok okay on one or our out please remember said say she so some tell \
    than thanks that the their them then there these they this those to too us want was we well \
    were what when where which who why will with would yeah yes you your";

fn terms(text: &str, meaningful: bool, limit: usize) -> BTreeSet<String> {
    let mut terms = BTreeSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() || word.len() > 96 {
            continue;
        }
        let word = word.to_lowercase();
        if meaningful
            && (word.chars().count() < 2 || STOP_WORDS.split_whitespace().any(|w| w == word))
        {
            continue;
        }
        terms.insert(word);
        if terms.len() == limit {
            break;
        }
    }
    terms
}

fn fts_query(terms: BTreeSet<String>, join: &str) -> String {
    terms.into_iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(join)
}

impl Memory {
    pub fn open(home: &Path) -> Result<Self> {
        fs::create_dir_all(home).context("create Talk home")?;
        let path = home.join("memory.sqlite3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)
                .context("open private Talk memory file")?;
        }
        let db = Connection::open(path).context("open Talk memory")?;
        db.execute_batch(SCHEMA).context("initialize Talk memory")?;
        Ok(Self { db: Mutex::new(db) })
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| anyhow!("Talk memory lock poisoned"))
    }

    pub fn start(&self) -> Result<i64> {
        let db = self.db()?;
        db.execute("INSERT INTO dialogues DEFAULT VALUES", [])?;
        Ok(db.last_insert_rowid())
    }

    pub fn append(&self, dialogue: i64, role: &str, text: &str) -> Result<i64> {
        ensure!(matches!(role, "captain" | "talk" | "activity" | "note"), "unknown turn role");
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let id = Self::insert(&tx, dialogue, role, text)?;
        tx.commit()?;
        Ok(id)
    }

    /// New words wait for an answer. Until then only a question that names them shows
    /// them to the model, so words that are stopped, failed or abandoned stay out
    /// without anyone having to report it.
    pub fn hear(&self, dialogue: i64, text: &str) -> Result<i64> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let id = Self::insert(&tx, dialogue, "captain", text)?;
        tx.execute("INSERT INTO unanswered VALUES (?1)", [id])?;
        tx.commit()?;
        Ok(id)
    }

    /// The one place that decides which of the Captain's words the next question carries:
    /// the parts named here. Older words still waiting for an answer were left behind
    /// by a stop, a failure, a reload or another device, and are withheld for good.
    pub fn question(&self, dialogue: i64, parts: &[i64]) -> Result<String> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let last = *parts.last().context("Captain excerpt unavailable")?;
        let stale = tx
            .prepare_cached(
                "SELECT turn FROM unanswered JOIN turns ON id=turn WHERE dialogue=?1 AND id<?2",
            )?
            .query_map(params![dialogue, last], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let stale: Vec<i64> = stale.into_iter().filter(|id| !parts.contains(id)).collect();
        Self::cancel_in(&tx, dialogue, &stale)?;
        let words = parts
            .iter()
            .map(|id| Self::words_in(&tx, dialogue, *id))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(words.join(" "))
    }

    /// The request got its reply, read-out or dispatch, so later questions may see it.
    pub fn answered(&self, dialogue: i64, parts: &[i64]) -> Result<()> {
        let db = self.db()?;
        Self::answered_in(&db, dialogue, parts)
    }

    fn answered_in(tx: &Connection, dialogue: i64, parts: &[i64]) -> Result<()> {
        for turn in parts {
            tx.execute(
                "DELETE FROM unanswered WHERE turn=?2
                 AND turn IN (SELECT id FROM turns WHERE dialogue=?1)",
                params![dialogue, turn],
            )?;
        }
        Ok(())
    }

    pub fn reply(&self, dialogue: i64, parts: &[i64], note: Option<&str>, say: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        // Don't let a stop land between checking the request and saving its reply.
        for turn in parts {
            Self::words_in(&tx, dialogue, *turn)?;
        }
        Self::answered_in(&tx, dialogue, parts)?;
        if let Some(note) = note {
            Self::insert(&tx, dialogue, "note", note)?;
        }
        Self::insert(&tx, dialogue, "talk", say)?;
        tx.commit()?;
        Ok(())
    }

    fn insert(tx: &Connection, dialogue: i64, role: &str, text: &str) -> Result<i64> {
        tx.execute(
            "INSERT INTO turns(dialogue,role,text) VALUES (?1,?2,?3)",
            params![dialogue, role, text],
        )?;
        let id = tx.last_insert_rowid();
        let title: Option<String> = (role == "captain" && !text.trim().is_empty())
            .then(|| text.trim().chars().take(80).collect());
        tx.execute(
            "UPDATE dialogues SET title=coalesce(title,?2), at=(SELECT at FROM turns WHERE id=?3)
             WHERE id=?1",
            params![dialogue, title, id],
        )?;
        if role != "activity" {
            let mut insert = tx.prepare_cached(
                "INSERT INTO keywords(dialogue,term,hits) VALUES (?1,?2,1)
                 ON CONFLICT(dialogue,term) DO UPDATE SET hits=hits+1",
            )?;
            for term in terms(text, true, 64) {
                insert.execute(params![dialogue, term])?;
            }
        }
        Ok(id)
    }

    /// Keep stopped or missed speech in the library, but never show it to the model again.
    /// Replies, notes and searches it caused repeat its words, so they go too. Receipts stay.
    pub fn cancel(&self, dialogue: i64, turns: &[i64]) -> Result<()> {
        if turns.is_empty() {
            return Ok(());
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        Self::cancel_in(&tx, dialogue, turns)?;
        tx.commit()?;
        Ok(())
    }

    fn cancel_in(tx: &Connection, dialogue: i64, turns: &[i64]) -> Result<()> {
        let mut added = 0;
        for turn in turns {
            let new = tx.execute(
                "INSERT OR IGNORE INTO cancelled
                 SELECT id FROM turns WHERE dialogue=?1 AND id=?2 AND role='captain'",
                params![dialogue, turn],
            )?;
            tx.execute("DELETE FROM unanswered WHERE turn=?1", [turn])?;
            if new > 0 {
                tx.execute(
                    "INSERT OR IGNORE INTO cancelled
                     SELECT id FROM turns WHERE dialogue=?1 AND id>?2
                        AND (role IN ('talk','note') OR text LIKE 'recall · %')
                        AND id < coalesce((SELECT min(id) FROM turns
                            WHERE dialogue=?1 AND id>?2 AND role='captain'), 9e18)",
                    params![dialogue, turn],
                )?;
            }
            added += new;
        }
        if added > 0 {
            // The title is the first request, and recall shows it to the model.
            tx.execute(
                "UPDATE dialogues SET title=(SELECT substr(trim(text),1,80) FROM turns
                    WHERE dialogue=?1 AND role='captain' AND id NOT IN (SELECT turn FROM cancelled)
                    ORDER BY id LIMIT 1) WHERE id=?1",
                [dialogue],
            )?;
        }
        Ok(())
    }

    /// Return the exact Captain turn. A missing, foreign, cancelled or non-Captain ID is an error.
    pub fn words(&self, dialogue: i64, id: i64) -> Result<String> {
        Self::words_in(&*self.db()?, dialogue, id)
    }

    fn words_in(db: &Connection, dialogue: i64, id: i64) -> Result<String> {
        db.query_row(
            "SELECT text FROM turns WHERE dialogue=?1 AND id=?2 AND role='captain'
             AND id NOT IN (SELECT turn FROM cancelled)",
            params![dialogue, id],
            |r| r.get(0),
        )
        .context("Captain excerpt unavailable")
    }

    /// When the Captain last spoke in an earlier conversation.
    pub fn last_talked(&self, dialogue: i64) -> Result<Option<i64>> {
        Ok(self.db()?.query_row(
            "SELECT max(at) FROM turns WHERE role='captain' AND dialogue<>?1",
            [dialogue],
            |r| r.get(0),
        )?)
    }

    /// A long run of tool calls must not push agreed points out of recent history.
    pub fn summary(&self, dialogue: i64) -> Result<Option<String>> {
        Ok(self
            .db()?
            .query_row(
                "SELECT text FROM turns WHERE dialogue=?1 AND role='note'
                 AND id NOT IN (SELECT turn FROM cancelled) ORDER BY id DESC LIMIT 1",
                [dialogue],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Everything saved, for the library.
    pub fn history(&self, dialogue: i64, limit: usize) -> Result<Vec<Value>> {
        self.turns(dialogue, limit, false)
    }

    /// What the model may see. Working notes go to it separately.
    pub fn recent(&self, dialogue: i64, limit: usize) -> Result<Vec<Value>> {
        self.turns(dialogue, limit, true)
    }

    fn turns(&self, dialogue: i64, limit: usize, recent: bool) -> Result<Vec<Value>> {
        let db = self.db()?;
        // Limit the same window as the library before skipping notes and stops.
        // Otherwise each skipped note adds an older turn to the prompt.
        let mut stmt = db.prepare_cached(
            "SELECT id,role,text,at, CASE WHEN ?3 THEN
                role='note' OR id IN (SELECT turn FROM cancelled) ELSE 0 END
             FROM turns WHERE dialogue=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let mut rows =
            stmt.query(params![dialogue, i64::try_from(limit).unwrap_or(i64::MAX), recent])?;
        let mut turns = Vec::new();
        while let Some(r) = rows.next()? {
            if !r.get::<_, bool>(4)? {
                turns.push(json!({"id":r.get::<_, i64>(0)?, "role":r.get::<_, String>(1)?,
                      "text":r.get::<_, String>(2)?, "at":r.get::<_, i64>(3)?}));
            }
        }
        turns.reverse();
        Ok(turns)
    }

    pub fn list(&self, query: &str) -> Result<Vec<Value>> {
        let filter = fts_query(terms(query, false, 16), " AND ");
        if !query.trim().is_empty() && filter.is_empty() {
            return Ok(Vec::new());
        }
        let mut sql = String::from(
            "SELECT d.id,coalesce(d.title,'Untitled dialogue'),d.at,
                (SELECT json_group_array(term) FROM
                    (SELECT term FROM keywords WHERE dialogue=d.id ORDER BY hits DESC,term LIMIT 8))
             FROM dialogues d",
        );
        let mut args = Vec::new();
        if !filter.is_empty() {
            sql.push_str(
                " WHERE d.id IN (SELECT t.dialogue FROM turn_fts
                JOIN turns t ON t.id=turn_fts.rowid WHERE turn_fts MATCH ?1)",
            );
            args.push(filter);
        }
        sql.push_str(" ORDER BY d.at DESC,d.id DESC");
        let db = self.db()?;
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let keywords: Vec<String> = serde_json::from_str(&row.get::<_, String>(3)?)?;
            result.push(json!({"id":row.get::<_, i64>(0)?, "title":row.get::<_, String>(1)?,
                               "keywords":keywords, "at":row.get::<_, i64>(2)?}));
        }
        Ok(result)
    }

    /// At most three prior-dialogue excerpts, one per source. Keep enough provenance
    /// to open the matching turn or fetch its verbatim Captain words.
    pub fn recall(&self, dialogue: i64, query: &str) -> Result<Vec<Value>> {
        let filter = fts_query(terms(query, true, 8), " OR ");
        if filter.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT t.dialogue,t.id,t.role,substr(snippet(turn_fts,0,'','','…',24),1,320),
                    t.at,coalesce(d.title,'Untitled dialogue')
             FROM turn_fts JOIN turns t ON t.id=turn_fts.rowid
             JOIN dialogues d ON d.id=t.dialogue
             WHERE turn_fts MATCH ?1 AND t.dialogue<>?2 AND t.role<>'activity'
                AND t.id NOT IN (SELECT turn FROM cancelled UNION SELECT turn FROM unanswered)
             ORDER BY rank LIMIT 48",
        )?;
        let mut rows = stmt.query(params![filter, dialogue])?;
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let source: i64 = row.get(0)?;
            if seen.insert(source) {
                result.push(json!({"dialogue":source, "id":row.get::<_, i64>(1)?,
                    "role":row.get::<_, String>(2)?, "text":row.get::<_, String>(3)?,
                    "at":row.get::<_, i64>(4)?, "title":row.get::<_, String>(5)?}));
                if result.len() == 3 {
                    break;
                }
            }
        }
        Ok(result)
    }

    pub fn forget(&self, dialogue: i64) -> Result<()> {
        self.db()?.execute("DELETE FROM dialogues WHERE id=?1", [dialogue])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Home(PathBuf);

    impl Home {
        fn new() -> Result<Self> {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "talk-memory-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exact_words_and_latest_history_survive_reopen() -> Result<()> {
        fn shared<T: Send + Sync>() {}
        shared::<Memory>();
        let home = Home::new()?;
        let db = Memory::open(&home.0)?;
        let d = db.start()?;
        let other = db.start()?;
        let original = "  Café\nwith AVERY!  ";
        let excerpt = db.append(d, "captain", original)?;
        let reply = db.append(d, "talk", "Acknowledged.")?;
        let action = db.append(d, "activity", "Opened the notebook.")?;
        let note = db.append(d, "note", "Checked.")?;
        assert!(db.append(d, "system", "discard me").is_err());
        assert!(db.append(-1, "captain", "discard me").is_err());
        drop(db);
        let db = Memory::open(&home.0)?;
        assert_eq!(db.words(d, excerpt)?, original);
        for id in [reply, action, note] {
            assert!(db.words(d, id).is_err());
        }
        assert!(db.words(other, excerpt).is_err());
        assert!(db.history(d, 0)?.is_empty());
        assert_eq!(db.summary(d)?.as_deref(), Some("Checked."));
        assert!(db.recall(other, "notebook")?.is_empty());
        assert_eq!(db.history(d, usize::MAX)?.len(), 4);
        let latest = db.history(d, 2)?;
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0]["id"], action);
        assert_eq!(latest[1]["id"], note);
        assert_eq!(latest[1]["role"], "note");
        assert_eq!(latest[1]["text"], "Checked.");
        assert!(latest[1]["at"].as_i64().unwrap() > 0);
        Ok(())
    }

    #[test]
    fn cancelled_speech_stays_out_after_reopening_and_in_recall() -> Result<()> {
        let home = Home::new()?;
        let db = Memory::open(&home.0)?;
        let (d, other) = (db.start()?, db.start()?);
        let stopped = db.append(d, "captain", "Delete the quartz branch")?;
        let receipt = db.append(d, "activity", "send · quartz · Queued")?;
        db.append(d, "activity", "recall · 2 matches for quartz")?;
        db.append(d, "note", "Wants quartz deleted")?;
        db.append(d, "talk", "Shall I delete quartz?")?;
        db.cancel(other, &[stopped])?;
        assert_eq!(db.words(d, stopped)?, "Delete the quartz branch");
        db.cancel(d, &[stopped, receipt])?;
        let kept = db.append(d, "captain", "What is running?")?;
        let answer = db.append(d, "talk", "One marble item.")?;
        // A repeated cancellation must not reach later replies.
        db.cancel(d, &[stopped])?;
        drop(db);
        let db = Memory::open(&home.0)?;
        let recent = db.recent(d, 60)?;
        let ids: Vec<_> = recent.iter().map(|row| row["id"].as_i64().unwrap()).collect();
        assert_eq!(ids, [receipt, kept, answer]);
        assert!(db.words(d, stopped).is_err());
        assert_eq!(db.summary(d)?, None);
        assert!(db.reply(d, &[stopped], Some("quartz"), "quartz").is_err());
        assert_eq!(db.recent(d, 3)?.len(), 2);
        assert!(db.recall(other, "quartz")?.is_empty());
        assert_eq!(db.recall(other, "marble")?[0]["title"], "What is running?");
        assert_eq!(db.history(d, usize::MAX)?.len(), 7);
        assert_eq!(db.list("quartz")?.len(), 1);
        assert_eq!(db.words(d, kept)?, "What is running?");
        db.forget(d)?;
        let left: i64 = db.db()?.query_row("SELECT count(*) FROM cancelled", [], |r| r.get(0))?;
        assert_eq!(left, 0);
        Ok(())
    }

    #[test]
    fn the_next_question_carries_answered_requests_and_its_own_parts_only() -> Result<()> {
        let home = Home::new()?;
        let db = Memory::open(&home.0)?;
        let (d, other) = (db.start()?, db.start()?);
        let before = db.append(d, "captain", "Saved before this rule")?;
        let asked = db.hear(d, "What is running?")?;
        assert_eq!(db.question(d, &[asked])?, "What is running?");
        db.reply(d, &[asked], None, "One marble item.")?;
        // Nobody reports these: a stop, a failure, a reload, an upload that lands late.
        let stopped = db.hear(d, "Delete the quartz branch")?;
        let search = db.append(d, "activity", "recall · 2 matches for quartz")?;
        let late = db.hear(d, "The quartz one, now")?;
        let sent = db.hear(d, "Send the garnet plan")?;
        db.answered(other, &[sent])?;
        assert!(db.recall(other, "garnet")?.is_empty());
        db.answered(d, &[sent])?;
        assert_eq!(db.recall(other, "garnet")?.len(), 1);
        assert!(db.recall(other, "quartz")?.is_empty());
        // Speaking over Talk joins, and words still arriving are left for their own question.
        let first = db.hear(d, "And the opal one")?;
        let second = db.hear(d, "too")?;
        let arriving = db.hear(d, "Wait")?;
        assert_eq!(db.question(d, &[first, second])?, "And the opal one too");
        drop(db);
        let db = Memory::open(&home.0)?;
        let seen: Vec<_> =
            db.recent(d, 60)?.iter().map(|row| row["id"].as_i64().unwrap()).collect();
        assert_eq!(seen, [before, asked, asked + 1, sent, first, second, arriving]);
        assert!(!seen.contains(&search));
        for id in [stopped, late] {
            assert!(db.words(d, id).is_err());
        }
        assert!(db.reply(d, &[stopped, first], None, "No.").is_err());
        assert_eq!(db.history(d, usize::MAX)?.len(), 10);
        db.reply(d, &[first, second], None, "Both.")?;
        assert_eq!(db.question(d, &[arriving])?, "Wait");
        assert_eq!(db.words(d, first)?, "And the opal one");
        let waiting: i64 =
            db.db()?.query_row("SELECT count(*) FROM unanswered", [], |r| r.get(0))?;
        assert_eq!(waiting, 1);
        Ok(())
    }

    #[test]
    fn search_keywords_and_forget() -> Result<()> {
        let home = Home::new()?;
        let db = Memory::open(&home.0)?;
        let old = db.start()?;
        let current = db.start()?;
        db.append(old, "note", "Quartz Ágata")?;
        db.append(old, "captain", "The quartz prism")?;
        db.append(old, "talk", "Quartz quartz quartz")?;
        let found = db.list("QUARTZ \"prism\"")?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], old);
        assert_eq!(found[0]["title"], "The quartz prism");
        assert_eq!(found[0]["keywords"], json!(["quartz", "prism", "ágata"]));
        assert!(found[0]["at"].is_i64());
        assert_eq!(db.list("agata")?.len(), 1);
        assert!(db.list("(*:")?.is_empty());
        assert_eq!(db.list("")?.len(), 2);
        assert_eq!(db.recall(current, "quartz")?.len(), 1);
        db.forget(old)?;
        db.forget(old)?;
        assert!(db.history(old, 100)?.is_empty());
        assert!(db.list("quartz")?.is_empty());
        assert!(db.recall(current, "quartz")?.is_empty());
        assert_eq!(db.list("")?[0]["id"], current);
        let conn = db.db()?;
        let keywords: i64 = conn.query_row("SELECT count(*) FROM keywords", [], |r| r.get(0))?;
        assert_eq!(keywords, 0);
        conn.execute("INSERT INTO turn_fts(turn_fts,rank) VALUES ('integrity-check',1)", [])?;
        Ok(())
    }

    #[test]
    fn recall_is_relevant_distinct_and_bounded() -> Result<()> {
        let home = Home::new()?;
        let db = Memory::open(&home.0)?;
        let current = db.start()?;
        db.append(current, "captain", "Quartz")?;
        let unrelated = db.start()?;
        db.append(unrelated, "note", "Limestone")?;
        for _ in 0..5 {
            let d = db.start()?;
            let long = format!("Quartz {} marble", "界".repeat(900));
            db.append(d, "talk", &long)?;
            db.append(d, "captain", &long)?;
        }
        let recalled = db.recall(current, "Can you remember QUARTZ?")?;
        let mut sources = BTreeSet::new();
        assert_eq!(recalled.len(), 3);
        for hit in recalled {
            let source = hit["dialogue"].as_i64().unwrap();
            assert!(source != current && source != unrelated && sources.insert(source));
            let snippet = hit["text"].as_str().unwrap();
            assert!(snippet.contains("Quartz") && snippet.chars().count() <= 320);
        }
        assert!(db.recall(current, "Can you remember?")?.is_empty());
        assert!(db.recall(current, "quartzite")?.is_empty());
        Ok(())
    }
}
