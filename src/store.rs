//! The one SQLite file: settings, repos, chat and the event log. Items and memory have
//! their own modules. The daemon and the `aeon` CLI both open it; WAL lets them share.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::engines;
use crate::model::{ChatImage, ChatMessage, Delivery, Event, Repo, TalkRequest};
use crate::origin::{self, AllowedOrigin};
use crate::redact::Redactor;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS bus_cursor (id INTEGER PRIMARY KEY, position INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS repos (
  name TEXT PRIMARY KEY, path TEXT NOT NULL, base TEXT NOT NULL, delivery TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS profile_suggestions (
  id INTEGER PRIMARY KEY AUTOINCREMENT, repo TEXT, base TEXT NOT NULL, text TEXT NOT NULL,
  announcement INTEGER);
CREATE TABLE IF NOT EXISTS merge_authority (repo TEXT PRIMARY KEY, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS repo_moves (repo TEXT PRIMARY KEY, last_item INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS items (
  id INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT UNIQUE,
  repo TEXT NOT NULL, title TEXT NOT NULL, brief TEXT NOT NULL,
  priority INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL, waiting TEXT,
  depends_on TEXT NOT NULL DEFAULT '[]', stack_on INTEGER, onto TEXT,
  engine TEXT NOT NULL, model TEXT NOT NULL, effort TEXT, heavy INTEGER NOT NULL DEFAULT 0,
  time_limit_secs INTEGER, spend_limit_usd REAL,
  branch TEXT, base_ref TEXT, start_sha TEXT, worktree TEXT, session TEXT, pid INTEGER,
  attempt INTEGER NOT NULL DEFAULT 0,
  commit_sha TEXT, pr_url TEXT, result TEXT, error TEXT,
  activity TEXT, tokens INTEGER NOT NULL DEFAULT 0, cost_usd REAL,
  created_at INTEGER NOT NULL, started_at INTEGER, finished_at INTEGER,
  cancel_requested INTEGER NOT NULL DEFAULT 0, merged_at INTEGER);
CREATE INDEX IF NOT EXISTS items_by_state ON items (state);
CREATE TABLE IF NOT EXISTS worker_follow_ups (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), message TEXT);
CREATE TABLE IF NOT EXISTS retry_messages (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), message TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS codex_session_usage (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), session TEXT NOT NULL, tokens INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS claude_session_usage (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), session TEXT NOT NULL,
  tokens INTEGER NOT NULL, cost_usd REAL, prior_cost_usd REAL);
CREATE TABLE IF NOT EXISTS claude_unreported_usage (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), session TEXT NOT NULL,
  tokens INTEGER NOT NULL, prior_tokens INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS running_usage (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), attempt INTEGER NOT NULL,
  tokens INTEGER NOT NULL, cost_usd REAL, session_tokens INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS clear_running_usage AFTER UPDATE OF state ON items
  WHEN OLD.state = 'running' AND NEW.state != 'running'
  BEGIN DELETE FROM running_usage WHERE item_id = NEW.id; END;
CREATE TABLE IF NOT EXISTS fresh_onto_retries (item_id INTEGER PRIMARY KEY REFERENCES items(id));
CREATE TABLE IF NOT EXISTS worktree_cleanup (
  item_id INTEGER PRIMARY KEY REFERENCES items(id), repo_path TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS shipped_pr_heads (url TEXT PRIMARY KEY, head TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS onto_commits (
  id INTEGER PRIMARY KEY REFERENCES items(id), onto_commit TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS onto_pull_requests (
  id INTEGER PRIMARY KEY REFERENCES items(id),
  target_number INTEGER NOT NULL, target_base TEXT NOT NULL, target_url TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS memories (
  id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL, created_at INTEGER NOT NULL,
  superseded_by INTEGER);
CREATE INDEX IF NOT EXISTS current_memories ON memories (id) WHERE superseded_by IS NULL;
CREATE TABLE IF NOT EXISTS directives (
  id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS chat (
  id INTEGER PRIMARY KEY AUTOINCREMENT, role TEXT NOT NULL, text TEXT NOT NULL,
  at INTEGER NOT NULL, delivered INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS chat_images (
  chat_id INTEGER PRIMARY KEY REFERENCES chat(id), images TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS pending_chat ON chat (id) WHERE delivered = 0;
CREATE INDEX IF NOT EXISTS pending_operator ON chat (id) WHERE delivered = 0 AND role = 'operator';
CREATE TABLE IF NOT EXISTS chat_turn (
  id INTEGER PRIMARY KEY CHECK (id = 1), last INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS chat_action (
  id INTEGER PRIMARY KEY CHECK (id = 1), last INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS chat_retry (
  id INTEGER PRIMARY KEY CHECK (id = 1), seen_through INTEGER NOT NULL,
  acted_through INTEGER NOT NULL, retry_at INTEGER NOT NULL, delay_secs INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, kind TEXT NOT NULL,
  item_id INTEGER, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS item_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT, item_id INTEGER NOT NULL, at INTEGER NOT NULL,
  kind TEXT NOT NULL, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS pending_warnings (
  item_id INTEGER NOT NULL REFERENCES items(id), log_id INTEGER PRIMARY KEY REFERENCES item_log(id));
CREATE INDEX IF NOT EXISTS item_log_by_item ON item_log (item_id, id);
CREATE INDEX IF NOT EXISTS item_notes ON item_log (item_id, id) WHERE kind = 'note';
CREATE TABLE IF NOT EXISTS subscription_usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, provider TEXT NOT NULL,
  report TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS subscription_usage_by_time ON subscription_usage (at);
CREATE TABLE IF NOT EXISTS orchestrator_spend (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, engine TEXT NOT NULL,
  tokens INTEGER NOT NULL, cost_usd REAL);
CREATE INDEX IF NOT EXISTS orchestrator_spend_by_time ON orchestrator_spend (at);
CREATE TABLE IF NOT EXISTS setup (
  id INTEGER PRIMARY KEY CHECK (id = 1), state TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS profile_restore (
  id INTEGER PRIMARY KEY CHECK (id = 1), at INTEGER NOT NULL, point TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS setup_spend (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, engine TEXT NOT NULL,
  tokens INTEGER NOT NULL, cost_usd REAL);
CREATE TABLE IF NOT EXISTS wakeups (
  id INTEGER PRIMARY KEY AUTOINCREMENT, note TEXT NOT NULL, due_at INTEGER NOT NULL,
  every_secs INTEGER, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS wakeups_by_due ON wakeups (due_at);
CREATE TABLE IF NOT EXISTS cards (
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'open',
  question TEXT NOT NULL, note TEXT, repo TEXT, item_id INTEGER, pr_url TEXT,
  suggestion_id INTEGER UNIQUE, commit_sha TEXT, seen TEXT, blocks TEXT,
  body TEXT, evidence TEXT, reach TEXT, revision INTEGER NOT NULL DEFAULT 0,
  saves INTEGER NOT NULL DEFAULT 0, moot TEXT,
  compose INTEGER NOT NULL DEFAULT 1, tries INTEGER NOT NULL DEFAULT 0, problem TEXT,
  resolution TEXT, settled_why TEXT, settled_after INTEGER, taken_back_by INTEGER,
  pr_end TEXT, session TEXT,
  model TEXT, runs INTEGER NOT NULL DEFAULT 0, tokens INTEGER NOT NULL DEFAULT 0, cost_usd REAL,
  created_at INTEGER NOT NULL, settled_at INTEGER);
CREATE INDEX IF NOT EXISTS open_cards ON cards (id) WHERE state = 'open';
CREATE INDEX IF NOT EXISTS settled_cards ON cards (settled_at, id) WHERE state != 'open';
CREATE INDEX IF NOT EXISTS merge_cards ON cards (item_id) WHERE kind = 'merge';
CREATE TABLE IF NOT EXISTS vision_proposals (
  card_id INTEGER PRIMARY KEY REFERENCES cards(id), repo TEXT NOT NULL, path TEXT NOT NULL,
  base INTEGER NOT NULL, text TEXT NOT NULL, restore INTEGER, author TEXT NOT NULL,
  rationale TEXT NOT NULL, tradeoffs TEXT NOT NULL, approved INTEGER,
  UNIQUE (repo, path, approved));
CREATE INDEX IF NOT EXISTS vision_history ON vision_proposals (repo, path, card_id);
CREATE TABLE IF NOT EXISTS card_messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT, card_id INTEGER NOT NULL REFERENCES cards(id),
  at INTEGER NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL, answered INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS card_talk ON card_messages (card_id, id);
CREATE INDEX IF NOT EXISTS card_questions ON card_messages (card_id) WHERE answered = 0;
CREATE TABLE IF NOT EXISTS card_answers (
  card_id INTEGER NOT NULL REFERENCES cards(id), item_id INTEGER NOT NULL REFERENCES items(id),
  step TEXT NOT NULL, PRIMARY KEY (card_id, item_id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS answers_by_item ON card_answers (item_id);
CREATE INDEX IF NOT EXISTS unread_answers ON card_answers (item_id)
  WHERE step IN ('waiting', 'sending', 'sent');
";

/// Settings with their defaults; `aeon config` lists and changes them.
pub const SETTINGS: &[(&str, &str, &str)] = &[
    ("max_agents", "2", "worker agents that may run at once"),
    ("max_load", "0", "1-minute load above which no further agent starts (0 = CPU count)"),
    ("orchestrator_engine", "claude-code", "claude-code, codex or agy"),
    ("orchestrator_model", "opus", "model of the orchestrator"),
    ("orchestrator_effort", "high", "effort of the orchestrator"),
    ("card_engine", "claude-code", "engine of the agent that writes and discusses inbox cards"),
    ("card_model", "haiku", "its model: a small one reads and summarizes well enough"),
    ("card_effort", "low", "its effort"),
    ("time_limit_secs", "0", "default runaway guard per item run (0 = none)"),
    ("max_session_turns", "40", "orchestrator turns before the harness starts a fresh session"),
    ("merge_method", "squash", "gh pr merge method: squash, merge or rebase"),
    ("calm", "off", "on = the orchestrator reports only outcomes, blockers and decisions"),
    ("profile_updates", "ask", "ask for approval or apply profile suggestions automatically"),
    ("signal_guard", "off", "on = agents on Linux cannot kill(-1) or use sudo; restart to apply"),
    (origin::SETTING, "", "comma-separated reverse proxy origins, read at startup"),
    (origin::ASSET_SETTING, "", "proxy origins for agent files, never an allow_origin"),
];

pub fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock is after 1970");
    elapsed.as_secs() as i64
}

/// Settings that name an engine and its model, which must fit together.
const ENGINE_AND_MODEL: [(&str, &str); 2] =
    [("orchestrator_engine", "orchestrator_model"), ("card_engine", "card_model")];

#[derive(Debug)]
pub(crate) struct SettingsWrite;

impl std::fmt::Display for SettingsWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("could not save settings")
    }
}

pub struct Store {
    conn: Mutex<Connection>,
    pub(crate) profile_dir: PathBuf,
    pub(crate) redactor: Redactor,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path)
            .with_context(|| format!("could not open the database {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // A home that was in use before guided setup existed already has its tables.
        let in_use: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'settings')",
            [],
            |row| row.get(0),
        )?;
        conn.execute_batch(SCHEMA).context("could not create the schema")?;
        crate::setup::remember_home(&conn, in_use)?;
        let profile_dir = path.parent().unwrap_or(Path::new("")).join("profile");
        Ok(Store { conn: Mutex::new(conn), profile_dir, redactor: Redactor::default() })
    }

    pub(crate) fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self.conn.lock().expect("store lock is never poisoned by a panic we survive");
        work(&conn)
    }

    /// Runs `work` in one write transaction: all of it lands, or none.
    pub(crate) fn write<T>(&self, work: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut conn =
            self.conn.lock().expect("store lock is never poisoned by a panic we survive");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = work(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    pub fn setting(&self, key: &str) -> Result<String> {
        self.read(|conn| setting(conn, key))
    }

    pub fn setting_number(&self, key: &str) -> Result<f64> {
        let text = self.setting(key)?;
        text.parse().with_context(|| format!("setting `{key}` is not a number: `{text}`"))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.set_settings(&[(key, value)])
    }

    /// Changes several settings together: every pair is checked first, then all land in
    /// one transaction or none does. An engine and model that cannot go together are
    /// refused, judged on the values the batch would leave.
    pub fn set_settings(&self, changes: &[(&str, &str)]) -> Result<()> {
        self.set_settings_from(changes, &[])
    }

    /// As [`Store::set_settings`], but only while each setting in `seen` still holds the
    /// value its caller read: one that changed since is named and nothing is written. The
    /// look and the write are one transaction, so no change can slip in between them.
    pub fn set_settings_from(&self, changes: &[(&str, &str)], seen: &[(&str, &str)]) -> Result<()> {
        for (key, _) in seen {
            ensure!(SETTINGS.iter().any(|(name, _, _)| name == key), "unknown setting `{key}`");
        }
        let stored = changes
            .iter()
            .map(|(key, value)| validate_setting(key, value))
            .collect::<Result<Vec<_>>>()?;
        let asked = |key: &str| {
            changes
                .iter()
                .zip(&stored)
                .rfind(|((name, _), _)| *name == key)
                .map(|(_, v)| v.as_str())
        };
        let refusal = self
            .write(|tx| {
                let mut moved = Vec::new();
                for (key, value) in seen {
                    let now = setting(tx, key)?;
                    if now != *value {
                        moved.push(format!("`{key}` is now `{now}`"));
                    }
                }
                if !moved.is_empty() {
                    let moved = moved.join(", ");
                    return Ok(Some(format!(
                        "the settings changed: {moved}; reload them before saving"
                    )));
                }
                let current = |key| match asked(key) {
                    Some(value) => Ok(value.to_owned()),
                    None => setting(tx, key),
                };
                for (engine, model) in ENGINE_AND_MODEL {
                    if asked(engine).is_none() && asked(model).is_none() {
                        continue;
                    }
                    let problem = engines::pair_problem(&current(engine)?, &current(model)?);
                    if problem.is_some() {
                        return Ok(problem);
                    }
                }
                let sql = "INSERT INTO settings (key, value) VALUES (?1, ?2)
                           ON CONFLICT(key) DO UPDATE SET value = excluded.value";
                for ((key, _), value) in changes.iter().zip(&stored) {
                    tx.execute(sql, [key, value.as_str()])?;
                    append_event(tx, "setting", None, json!({ "key": key, "value": value }))?;
                }
                // Verify before commit so a skipped write cannot leave a partial batch.
                for (&(key, _), value) in changes.iter().zip(&stored) {
                    ensure!(setting(tx, key)? == *value, "setting `{key}` did not stick");
                }
                Ok(None)
            })
            .context(SettingsWrite)?;
        match refusal {
            Some(problem) => bail!("{problem}"),
            None => Ok(()),
        }
    }

    pub fn calm(&self) -> Result<bool> {
        Ok(self.setting("calm")? == "on")
    }

    pub fn add_repo(&self, repo: &Repo) -> Result<()> {
        ensure!(!repo.name.is_empty() && !repo.base.is_empty(), "a repo needs a name and a base");
        // The name becomes a directory under the worktrees folder.
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        ensure!(
            repo.name.chars().all(plain) && !repo.name.starts_with('.'),
            "a repo name is made of letters, digits, `-`, `_` and `.`, and starts with none of `.`"
        );
        ensure!(Path::new(&repo.path).is_absolute(), "the repo path must be absolute");
        self.write(|tx| {
            let sql = "SELECT EXISTS(SELECT 1 FROM repos WHERE name = ?1 AND path <> ?2)";
            if tx.query_row(sql, [&repo.name, &repo.path], |row| row.get(0))? {
                self.void_merge_authority(tx, &repo.name)?;
            }
            let sql = "INSERT INTO repos (name, path, base, delivery) VALUES (?1, ?2, ?3, ?4)
                       ON CONFLICT(name) DO UPDATE SET path = excluded.path,
                         base = excluded.base, delivery = excluded.delivery";
            tx.execute(sql, params![repo.name, repo.path, repo.base, repo.delivery.as_str()])?;
            self.retire_vision_cards(tx, &repo.name, Some(&repo.path))?;
            append_event(tx, "repo", None, json!({ "what": "added", "repo": repo }))
        })
    }

    pub fn remove_repo(&self, name: &str) -> Result<bool> {
        self.write(|tx| {
            let removed = tx.execute("DELETE FROM repos WHERE name = ?1", [name])?;
            self.retire_vision_cards(tx, name, None)?;
            self.void_merge_authority(tx, name)?;
            append_event(tx, "repo", None, json!({ "what": "removed", "name": name }))?;
            Ok(removed == 1)
        })
    }

    pub fn repos(&self) -> Result<Vec<Repo>> {
        self.read(|conn| {
            let mut query =
                conn.prepare("SELECT name, path, base, delivery FROM repos ORDER BY name")?;
            let rows = query.query_map([], |row| {
                let delivery: String = row.get(3)?;
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, delivery))
            })?;
            let mut repos = Vec::new();
            for row in rows {
                let (name, path, base, delivery) = row?;
                let delivery = Delivery::parse(&delivery)
                    .with_context(|| format!("repo `{name}` has unknown delivery `{delivery}`"))?;
                repos.push(Repo { name, path, base, delivery });
            }
            Ok(repos)
        })
    }

    pub fn repo(&self, name: &str) -> Result<Repo> {
        let found = self.repos()?.into_iter().find(|repo| repo.name == name);
        found.with_context(|| format!("no repo named `{name}`; see `aeon repos`"))
    }

    /// Adds a chat message. Operator and event messages wait for the orchestrator unless
    /// `delivered` says the harness already dealt with them.
    pub fn post_chat(&self, role: &str, text: &str, delivered: bool) -> Result<ChatMessage> {
        ensure!(
            matches!(role, "operator" | "orchestrator" | "event" | "system"),
            "bad role {role}"
        );
        ensure!(!text.trim().is_empty(), "a chat message needs text");
        self.write(|tx| self.insert_chat(tx, role, text, delivered))
    }

    /// Adds an operator message with images already stored in Aeon's home. The images may be
    /// all it says.
    pub(crate) fn post_images(&self, text: &str, images: &[ChatImage]) -> Result<ChatMessage> {
        ensure!(!images.is_empty(), "a message with images needs one");
        self.write(|tx| self.insert_chat_record(tx, "operator", text, images, false))
    }

    /// Text nobody can guess, fit for a file name.
    pub(crate) fn random_name(&self) -> Result<String> {
        let sql = "SELECT lower(hex(randomblob(16)))";
        self.read(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
    }

    pub(crate) fn insert_chat(
        &self,
        tx: &Transaction,
        role: &str,
        text: &str,
        delivered: bool,
    ) -> Result<ChatMessage> {
        self.insert_chat_record(tx, role, text, &[], delivered)
    }

    fn insert_chat_record(
        &self,
        tx: &Transaction,
        role: &str,
        text: &str,
        images: &[ChatImage],
        delivered: bool,
    ) -> Result<ChatMessage> {
        let text = self.redactor.redact(text);
        let at = now();
        let sql = "INSERT INTO chat (role, text, at, delivered) VALUES (?1, ?2, ?3, ?4)";
        tx.execute(sql, params![role, text, at, delivered])?;
        let id = tx.last_insert_rowid();
        let mut images = images.to_vec();
        for image in &mut images {
            image.name = self.redactor.redact(&image.name);
        }
        if !images.is_empty() {
            let sql = "INSERT INTO chat_images (chat_id, images) VALUES (?1, ?2)";
            tx.execute(sql, params![id, serde_json::to_string(&images)?])?;
        }
        let message = ChatMessage { id, role: role.into(), text, at, images };
        append_event(tx, "chat", None, serde_json::to_value(&message)?)?;
        Ok(message)
    }

    pub(crate) fn chat_ready_for_turn(&self) -> Result<bool> {
        let sql = "SELECT EXISTS(SELECT 1 FROM chat
                   WHERE delivered = 0 AND role IN ('operator', 'event'))
                   AND COALESCE((SELECT (delay_secs > 0 AND retry_at <= ?1) OR EXISTS(SELECT 1 FROM chat
                     WHERE delivered = 0 AND id > chat_retry.seen_through
                       AND (role = 'operator' OR (delay_secs = 0 AND role = 'event')))
                     FROM chat_retry), 1)";
        self.read(|conn| Ok(conn.prepare_cached(sql)?.query_row([now()], |row| row.get(0))?))
    }

    pub(crate) fn chat_turn_cursors(&self) -> Result<(i64, Option<i64>)> {
        let sql = "SELECT COALESCE((SELECT acted_through FROM chat_retry), 0),
                          (SELECT last FROM chat_action)";
        self.read(|conn| Ok(conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?))
    }

    /// The queue CLI runs in a different process. New arrivals belong to the next turn.
    pub(crate) fn begin_chat_turn(&self, last: i64) -> Result<()> {
        assert!(last > 0, "chat IDs start at one");
        self.write(|tx| {
            let sql = "INSERT OR REPLACE INTO chat_turn (id, last) VALUES (1, ?1)";
            ensure!(tx.execute(sql, [last])? == 1, "could not record the chat turn");
            Ok(())
        })
    }

    /// What the operator asked for in this turn, typed in Chat or said to Talk.
    pub(crate) fn turn_requests(&self) -> Result<Vec<String>> {
        let sql = "SELECT role, text FROM chat WHERE delivered = 0
                   AND (role = 'operator' OR (role = 'event' AND text LIKE 'From Talk. %'))
                   AND id <= (SELECT last FROM chat_turn) ORDER BY id";
        self.read(|conn| {
            let mut query = conn.prepare(sql)?;
            let mut rows = query.query([])?;
            let mut requests = Vec::new();
            while let Some(row) = rows.next()? {
                let text: String = row.get(1)?;
                if row.get_ref(0)?.as_str()? == "operator" {
                    requests.push(text);
                } else {
                    requests.extend(TalkRequest::parse(&text).map(|talk| talk.transcript()));
                }
            }
            Ok(requests)
        })
    }

    /// A crash after a tool call must not trigger automatic replay of the same batch.
    pub(crate) fn mark_chat_action(&self, last: i64) -> Result<()> {
        assert!(last > 0);
        self.write(|tx| {
            let inserted = tx.execute("INSERT INTO chat_action VALUES (1, ?1)", [last])?;
            ensure!(inserted == 1, "could not record the active chat batch");
            Ok(())
        })
    }

    /// Leave events pending. Failed operator requests (2) are neither pending (0) nor history (1).
    pub(crate) fn defer_event_chat(&self, last: i64, acted: bool, why: &str) -> Result<()> {
        assert!(last > 0, "chat IDs start at one");
        self.write(|tx| {
            tx.execute("DELETE FROM chat_action", [])?;
            let operators = tx.execute(
                "UPDATE chat SET delivered = 2 WHERE delivered = 0 AND role = 'operator' AND id <= ?1",
                [last],
            )?;
            let previous: Option<i64> = tx
                .query_row("SELECT delay_secs FROM chat_retry", [], |row| row.get(0))
                .optional()?;
            // Zero disables timer retries. Only new inbox input can wake the batch.
            let delay = match previous {
                _ if acted => 0,
                None => 3,
                Some(..=0 | 300..) => 0,
                Some(seconds) => (seconds * 2).min(300),
            };
            let sql = "INSERT INTO chat_retry (id, seen_through, acted_through, retry_at, delay_secs)
                       VALUES (1, ?1, ?2, ?3, ?4) ON CONFLICT(id) DO UPDATE SET
                       seen_through = excluded.seen_through,
                       acted_through = MAX(acted_through, excluded.acted_through),
                       retry_at = excluded.retry_at, delay_secs = excluded.delay_secs";
            let acted_through = if acted { last } else { 0 };
            tx.execute(sql, params![last, acted_through, now() + delay, delay])?;
            if previous.is_none() || operators != 0 || (delay == 0 && previous != Some(0)) {
                let next = if delay == 0 {
                    "Retries paused until the next event or operator message."
                } else {
                    "Pending events will be retried automatically."
                };
                let mut notice = format!("The orchestrator could not answer ({why}). {next}");
                if acted {
                    notice.push_str(" Tools ran before the failure.");
                }
                if operators != 0 {
                    notice.push_str(" Please check existing work before resending your request.");
                }
                self.insert_chat(tx, "system", &notice, true)?;
            }
            self.announce_profile_suggestions(tx)
        })
    }

    /// Read a bounded prefix. A single oversized message goes alone, intact.
    pub fn undelivered_chat(&self) -> Result<Vec<ChatMessage>> {
        const BATCH_BYTES: usize = 64 * 1024;
        const BATCH_MESSAGES: usize = 128;
        let sql = "SELECT id, role, text, at, images FROM chat
                   LEFT JOIN chat_images ON chat_id = id
                   WHERE delivered = 0 AND role IN ('operator', 'event') ORDER BY id LIMIT ?1";
        self.read(|conn| {
            let mut query = conn.prepare(sql)?;
            let mut batch = Vec::new();
            let mut bytes = 0;
            for row in query.query_map([BATCH_MESSAGES as i64], chat_row)? {
                let message = row?;
                bytes += message.text.len();
                if bytes > BATCH_BYTES && !batch.is_empty() {
                    break;
                }
                batch.push(message);
            }
            assert!(batch.len() <= BATCH_MESSAGES);
            assert!(batch.windows(2).all(|pair| pair[0].id < pair[1].id));
            Ok(batch)
        })
    }

    /// Marks the inbox up to `up_to_id` as read and saves the answer to it, as one step:
    /// a message is never marked read without its answer.
    pub fn answer_chat(&self, up_to_id: i64, role: &str, answer: Option<&str>) -> Result<()> {
        assert!(matches!(role, "orchestrator" | "system"), "bad answering role {role}");
        self.write(|tx| {
            tx.execute(
                "UPDATE chat SET delivered = ?2 WHERE delivered = 0 AND id <= ?1",
                params![up_to_id, if role == "system" { 2 } else { 1 }],
            )?;
            tx.execute("DELETE FROM chat_action", [])?;
            tx.execute("DELETE FROM chat_retry", [])?;
            if let Some(text) = answer.filter(|text| !text.trim().is_empty()) {
                self.insert_chat(tx, role, text.trim(), true)?;
            }
            // Post approval requests last so a bare yes follows the diff.
            self.announce_profile_suggestions(tx)
        })
    }

    /// Messages after `after`, or the latest `limit` without a cursor, oldest first.
    pub fn chat(&self, after: Option<i64>, limit: i64) -> Result<Vec<ChatMessage>> {
        ensure!(limit > 0, "limit must be positive");
        self.read(|conn| match after {
            Some(after) => chat_rows(
                conn,
                "SELECT id, role, text, at, images FROM chat
                 LEFT JOIN chat_images ON chat_id = id WHERE id > ?1 ORDER BY id LIMIT ?2",
                &[after, limit],
            ),
            None => chat_rows(
                conn,
                "SELECT id, role, text, at, images FROM (
                     SELECT * FROM chat ORDER BY id DESC LIMIT ?1)
                 LEFT JOIN chat_images ON chat_id = id ORDER BY id",
                &[limit],
            ),
        })
    }

    /// The last `limit` lines the operator and the orchestrator exchanged, oldest first.
    /// Chat commands and messages the orchestrator has yet to read are left out.
    pub fn recent_conversation(&self, limit: i64) -> Result<Vec<ChatMessage>> {
        ensure!(limit > 0, "limit must be positive");
        let sql = "SELECT id, role, text, at, images FROM (
                     SELECT * FROM chat WHERE delivered = 1 AND text NOT LIKE '/%'
                       AND (role IN ('operator', 'orchestrator')
                         OR (role = 'event' AND text LIKE 'From Talk. %')) ORDER BY id DESC LIMIT ?1)
                   LEFT JOIN chat_images ON chat_id = id ORDER BY id";
        self.read(|conn| chat_rows(conn, sql, &[limit]))
    }

    /// What the operator said that can be about `item`, oldest first: the last message
    /// before queueing or the latest follow-up, unless a merge answered that one since, and all
    /// later ones. Nothing from before the event `after`.
    pub(crate) fn operator_words_about(&self, item: i64, after: i64) -> Result<Vec<String>> {
        assert!(item > 0, "item ids start at 1");
        // The events table orders chat, queueing and merges exactly; timestamps do not.
        // `command` marks a "yes" from when Aeon still took one in chat for a profile.
        let sql = "WITH born(id) AS (SELECT COALESCE(MAX(id), 0) FROM events
                                     WHERE kind = 'item' AND item_id = ?1
                                       AND json_extract(data, '$.what') IN ('queued', 'follow_up')),
                     said AS (SELECT id, json_extract(data, '$.text') AS text FROM events
                              WHERE kind = 'chat' AND json_extract(data, '$.role') = 'operator'
                                AND json_extract(data, '$.command') IS NOT TRUE
                                AND json_extract(data, '$.text') NOT LIKE '/%'),
                     origin(id) AS (SELECT COALESCE(MAX(said.id), 0) FROM said, born
                                    WHERE said.id < born.id),
                     answered(yes) AS (SELECT EXISTS (SELECT 1 FROM events, origin, born
                                       WHERE kind = 'merge' AND events.id > origin.id
                                         AND events.id < born.id))
                   SELECT said.text FROM said, origin, answered
                   WHERE said.id > ?2
                     AND (said.id > origin.id OR (said.id = origin.id AND NOT answered.yes))
                   ORDER BY said.id";
        self.read(|conn| {
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([item, after], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
        })
    }

    pub fn events(&self, after: i64, limit: i64) -> Result<Vec<Event>> {
        ensure!(limit > 0, "limit must be positive");
        self.read(|conn| {
            let sql = "SELECT id, at, kind, item_id, data FROM events WHERE id > ?1
                       ORDER BY id LIMIT ?2";
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([after, limit], |row| {
                let data: String = row.get(4)?;
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, data))
            })?;
            let mut events = Vec::new();
            for row in rows {
                let (id, at, kind, item_id, data) = row?;
                let data = serde_json::from_str(&data).context("event data is not JSON")?;
                events.push(Event { id, at, kind, item_id, data });
            }
            Ok(events)
        })
    }

    pub fn last_event_id(&self) -> Result<i64> {
        self.read(|conn| {
            Ok(conn.query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |row| row.get(0))?)
        })
    }

    pub fn log_event(&self, kind: &str, item_id: Option<i64>, data: Value) -> Result<()> {
        self.write(|tx| append_event(tx, kind, item_id, data))
    }
}

/// Longest model or effort name accepted; real ones are far shorter.
const MAX_CHOICE_LEN: usize = 128;

/// Mirrors what Tau refuses in a run spec, so a bad choice fails here and not on every turn.
fn check_choice(key: &str, value: &str) -> Result<()> {
    let reason = if value.starts_with('-') {
        "not start with `-`"
    } else if value.chars().any(char::is_control) {
        "have no control characters"
    } else if value.chars().count() > MAX_CHOICE_LEN {
        "be at most 128 characters"
    } else if matches!(key, "orchestrator_effort" | "card_effort")
        && !value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        "be a single word of letters, digits, `_` or `-`"
    } else {
        return Ok(());
    };
    bail!("setting `{key}` must {reason}")
}

/// Rejects an unknown key, or a value its setting cannot take. Returns the value to store.
pub(crate) fn validate_setting(key: &str, value: &str) -> Result<String> {
    ensure!(SETTINGS.iter().any(|(name, _, _)| *name == key), "unknown setting `{key}`");
    if matches!(key, origin::SETTING | origin::ASSET_SETTING) {
        AllowedOrigin::parse_list(value).with_context(|| format!("invalid {key} setting"))?;
    }
    let range = match key {
        "calm" | "signal_guard" if !matches!(value, "on" | "off") => Some("on or off"),
        "merge_method" if !matches!(value, "squash" | "merge" | "rebase") => {
            Some("squash, merge or rebase")
        }
        "orchestrator_engine" | "card_engine"
            if !matches!(value, "claude-code" | "codex" | "agy") =>
        {
            Some("claude-code, codex or agy")
        }
        "profile_updates" if !matches!(value, "ask" | "auto") => Some("ask or auto"),
        "orchestrator_model" | "orchestrator_effort" | "card_model" | "card_effort"
            if value.trim().is_empty() =>
        {
            Some("nonempty")
        }
        "max_agents" if value.parse::<usize>().is_err() => Some("a nonnegative integer"),
        "max_load" if !value.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.0) => {
            Some("a finite nonnegative number")
        }
        "time_limit_secs" if !value.parse::<i64>().is_ok_and(|n| n >= 0) => {
            Some("a nonnegative integer in seconds")
        }
        "max_session_turns" if !value.parse::<u32>().is_ok_and(|n| n > 0) => {
            Some("a positive integer up to 4294967295")
        }
        _ => None,
    };
    if let Some(range) = range {
        bail!("setting `{key}` must be {range}");
    }
    if matches!(key, "orchestrator_model" | "orchestrator_effort" | "card_model" | "card_effort") {
        let value = value.trim();
        check_choice(key, value)?;
        return Ok(value.to_owned());
    }
    Ok(value.to_owned())
}

pub(crate) fn setting(conn: &Connection, key: &str) -> Result<String> {
    let default = SETTINGS.iter().find(|(name, _, _)| *name == key);
    let Some((_, default, _)) = default else { bail!("unknown setting `{key}`") };
    let sql = "SELECT value FROM settings WHERE key = ?1";
    let stored: Option<String> = conn.query_row(sql, [key], |row| row.get(0)).optional()?;
    // Older homes used an empty effort to request the engine default.
    let stored = stored.filter(|v| key != "orchestrator_effort" || !v.trim().is_empty());
    Ok(stored.unwrap_or_else(|| default.to_string()))
}

pub(crate) fn append_event(
    tx: &Transaction,
    kind: &str,
    item_id: Option<i64>,
    data: Value,
) -> Result<()> {
    debug_assert!(!kind.is_empty(), "an event needs a kind");
    let sql = "INSERT INTO events (at, kind, item_id, data) VALUES (?1, ?2, ?3, ?4)";
    tx.execute(sql, params![now(), kind, item_id, data.to_string()])?;
    Ok(())
}

fn chat_rows(conn: &Connection, sql: &str, args: &[i64]) -> Result<Vec<ChatMessage>> {
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map(rusqlite::params_from_iter(args), chat_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn chat_row(row: &rusqlite::Row) -> rusqlite::Result<ChatMessage> {
    let images = match row.get::<_, Option<String>>(4)? {
        Some(images) => serde_json::from_str(&images).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(err))
        })?,
        None => Vec::new(),
    };
    let (id, role, text, at) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
    Ok(ChatMessage { id, role, text, at, images })
}
