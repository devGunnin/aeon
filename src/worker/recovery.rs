//! Reconcile a stopped run before a new attempt reuses its Pneuma name.

use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};

use super::{WorkerRun, over_spend};
use crate::bus;
use crate::daemon::Ctx;
use crate::items::Live;
use crate::model::{Item, ItemState};
use crate::store::Store;

pub(crate) async fn interrupted(ctx: &Ctx, mut item: Item, url: &str) -> Result<()> {
    assert_eq!(item.state, ItemState::Running);
    let id = item.id;
    let resume = || ctx.store.requeue_item(id, "recovered after a restart");
    // Only an observed session proves this attempt registered under the reusable name.
    let live_cost = item.cost_usd;
    let Some(prior_tokens) = restore_baseline(&ctx.store, &mut item)? else {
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
        prior_tokens,
        ..WorkerRun::default()
    };
    let codex_tokens = run.final_usage(&item, &done)?;
    ctx.store.set_live(&item, &run.live, codex_tokens, None)?;
    if let Some(why) = over_spend(&item, run.live.cost_usd) {
        return ctx.store.recovered_limit(id, &why, run.live.tokens);
    }
    resume()
}

/// Live snapshots may already include some or all of the result. Rebuild from claim time.
fn restore_baseline(store: &Store, item: &mut Item) -> Result<Option<i64>> {
    let saved = store.read(|conn| {
        let sql = "SELECT tokens, cost_usd, session_tokens FROM running_usage
                   WHERE item_id = ?1 AND attempt = ?2";
        let row = conn.query_row(sql, params![item.id, item.attempt], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        });
        Ok(row.optional()?)
    })?;
    let Some((tokens, cost, prior_tokens)) = saved else { return Ok(None) };
    ensure!(tokens <= item.tokens && prior_tokens <= tokens, "invalid saved token totals");
    ensure!(cost <= item.cost_usd, "invalid saved cost");
    item.tokens = tokens;
    item.cost_usd = cost;
    Ok(Some(prior_tokens))
}
