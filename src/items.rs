//! Queue items in the store: every state change is one transaction that also appends
//! the event and, for news the orchestrator must hear, its inbox message.

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde_json::json;

use crate::model::{Item, ItemState, NewItem, PullRequestTarget};
use crate::store::{Store, append_event, now};
use crate::usage::{SessionUsage, Usage};

const RESULT_CHARS: usize = 8000;
pub(crate) const RETRY_NOTE: &str = "its worktree and session are kept for a retry";

/// How a finished run of an item ended.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub commit_sha: Option<String>,
    pub pr_url: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
}

pub(crate) struct FollowUp {
    pub message: Option<String>,
}

/// What a running agent last reported.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub activity: Option<String>,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub session: Option<String>,
    pub pid: Option<i64>,
}

fn save_session_usage(
    tx: &Transaction,
    item: &Item,
    session: &str,
    own: SessionUsage,
    prior: SessionUsage,
) -> Result<()> {
    let (now, before) = (own.counted, prior.counted);
    ensure!(now.tokens >= before.tokens && before.tokens >= 0, "session token count decreased");
    // The cost itself may drop: Claude's counter can restart on a resume.
    ensure!(now.cost_usd.is_some() || before.cost_usd.is_none(), "session cost disappeared");
    // Codex and agy report every token of a run, so one session counter is enough.
    if matches!(item.engine.as_str(), "codex" | "agy") {
        ensure!(
            own.unreported == 0 && prior.unreported == 0,
            "{} reports every token",
            item.engine
        );
        let sql = "INSERT OR REPLACE INTO codex_session_usage (item_id, session, tokens)
                   VALUES (?1, ?2, ?3)";
        tx.execute(sql, params![item.id, session, now.tokens])?;
    } else {
        // Crash recovery needs the session from before any live snapshot of this attempt.
        let sql = "INSERT OR REPLACE INTO claude_session_usage
                   (item_id, session, tokens, cost_usd, prior_cost_usd)
                   VALUES (?1, ?2, ?3, ?4, ?5)";
        tx.execute(sql, params![item.id, session, now.tokens, now.cost_usd, before.cost_usd])?;
        let sql = "INSERT OR REPLACE INTO claude_unreported_usage
                   (item_id, session, tokens, prior_tokens) VALUES (?1, ?2, ?3, ?4)";
        tx.execute(sql, params![item.id, session, own.unreported, prior.unreported])?;
    }
    Ok(())
}

fn validate_item(new: &NewItem) -> Result<()> {
    ensure!(!new.title.trim().is_empty(), "an item needs a title");
    ensure!(!new.brief.trim().is_empty(), "an item needs a brief");
    let onto = new.onto.is_some() || new.onto_commit.is_some();
    ensure!(new.stack_on.is_none() || !onto, "use --stack or --onto, not both");
    if let Some(sha) = &new.onto_commit {
        ensure!(new.onto.is_none() && new.onto_pr.is_none(), "a commit target uses its own branch");
        ensure!(
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid commit ID `{sha}`"
        );
    }
    ensure!(new.time_limit_secs.is_none_or(|s| s >= 0), "--time-limit must be nonnegative");
    ensure!(
        new.spend_limit_usd.is_none_or(|usd| usd.is_finite() && usd >= 0.0),
        "--spend-limit must be finite and nonnegative"
    );
    let engine = &new.engine;
    ensure!(
        matches!(engine.as_str(), "claude-code" | "codex" | "agy"),
        "unknown engine `{engine}`"
    );
    ensure!(!new.model.trim().is_empty(), "--model is required");
    ensure!(!new.effort.trim().is_empty(), "--effort is required");
    Ok(())
}

impl Store {
    /// Queues an item; a known idempotency key returns the item queued before (`false`).
    pub fn queue_item(&self, new: &NewItem) -> Result<(Item, bool)> {
        validate_item(new)?;
        let repo = self.repo(&new.repo)?;
        let default_limit = self.setting_number("time_limit_secs")? as i64;
        let time_limit = new.time_limit_secs.or(Some(default_limit)).filter(|secs| *secs > 0);
        let key = new.key.as_deref();
        let plain = key.is_none_or(|key| self.redactor.redact(key) == key);
        ensure!(plain, "an idempotency key must not look like a credential: pick a plain one");
        self.write(|tx| {
            if let Some(existing) = find_by_key(tx, key)? {
                return Ok((existing, false));
            }
            let depends_on = queue_dependencies(tx, new)?;
            let sql = "INSERT INTO items (key, repo, title, brief, priority, state, depends_on,
                         stack_on, onto, engine, model, effort, heavy, time_limit_secs,
                         spend_limit_usd, created_at)
                       VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                         ?14, ?15)";
            tx.execute(
                sql,
                params![
                    key,
                    repo.name,
                    self.redactor.redact(new.title.trim()),
                    self.redactor.redact(&new.brief),
                    new.priority,
                    serde_json::to_string(&depends_on)?,
                    new.stack_on,
                    // Older daemons read a commit here as a missing branch and fail the item.
                    new.onto.as_deref().or(new.onto_commit.as_deref()),
                    new.engine,
                    new.model,
                    new.effort,
                    new.heavy,
                    time_limit,
                    new.spend_limit_usd,
                    now()
                ],
            )?;
            let id = tx.last_insert_rowid();
            if let Some(sha) = &new.onto_commit {
                tx.execute(
                    "INSERT INTO onto_commits (id, onto_commit) VALUES (?1, ?2)",
                    params![id, sha],
                )?;
            }
            if let Some(pr) = &new.onto_pr {
                insert_pr_target(tx, id, new.onto.as_deref(), pr)?;
            }
            Ok((item_event(tx, id, "queued")?, true))
        })
    }

    pub fn item(&self, id: i64) -> Result<Item> {
        self.find_item(id)?.with_context(|| format!("no item #{id}"))
    }

    pub(crate) fn find_item(&self, id: i64) -> Result<Option<Item>> {
        self.read(|conn| load(conn, id))
    }

    pub(crate) fn item_repo(&self, id: i64) -> Result<Option<String>> {
        self.read(|conn| {
            let sql = "SELECT repo FROM items WHERE id = ?1";
            Ok(conn.query_row(sql, [id], |row| row.get(0)).optional()?)
        })
    }

    pub(crate) fn reserves_generated_branch(&self, repo: &str, branch: &str) -> Result<bool> {
        let Some((number, _)) = branch.strip_prefix("aeon/").and_then(|s| s.split_once('-')) else {
            return Ok(false);
        };
        let Ok(id) = number.parse::<i64>() else { return Ok(false) };
        self.read(|conn| {
            let sql = "SELECT title FROM items WHERE id = ?1 AND repo = ?2
                       AND (onto IS NULL OR id IN (SELECT id FROM onto_commits))
                       AND state IN ('queued', 'blocked', 'running', 'shipping')";
            let title: Option<String> =
                conn.query_row(sql, params![id, repo], |row| row.get(0)).optional()?;
            Ok(title.is_some_and(|title| crate::worker::default_branch(id, &title) == branch))
        })
    }

    pub(crate) fn item_by_key(&self, key: Option<&str>) -> Result<Option<Item>> {
        self.read(|conn| find_by_key(conn, key))
    }

    /// Open items only, or every item; in queue order.
    pub fn items(&self, include_settled: bool) -> Result<Vec<Item>> {
        let filter = if include_settled {
            ""
        } else {
            "WHERE state IN ('queued', 'blocked', 'running', 'shipping')"
        };
        self.ordered_items(filter)
    }

    pub(crate) fn active_items(&self) -> Result<Vec<Item>> {
        self.ordered_items("WHERE state IN ('running', 'shipping')")
    }

    fn ordered_items(&self, filter: &str) -> Result<Vec<Item>> {
        self.read(|conn| {
            let sql = format!(
                "SELECT * FROM items LEFT JOIN onto_pull_requests USING (id)
                 LEFT JOIN onto_commits USING (id) {filter} ORDER BY priority DESC, id"
            );
            let mut query = conn.prepare_cached(&sql)?;
            let rows = query.query_map([], |row| Ok(from_row(row)))?;
            rows.map(|row| row?).collect()
        })
    }

    /// Sets why a queued item waits. Call it when the reason changed: each call that
    /// finds the item queued tells the live stream, so every view shows the new reason.
    pub fn set_waiting(&self, id: i64, reason: &str) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE items SET waiting = ?2 WHERE id = ?1 AND state = 'queued'";
            if tx.execute(sql, params![id, reason])? == 1 {
                item_event(tx, id, "waiting")?;
            }
            Ok(())
        })
    }

    /// Claims a queued item for a run. False when it is no longer queued.
    pub fn start_item(&self, id: i64) -> Result<bool> {
        self.write(|tx| {
            let sql = "UPDATE items SET state = 'running', waiting = NULL,
                         activity = 'preparing the worktree', attempt = attempt + 1,
                         started_at = ?2, finished_at = NULL, cancel_requested = 0, pid = NULL
                       WHERE id = ?1 AND state = 'queued'";
            if tx.execute(sql, params![id, now()])? == 0 {
                return Ok(false);
            }
            item_event(tx, id, "started")?;
            Ok(true)
        })
    }

    /// Records the workspace and accepts a pending fresh retry in the same transaction.
    pub fn set_workspace(
        &self,
        id: i64,
        branch: &str,
        base: &str,
        sha: &str,
        dir: &str,
    ) -> Result<()> {
        ensure!(sha.len() >= 7, "start commit `{sha}` is not a commit id");
        self.write(|tx| {
            let fresh = tx.execute("DELETE FROM fresh_onto_retries WHERE item_id = ?1", [id])? == 1;
            let sql = "UPDATE items SET branch = ?2, base_ref = ?3, start_sha = ?4, worktree = ?5,
                         session = CASE WHEN ?6 THEN NULL ELSE session END,
                         error = CASE WHEN ?6 THEN NULL ELSE error END
                       WHERE id = ?1";
            let changed = tx.execute(sql, params![id, branch, base, sha, dir, fresh])?;
            ensure!(changed == 1, "no item #{id}");
            Ok(())
        })
    }

    /// Once the old tree is gone, even a failed checkout can move the branch.
    pub(crate) fn begin_branch_reset(&self, item: &Item) -> Result<()> {
        assert!(item.onto.is_none() && item.branch.is_some());
        self.write(|tx| {
            let sql = "UPDATE items SET session = NULL, base_ref = NULL, start_sha = NULL,
                         worktree = NULL, error = NULL
                       WHERE id = ?1 AND state = 'running' AND attempt = ?2 AND branch = ?3";
            let changed = tx.execute(sql, params![item.id, item.attempt, item.branch])?;
            ensure!(changed == 1, "item #{} changed before branch reset", item.id);
            Ok(())
        })
    }

    pub(crate) fn fresh_retry(&self, id: i64) -> Result<bool> {
        self.read(|conn| {
            let sql = "SELECT EXISTS(SELECT 1 FROM fresh_onto_retries WHERE item_id = ?1)";
            Ok(conn.query_row(sql, [id], |row| row.get(0))?)
        })
    }

    pub(crate) fn session_usage(&self, item: &Item, session: &str) -> Result<Option<SessionUsage>> {
        // Sessions recorded before unreported tokens were tracked assume none.
        let sql = match item.engine.as_str() {
            "codex" | "agy" => "SELECT tokens, NULL, 0 FROM codex_session_usage c",
            "claude-code" => {
                "SELECT c.tokens, c.cost_usd, COALESCE(u.tokens, 0) FROM claude_session_usage c
                 LEFT JOIN claude_unreported_usage u
                   ON u.item_id = c.item_id AND u.session = c.session"
            }
            engine => bail!("unknown engine {engine}"),
        };
        let sql = format!("{sql} WHERE c.item_id = ?1 AND c.session = ?2");
        let saved = self.read(|conn| {
            Ok(conn
                .query_row(&sql, params![item.id, session], |row| {
                    Ok((Usage { tokens: row.get(0)?, cost_usd: row.get(1)? }, row.get(2)?))
                })
                .optional()?)
        })?;
        saved.map(|(counted, unreported)| SessionUsage::new(counted, unreported)).transpose()
    }

    /// Each snapshot replaces this run's usage, added once to the totals at claim time.
    pub(crate) fn set_live(
        &self,
        item: &Item,
        live: &Live,
        session_usage: Option<SessionUsage>,
        prior: SessionUsage,
        started: bool,
    ) -> Result<()> {
        assert_eq!(item.state, ItemState::Running);
        ensure!(live.tokens >= 0, "negative token count for item #{}", item.id);
        ensure!(live.cost_usd.is_none_or(|cost| cost >= 0.0), "invalid cost for item #{}", item.id);
        let base = Usage { tokens: item.tokens, cost_usd: item.cost_usd };
        let total = base.plus(Usage { tokens: live.tokens, cost_usd: live.cost_usd })?;
        self.write(|tx| {
            let sql = "UPDATE items SET activity = ?2, tokens = ?3, cost_usd = ?4,
                         session = COALESCE(?5, session), pid = COALESCE(?6, pid)
                       WHERE id = ?1 AND state = 'running' AND attempt = ?7";
            let activity = live.activity.as_deref().map(|text| self.redactor.redact(text));
            let args = params![
                item.id,
                activity,
                total.tokens,
                total.cost_usd,
                live.session,
                live.pid,
                item.attempt
            ];
            ensure!(tx.execute(sql, args)? == 1, "item #{} changed during the run", item.id);
            if started {
                let prior = prior.counted.tokens;
                ensure!(live.session.is_some() && prior >= 0, "invalid session baseline");
                let sql = "INSERT OR REPLACE INTO running_usage
                           (item_id, attempt, tokens, cost_usd, session_tokens)
                           VALUES (?1, ?2, ?3, ?4, ?5)";
                tx.execute(sql, params![item.id, item.attempt, item.tokens, item.cost_usd, prior])?;
            }
            if let Some(own) = session_usage {
                let session = live.session.as_deref().context("missing worker session")?;
                ensure!(own.counted.tokens <= total.tokens, "session exceeds item token count");
                save_session_usage(tx, item, session, own, prior)?;
            }
            Ok(())
        })
    }

    pub(crate) fn shipped_pr_head(&self, url: &str) -> Result<Option<String>> {
        self.read(|conn| {
            let sql = "SELECT head FROM shipped_pr_heads WHERE url = ?1";
            Ok(conn.query_row(sql, [url], |row| row.get(0)).optional()?)
        })
    }

    /// The item that holds `commit`, for a refusal to merge `item`: itself if it does, else the
    /// last one that delivered it, first on the same branch.
    pub(crate) fn holder_of(&self, commit: &str, item: &Item) -> Result<Option<i64>> {
        self.read(|conn| {
            let sql = "SELECT id FROM items WHERE commit_sha = ?1
                       ORDER BY id = ?2 DESC, branch IS ?3 DESC, finished_at DESC, id DESC LIMIT 1";
            let args = params![commit, item.id, item.branch];
            Ok(conn.query_row(sql, args, |row| row.get(0)).optional()?)
        })
    }

    /// Whether item `later` last succeeded after item `earlier` last did.
    pub(crate) fn succeeded_after(&self, later: i64, earlier: i64) -> Result<bool> {
        self.read(|conn| {
            let sql = "SELECT MAX(id) FROM events WHERE item_id = ?1 AND kind = 'item'
                       AND json_extract(data, '$.what') = 'succeeded'";
            let last = |id: i64| conn.query_row(sql, [id], |row| row.get::<_, Option<i64>>(0));
            Ok(last(later)?.zip(last(earlier)?).is_some_and(|(later, earlier)| later > earlier))
        })
    }

    /// Moves a finished run on to shipping. `false`: a cancel was asked for meanwhile,
    /// and the item is cancelled instead.
    pub fn set_shipping(&self, id: i64, report: &str) -> Result<bool> {
        let report = clip(&self.redactor.redact(report), RESULT_CHARS);
        self.write(|tx| {
            if self.cancel_if_requested(tx, id)? {
                return Ok(false);
            }
            let sql = "UPDATE items SET state = 'shipping', activity = 'shipping', pid = NULL,
                         result = ?2
                       WHERE id = ?1 AND state = 'running'";
            ensure!(tx.execute(sql, params![id, report])? == 1, "item #{id} is not running");
            item_event(tx, id, "shipping").map(|_| true)
        })
    }

    /// Settles an active item and tells the orchestrator.
    pub fn finish_item(&self, id: i64, state: ItemState, outcome: &Outcome) -> Result<Item> {
        self.finish_item_with_cleanup(id, state, outcome, None, None)
    }

    pub(crate) fn finish_item_with_cleanup(
        &self,
        id: i64,
        state: ItemState,
        outcome: &Outcome,
        cleanup_repo_path: Option<&str>,
        delivery: Option<(&str, &str)>,
    ) -> Result<Item> {
        ensure!(!state.is_open(), "finish needs a settled state, got {}", state.as_str());
        assert!(cleanup_repo_path.is_none() || state == ItemState::Succeeded);
        assert!(delivery.is_none() || state == ItemState::Succeeded);
        self.write(|tx| {
            let sql = "UPDATE items SET state = ?2, commit_sha = COALESCE(?3, commit_sha),
                         pr_url = COALESCE(?4, pr_url), result = COALESCE(?5, result), error = ?6,
                         activity = NULL, pid = NULL, waiting = NULL, finished_at = ?7,
                         cancel_requested = 0
                       WHERE id = ?1 AND state IN ('running', 'shipping')";
            let result = outcome
                .result
                .as_deref()
                .map(|text| clip(&self.redactor.redact(text), RESULT_CHARS));
            let error = outcome.error.as_deref().map(|text| self.redactor.redact(text));
            let args = params![
                id,
                state.as_str(),
                outcome.commit_sha,
                outcome.pr_url,
                result,
                error,
                now()
            ];
            ensure!(tx.execute(sql, args)? == 1, "item #{id} is not active");
            if state == ItemState::Succeeded {
                ensure!(
                    outcome.pr_url.is_none() || outcome.commit_sha.is_some(),
                    "missing shipped PR head"
                );
                if let Some(head) = &outcome.commit_sha {
                    set_shipped_pr_heads(tx, id, head)?;
                }
            }
            let item = self.settle_and_notify(tx, id, state, delivery)?;
            if let Some(path) = cleanup_repo_path {
                assert!(item.worktree.is_some(), "cleanup requires a recorded worktree");
                let sql = "INSERT INTO worktree_cleanup (item_id, repo_path) VALUES (?1, ?2)";
                tx.execute(sql, params![id, path])?;
            }
            Ok(item)
        })
    }

    fn settle_and_notify(
        &self,
        tx: &Transaction,
        id: i64,
        state: ItemState,
        delivery: Option<(&str, &str)>,
    ) -> Result<Item> {
        assert!(!state.is_open());
        assert!(delivery.is_none_or(|(summary, _)| summary.lines().count() == 1));
        let item = settlement_event(tx, id, state)?;
        let mut line = match delivery {
            Some((summary, _)) => format!("{}: {summary}", outcome_status(&item)),
            None => outcome_line(&item),
        };
        let sql = "DELETE FROM pending_warnings WHERE item_id = ?1
                   RETURNING (SELECT text FROM item_log WHERE id = log_id)";
        let mut query = tx.prepare(sql)?;
        let warnings = query.query_map([id], |row| row.get::<_, String>(0))?;
        for warning in warnings {
            line.push_str(&format!(" Warning: {}", clip(&warning?, 300)));
        }
        if let Some((_, report)) = delivery
            && !report.trim().is_empty()
        {
            let preview = clip(report, 1500);
            line.push_str("\nWorker report:\n> ");
            line.push_str(&preview.replace('\n', "\n> "));
            if preview != report {
                line.push_str(&format!("\nMore: aeon show {id}"));
            }
        }
        self.insert_chat(tx, "event", &line, false)?;
        Ok(item)
    }

    /// Settles a running item as cancelled when a cancel is waiting for it.
    fn cancel_if_requested(&self, tx: &Transaction, id: i64) -> Result<bool> {
        let sql =
            "UPDATE items SET state = 'cancelled', activity = NULL, pid = NULL, waiting = NULL,
                 error = NULL,
                 finished_at = ?2, cancel_requested = 0
               WHERE id = ?1 AND state = 'running' AND cancel_requested = 1";
        if tx.execute(sql, params![id, now()])? == 0 {
            return Ok(false);
        }
        self.settle_and_notify(tx, id, ItemState::Cancelled, None).map(|_| true)
    }

    pub(crate) fn pending_worktree_cleanup(&self) -> Result<Vec<(i64, String, String)>> {
        self.read(|conn| {
            let sql = "SELECT item_id, repo_path, worktree FROM worktree_cleanup
                       JOIN items ON items.id = item_id ORDER BY item_id";
            let mut query = conn.prepare(sql)?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn finish_worktree_cleanup(
        &self,
        id: i64,
        kept: Option<(&str, &str)>,
    ) -> Result<()> {
        self.write(|tx| {
            let removed = tx.execute("DELETE FROM worktree_cleanup WHERE item_id = ?1", [id])?;
            assert_eq!(removed, 1, "cleanup must be pending for item #{id}");
            if let Some((dir, why)) = kept {
                append_event(tx, "worktree", Some(id), json!({ "kept": dir, "why": why }))?;
                let text = format!("#{id} kept worktree {dir} after shipping: {}", clip(why, 300));
                self.insert_chat(tx, "event", &text, false)?;
            }
            Ok(())
        })
    }

    pub(crate) fn recovered_limit(&self, id: i64, why: &str, tokens: i64) -> Result<()> {
        ensure!(!why.is_empty() && tokens >= 0, "invalid recovered limit");
        self.write(|tx| {
            let data = json!({"limit": why, "tokens": tokens});
            append_event(tx, "limit", Some(id), data)?;
            if self.cancel_if_requested(tx, id)? {
                return Ok(());
            }
            let sql = "UPDATE items SET state = 'failed', activity = NULL, pid = NULL,
                         error = ?2, finished_at = ?3 WHERE id = ?1 AND state = 'running'";
            ensure!(tx.execute(sql, params![id, why, now()])? == 1, "item #{id} is not running");
            self.settle_and_notify(tx, id, ItemState::Failed, None).map(|_| ())
        })
    }

    /// Puts an interrupted item back in the queue, unless a cancel was asked for.
    pub fn requeue_item(&self, id: i64, reason: &str) -> Result<()> {
        self.write(|tx| {
            if self.cancel_if_requested(tx, id)? {
                return Ok(());
            }
            let sql = "UPDATE items SET state = 'queued', waiting = ?2, activity = NULL, pid = NULL
                       WHERE id = ?1 AND state IN ('running', 'shipping')";
            ensure!(tx.execute(sql, params![id, reason])? == 1, "item #{id} is not active");
            item_event(tx, id, "requeued").map(|_| ())
        })
    }

    pub fn block_item(&self, id: i64, reason: &str) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE items SET state = 'blocked', waiting = ?2
                       WHERE id = ?1 AND state = 'queued'";
            if tx.execute(sql, params![id, reason])? == 1 {
                let item = item_event(tx, id, "blocked")?;
                self.insert_chat(tx, "event", &outcome_line(&item), false)?;
            }
            Ok(())
        })
    }

    pub fn unblock_item(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE items SET state = 'queued', waiting = NULL
                       WHERE id = ?1 AND state = 'blocked'";
            if tx.execute(sql, [id])? == 1 {
                item_event(tx, id, "unblocked")?;
            }
            Ok(())
        })
    }

    /// Cancels a waiting item at once; an active one is stopped by the daemon.
    pub fn cancel_item(&self, id: i64) -> Result<Item> {
        self.write(|tx| {
            let item = load(tx, id)?.with_context(|| format!("no item #{id}"))?;
            match item.state {
                ItemState::Queued | ItemState::Blocked => {
                    let sql = "UPDATE items SET state = 'cancelled', waiting = NULL,
                                 finished_at = ?2 WHERE id = ?1";
                    tx.execute(sql, params![id, now()])?;
                    self.settle_and_notify(tx, id, ItemState::Cancelled, None)
                }
                ItemState::Running => {
                    tx.execute("UPDATE items SET cancel_requested = 1 WHERE id = ?1", [id])?;
                    item_event(tx, id, "cancel_requested")
                }
                ItemState::Shipping => bail!("item #{id} is being delivered: too late to cancel"),
                settled => bail!("item #{id} is already {}", settled.as_str()),
            }
        })
    }

    /// Queue the request and its message together so a restart cannot lose the prompt.
    pub(crate) fn queue_follow_up(&self, item: &Item, message: Option<&str>) -> Result<Item> {
        assert_eq!(item.state, ItemState::Succeeded);
        assert!(item.session.is_some() && message.is_none_or(|text| !text.trim().is_empty()));
        let id = item.id;
        self.write(|tx| {
            let sql = "UPDATE items SET state = 'queued', finished_at = NULL,
                         error = CASE WHEN ?3 THEN NULL ELSE error END
                       WHERE id = ?1 AND state = 'succeeded' AND attempt = ?2 AND merged_at IS NULL";
            let args = params![id, item.attempt, message.is_some()];
            ensure!(tx.execute(sql, args)? == 1, "item #{id} changed, check it again");
            if let Some(message) = message {
                tx.execute(
                    "INSERT OR REPLACE INTO worker_follow_ups (item_id, message) VALUES (?1, ?2)",
                    params![id, self.redactor.redact(message)],
                )?;
            } else {
                ensure!(load_follow_up(tx, id)?.is_some(), "item #{id} has no follow-up to retry");
            }
            item_event(tx, id, "follow_up")
        })
    }

    pub(crate) fn follow_up(&self, id: i64) -> Result<Option<FollowUp>> {
        self.read(|conn| load_follow_up(conn, id))
    }

    pub(crate) fn retry_message(&self, id: i64) -> Result<Option<String>> {
        self.read(|conn| {
            let sql = "SELECT message FROM retry_messages WHERE item_id = ?1";
            Ok(conn.query_row(sql, [id], |row| row.get(0)).optional()?)
        })
    }

    /// Once the agent acts on the message, ordinary retries should continue, not replay it.
    pub(crate) fn worker_message_received(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            let retry = tx.execute("DELETE FROM retry_messages WHERE item_id = ?1", [id])?;
            let sql = "UPDATE worker_follow_ups SET message = NULL WHERE item_id = ?1";
            let follow_up = tx.execute(sql, [id])?;
            ensure!(retry + follow_up == 1, "expected one pending message for item #{id}");
            Ok(())
        })
    }

    /// Queues a failed, cancelled or blocked item again. It continues in its worktree
    /// and session. Keep both until preparation accepts a fresh start.
    pub fn retry_item(&self, id: i64, fresh: bool) -> Result<Item> {
        self.queue_retry(id, fresh, None)
    }

    pub(crate) fn queue_retry(&self, id: i64, fresh: bool, message: Option<&str>) -> Result<Item> {
        self.write(|tx| {
            let item = load(tx, id)?.with_context(|| format!("no item #{id}"))?;
            let state = item.state;
            let retryable =
                matches!(state, ItemState::Failed | ItemState::Cancelled | ItemState::Blocked);
            ensure!(
                state != ItemState::Succeeded,
                "item #{id} succeeded, use --message TEXT to follow up"
            );
            ensure!(retryable, "item #{id} is {}; nothing to retry", state.as_str());
            if let Some(message) = message {
                ensure!(!fresh && !message.trim().is_empty(), "invalid retry message");
                ensure!(state == ItemState::Failed && item.session.is_some(), "item #{id} changed");
                let sql =
                    "INSERT OR REPLACE INTO retry_messages (item_id, message) VALUES (?1, ?2)";
                tx.execute(sql, params![id, self.redactor.redact(message)])?;
            }
            if fresh {
                tx.execute("DELETE FROM retry_messages WHERE item_id = ?1", [id])?;
                ensure!(
                    load_follow_up(tx, id)?.is_none(),
                    "cannot reset a follow-up, use `aeon queue --onto` for a new worker"
                );
            }
            let sql = "UPDATE items SET state = 'queued', waiting = NULL, finished_at = NULL
                       WHERE id = ?1";
            tx.execute(sql, [id])?;
            // The original table name predates protecting generated branches too.
            let sql = if fresh {
                "INSERT OR IGNORE INTO fresh_onto_retries (item_id) VALUES (?1)"
            } else {
                "DELETE FROM fresh_onto_retries WHERE item_id = ?1"
            };
            tx.execute(sql, [id])?;
            item_event(tx, id, "retried")
        })
    }

    pub fn set_merged(&self, id: i64, asked: &str, review: Option<(i64, &str)>) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE items SET merged_at = ?2 WHERE id = ?1 AND state = 'succeeded'";
            ensure!(tx.execute(sql, params![id, now()])? == 1, "item #{id} has not succeeded");
            tx.execute("DELETE FROM worker_follow_ups WHERE item_id = ?1", [id])?;
            let mut data = json!({ "asked": asked });
            if let Some((review_id, head)) = review {
                data["reviewed_head"] = json!(head);
                data["reviewed_by"] = json!(review_id);
                // Other successful deliveries of this exact PR head landed in the same merge.
                let sql = "UPDATE items SET merged_at = ?2 WHERE id != ?1 AND state = 'succeeded'
                    AND merged_at IS NULL AND commit_sha = ?3
                    AND repo = (SELECT repo FROM items WHERE id = ?1)
                    AND pr_url = (SELECT pr_url FROM items WHERE id = ?1) RETURNING id";
                let mut query = tx.prepare(sql)?;
                let landed = query
                    .query_map(params![id, now(), head], |row| row.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for other in &landed {
                    tx.execute("DELETE FROM worker_follow_ups WHERE item_id = ?1", [other])?;
                }
                data["also_merged"] = json!(landed);
            }
            append_event(tx, "merge", Some(id), data)
        })
    }
}

fn queue_dependencies(tx: &Transaction, new: &NewItem) -> Result<Vec<i64>> {
    let mut depends_on = new.depends_on.clone();
    depends_on.extend(new.stack_on);
    depends_on.sort_unstable();
    depends_on.dedup();
    for &id in &depends_on {
        let parent = load(tx, id)?.with_context(|| format!("item #{id} does not exist"))?;
        ensure!(
            new.stack_on != Some(id) || parent.repo == new.repo,
            "cannot stack on item #{id} from a different repository; use --after to order them"
        );
    }
    Ok(depends_on)
}

/// Makes `head` the latest delivery to every pull request of the item's branch, whether or not
/// the item found one or pushed: all items on a branch build on its one local tip. An approval of
/// what an earlier run delivered there must not outlast that.
fn set_shipped_pr_heads(tx: &Transaction, id: i64, head: &str) -> Result<()> {
    let sql = "INSERT OR REPLACE INTO shipped_pr_heads (url, head)
               SELECT known.pr_url, ?2 FROM items AS own JOIN items AS known
                 ON known.id = own.id OR (known.repo = own.repo AND known.branch = own.branch)
                 WHERE own.id = ?1 AND known.pr_url IS NOT NULL
               UNION SELECT target_url, ?2 FROM onto_pull_requests WHERE id = ?1";
    tx.execute(sql, params![id, head])?;
    Ok(())
}

fn insert_pr_target(
    tx: &Transaction,
    id: i64,
    head: Option<&str>,
    pr: &PullRequestTarget,
) -> Result<()> {
    ensure!(pr.number > 0, "a pull request needs a positive number");
    ensure!(
        !pr.base.is_empty() && head.is_some_and(|head| !head.is_empty() && head != pr.base),
        "a pull request needs distinct head and base branches"
    );
    tx.execute(
        "INSERT INTO onto_pull_requests (id, target_number, target_base, target_url)
         VALUES (?1, ?2, ?3, ?4)",
        params![id, pr.number, pr.base, pr.url],
    )?;
    Ok(())
}

fn load_follow_up(conn: &Connection, id: i64) -> Result<Option<FollowUp>> {
    let sql = "SELECT message FROM worker_follow_ups WHERE item_id = ?1";
    Ok(conn.query_row(sql, [id], |row| Ok(FollowUp { message: row.get(0)? })).optional()?)
}

/// Preserve the delivery and the pending request so the operator can merge or retry it.
fn settlement_event(tx: &Transaction, id: i64, state: ItemState) -> Result<Item> {
    assert!(!state.is_open());
    tx.execute("DELETE FROM retry_messages WHERE item_id = ?1", [id])?;
    if state == ItemState::Succeeded {
        tx.execute("DELETE FROM worker_follow_ups WHERE item_id = ?1", [id])?;
        return item_event(tx, id, "succeeded");
    }
    if load_follow_up(tx, id)?.is_none() {
        return item_event(tx, id, state.as_str());
    }
    // Shipping stages the new report in items.result. The last success snapshot still
    // holds the delivered report, even after a restart or a second failed attempt.
    let sql = "SELECT json_extract(data, '$.item.result') FROM events
               WHERE item_id = ?1 AND kind = 'item' AND json_extract(data, '$.what') = 'succeeded'
               ORDER BY id DESC LIMIT 1";
    let report: Option<String> = tx.query_row(sql, [id], |row| row.get(0))?;
    let sql = "UPDATE items SET state = 'succeeded', result = ?2,
                 error = CASE WHEN state = 'cancelled' THEN 'follow-up cancelled'
                              ELSE 'follow-up failed' || COALESCE(': ' || error, '') END
               WHERE id = ?1";
    ensure!(tx.execute(sql, params![id, report])? == 1, "no item #{id}");
    let item = item_event(tx, id, &format!("follow_up_{}", state.as_str()))?;
    assert!(item.error.is_some() && item.state == ItemState::Succeeded);
    Ok(item)
}

fn find_by_key(conn: &Connection, key: Option<&str>) -> Result<Option<Item>> {
    let Some(key) = key else { return Ok(None) };
    ensure!(!key.is_empty(), "an idempotency key must not be empty");
    let sql = "SELECT * FROM items LEFT JOIN onto_pull_requests USING (id)
               LEFT JOIN onto_commits USING (id) WHERE key = ?1";
    let found = conn.query_row(sql, [key], |row| Ok(from_row(row)));
    found.optional()?.transpose()
}

pub(crate) fn load(conn: &Connection, id: i64) -> Result<Option<Item>> {
    let sql = "SELECT * FROM items LEFT JOIN onto_pull_requests USING (id)
               LEFT JOIN onto_commits USING (id) WHERE id = ?1";
    let found = conn.query_row(sql, [id], |row| Ok(from_row(row)));
    found.optional()?.transpose()
}

/// Appends the item's event with its current row (brief left out) and returns the item.
fn item_event(tx: &Transaction, id: i64, what: &str) -> Result<Item> {
    let item = load(tx, id)?.with_context(|| format!("no item #{id}"))?;
    let mut snapshot = serde_json::to_value(&item)?;
    snapshot.as_object_mut().expect("an item is a JSON object").remove("brief");
    append_event(tx, "item", Some(id), json!({ "what": what, "item": snapshot }))?;
    Ok(item)
}

fn outcome_status(item: &Item) -> String {
    let status = match (item.state, &item.error) {
        (ItemState::Succeeded, Some(error)) => {
            format!("{} (previous delivery kept)", clip(error, 300))
        }
        _ => item.state.as_str().to_owned(),
    };
    let title = clip(item.title.lines().next().unwrap_or_default(), 140);
    format!("#{} \"{title}\" {status}", item.id)
}

/// The item and its status, before any delivery details for this attempt.
pub fn outcome_line(item: &Item) -> String {
    let mut line = outcome_status(item);
    let detail = match item.state {
        ItemState::Succeeded => item.pr_url.clone().or_else(|| item.branch.clone()),
        ItemState::Blocked => item.waiting.clone(),
        _ => item.error.clone(),
    };
    if let Some(detail) = detail {
        line.push_str(&format!(": {}", clip(&detail, 300)));
    }
    if item.state == ItemState::Failed
        && item.worktree.is_some()
        && item.session.as_deref().is_some_and(|id| !id.trim().is_empty())
        && !line.ends_with(RETRY_NOTE)
    {
        line.push_str(&format!("; {RETRY_NOTE}"));
    }
    if item.state != ItemState::Succeeded || item.error.is_some() {
        line.push_str(&format!(" (aeon show {})", item.id));
    }
    line
}

/// The item numbers a message names, written `#4` or `item 4`.
pub(crate) fn named_items(text: &str) -> Vec<i64> {
    let number = |word: &str| -> Option<i64> {
        let end = word.find(|c: char| !c.is_ascii_digit()).unwrap_or(word.len());
        word[..end].parse().ok()
    };
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let after_item =
        |index: usize| index > 0 && matches!(words[index - 1].as_str(), "item" | "items");
    let named = |(index, word): (usize, &String)| {
        let word = word.trim_start_matches(|c: char| {
            (c.is_ascii_punctuation() && !matches!(c, '#' | '/')) || matches!(c, '“' | '‘')
        });
        let digits = word.strip_prefix('#').or_else(|| after_item(index).then_some(word))?;
        number(digits)
    };
    words.iter().enumerate().filter_map(named).collect()
}

/// `text` cut to at most `max` characters, with an ellipsis when cut.
pub fn clip(text: &str, max: usize) -> String {
    debug_assert!(max >= 1, "clip needs room for the ellipsis");
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

fn from_row(row: &Row) -> Result<Item> {
    let state: String = row.get("state")?;
    let depends_on: String = row.get("depends_on")?;
    let get_text = |name: &str| -> rusqlite::Result<Option<String>> { row.get(name) };
    let onto_pr = match row.get::<_, Option<i64>>("target_number")? {
        Some(number) => Some(PullRequestTarget {
            number,
            base: row.get("target_base")?,
            url: row.get("target_url")?,
        }),
        None => None,
    };
    let (onto, onto_commit) = (get_text("onto")?, get_text("onto_commit")?);
    ensure!(onto_commit.is_none() || onto == onto_commit, "commit target differs from `onto`");
    Ok(Item {
        id: row.get("id")?,
        key: get_text("key")?,
        repo: row.get("repo")?,
        title: row.get("title")?,
        brief: row.get("brief")?,
        priority: row.get("priority")?,
        state: ItemState::parse(&state).with_context(|| format!("unknown item state `{state}`"))?,
        waiting: get_text("waiting")?,
        depends_on: serde_json::from_str(&depends_on).context("depends_on is not a JSON list")?,
        stack_on: row.get("stack_on")?,
        onto: if onto_commit.is_some() { None } else { onto },
        onto_pr,
        onto_commit,
        engine: row.get("engine")?,
        model: row.get("model")?,
        effort: get_text("effort")?.unwrap_or_else(|| "high".into()),
        heavy: row.get("heavy")?,
        time_limit_secs: row.get("time_limit_secs")?,
        spend_limit_usd: row.get("spend_limit_usd")?,
        branch: get_text("branch")?,
        base_ref: get_text("base_ref")?,
        start_sha: get_text("start_sha")?,
        worktree: get_text("worktree")?,
        session: get_text("session")?,
        pid: row.get("pid")?,
        attempt: row.get("attempt")?,
        commit_sha: get_text("commit_sha")?,
        pr_url: get_text("pr_url")?,
        result: get_text("result")?,
        error: get_text("error")?,
        activity: get_text("activity")?,
        tokens: row.get("tokens")?,
        cost_usd: row.get("cost_usd")?,
        created_at: row.get("created_at")?,
        started_at: row.get("started_at")?,
        finished_at: row.get("finished_at")?,
        cancel_requested: row.get("cancel_requested")?,
        merged_at: row.get("merged_at")?,
    })
}
