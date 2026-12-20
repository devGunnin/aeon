//! Reconcile a stopped run before a new attempt reuses its Tau name.

use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};

use super::{WorkerRun, begin_shipping, ending, over_spend};
use crate::bus;
use crate::daemon::Ctx;
use crate::items::{Live, Outcome};
use crate::model::{Item, ItemState};
use crate::store::Store;
use crate::tau::Done;
use crate::usage::{SessionUsage, Usage};

/// Reconciles an interrupted run on startup. Returns `true` when it moved to `shipping`.
pub(crate) async fn interrupted(ctx: &Ctx, mut item: Item, url: &str) -> Result<bool> {
    assert_eq!(item.state, ItemState::Running);
    let id = item.id;
    let resume = || ctx.store.requeue_item(id, "recovered after a restart").map(|()| false);
    // Only an observed session proves this attempt registered under the reusable name.
    let live = Usage { tokens: item.tokens, cost_usd: item.cost_usd };
    let Some(saved) = restore_baseline(&ctx.store, &mut item)? else {
        return resume();
    };
    let session = item.session.as_deref().context("interrupted run has no session")?;
    // An unchanged lifetime cost does not establish a price for the interrupted attempt.
    let cost_usd = live
        .cost_usd
        .filter(|cost| Some(*cost) != item.cost_usd)
        .map(|cost| cost - item.cost_usd.unwrap_or_default());
    let done = match bus::completed_run(url, &format!("item-{id}"), session).await {
        Ok(done) => done,
        Err(err) => {
            let note = format!("kept last live usage, could not recover run totals: {err:#}");
            ctx.store.append_warning(id, &note)?;
            if let Some(why) = over_spend(&item, cost_usd) {
                ctx.store.recovered_limit(id, &why, live.tokens - item.tokens)?;
                return Ok(false);
            }
            return resume();
        }
    };
    let (prior, tokens) = match saved {
        Baseline::Tracked { prior, streamed } => (prior, streamed),
        Baseline::LegacyClaude => {
            (journal_baseline(ctx, &item, session, History::BeforeInterrupted).await?, 0)
        }
    };
    let mut run = WorkerRun {
        live: Live { session: item.session.clone(), tokens, cost_usd, ..Live::default() },
        prior,
        ..WorkerRun::default()
    };
    let session_usage = run.final_usage(ctx, &item, &done)?;
    ctx.store.set_live(
        &item,
        &run.live,
        session_usage,
        prior,
        matches!(saved, Baseline::LegacyClaude),
    )?;
    if done.status == "ok" {
        return ship_recovered(ctx, &item, done, run.live).await;
    }
    if let Some(why) = over_spend(&item, run.live.cost_usd) {
        ctx.store.recovered_limit(id, &why, run.live.tokens)?;
        return Ok(false);
    }
    resume()
}

/// A run that completed before the restart settles like a live one, without a new attempt.
async fn ship_recovered(ctx: &Ctx, item: &Item, mut done: Done, run: Live) -> Result<bool> {
    assert_eq!(done.status, "ok", "only a completed run ships");
    assert!(run.tokens >= 0, "negative recovered token count");
    done.total_tokens = Some(run.tokens);
    done.total_cost_usd = run.cost_usd;
    if let Some(warning) = done.item_warning(item.id) {
        ctx.store.append_warning(item.id, &warning)?;
    }
    ctx.store.append_log(item.id, "note", &ending(&done))?;
    match begin_shipping(ctx, item, &done, None).await {
        Ok(shipping) => Ok(shipping),
        // Settle only this item, so the rest of recovery still runs.
        Err(err) => {
            let notes = Some(done.final_text).filter(|text| !text.trim().is_empty());
            let error = Some(format!("{err:#}"));
            let outcome = Outcome { error, result: notes, ..Outcome::default() };
            ctx.store.finish_item(item.id, ItemState::Failed, &outcome)?;
            Ok(false)
        }
    }
}

#[derive(Clone, Copy)]
enum Baseline {
    Tracked { prior: SessionUsage, streamed: i64 },
    LegacyClaude,
}

/// Live snapshots may already include some or all of the result. Rebuild from claim time.
fn restore_baseline(store: &Store, item: &mut Item) -> Result<Option<Baseline>> {
    let saved = store.read(|conn| {
        let sql = "SELECT r.tokens, r.cost_usd, r.session_tokens, c.prior_cost_usd, c.tokens,
                          COALESCE(u.prior_tokens, 0)
                   FROM running_usage r LEFT JOIN claude_session_usage c
                     ON c.item_id = r.item_id AND c.session = ?3
                   LEFT JOIN claude_unreported_usage u
                     ON u.item_id = r.item_id AND u.session = ?3
                   WHERE r.item_id = ?1 AND r.attempt = ?2";
        let row = conn.query_row(sql, params![item.id, item.attempt, item.session], |row| {
            let at_claim = Usage { tokens: row.get(0)?, cost_usd: row.get(1)? };
            let counted = Usage { tokens: row.get(2)?, cost_usd: row.get(3)? };
            Ok((at_claim, counted, row.get::<_, Option<i64>>(4)?, row.get::<_, i64>(5)?))
        });
        Ok(row.optional()?)
    })?;
    let Some((at_claim, counted, own, unreported)) = saved else { return Ok(None) };
    let Usage { tokens, cost_usd: cost } = at_claim;
    let prior = SessionUsage::new(counted, unreported).context("invalid saved session")?;
    let baseline = match (item.engine.as_str(), own) {
        ("claude-code", None) => Baseline::LegacyClaude,
        ("claude-code", Some(own)) => Baseline::Tracked { prior, streamed: own - counted.tokens },
        _ => Baseline::Tracked { prior, streamed: 0 },
    };
    ensure!(tokens <= item.tokens && tokens >= 0, "invalid saved token totals");
    ensure!(cost <= item.cost_usd, "invalid saved cost");
    if let Baseline::Tracked { prior, streamed } = baseline {
        ensure!(streamed >= 0 && streamed <= item.tokens - tokens, "invalid live session count");
        let counted = prior.counted;
        ensure!(counted.tokens <= tokens && counted.cost_usd <= cost, "invalid session baseline");
    }
    item.tokens = tokens;
    item.cost_usd = cost;
    Ok(Some(baseline))
}

#[derive(Clone, Copy)]
pub(super) enum History {
    BeforeLaunch(Option<SessionUsage>),
    BeforeInterrupted,
}

/// Use only observed own usage as credit when a legacy checkpoint cannot be reconstructed.
pub(super) async fn journal_baseline(
    ctx: &Ctx,
    item: &Item,
    session: &str,
    history: History,
) -> Result<SessionUsage> {
    if item.tokens == 0 && item.cost_usd.unwrap_or_default() == 0.0 {
        return Ok(SessionUsage::default());
    }
    let interrupted = matches!(history, History::BeforeInterrupted);
    match bus::session_history(&ctx.home, item, session, interrupted).await {
        Ok(usage) => Ok(usage),
        Err(err) => {
            let (baseline, source) = match history {
                History::BeforeLaunch(Some(own)) => (own, "using only the last worker result"),
                _ => (SessionUsage::default(), "using zero prior usage"),
            };
            let note = format!(
                "legacy session usage unavailable ({err:#}), {source}. \
                 The next cumulative result may count earlier usage again."
            );
            ctx.store.append_warning(item.id, &note)?;
            Ok(baseline)
        }
    }
}
