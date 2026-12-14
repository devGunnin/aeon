//! Reconcile a stopped run before a new attempt reuses its Pneuma name.

use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};

use super::{WorkerRun, over_spend};
use crate::bus;
use crate::daemon::Ctx;
use crate::items::Live;
use crate::model::{Item, ItemState};
use crate::store::Store;
use crate::usage::Usage;

pub(crate) async fn interrupted(ctx: &Ctx, mut item: Item, url: &str) -> Result<()> {
    assert_eq!(item.state, ItemState::Running);
    let id = item.id;
    let resume = || ctx.store.requeue_item(id, "recovered after a restart");
    // Only an observed session proves this attempt registered under the reusable name.
    let live_cost = item.cost_usd;
    let Some(prior) = restore_baseline(&ctx.store, &mut item)? else {
        return resume();
    };
    let session = item.session.as_deref().context("interrupted run has no session")?;
    let done = match bus::completed_run(url, &format!("item-{id}"), session).await {
        Ok(done) => done,
        Err(err) => {
            let note = format!("kept last live usage, could not recover run totals: {err:#}");
            ctx.store.append_log(id, "note", &note)?;
            return resume();
        }
    };
    let cost_usd = live_cost.map(|cost| cost - item.cost_usd.unwrap_or_default());
    let mut run = WorkerRun {
        live: Live { session: item.session.clone(), cost_usd, ..Live::default() },
        prior,
        ..WorkerRun::default()
    };
    let session_usage = run.final_usage(&item, &done)?;
    ctx.store.set_live(&item, &run.live, session_usage, prior, false)?;
    if let Some(why) = over_spend(&item, run.live.cost_usd) {
        return ctx.store.recovered_limit(id, &why, run.live.tokens);
    }
    resume()
}

/// Live snapshots may already include some or all of the result. Rebuild from claim time.
fn restore_baseline(store: &Store, item: &mut Item) -> Result<Option<Usage>> {
    let saved = store.read(|conn| {
        let sql = "SELECT r.tokens, r.cost_usd, r.session_tokens, c.prior_cost_usd
                   FROM running_usage r LEFT JOIN claude_session_usage c
                     ON c.item_id = r.item_id AND c.session = ?3
                   WHERE r.item_id = ?1 AND r.attempt = ?2";
        let row = conn.query_row(sql, params![item.id, item.attempt, item.session], |row| {
            let prior = Usage { tokens: row.get(2)?, cost_usd: row.get(3)? };
            Ok((row.get(0)?, row.get(1)?, prior))
        });
        Ok(row.optional()?)
    })?;
    let Some((tokens, cost, prior)) = saved else { return Ok(None) };
    ensure!(tokens <= item.tokens && prior.tokens <= tokens, "invalid saved token totals");
    ensure!(prior.cost_usd <= cost && cost <= item.cost_usd, "invalid saved cost");
    item.tokens = tokens;
    item.cost_usd = cost;
    Ok(Some(prior))
}
