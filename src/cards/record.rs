//! A card as it is stored, and what follows from it and the items it is about.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Row};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::draft::{Body, Offer};
use super::facets::{FACETS, Facet, REACH, Reading};
use super::{Card, Choice, Effect, FacetView, Kind, Lands, Resolution, Spent, State};
use crate::items;
use crate::model::{Item, ItemState};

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
    pub revision: i64,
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

/// Where the kept diff starts and ends, and whether it was cut short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Pinned {
    pub from: Option<String>,
    pub to: Option<String>,
    pub truncated: bool,
    /// Set for a merge card.
    pub lands: Option<Lands>,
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
        let kind = Kind::ALL.into_iter().find(|known| known.as_str() == kind);
        let state = State::ALL.into_iter().find(|known| known.as_str() == state);
        Ok(Record {
            id,
            kind: kind.with_context(|| format!("card c{id} has an unknown kind"))?,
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
        let fixed = self.kind.fixed().iter().map(|&(label, detail, effect)| Choice {
            label: label.into(),
            detail: detail.into(),
            pros: Vec::new(),
            cons: Vec::new(),
            effect,
        });
        let offered = self.body.iter().flat_map(|body| &body.options);
        let offered = offered.cloned().map(|Offer { label, detail, pros, cons }| Choice {
            label,
            detail,
            pros,
            cons,
            effect: Effect::Answer,
        });
        match self.kind {
            // What the card agent found comes before handing the decision back.
            Kind::Decision | Kind::Question => offered.chain(fixed).collect(),
            Kind::Merge | Kind::Profile => fixed.chain(offered).collect(),
        }
    }

    /// Every facet, in the one order all cards share. A merge card always shows them: what was
    /// not looked at must say so.
    fn facets(&self) -> Vec<FacetView> {
        if self.reach.is_none() && self.kind != Kind::Merge {
            return Vec::new();
        }
        let view = |facet: &Facet| {
            let reading = match facet.key {
                REACH => self.reach.as_ref(),
                key => self.body.as_ref().and_then(|body| body.facets.get(key)),
            };
            FacetView {
                key: facet.key,
                label: facet.label,
                level: reading.map(|reading| reading.level),
                value: reading.map_or("not checked".into(), |reading| reading.value.clone()),
                basis: reading.map(|reading| reading.basis),
                evidence: reading.map(|reading| reading.evidence.clone()).unwrap_or_default(),
                missed: reading.map(|reading| reading.missed.clone()).unwrap_or_default(),
            }
        };
        FACETS.iter().map(view).collect()
    }

    pub fn view(self, work: Option<&'static str>, blocks: Vec<i64>, stale: Option<String>) -> Card {
        let (options, facets) = (self.choices(), self.facets());
        let title = self.body.as_ref().map(|body| body.title.clone());
        let body = self.body.unwrap_or_default();
        Card {
            title,
            about: body.about,
            pros: body.pros,
            cons: body.cons,
            proof: body.proof,
            suggest: body.suggest,
            options,
            facets,
            id: self.id,
            kind: self.kind,
            state: self.state,
            question: self.question,
            repo: self.repo,
            item_id: self.item_id,
            pr_url: self.pr_url,
            commit_sha: self.commit_sha,
            has_diff: self.evidence.is_some() || self.suggestion_id.is_some(),
            lands: self.evidence.and_then(|shown| shown.lands),
            revision: self.revision,
            work,
            problem: self.problem,
            blocks,
            stale,
            resolution: self.resolution,
            settled_why: self.settled_why,
            taken_back_by: self.taken_back_by,
            agent: self.spent,
            created_at: self.created_at,
            settled_at: self.settled_at,
        }
    }

    /// Why no answer to this card would still fit.
    pub fn overtaken(&self, conn: &Connection) -> Result<Option<String>> {
        let Some(id) = self.item_id else { return Ok(None) };
        let Some(item) = items::load(conn, id)? else { return Ok(Some(format!("#{id} is gone"))) };
        let was = self.seen.as_ref().map(|seen| seen.state);
        if item.state == ItemState::Cancelled && was != Some(ItemState::Cancelled) {
            return Ok(Some(format!("#{id} was cancelled")));
        }
        if self.kind != Kind::Merge {
            return Ok(None);
        }
        Ok(if item.merged_at.is_some() {
            Some(format!("#{id} is merged"))
        } else if item.state != ItemState::Succeeded || item.commit_sha != self.commit_sha {
            Some(format!("#{id} has newer work than this card"))
        } else {
            self.pull_ended()
        })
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
