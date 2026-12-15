//! How an answer reaches the items that wait for it. A running worker gets it over the bus, any
//! other in the prompt of its next run; until then an open card keeps those items in the queue.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, Transaction, params};
use serde::Serialize;

use super::kind::Effect;
use super::record::Record;
use super::{Kind, State};
use crate::bus;
use crate::daemon::Ctx;
use crate::items;
use crate::model::{Item, ItemState};
use crate::store::Store;

#[cfg(test)]
mod tests;

/// How long after a failed delivery the next one is tried.
const RETRY_AFTER: Duration = Duration::from_secs(3);
/// The bus sends under this name. Workers know it as whom they work for.
pub(crate) const SENDER: &str = "operator";

/// Where one answer is on its way to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Nobody has it.
    Waiting,
    /// On its way to the bus. An inbox emptied now need not have held it.
    Sending,
    /// In the worker's inbox or prompt.
    Sent,
    Read,
    /// The last run ended without it, which the orchestrator knows. The next one starts with it.
    Missed,
}

impl Step {
    fn as_str(self) -> &'static str {
        match self {
            Step::Waiting => "waiting",
            Step::Sending => "sending",
            Step::Sent => "sent",
            Step::Read => "read",
            Step::Missed => "missed",
        }
    }
}

/// One item an answer is for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Told {
    pub item: i64,
    /// Whether a worker has read it.
    pub read: bool,
}

/// Answers on their way to one run.
#[derive(Debug)]
pub(crate) struct Handed {
    pub cards: Vec<i64>,
    pub text: String,
}

/// An item with answers that its worker has not read.
#[derive(Debug, PartialEq)]
pub(crate) struct Unread {
    pub item: i64,
    /// Some of them were not even sent.
    pub waits: bool,
    /// No run of the item is to come.
    pub ended: bool,
}

/// The items a card's answer is for. Merged and cancelled work has no use for one.
pub(super) fn recipients(conn: &Connection, card: &Record) -> Result<Vec<Item>> {
    let own = card.item_id.filter(|_| card.kind.tells_item());
    let mut ids: Vec<i64> = own.into_iter().chain(card.blocks.iter().copied()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut items = Vec::new();
    for id in ids {
        let item = items::load(conn, id)?.with_context(|| format!("no item #{id}"))?;
        if item.state != ItemState::Cancelled && item.merged_at.is_none() {
            items.push(item);
        }
    }
    Ok(items)
}

pub(super) fn hand_out(tx: &Transaction, card: i64, items: &[Item]) -> Result<()> {
    for item in items {
        let step = if item.state.is_open() { Step::Waiting } else { Step::Missed };
        let sql = "INSERT INTO card_answers (card_id, item_id, step) VALUES (?1, ?2, ?3)";
        tx.execute(sql, params![card, item.id, step.as_str()])?;
    }
    Ok(())
}

pub(super) fn told(conn: &Connection, card: i64) -> Result<Vec<Told>> {
    let sql = "SELECT item_id, step = 'read' FROM card_answers WHERE card_id = ?1 ORDER BY item_id";
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map([card], |row| Ok(Told { item: row.get(0)?, read: row.get(1)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The oldest open card that keeps an item in the queue, by item.
pub(crate) fn holds(conn: &Connection) -> Result<HashMap<i64, i64>> {
    // The planner asks every tick, so this leaves the cards' contents alone.
    let sql = "SELECT id, kind, item_id, COALESCE(blocks, '[]') FROM cards
               WHERE state = 'open' ORDER BY id";
    let mut query = conn.prepare_cached(sql)?;
    let mut rows = query.query([])?;
    let mut held = HashMap::new();
    while let Some(row) = rows.next()? {
        let (id, kind, blocks): (i64, String, String) = (row.get(0)?, row.get(1)?, row.get(3)?);
        let kind = Kind::parse(&kind).with_context(|| format!("card c{id} has an unknown kind"))?;
        let own = row.get::<_, Option<i64>>(2)?.filter(|_| kind.holds_item());
        let named: Vec<i64> =
            serde_json::from_str(&blocks).context("a card's `blocks` is unreadable")?;
        for item in own.into_iter().chain(named) {
            held.entry(item).or_insert(id);
        }
    }
    Ok(held)
}

/// What a worker is told: enough to act on without looking anything up.
fn words(card: &Record) -> Result<String> {
    assert_eq!(card.state, State::Resolved, "only an answered card has an answer");
    let answer = card.resolution.as_ref().context("a resolved card has an answer")?;
    let asked = card.body.as_ref().and_then(|body| body.title.as_ref()).unwrap_or(&card.question);
    let mut text = format!("The operator answered card c{}: {asked}\n", card.id);
    match (&answer.label, &answer.words) {
        _ if answer.effect == Effect::Defer => text.push_str(
            "They leave it to the orchestrator. Go by what it tells you; without a word from it, \
             use your own judgement and say so in your report.",
        ),
        (Some(label), _) => {
            text.push_str(&format!("Their choice: {label}"));
            let chosen = card.choices().into_iter().find(|choice| choice.label == *label);
            if let Some(detail) = chosen.map(|choice| choice.detail).filter(|d| !d.is_empty()) {
                text.push_str(&format!(" ({detail})"));
            }
        }
        (None, Some(words)) => text.push_str(&format!("In their own words: {words}")),
        (None, None) => bail!("card c{} has an answer without content", card.id),
    }
    if card.kind == Kind::Merge {
        text.push_str("\nThe merge itself is the orchestrator's, never yours.");
    }
    Ok(text)
}

/// Cards whose answer is at one of `steps` for an item, oldest first.
fn cards_at(conn: &Connection, item: i64, steps: &[Step]) -> Result<Vec<i64>> {
    let sql = "SELECT card_id, step FROM card_answers WHERE item_id = ?1 ORDER BY card_id";
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map([item], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    let rows = rows.collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    let at = |step: &str| steps.iter().any(|known| known.as_str() == step);
    Ok(rows.into_iter().filter(|(_, step)| at(step)).map(|(card, _)| card).collect())
}

impl Store {
    /// The answers a run of the item starts from: those nobody read yet, and for a session
    /// that knows nothing all there are. They count as sent from here on.
    pub(crate) fn take_answers(&self, item: i64, fresh: bool) -> Result<Option<Handed>> {
        let unread = [Step::Waiting, Step::Sending, Step::Sent, Step::Missed];
        let with_read = [Step::Waiting, Step::Sending, Step::Sent, Step::Missed, Step::Read];
        self.hand_over(item, if fresh { &with_read } else { &unread }, Step::Sent)
    }

    fn hand_over(&self, item: i64, from: &[Step], to: Step) -> Result<Option<Handed>> {
        self.write(|tx| {
            let cards = cards_at(tx, item, from)?;
            if cards.is_empty() {
                return Ok(None);
            }
            self.move_answers(tx, item, &cards, to)?;
            let find = |id: i64| Record::find(tx, id)?.with_context(|| format!("no card c{id}"));
            let said: Result<Vec<String>> = cards.iter().map(|&id| words(&find(id)?)).collect();
            Ok(Some(Handed { text: said?.join("\n\n"), cards }))
        })
    }

    fn move_answers(&self, tx: &Transaction, item: i64, cards: &[i64], to: Step) -> Result<()> {
        for &card in cards {
            let sql = "UPDATE card_answers SET step = ?3 WHERE card_id = ?1 AND item_id = ?2";
            let moved = tx.execute(sql, params![card, item, to.as_str()])?;
            ensure!(moved == 1, "card c{card} has no answer for item #{item}");
            self.card_changed(tx, card)?;
        }
        Ok(())
    }

    /// The worker went on with these in its prompt.
    pub(crate) fn answers_read(&self, item: i64, cards: &[i64]) -> Result<()> {
        self.write(|tx| self.move_answers(tx, item, cards, Step::Read))
    }

    /// The journal has the message: whoever empties that inbox from here on reads it.
    pub(crate) fn answers_sent(&self, tx: &Transaction, item: i64) -> Result<()> {
        let cards = cards_at(tx, item, &[Step::Sending])?;
        self.move_answers(tx, item, &cards, Step::Sent)
    }

    /// The worker emptied its inbox.
    pub(crate) fn inbox_read(&self, tx: &Transaction, item: i64) -> Result<()> {
        let cards = cards_at(tx, item, &[Step::Sent])?;
        self.move_answers(tx, item, &cards, Step::Read)
    }

    /// What an earlier daemon was sending may not have left: it is sent again.
    pub(crate) fn resend_answers(&self) -> Result<()> {
        self.write(|tx| {
            let sql = "UPDATE card_answers SET step = 'waiting' WHERE step = 'sending'";
            tx.execute(sql, [])?;
            Ok(())
        })
    }

    pub(crate) fn unread_answers(&self) -> Result<Vec<Unread>> {
        self.read(|conn| {
            let sql = "SELECT item_id, MAX(step = 'waiting'), state
                       FROM card_answers JOIN items ON items.id = item_id
                       WHERE step IN ('waiting', 'sending', 'sent') GROUP BY item_id";
            let mut query = conn.prepare_cached(sql)?;
            let rows = query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)))?;
            let mut unread = Vec::new();
            for row in rows {
                let (item, waits, state) = row?;
                let state = ItemState::parse(&state).context("unknown item state")?;
                unread.push(Unread { item, waits, ended: !state.is_open() });
            }
            Ok(unread)
        })
    }

    /// The run is over and the answer was not read. Only another run can bring it in.
    pub(crate) fn answers_missed(&self, item: i64) -> Result<()> {
        self.write(|tx| {
            let found = items::load(tx, item)?.with_context(|| format!("no item #{item}"))?;
            if found.state.is_open() {
                return Ok(());
            }
            let cards = cards_at(tx, item, &[Step::Waiting, Step::Sending, Step::Sent])?;
            self.move_answers(tx, item, &cards, Step::Missed)?;
            let done_with = found.state == ItemState::Cancelled || found.merged_at.is_some();
            if !cards.is_empty() && !done_with {
                let line = format!(
                    "#{item} ended before it read the operator's answer to {}. `aeon retry {item}` \
                     hands it over, if that still matters.",
                    names(&cards)
                );
                self.insert_chat(tx, "event", &line, false)?;
            }
            Ok(())
        })
    }
}

fn names(cards: &[i64]) -> String {
    let names: Vec<String> = cards.iter().map(|card| format!("card c{card}")).collect();
    names.join(", ")
}

/// Sends these running workers the answers that wait for them. Tau shows a worker its messages
/// at its next step, or at once when it waits for one.
pub(crate) async fn tell(ctx: Arc<Ctx>, url: String, items: Vec<i64>) {
    let mut failed = false;
    for item in items {
        if let Err(err) = tell_one(&ctx, &url, item).await {
            eprintln!("aeon: the operator's answer did not reach item #{item}: {err:#}");
            failed = true;
        }
    }
    if failed {
        tokio::time::sleep(RETRY_AFTER).await;
    }
}

async fn tell_one(ctx: &Ctx, url: &str, item: i64) -> Result<()> {
    let handed = ctx.store.hand_over(item, &[Step::Waiting], Step::Sending)?;
    let Some(Handed { cards, text }) = handed else { return Ok(()) };
    if let Err(err) = bus::send(url, SENDER, &format!("item-{item}"), &text).await {
        ctx.store.write(|tx| {
            let unsent = cards_at(tx, item, &[Step::Sending])?;
            ctx.store.move_answers(tx, item, &unsent, Step::Waiting)
        })?;
        return Err(err);
    }
    let note = format!("the operator's answer to {} went to the worker", names(&cards));
    ctx.store.append_log(item, "note", &note)
}
