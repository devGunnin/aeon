//! Follows the pull requests that open cards are about. Others merge and close them on GitHub,
//! where Aeon's own record does not show it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::params;
use tokio::sync::watch;

use crate::daemon::Ctx;
use crate::ship::{self, PullEnd};
use crate::store::Store;

const ANSWER_WAIT: Duration = Duration::from_secs(20);

pub(crate) async fn watch(ctx: Arc<Ctx>, every: Duration, mut stopped: watch::Receiver<bool>) {
    let mut failing = false;
    loop {
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return,
            result = look(&ctx) => {
                // Offline it fails each time; the first says it.
                if let (Err(err), false) = (&result, failing) {
                    eprintln!("aeon: could not check the pull requests of open cards: {err:#}");
                }
                failing = result.is_err();
            }
        }
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return,
            _ = tokio::time::sleep(every) => {}
        }
    }
}

/// One that cannot be read does not keep the others from being seen.
async fn look(ctx: &Ctx) -> Result<()> {
    let mut failed = None;
    for (url, dir) in ctx.store.card_pulls()? {
        let asked = ship::pull_end(&ctx.shell, Path::new(&dir), &url);
        let answer = tokio::time::timeout(ANSWER_WAIT, asked).await;
        match answer.with_context(|| format!("gh did not answer about {url}")).flatten() {
            Ok(end) => ctx.store.pull_seen(&url, end)?,
            Err(err) => failed = Some(err),
        }
    }
    failed.map_or(Ok(()), Err)
}

impl Store {
    /// Each pull request an open card is about, and a checkout of its repository.
    fn card_pulls(&self) -> Result<Vec<(String, String)>> {
        let sql = "SELECT DISTINCT cards.pr_url, repos.path FROM cards
                   JOIN repos ON repos.name = cards.repo
                   WHERE cards.state = 'open' AND cards.pr_url IS NOT NULL ORDER BY cards.id";
        self.read(|conn| {
            let mut query = conn.prepare_cached(sql)?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// `None` for one that is open, also when it was closed before.
    fn pull_seen(&self, url: &str, end: Option<PullEnd>) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE cards SET pr_end = ?2
                       WHERE state = 'open' AND pr_url = ?1 AND pr_end IS NOT ?2 RETURNING id";
            let mut query = tx.prepare_cached(sql)?;
            let changed = query.query_map(params![url, end.map(PullEnd::as_str)], |r| r.get(0))?;
            for id in changed.collect::<rusqlite::Result<Vec<i64>>>()? {
                self.card_changed(tx, id)?;
            }
            Ok(())
        })
    }
}
