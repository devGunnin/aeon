//! A card as it is stored, and what follows from it and the items it is about.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Row};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::canvas::Block;
use super::draft::{Body, Offer};
use super::facets::{FACETS, REACH, Reading};
use super::kind::{MERGE, NOT_YET};
use super::proof;
use super::{
    Card, Choice, Effect, FacetView, Frontend, Kind, Lands, Resolution, Spent, State, Told,
};
use crate::items;
use crate::model::{Item, ItemState};
use crate::ship::PullEnd;

pub(super) struct Record {
    pub id: i64,
    pub kind: Kind,
    pub state: State,
    pub question: String,
    pub note: Option<String>,
    pub repo: Option<String>,
    pub item_id: Option<i64>,
    pub pr_url: Option<String>,
    /// `merged` or `closed` once GitHub says so.
    pub pr_end: Option<String>,
    pub suggestion_id: Option<i64>,
    pub commit_sha: Option<String>,
    /// The item when the card was last written.
    pub seen: Option<Seen>,
    /// Items the orchestrator named beside the one the card is about.
    pub blocks: Vec<i64>,
    pub body: Option<Body>,
    /// The diff kept beside the card, which its facets cite.
    pub evidence: Option<Pinned>,
    pub reach: Option<Reading>,
    /// Moves with everything the card shows, so that an answer says what it was given to.
    pub revision: i64,
    /// How often its agent saved it.
    pub saves: i64,
    /// Why no answer fits, as the orchestrator was told while other items still wait for one.
    pub moot: Option<String>,
    pub compose: bool,
    pub tries: i64,
    pub problem: Option<String>,
    pub resolution: Option<Resolution>,
    pub settled_why: Option<String>,
    /// The last event before the card was settled.
    pub settled_after: Option<i64>,
    pub taken_back_by: Option<i64>,
    pub session: Option<AgentSession>,
    pub spent: Spent,
    pub created_at: i64,
    pub settled_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Seen {
    state: ItemState,
    attempt: i64,
}

/// The change the card shows: where the kept diff starts and ends, and whether it was cut short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Pinned {
    pub from: Option<String>,
    pub to: Option<String>,
    pub truncated: bool,
    /// The diff has no line, as of a merge that brings only empty commits.
    pub empty: bool,
    /// Set for a merge card.
    pub lands: Option<Lands>,
    /// Set for a merge card that changes what the operator sees.
    pub frontend: Option<Frontend>,
}

/// Why no answer to a card fits what it is about any more.
pub(super) struct Moot {
    pub why: String,
    /// What it asked is decided. Work that went on leaves the question open instead.
    pub decided: bool,
}

/// The card agent's conversation, resumed for each follow-up, and what its engine counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AgentSession {
    pub engine: String,
    pub id: String,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub unreported: i64,
}

impl Seen {
    pub fn of(item: &Item) -> Seen {
        Seen { state: item.state, attempt: item.attempt }
    }

    /// A worker that only went on working changes nothing the card said.
    fn moved(&self, item: &Item) -> bool {
        self.attempt != item.attempt || (!item.state.is_open() && self.state != item.state)
    }
}

impl Record {
    pub fn find(conn: &Connection, id: i64) -> Result<Option<Record>> {
        Ok(Record::select(conn, "id = ?1", [id])?.pop())
    }

    pub fn open(conn: &Connection, id: i64) -> Result<Record> {
        let record = Record::find(conn, id)?.with_context(|| format!("no card c{id}"))?;
        ensure!(record.state == State::Open, "card c{id} is already {}", record.state.as_str());
        Ok(record)
    }

    /// `filter` is SQL of ours, never input.
    pub fn select(
        conn: &Connection,
        filter: &str,
        args: impl rusqlite::Params,
    ) -> Result<Vec<Record>> {
        let mut query = conn.prepare_cached(&format!("SELECT * FROM cards WHERE {filter}"))?;
        let rows = query.query_map(args, |row| Ok(Record::read(row)))?;
        rows.map(|row| row?).collect()
    }

    fn read(row: &Row) -> Result<Record> {
        let id = row.get("id")?;
        let (kind, state): (String, String) = (row.get("kind")?, row.get("state")?);
        let state = State::ALL.into_iter().find(|known| known.as_str() == state);
        Ok(Record {
            id,
            kind: Kind::parse(&kind).with_context(|| format!("card c{id} has an unknown kind"))?,
            state: state.with_context(|| format!("card c{id} has an unknown state"))?,
            question: row.get("question")?,
            note: row.get("note")?,
            repo: row.get("repo")?,
            item_id: row.get("item_id")?,
            pr_url: row.get("pr_url")?,
            pr_end: row.get("pr_end")?,
            suggestion_id: row.get("suggestion_id")?,
            commit_sha: row.get("commit_sha")?,
            seen: json(row, "seen")?,
            blocks: json(row, "blocks")?.unwrap_or_default(),
            body: json(row, "body")?,
            evidence: json(row, "evidence")?,
            reach: json(row, "reach")?,
            revision: row.get("revision")?,
            saves: row.get("saves")?,
            moot: row.get("moot")?,
            compose: row.get("compose")?,
            tries: row.get("tries")?,
            problem: row.get("problem")?,
            resolution: json(row, "resolution")?,
            settled_why: row.get("settled_why")?,
            settled_after: row.get("settled_after")?,
            taken_back_by: row.get("taken_back_by")?,
            session: json(row, "session")?,
            spent: Spent {
                model: row.get("model")?,
                runs: row.get("runs")?,
                tokens: row.get("tokens")?,
                cost_usd: row.get("cost_usd")?,
            },
            created_at: row.get("created_at")?,
            settled_at: row.get("settled_at")?,
        })
    }

    /// Starts every line about the card. The item goes first: context.rs loads the profile of
    /// the repository whose item an event names.
    pub fn name(&self) -> String {
        match self.item_id {
            Some(item) => format!("#{item} card c{}", self.id),
            None => format!("Card c{}", self.id),
        }
    }

    pub fn choices(&self) -> Vec<Choice> {
        let fixed = self.kind.fixed().iter().map(|fixed| Choice {
            label: fixed.label.into(),
            detail: fixed.detail.into(),
            effect: fixed.effect,
        });
        let own = self.body.iter().flat_map(|body| body.options.iter().cloned());
        let own = own.map(|Offer { label, detail, merge }| {
            if self.kind != Kind::Merge {
                return Choice { label, detail, effect: Effect::Answer };
            }
            // Show the consequence before the tap, even when two labels sound alike.
            let action = if merge { MERGE } else { NOT_YET };
            let detail = if detail.is_empty() {
                action.detail.into()
            } else {
                format!("{}. {detail}", action.detail)
            };
            Choice { label, detail, effect: action.effect }
        });
        match self.kind.own_first() {
            true => own.chain(fixed).collect(),
            false => fixed.chain(own).collect(),
        }
    }

    /// The facets the card agent drew, the known ones in the one order all cards share. Of
    /// those all show, so that what was not looked at says so.
    fn facets(&self) -> Vec<FacetView> {
        let Some(drawn) = self.body.as_ref().and_then(|body| body.facets.as_ref()) else {
            return Vec::new();
        };
        let known = FACETS.iter().filter(|_| drawn.of_change).map(|facet| {
            let reading = match facet.key {
                REACH => self.reach.as_ref(),
                key => drawn.known.get(key),
            };
            FacetView::of(facet.key, facet.label, reading)
        });
        let own = drawn.own.iter().map(|own| {
            FacetView::of(&format!("own:{}", own.label), &own.label, Some(&own.reading))
        });
        known.chain(own).collect()
    }

    /// Why the operator cannot authorize this merge now. They can only for what the card has
    /// shown them: which work goes into which branch.
    pub fn withheld(&self, conn: &Connection) -> Result<Option<String>> {
        if self.kind != Kind::Merge || self.state != State::Open {
            return Ok(None);
        }
        if let Some(moot) = self.moot(conn)? {
            return Ok(Some(format!("{}.", moot.why)));
        }
        let shown = self.evidence.as_ref().is_some_and(|shown| shown.lands.is_some());
        Ok((!shown).then(|| match self.compose {
            true => "Aeon is still reading what this merge brings.".into(),
            false => "Aeon could not read what this merge brings.".into(),
        }))
    }

    /// The interface this merge changes, if the canvas compares no before with its after.
    fn unpictured(&self) -> Option<Frontend> {
        let frontend = self.evidence.as_ref()?.frontend.clone()?;
        let canvas = self.body.as_ref().map_or(&[][..], |body| &body.canvas);
        let files: Vec<&str> = canvas.iter().filter_map(Block::file).collect();
        let compared = canvas.iter().any(|block| matches!(block, Block::Pair { .. }))
            || !proof::pairs(&files).is_empty();
        (!compared).then_some(frontend)
    }

    pub fn view(
        self,
        work: Option<&'static str>,
        blocks: Vec<i64>,
        told: Vec<Told>,
        stale: Option<String>,
        withheld: Option<String>,
    ) -> Card {
        let (mut options, facets) = (self.choices(), self.facets());
        if withheld.is_some() {
            options.retain(|choice| choice.effect != Effect::Merge);
        }
        let unpictured = self.unpictured();
        let of_change = facets.iter().any(|facet| facet.key == REACH);
        let body = self.body.unwrap_or_default();
        Card {
            revised: body.rewrite.as_ref().map(|rewrite| rewrite.revised.clone()),
            backed: of_change || body.canvas.iter().any(Block::is_evidence),
            title: body.title,
            canvas: body.canvas,
            suggest: body.suggest,
            options,
            withheld,
            unpictured,
            facets,
            id: self.id,
            kind: self.kind,
            state: self.state,
            question: self.question,
            repo: self.repo,
            item_id: self.item_id,
            pr_url: self.pr_url,
            commit_sha: self.commit_sha,
            has_diff: self.evidence.as_ref().is_some_and(|shown| !shown.empty)
                || self.suggestion_id.is_some()
                || self.kind == Kind::Vision,
            change: self.reach.map(|reach| reach.value),
            lands: self.evidence.and_then(|shown| shown.lands),
            grants: None,
            revision: self.revision,
            work,
            problem: self.problem,
            blocks,
            told,
            stale,
            resolution: self.resolution,
            settled_why: self.settled_why,
            taken_back_by: self.taken_back_by,
            agent: self.spent,
            created_at: self.created_at,
            settled_at: self.settled_at,
        }
    }

    /// What makes this card pointless for the item it is about.
    pub fn moot(&self, conn: &Connection) -> Result<Option<Moot>> {
        let Some(id) = self.item_id else { return Ok(None) };
        let open = |why: String| Some(Moot { why, decided: false });
        let Some(item) = items::load(conn, id)? else { return Ok(open(format!("#{id} is gone"))) };
        let was = self.seen.as_ref().map(|seen| seen.state);
        if item.state == ItemState::Cancelled && was != Some(ItemState::Cancelled) {
            return Ok(open(format!("#{id} was cancelled")));
        }
        if self.kind != Kind::Merge {
            return Ok(None);
        }
        Ok(if item.merged_at.is_some() {
            Some(Moot { why: format!("#{id} is merged"), decided: true })
        } else if item.state != ItemState::Succeeded || item.commit_sha != self.commit_sha {
            open(format!("#{id} has newer work than this card"))
        } else {
            let decided = self.pr_end.as_deref() == Some(PullEnd::Merged.as_str());
            self.pull_ended().map(|why| Moot { why, decided })
        })
    }

    /// The open items the orchestrator named that only an answer lets go on. The one the card
    /// is about is none of them.
    pub fn held(&self, conn: &Connection) -> Result<Vec<i64>> {
        let mut held = Vec::new();
        for &id in self.blocks.iter().filter(|id| Some(**id) != self.item_id) {
            if items::load(conn, id)?.is_some_and(|item| item.state.is_open()) {
                held.push(id);
            }
        }
        Ok(held)
    }

    /// Why no answer to this card would still fit anybody. One that others wait for is still
    /// asked when its own item is out of it: nobody has answered them.
    pub fn overtaken(&self, conn: &Connection) -> Result<Option<String>> {
        let Some(moot) = self.moot(conn)? else { return Ok(None) };
        Ok((moot.decided || self.held(conn)?.is_empty()).then_some(moot.why))
    }

    pub fn pull_ended(&self) -> Option<String> {
        self.pr_end.as_ref().map(|end| format!("its pull request was {end} on GitHub"))
    }

    /// What moved under an open card since it was written.
    pub fn item_moved(&self, conn: &Connection) -> Result<Option<String>> {
        let (Some(id), Some(seen)) = (self.item_id, &self.seen) else { return Ok(None) };
        let Some(item) = items::load(conn, id)?.filter(|item| seen.moved(item)) else {
            return Ok(None);
        };
        let (was, is) = (seen.state.as_str(), item.state.as_str());
        Ok(Some(match was == is {
            true => format!("#{id} ran again since this was written"),
            false => format!("#{id} was {was}, now {is}"),
        }))
    }
}

fn json<T: DeserializeOwned>(row: &Row, column: &str) -> Result<Option<T>> {
    let text: Option<String> = row.get(column)?;
    let value = text.map(|text| serde_json::from_str(&text)).transpose();
    value.with_context(|| format!("a card's `{column}` is unreadable"))
}

/// Every item that has not succeeded, so that a card can say which of them wait for it.
pub(super) struct Waiting(BTreeMap<i64, (ItemState, Vec<i64>)>);

impl Waiting {
    pub fn load(conn: &Connection) -> Result<Waiting> {
        let sql = "SELECT id, state, depends_on FROM items WHERE state != 'succeeded'";
        let mut query = conn.prepare_cached(sql)?;
        let rows = query.query_map([], |row| {
            Ok((row.get(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?;
        let mut items = BTreeMap::new();
        for row in rows {
            let (id, state, depends_on) = row?;
            let state = ItemState::parse(&state).context("unknown item state")?;
            let depends_on =
                serde_json::from_str(&depends_on).context("depends_on is not a JSON list")?;
            items.insert(id, (state, depends_on));
        }
        Ok(Waiting(items))
    }

    /// The open items that cannot go on before this card is answered: the one it is about,
    /// those the orchestrator named, and all that depend on them.
    pub fn on(&self, record: &Record) -> Vec<i64> {
        let named = record.blocks.iter().copied().chain(record.item_id);
        let mut held: BTreeSet<i64> = named.filter(|id| self.0.contains_key(id)).collect();
        // An item is queued after what it depends on, so one pass in id order finds them all.
        for (id, (_, depends_on)) in &self.0 {
            if depends_on.iter().any(|on| held.contains(on)) {
                held.insert(*id);
            }
        }
        held.into_iter().filter(|id| self.0[id].0.is_open()).collect()
    }
}
