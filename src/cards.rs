//! The decision inbox. A card is a referent the orchestrator hands over, a canvas the card agent
//! fills as it sees fit, the talk under it, and one answer. The card's kind says where that goes.

mod agent;
mod answers;
mod canvas;
mod draft;
mod evidence;
mod facets;
mod frontend;
mod kind;
mod page;
mod patch;
mod preferences;
mod proof;
mod pulls;
mod record;
mod rewrite;
#[cfg(test)]
mod tests;
pub(crate) mod vision;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::assets::{self, Owner};
use crate::items::{self, clip};
use crate::model::{Item, ItemState};
use crate::ship;
use crate::store::{Store, append_event, now};

pub(crate) use agent::{NAME_PREFIX, run};
pub use answers::Told;
pub(crate) use answers::{Handed, SENDER, holds, tell};
pub use canvas::Block;
pub(crate) use evidence::evidence;
pub use frontend::Frontend;
use kind::MERGE;
pub use kind::{Effect, Kind};
use patch::Patch;
pub(crate) use preferences::{Author, EVENT as PREFERENCES_EVENT, MAX_BYTES as PREFERENCES_BYTES};
use proof::{Source, Sources};
pub(crate) use pulls::watch as watch_pulls;
use record::{Record, Seen, Waiting};
pub use rewrite::Revised;
use rewrite::Rewrite;

const QUESTION_CHARS: usize = 300;
const NOTE_CHARS: usize = 1500;
const WORDS_CHARS: usize = 4000;
const MESSAGE_CHARS: usize = 4000;
/// The latest lines of an item's log that a quote is looked for in.
const LOG_SEARCHED: i64 = 1000;
/// Settled cards a list still shows.
const SETTLED_SHOWN: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    /// The operator answered.
    Resolved,
    /// The orchestrator took it back.
    Withdrawn,
    /// What it asked about changed, so no answer would fit any more.
    Overtaken,
}

impl State {
    const ALL: [State; 4] = [State::Open, State::Resolved, State::Withdrawn, State::Overtaken];

    pub fn as_str(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Resolved => "resolved",
            State::Withdrawn => "withdrawn",
            State::Overtaken => "overtaken",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    pub effect: Effect,
}

/// How a card ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    /// The option chosen; `None` when the operator answered in their own words.
    pub label: Option<String>,
    pub words: Option<String>,
    pub effect: Effect,
}

/// One facet as a card shows it. Without a level it reads "not checked".
#[derive(Debug, Clone, Serialize)]
pub struct FacetView {
    pub key: String,
    pub label: String,
    pub level: Option<u8>,
    pub value: String,
    basis: Option<facets::Basis>,
    evidence: Vec<facets::Evidence>,
    missed: facets::Missed,
}

impl FacetView {
    fn of(key: &str, label: &str, reading: Option<&facets::Reading>) -> FacetView {
        FacetView {
            key: key.into(),
            label: label.into(),
            level: reading.map(|reading| reading.level),
            value: reading.map_or("not checked".into(), |reading| reading.value.clone()),
            basis: reading.map(|reading| reading.basis),
            evidence: reading.map(|reading| reading.evidence.clone()).unwrap_or_default(),
            missed: reading.map(|reading| reading.missed.clone()).unwrap_or_default(),
        }
    }
}

/// What a merge puts into its base branch. For work built on other work that is more than what
/// the item itself changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lands {
    pub into: String,
    pub commits: usize,
    /// How many of them were there before the item started.
    pub earlier: usize,
    /// Unmerged items it builds on, whose work comes along.
    pub with: Vec<i64>,
}

/// The answered merge cards about an item, or about the same commit in its repository.
const MERGES_ANSWERED: &str = "kind = 'merge' AND state = 'resolved'
    AND (item_id = ?1 OR (repo = ?2 AND commit_sha = ?3))";

/// What the card agent has spent on a card.
#[derive(Debug, Clone, Serialize)]
pub struct Spent {
    pub model: Option<String>,
    pub runs: i64,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
}

/// A card as the API serves it.
#[derive(Debug, Clone, Serialize)]
pub struct Card {
    pub id: i64,
    pub kind: Kind,
    pub state: State,
    /// The orchestrator's words, shown until the card agent has written the card.
    pub question: String,
    pub repo: Option<String>,
    pub item_id: Option<i64>,
    pub pr_url: Option<String>,
    /// The item's commit when the card was raised; a merge card authorizes no other.
    pub commit_sha: Option<String>,
    /// Whether there is a diff to look at.
    pub has_diff: bool,
    /// How large that change is, counted by Aeon.
    pub change: Option<String>,
    /// Set for a merge card once Aeon has read what the merge brings.
    pub lands: Option<Lands>,
    /// The standing merge authority that approving an open profile card gives, word for word.
    pub grants: Option<String>,
    pub title: Option<String>,
    /// Every answer it takes now.
    pub options: Vec<Choice>,
    /// Why an open merge card does not offer to merge.
    pub withheld: Option<String>,
    /// The interface a merge changes, when the canvas compares no before with its after.
    pub unpictured: Option<Frontend>,
    pub suggest: Option<String>,
    /// What the card agent made to show the decision, from top to bottom.
    pub canvas: Vec<Block>,
    /// Set when a block of the canvas is for them.
    pub facets: Vec<FacetView>,
    /// Whether the canvas shows anything the operator can check for themselves.
    pub backed: bool,
    /// Counts the times that what the card shows changed. An answer names the one the operator
    /// read.
    pub revision: i64,
    /// What the agent last changed on a card that was there to read already.
    pub revised: Option<Revised>,
    /// `composing` or `replying` while the card agent has work to do.
    pub work: Option<&'static str>,
    /// Why the card agent did not write the card.
    pub problem: Option<String>,
    /// Open items that cannot go on before the answer.
    pub blocks: Vec<i64>,
    /// The items the answer was for, once there is one.
    pub told: Vec<Told>,
    /// What moved under an open card since it was written.
    pub stale: Option<String>,
    pub resolution: Option<Resolution>,
    /// Why a card was withdrawn or overtaken.
    pub settled_why: Option<String>,
    /// The later card whose answer took back the permission to merge given on this one.
    pub taken_back_by: Option<i64>,
    pub agent: Spent,
    pub created_at: i64,
    pub settled_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CardMessage {
    pub id: i64,
    pub card_id: i64,
    /// `operator`, `agent`, `note` when Aeon has to say why there is no reply, or `revision`
    /// when it says what the agent changed on the card.
    pub role: String,
    pub text: String,
    pub at: i64,
}

/// The operator's last word on a merge, given on a card.
#[derive(Debug, PartialEq)]
pub(crate) enum MergeVerdict {
    Granted { card: i64, label: String, shown: Shown },
    Refused(Refusal),
}

/// The merge the operator had before them when they authorized it.
#[derive(Debug, PartialEq)]
pub(crate) struct Shown {
    /// The branch it goes into.
    pub into: String,
    /// The commit the change starts from.
    pub from: String,
}

/// What asking came to.
#[derive(Debug, PartialEq)]
pub enum Raised {
    New,
    /// The question was open already, and these were added to it.
    Added {
        blocks: Vec<i64>,
        note: bool,
    },
    /// The question was open already, with all of this.
    Same,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Refusal {
    pub card: i64,
    pub said: String,
    /// The last event before the answer: only words said later can overrule it.
    pub after: i64,
    /// It was about the commit the item is at now, not an earlier one.
    pub this_commit: bool,
}

/// All the orchestrator hands over: the card agent finds the rest.
#[derive(Debug, Clone, Default)]
pub struct Referent {
    pub question: String,
    pub merge: bool,
    pub item: Option<i64>,
    pub repo: Option<String>,
    pub pr_url: Option<String>,
    /// What nobody could find in the item, the diff or the pull request.
    pub note: Option<String>,
    pub blocks: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// An option, by its label, as the operator read it at `revision`.
    Choice {
        label: String,
        revision: i64,
    },
    Vision {
        repo: String,
        base: i64,
        revision: i64,
        label: String,
    },
    /// The operator's own words on the card as they read it at `revision`.
    Said {
        text: String,
        revision: i64,
    },
    /// Words given without a look at the card: no change to it refuses them.
    Words(String),
}

/// What its agent saved last, beside the card.
const WRITTEN: &str = "card.md";

/// A card's own directory: the pinned diff, and where its agent works.
pub(crate) fn card_dir(home: &Path, id: i64) -> PathBuf {
    assert!(id > 0, "card ids start at 1");
    home.join("cards").join(id.to_string())
}

/// Whose asset shelf has the pictures of a card.
fn shelf_of(item: Option<i64>) -> Owner {
    item.map_or(Owner::Orchestrator, Owner::Item)
}

/// Where on that shelf the card's own files go.
fn shelf_dir_of(id: i64) -> String {
    format!("{NAME_PREFIX}{id}")
}

impl Store {
    /// Puts a question in the inbox. The same open question twice is one card, which then has
    /// what either asked for.
    pub fn raise_card(&self, asked: &Referent) -> Result<(Card, Raised)> {
        let question = draft::line(&asked.question, QUESTION_CHARS).map_err(|why| {
            anyhow::anyhow!("the question {why}; the card agent reads the item, diff and PR itself")
        })?;
        let question = self.redactor.redact(&question);
        let note = asked.note.as_deref().map(str::trim).filter(|note| !note.is_empty());
        ensure!(
            note.is_none_or(|note| note.chars().count() <= NOTE_CHARS),
            "the note is for what only you know, in at most {NOTE_CHARS} characters"
        );
        let note = note.map(|note| self.redactor.redact(note));
        if asked.merge {
            let item = self.item(asked.item.context("--merge needs --item ID")?)?;
            check_mergeable(&item)?;
            ship::route(&self.repo(&item.repo)?, &item)?;
        }
        self.write(|tx| {
            let item = asked.item.map(|id| existing(tx, id)).transpose()?;
            for &id in &asked.blocks {
                existing(tx, id)?;
            }
            let kind = match &item {
                _ if asked.merge => Kind::Merge,
                Some(item) if item.state == ItemState::Running => Kind::Question,
                _ => Kind::Direction,
            };
            // It may have changed since the look above.
            if let (Kind::Merge, Some(item)) = (kind, &item) {
                check_mergeable(item)?;
            }
            let commit = item.as_ref().and_then(|item| item.commit_sha.clone());
            let same = "state = 'open' AND kind = ?1 AND item_id IS ?2 AND commit_sha IS ?3
                          AND (kind = 'merge' OR question = ?4)
                          AND (item_id IS NOT NULL OR (repo IS ?5 AND pr_url IS ?6))";
            let args =
                params![kind.as_str(), asked.item, commit, question, asked.repo, asked.pr_url];
            if let Some(open) = Record::select(tx, same, args)?.pop() {
                return self.add_to_card(tx, open, note.as_deref(), &asked.blocks);
            }
            let repo = item.as_ref().map(|item| &item.repo).or(asked.repo.as_ref());
            let pr_url = item.as_ref().and_then(|item| item.pr_url.as_ref());
            let seen = item.as_ref().map(Seen::of);
            let sql = "INSERT INTO cards (kind, question, note, repo, item_id, pr_url, commit_sha,
                         seen, blocks, created_at)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
            let args = params![
                kind.as_str(),
                question,
                note,
                repo,
                asked.item,
                pr_url.or(asked.pr_url.as_ref()),
                commit,
                seen.map(|seen| serde_json::to_string(&seen)).transpose()?,
                serde_json::to_string(&asked.blocks)?,
                now()
            ];
            tx.execute(sql, args)?;
            Ok((self.card_changed(tx, tx.last_insert_rowid())?, Raised::New))
        })
    }

    /// Adds what an open card lacks of the same question asked again. Its agent reads the card
    /// anew for a note.
    fn add_to_card(
        &self,
        tx: &Transaction,
        open: Record,
        note: Option<&str>,
        blocks: &[i64],
    ) -> Result<(Card, Raised)> {
        let id = open.id;
        let mut all = open.blocks.clone();
        for &item in blocks {
            if !all.contains(&item) {
                all.push(item);
            }
        }
        let added = all.split_off(open.blocks.len());
        let said = open.note.as_deref().unwrap_or_default();
        let note = note.filter(|note| !said.contains(note));
        if added.is_empty() && note.is_none() {
            return Ok((self.card_in(tx, id)?, Raised::Same));
        }
        if !added.is_empty() {
            let blocks = serde_json::to_string(&[open.blocks, added.clone()].concat())?;
            let sql = "UPDATE cards SET blocks = ?2, revision = revision + 1 WHERE id = ?1";
            tx.execute(sql, params![id, blocks])?;
        }
        if let Some(note) = note {
            let both = format!("{said}\n{note}");
            ensure!(
                both.trim().chars().count() <= NOTE_CHARS,
                "nothing was added: card c{id} asks this already, and its note and this one are \
                 over {NOTE_CHARS} characters together"
            );
            let sql = "UPDATE cards SET note = ?2 WHERE id = ?1";
            tx.execute(sql, params![id, both.trim()])?;
            compose_again(tx, id)?;
        }
        let card = self.card_changed(tx, id)?;
        Ok((card, Raised::Added { blocks: added, note: note.is_some() }))
    }

    pub(crate) fn direction_repo(&self, id: i64) -> Result<Option<String>> {
        self.read(|conn| {
            let sql = "SELECT repo FROM cards WHERE id = ?1 AND kind = 'direction'
                       AND state = 'resolved' AND repo IS NOT NULL";
            Ok(conn.query_row(sql, [id], |row| row.get(0)).optional()?)
        })
    }

    pub fn card(&self, id: i64) -> Result<Card> {
        self.read(|conn| self.card_in(conn, id))
    }

    /// Open cards, longest wait first, then the latest settled ones when asked for.
    pub fn cards(&self, settled: bool) -> Result<Vec<Card>> {
        self.read(|conn| {
            let mut cards = self.cards_where(conn, "state = 'open' ORDER BY id", [])?;
            if settled {
                let filter = "state != 'open' ORDER BY settled_at DESC, id DESC LIMIT ?1";
                cards.extend(self.cards_where(conn, filter, [SETTLED_SHOWN])?);
            }
            Ok(cards)
        })
    }

    pub fn card_messages(&self, id: i64) -> Result<Vec<CardMessage>> {
        self.read(|conn| messages(conn, id))
    }

    /// Adds what the operator says under a card; the card agent answers it there.
    pub fn say_to_card(&self, id: i64, text: &str) -> Result<CardMessage> {
        let text = text.trim();
        ensure!(!text.is_empty(), "a message needs text");
        ensure!(
            text.chars().count() <= MESSAGE_CHARS,
            "a message holds {MESSAGE_CHARS} characters"
        );
        self.write(|tx| {
            Record::open(tx, id)?;
            let said = self.insert_card_message(tx, id, "operator", text)?;
            self.card_changed(tx, id)?;
            Ok(said)
        })
    }

    /// Has the card agent read everything again and write the card anew.
    pub fn recheck_card(&self, id: i64) -> Result<Card> {
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            ensure!(record.kind != Kind::Vision, "Vision proposals are immutable");
            compose_again(tx, id)?;
            self.card_changed(tx, id)
        })
    }

    /// Takes the operator's answer. It is what authorizes a merge or approves a document, and
    /// the one time a card reaches the orchestrator.
    pub fn resolve_card(&self, id: i64, answer: &Answer) -> Result<Card> {
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            if let Some(why) = record.overtaken(tx)? {
                bail!("card c{id} no longer fits: {why}");
            }
            let resolution = self.resolution(&record, answer)?;
            if let (Effect::Merge, Some(why)) = (resolution.effect, record.withheld(tx)?) {
                bail!("card c{id} cannot authorize a merge now: {why}");
            }
            settle(tx, id, State::Resolved, Some(&resolution), None)?;
            if let Answer::Vision { repo, base, .. } = answer {
                self.decide_vision(tx, &record, repo, *base, resolution.effect)?;
            }
            let told = self.carry_out(tx, &record, &resolution)?;
            if let Some(line) = handed_back(tx, &record, &resolution, &told)? {
                self.insert_chat(tx, "event", &line, false)?;
            }
            self.card_changed(tx, id)
        })
    }

    /// Brings an answer to what acts on it. Returns the items it was handed to.
    fn carry_out(&self, tx: &Transaction, card: &Record, answer: &Resolution) -> Result<Vec<Item>> {
        match card.kind {
            Kind::Direction | Kind::Question | Kind::Vision => {}
            // A yes lies where `aeon merge` looks for one: see `merge_verdict`.
            Kind::Merge if answer.effect == Effect::Merge => {}
            Kind::Merge => self.take_back(tx, card)?,
            Kind::Profile => {
                let suggestion = card.suggestion_id.context("a profile card has a suggestion")?;
                self.decide_profile(tx, suggestion, answer.effect == Effect::Approve)?;
            }
        }
        let items = answers::recipients(tx, card)?;
        answers::hand_out(tx, card.id, &items)?;
        Ok(items)
    }

    /// Marks the permissions that the refusal on card `no` ends. One that a merge has used is past.
    fn take_back(&self, tx: &Transaction, no: &Record) -> Result<()> {
        let args = params![no.item_id, no.repo, no.commit_sha];
        for earlier in Record::select(tx, MERGES_ANSWERED, args)? {
            let granted = earlier.resolution.is_some_and(|answer| answer.effect == Effect::Merge);
            let item = earlier.item_id.map(|item| items::load(tx, item)).transpose()?.flatten();
            let merged = item.is_some_and(|item| item.merged_at.is_some());
            if !granted || merged || earlier.taken_back_by.is_some() {
                continue;
            }
            let sql = "UPDATE cards SET taken_back_by = ?2 WHERE id = ?1";
            tx.execute(sql, [earlier.id, no.id])?;
            self.card_changed(tx, earlier.id)?;
        }
        Ok(())
    }

    fn resolution(&self, record: &Record, answer: &Answer) -> Result<Resolution> {
        match answer {
            Answer::Words(words) | Answer::Said { text: words, .. } => {
                if let Answer::Said { revision, .. } = answer {
                    check_current(record, *revision)?;
                }
                let words = words.trim();
                ensure!(!words.is_empty(), "an answer needs text");
                ensure!(
                    words.chars().count() <= WORDS_CHARS,
                    "an answer holds at most {WORDS_CHARS} characters"
                );
                let words = Some(self.redactor.redact(words));
                Ok(Resolution { label: None, words, effect: record.kind.words() })
            }
            Answer::Choice { label, revision } | Answer::Vision { label, revision, .. } => {
                ensure!(
                    matches!(answer, Answer::Vision { .. }) == (record.kind == Kind::Vision),
                    "a Vision choice requires its repository and base"
                );
                check_current(record, *revision)?;
                let choice = record.choices().into_iter().find(|choice| choice.label == *label);
                let choice = choice
                    .with_context(|| format!("card c{} has no option `{label}`", record.id))?;
                Ok(Resolution { label: Some(choice.label), words: None, effect: choice.effect })
            }
        }
    }

    /// Takes back a card in the caller's transaction, if it is still open. Whether it was.
    pub(crate) fn withdraw_open_card(&self, tx: &Transaction, id: i64, why: &str) -> Result<bool> {
        let sql = "SELECT state = 'open' FROM cards WHERE id = ?1";
        let open: Option<bool> = tx.query_row(sql, [id], |row| row.get(0)).optional()?;
        if open != Some(true) {
            return Ok(false);
        }
        settle(tx, id, State::Withdrawn, None, Some(why))?;
        self.card_changed(tx, id)?;
        Ok(true)
    }

    pub fn withdraw_card(&self, id: i64, why: Option<&str>) -> Result<Card> {
        let why = why.map(|why| clip(&self.redactor.redact(why.trim()), QUESTION_CHARS));
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            ensure!(
                record.kind != Kind::Profile,
                "use `aeon profile withdraw` to take back a profile suggestion"
            );
            settle(tx, id, State::Withdrawn, None, why.as_deref().filter(|why| !why.is_empty()))?;
            self.card_changed(tx, id)
        })
    }

    /// Closes the cards whose subject is gone, so that nobody spends thought on them. One that
    /// other items wait for stays, and the orchestrator hears of it.
    pub(crate) fn overtake_cards(&self) -> Result<()> {
        let changed = self.read(|conn| {
            let mut changed = Vec::new();
            for record in Record::select(conn, "state = 'open' AND item_id IS NOT NULL", [])? {
                // Most cards fit all along, and this runs at every tick.
                let moot = record.moot(conn)?.map(|moot| moot.why);
                if moot != record.moot || record.overtaken(conn)?.is_some() {
                    changed.push(record.id);
                }
            }
            Ok(changed)
        })?;
        for id in changed {
            self.write(|tx| {
                // The operator may have answered, or the item come back, since the look above.
                let record = Record::find(tx, id)?.filter(|card| card.state == State::Open);
                record.map_or(Ok(()), |record| self.follow_item(tx, &record))
            })?;
        }
        Ok(())
    }

    fn follow_item(&self, tx: &Transaction, record: &Record) -> Result<()> {
        let id = record.id;
        let moot = record.moot(tx)?;
        let held = record.held(tx)?;
        let names = held.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(", ");
        let wait = if held.len() == 1 { "waits" } else { "wait" };
        let line = match &moot {
            Some(moot) if moot.decided || held.is_empty() => {
                settle(tx, id, State::Overtaken, None, Some(&moot.why))?;
                // Everything else that overtakes a card, the orchestrator did or was told.
                let said = !held.is_empty() || record.pull_ended().as_ref() == Some(&moot.why);
                let mut line = format!("{} no longer fits: {}.", record.name(), moot.why);
                if !held.is_empty() {
                    line.push_str(&format!(" {names} no longer {wait} for it."));
                }
                said.then_some(line)
            }
            Some(moot) if record.moot.as_ref() != Some(&moot.why) => Some(format!(
                "{} no longer fits: {}. It stays open, because {names} still {wait} for its \
                 answer. Leave it to the operator, or ask anew with --blocks and then take it back \
                 with `aeon card withdraw {id}`, which lets them go on.",
                record.name(),
                moot.why
            )),
            _ => None,
        };
        tx.execute("UPDATE cards SET moot = ?2 WHERE id = ?1", params![id, moot.map(|m| m.why)])?;
        self.card_changed(tx, id)?;
        if let Some(line) = line {
            self.insert_chat(tx, "event", &line, false)?;
        }
        Ok(())
    }

    /// What the last answered merge card about this item, or about the same commit, says of
    /// merging it as it is now.
    pub(crate) fn merge_verdict(&self, item: &Item) -> Result<Option<MergeVerdict>> {
        let filter = format!("{MERGES_ANSWERED} ORDER BY settled_after DESC, id DESC LIMIT 1");
        let args = params![item.id, item.repo, item.commit_sha];
        let last = self.read(|conn| Ok(Record::select(conn, &filter, args)?.pop()))?;
        let Some(record) = last else { return Ok(None) };
        let card = record.id;
        let answer = record.resolution.context("a resolved card has an answer")?;
        let this_commit = record.commit_sha == item.commit_sha;
        if answer.effect == Effect::Merge {
            if !this_commit || record.item_id != Some(item.id) {
                return Ok(None);
            }
            let unseen = || format!("card c{card} was answered Merge, but shows no merge");
            let shown = record.evidence.with_context(unseen)?;
            let into = shown.lands.with_context(unseen)?.into;
            let shown = Shown { into, from: shown.from.with_context(unseen)? };
            let label = answer.label.context("a merge approval has a chosen option")?;
            return Ok(Some(MergeVerdict::Granted { card, label, shown }));
        }
        let said = answer.label.or(answer.words).context("an answer has content")?;
        let after = record.settled_after.context("an answer has its place in the events")?;
        let said = clip(&said, QUESTION_CHARS);
        Ok(Some(MergeVerdict::Refused(Refusal { card, said, after, this_commit })))
    }

    /// Gives every profile suggestion the operator can decide its card.
    pub(crate) fn raise_profile_cards(&self, tx: &Transaction) -> Result<()> {
        let sql = "INSERT INTO cards (kind, question, repo, suggestion_id, created_at)
                   SELECT 'profile', 'Apply this change to the '
                       || COALESCE('`' || repo || '`', 'global') || ' profile?', repo, id, ?1
                   FROM profile_suggestions WHERE announcement IS NOT NULL
                     AND id NOT IN (SELECT suggestion_id FROM cards WHERE suggestion_id IS NOT NULL)
                   RETURNING id";
        let mut query = tx.prepare(sql)?;
        let raised: Vec<i64> =
            query.query_map([now()], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in raised {
            self.card_changed(tx, id)?;
        }
        Ok(())
    }

    /// Follows a suggestion that was decided in chat or on the profile page, or withdrawn.
    pub(crate) fn settle_profile_card(
        &self,
        tx: &Transaction,
        suggestion: i64,
        approved: Option<bool>,
    ) -> Result<()> {
        let sql = "SELECT id FROM cards WHERE suggestion_id = ?1 AND state = 'open'";
        let Some(id) = tx.query_row(sql, [suggestion], |row| row.get(0)).optional()? else {
            return Ok(());
        };
        let decided = |approve| {
            let effect = if approve { Effect::Approve } else { Effect::Reject };
            let label = Kind::Profile.fixed().iter().find(|fixed| fixed.effect == effect);
            let label = label.map(|fixed| fixed.label.to_string());
            Resolution { label, words: None, effect }
        };
        match approved.map(decided) {
            Some(answer) => settle(tx, id, State::Resolved, Some(&answer), None)?,
            None => settle(tx, id, State::Withdrawn, None, None)?,
        }
        self.card_changed(tx, id).map(|_| ())
    }

    /// Saves the card agent's text as the card. Returns what its agent should know about it, or
    /// everything that is wrong with what it asks.
    pub(crate) fn write_card(
        &self,
        id: i64,
        home: &Path,
        text: &str,
    ) -> Result<(Card, Vec<String>)> {
        let record = self.read(|conn| Record::open(conn, id))?;
        ensure!(record.kind != Kind::Vision, "Vision proposals are immutable");
        let refused =
            |errors: Vec<String>| anyhow::anyhow!("not saved:\n- {}", errors.join("\n- "));
        let text = self.redactor.redact(text);
        let (ask, canvas) = draft::split(&text).map_err(|why| refused(vec![why]))?;
        let mut notes = Vec::new();
        let mut body = ask.check(record.kind, &self.redactor, &mut notes).map_err(refused)?;

        let item = record.item_id.map(|id| self.item(id)).transpose()?;
        let (owner, dir) = (shelf_of(record.item_id), shelf_dir_of(id));
        let shelf = |path: &str| assets::open(home, owner, path);
        let said = |quote: &str| match &item {
            Some(item) => self.worker_said(item, quote),
            None => Ok(None),
        };
        let sources = Sources { shelf: &shelf, said: &said };
        let canvas = canvas::read(&canvas::plain(canvas), &dir, &sources);
        let written = canvas.written();
        if written > canvas::TEXT_BYTES {
            let (has, most) = (written.div_ceil(1024), canvas::TEXT_BYTES / 1024);
            let why = format!("the canvas has {has} KB of text, at most {most} besides its pages");
            return Err(refused(vec![why]));
        }
        notes.extend(canvas.notes);
        if let Some(claims) = &canvas.claims {
            let diff = evidence::pinned(home, &record)?.filter(|_| record.reach.is_some());
            let patch = diff.as_ref().map(|diff| Patch::parse(&diff.diff, !diff.truncated));
            body.facets = Some(facets::draw(claims, patch.as_ref(), &mut notes));
        }
        body.canvas = canvas.blocks;

        // The pages are there before the card shows them, and the old ones until it does not.
        for page in &canvas.pages {
            page.publish(home, owner)?;
        }
        let saved = self.write(|tx| {
            let now = Record::open(tx, id)?;
            ensure!(now.evidence == record.evidence, "the diff changed meanwhile; read it again");
            let shown = now.body.as_ref();
            let same = shown.is_some_and(|shown| body.shows_the_same(shown));
            body.rewrite = shown.and_then(|shown| Rewrite::of(shown, &body, now.spent.runs));
            let item = now.item_id.map(|item| items::load(tx, item)).transpose()?.flatten();
            let seen = item.map(|item| serde_json::to_string(&Seen::of(&item))).transpose()?;
            let sql = "UPDATE cards SET body = ?2, seen = ?3, revision = revision + ?4,
                         saves = saves + 1, problem = NULL WHERE id = ?1";
            tx.execute(sql, params![id, serde_json::to_string(&body)?, seen, !same])?;
            let card = self.card_changed(tx, id)?;
            // Last, so that nothing is written beside a card that stays as it was.
            evidence::keep(home, id, WRITTEN, &text)?;
            Ok(card)
        });
        let clear_pages = |card: &Card| {
            let shown: Vec<&str> = card.canvas.iter().filter_map(Block::page).collect();
            page::sweep(home, owner, &dir, &shown)
        };
        let card = match saved {
            Ok(card) => card,
            Err(err) => {
                // Nothing shows the pages that were to come with it.
                let cleared = self.card(id).and_then(|card| clear_pages(&card));
                return Err(match cleared {
                    Ok(()) => err,
                    Err(also) => err.context(format!("its new pages were left behind: {also:#}")),
                });
            }
        };
        clear_pages(&card)?;
        notes.extend(self.card_gaps(&card, home)?);
        Ok((card, notes))
    }

    /// Finds `quote` in what the item's worker said, its report first.
    fn worker_said(&self, item: &Item, quote: &str) -> Result<Option<Source>> {
        if item.result.as_ref().is_some_and(|report| proof::holds(report, quote)) {
            return Ok(Some(Source::Report));
        }
        let log = self.item_log(item.id, None, LOG_SEARCHED)?;
        Ok(log.iter().any(|entry| proof::holds(&entry.text, quote)).then_some(Source::Log))
    }

    /// What a saved card could still show, for its agent to judge: a thin card is no mistake.
    fn card_gaps(&self, card: &Card, home: &Path) -> Result<Vec<String>> {
        let mut gaps = Vec::new();
        let unread: Vec<&str> = card
            .facets
            .iter()
            .filter(|facet| facet.level.is_none())
            .map(|facet| facet.key.as_str())
            .collect();
        if !unread.is_empty() {
            gaps.push(format!("facets not checked: {}", unread.join(", ")));
        }
        // A profile card shows the change itself.
        if card.kind == Kind::Profile {
            return Ok(gaps);
        }
        if card.canvas.is_empty() {
            gaps.push("the canvas is empty: the operator has only the question".into());
        }
        let visual = |block: &Block| match block {
            Block::Pair { .. } => true,
            Block::File { file, .. } => {
                assets::Kind::of_name(&file.path).is_some_and(assets::Kind::is_visual)
            }
            _ => false,
        };
        if !card.canvas.iter().any(visual) {
            let shelf = assets::shelf(home, self, shelf_of(card.item_id))?;
            let count = shelf.assets.iter().filter(|asset| asset.kind.is_visual()).count();
            let files: Vec<&str> = shelf.assets.iter().map(|asset| asset.path.as_str()).collect();
            match proof::pairs(&files).first() {
                Some((before, after)) => {
                    gaps.push(format!("not used: `{before}` and `{after}` on the shelf"));
                }
                None if count > 0 => {
                    gaps.push(format!("not used: {count} pictures or recordings on the shelf"));
                }
                None => {}
            }
        }
        if let Some(frontend) = &card.unpictured {
            gaps.push(format!(
                "the merge changes the interface (`{}`) and no `compare` shows it before and \
                 after: the operator is told so",
                frontend.first
            ));
        }
        if !card.backed {
            gaps.push("nothing on it can be checked: the operator is told so".into());
        }
        Ok(gaps)
    }

    /// Says under a card what Aeon could not do for it.
    fn note_on_card(&self, id: i64, text: &str) -> Result<()> {
        self.write(|tx| self.insert_card_message(tx, id, "note", text).map(|_| ()))
    }

    fn insert_card_message(
        &self,
        tx: &Transaction,
        id: i64,
        role: &str,
        text: &str,
    ) -> Result<CardMessage> {
        assert!(
            matches!(role, "operator" | "agent" | "note" | "revision"),
            "unknown card role {role}"
        );
        let text = clip(&self.redactor.redact(text), MESSAGE_CHARS);
        let at = now();
        let sql = "INSERT INTO card_messages (card_id, role, text, at, answered)
                   VALUES (?1, ?2, ?3, ?4, ?5)";
        tx.execute(sql, params![id, role, text, at, role != "operator"])?;
        let message =
            CardMessage { id: tx.last_insert_rowid(), card_id: id, role: role.into(), text, at };
        append_event(tx, "card_message", None, serde_json::to_value(&message)?)?;
        Ok(message)
    }

    /// Tells the live stream how a card looks now.
    fn card_changed(&self, tx: &Transaction, id: i64) -> Result<Card> {
        let card = self.card_in(tx, id)?;
        if card.kind == Kind::Vision {
            append_event(tx, "profile", None, serde_json::json!({"repo": card.repo}))?;
        }
        append_event(tx, "card", card.item_id, serde_json::to_value(&card)?)?;
        Ok(card)
    }

    fn card_in(&self, conn: &Connection, id: i64) -> Result<Card> {
        self.cards_where(conn, "id = ?1", [id])?.pop().with_context(|| format!("no card c{id}"))
    }

    fn cards_where(
        &self,
        conn: &Connection,
        filter: &str,
        args: impl rusqlite::Params,
    ) -> Result<Vec<Card>> {
        let records = Record::select(conn, filter, args)?;
        let waiting = Waiting::load(conn)?;
        let view = |record: Record| {
            if record.state != State::Open {
                let told = answers::told(conn, record.id)?;
                return Ok(record.view(None, Vec::new(), told, None, None));
            }
            let stale = match record.suggestion_id {
                Some(id) => self
                    .suggested_profile_moved(conn, id)?
                    .then(|| "the profile changed since this was suggested".into()),
                None => record.item_moved(conn)?.or_else(|| record.pull_ended()),
            };
            let grants = match record.suggestion_id {
                Some(id) => self.suggested_authority(conn, id)?,
                None => None,
            };
            let (work, blocks) = (work(conn, &record)?, waiting.on(&record));
            let withheld = record.withheld(conn)?;
            Ok(Card { grants, ..record.view(work, blocks, Vec::new(), stale, withheld) })
        };
        records.into_iter().map(view).collect()
    }
}

/// What the operator still has to answer, as one line of the orchestrator's saved state.
pub(crate) fn open_line(conn: &Connection) -> Result<Option<String>> {
    let sql = "SELECT id, item_id FROM cards
               WHERE state = 'open' AND kind != 'profile' ORDER BY id";
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map([], |row| {
        let (id, item): (i64, Option<i64>) = (row.get(0)?, row.get(1)?);
        Ok(item.map_or(format!("c{id}"), |item| format!("c{id} (#{item})")))
    })?;
    let open = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((!open.is_empty()).then(|| format!("Asked, unanswered (`aeon cards`): {}", open.join(", "))))
}

/// What the orchestrator is told about an answer, if it was the one asking.
fn handed_back(
    conn: &Connection,
    record: &Record,
    answer: &Resolution,
    told: &[Item],
) -> Result<Option<String>> {
    let id = record.id;
    let mut line = match (&answer.label, &answer.words) {
        (_, Some(words)) => {
            format!("{} answered in the operator's words: \"{words}\".", record.name())
        }
        // Aeon applied or dropped the profile itself, which chat says already.
        _ if record.kind == Kind::Profile => return Ok(None),
        (Some(label), None) => {
            let mut line = format!("{} answered: {label}", record.name());
            if let Some(offer) = record.body.iter().flat_map(|body| &body.options).find(|offer| {
                record.kind == Kind::Merge && offer.label == *label && !offer.detail.is_empty()
            }) {
                line.push_str(&format!(" ({})", offer.detail));
            }
            format!("{line}.")
        }
        (None, None) => bail!("card c{id} has an answer without content"),
    };
    let next = match (answer.effect, record.item_id) {
        (Effect::Merge, Some(item)) => {
            let commit: String =
                record.commit_sha.as_deref().unwrap_or_default().chars().take(7).collect();
            if answer.label.as_deref() == Some(MERGE.label) {
                format!(" The operator authorized merging {commit}: run `aeon merge {item}`.")
            } else {
                format!(
                    " This choice is marked as authorizing merging {commit}. Follow the full answer, and run \
                     `aeon merge {item}` if it approves merging now. If the answer delays or \
                     conditions the merge itself, ask for fresh approval when ready."
                )
            }
        }
        (Effect::Defer, _) => " Use your own judgement.".into(),
        _ if record.kind == Kind::Merge => " This is no authority to merge.".into(),
        _ => String::new(),
    };
    line.push_str(&next);
    line.push_str(&handed_to(told));
    line.push_str(&format!(" It asked: {}", record.question));
    let talked: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM card_messages WHERE card_id = ?1 AND role = 'operator')",
        [id],
        |row| row.get(0),
    )?;
    if talked {
        line.push_str(&format!(" (talked over: aeon card show {id})"));
    }
    Ok(Some(line))
}

/// Who has the answer already, so that the orchestrator neither repeats it nor forgets those
/// that nobody runs any more.
fn handed_to(items: &[Item]) -> String {
    let (open, ended): (Vec<&Item>, Vec<&Item>) =
        items.iter().partition(|item| item.state.is_open());
    let names = |items: &[&Item]| {
        items.iter().map(|item| format!("#{}", item.id)).collect::<Vec<_>>().join(", ")
    };
    let mut text = String::new();
    if !open.is_empty() {
        text.push_str(&format!(" Aeon hands it to {}.", names(&open)));
    }
    match ended.len() {
        0 => {}
        1 => text.push_str(&format!(" {} gets it once you retry it.", names(&ended))),
        _ => text.push_str(&format!(" {} get it once you retry them.", names(&ended))),
    }
    text
}

/// Has the card agent read everything again, however often it failed before.
fn compose_again(tx: &Transaction, id: i64) -> Result<()> {
    let sql = "UPDATE cards SET compose = 1, tries = 0, problem = NULL WHERE id = ?1";
    tx.execute(sql, [id])?;
    Ok(())
}

fn existing(conn: &Connection, id: i64) -> Result<Item> {
    items::load(conn, id)?.with_context(|| format!("no item #{id}"))
}

/// An answer is only to the card that the operator had before them.
fn check_current(record: &Record, revision: i64) -> Result<()> {
    let id = record.id;
    ensure!(
        revision == record.revision,
        "card c{id} changed while you were reading it; look again"
    );
    Ok(())
}

fn check_mergeable(item: &Item) -> Result<()> {
    let id = item.id;
    ensure!(item.state == ItemState::Succeeded, "item #{id} is {}", item.state.as_str());
    ensure!(item.merged_at.is_none(), "item #{id} is already merged");
    ensure!(item.commit_sha.is_some(), "item #{id} recorded no commit to merge");
    Ok(())
}

/// What the card agent has still to do for an open card.
fn work(conn: &Connection, record: &Record) -> Result<Option<&'static str>> {
    if record.compose {
        return Ok(Some("composing"));
    }
    let sql = "SELECT EXISTS(SELECT 1 FROM card_messages WHERE card_id = ?1 AND answered = 0)";
    let asked = conn.prepare_cached(sql)?.query_row([record.id], |row| row.get(0))?;
    Ok(if asked { Some("replying") } else { None })
}

fn settle(
    tx: &Transaction,
    id: i64,
    state: State,
    resolution: Option<&Resolution>,
    why: Option<&str>,
) -> Result<()> {
    assert_ne!(state, State::Open, "a settled card does not reopen");
    let resolution = resolution.map(serde_json::to_string).transpose()?;
    // Events order chat and answers exactly; timestamps do not.
    let sql = "UPDATE cards SET state = ?2, resolution = ?3, settled_why = ?4, settled_at = ?5,
                 settled_after = (SELECT COALESCE(MAX(id), 0) FROM events), compose = 0
               WHERE id = ?1 AND state = 'open'";
    let changed = tx.execute(sql, params![id, state.as_str(), resolution, why, now()])?;
    ensure!(changed == 1, "card c{id} is settled already");
    tx.execute("UPDATE card_messages SET answered = 1 WHERE card_id = ?1", [id])?;
    Ok(())
}

fn messages(conn: &Connection, id: i64) -> Result<Vec<CardMessage>> {
    select_messages(conn, "card_id = ?1", id)
}

/// `filter` is SQL of ours, with the card as its one argument.
fn select_messages(conn: &Connection, filter: &str, id: i64) -> Result<Vec<CardMessage>> {
    let sql = "SELECT id, card_id, role, text, at FROM card_messages WHERE";
    let mut query = conn.prepare_cached(&format!("{sql} {filter} ORDER BY id"))?;
    let rows = query.query_map([id], |row| {
        Ok(CardMessage {
            id: row.get(0)?,
            card_id: row.get(1)?,
            role: row.get(2)?,
            text: row.get(3)?,
            at: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
