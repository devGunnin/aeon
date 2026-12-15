//! The decision inbox. Whatever needs the operator is one card: a referent the orchestrator
//! hands over, a body the card agent writes, the talk under it, and one answer.

mod agent;
mod draft;
mod evidence;
mod facets;
mod patch;
mod proof;
mod pulls;
mod record;
#[cfg(test)]
mod tests;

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
use draft::{Draft, Rules};
pub(crate) use evidence::evidence;
use patch::Patch;
use proof::{Proof, Source, Sources};
pub(crate) use pulls::watch as watch_pulls;
use record::{Record, Seen, Waiting};

const QUESTION_CHARS: usize = 300;
const NOTE_CHARS: usize = 1500;
const WORDS_CHARS: usize = 4000;
const MESSAGE_CHARS: usize = 4000;
/// The latest lines of an item's log that a quote is looked for in.
const LOG_SEARCHED: i64 = 1000;
/// Settled cards a list still shows.
const SETTLED_SHOWN: i64 = 100;

/// What an answer does. The kinds differ in this and in nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Decision,
    /// About an item whose worker is running, and so waiting.
    Question,
    /// Approving it authorizes `aeon merge` for the commit it was raised at.
    Merge,
    /// Approving it applies a suggested profile.
    Profile,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Decision, Kind::Question, Kind::Merge, Kind::Profile];

    fn as_str(self) -> &'static str {
        match self {
            Kind::Decision => "decision",
            Kind::Question => "question",
            Kind::Merge => "merge",
            Kind::Profile => "profile",
        }
    }

    /// The answers every card of this kind has.
    fn fixed(self) -> &'static [(&'static str, &'static str, Effect)] {
        match self {
            Kind::Decision | Kind::Question => {
                &[("You decide", "leave it to the orchestrator", Effect::Defer)]
            }
            Kind::Merge => &[
                ("Merge", "authorizes this commit, no other", Effect::Merge),
                ("Not yet", "nothing is merged", Effect::Answer),
            ],
            Kind::Profile => &[
                ("Approve", "agents follow it from now on", Effect::Approve),
                ("Reject", "the profile stays as it is", Effect::Reject),
            ],
        }
    }

    /// How many answers the card agent adds.
    fn offers(self) -> (usize, usize) {
        match self {
            Kind::Decision | Kind::Question => (2, draft::MAX_OPTIONS),
            Kind::Merge => (0, draft::MAX_OPTIONS - 2),
            Kind::Profile => (0, 0),
        }
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Only tells the orchestrator.
    Answer,
    /// Tells it to use its own judgement.
    Defer,
    Merge,
    Approve,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    pub pros: Vec<String>,
    pub cons: Vec<String>,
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
    pub key: &'static str,
    pub label: &'static str,
    pub level: Option<u8>,
    pub value: String,
    basis: Option<facets::Basis>,
    evidence: Vec<facets::Evidence>,
    missed: facets::Missed,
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
    /// Set for a merge card once Aeon has read what the merge brings.
    pub lands: Option<Lands>,
    pub title: Option<String>,
    /// What this is, in a line or two.
    pub about: Option<String>,
    /// For and against what the title asks; an option can have its own.
    pub pros: Vec<String>,
    pub cons: Vec<String>,
    pub options: Vec<Choice>,
    pub suggest: Option<String>,
    /// Empty when the card is about no change.
    pub facets: Vec<FacetView>,
    /// The evidence. A written card without any says so.
    pub proof: Vec<Proof>,
    /// Counts the times the card was written. An answer names the one the operator read.
    pub revision: i64,
    /// `composing` or `replying` while the card agent has work to do.
    pub work: Option<&'static str>,
    /// Why the card agent did not write the card.
    pub problem: Option<String>,
    /// Open items that cannot go on before the answer.
    pub blocks: Vec<i64>,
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
    /// `operator`, `agent`, or `note` when Aeon has to say why there is no reply.
    pub role: String,
    pub text: String,
    pub at: i64,
}

/// The operator's last word on a merge, given on a card.
#[derive(Debug, PartialEq)]
pub(crate) enum MergeVerdict {
    Granted {
        card: i64,
        /// The commit the change on the card started from, if it showed one.
        shown_from: Option<String>,
    },
    Refused(Refusal),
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
    Words(String),
}

/// A card's own directory: the pinned diff, and where its agent works.
pub(crate) fn card_dir(home: &Path, id: i64) -> PathBuf {
    assert!(id > 0, "card ids start at 1");
    home.join("cards").join(id.to_string())
}

/// Whose asset shelf has the pictures of a card.
fn shelf_of(item: Option<i64>) -> Owner {
    item.map_or(Owner::Orchestrator, Owner::Item)
}

impl Store {
    /// Puts a question in the inbox. The same open question twice is one card (`false`).
    pub fn raise_card(&self, asked: &Referent) -> Result<(Card, bool)> {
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
                _ => Kind::Decision,
            };
            // It may have changed since the look above.
            if let (Kind::Merge, Some(item)) = (kind, &item) {
                check_mergeable(item)?;
            }
            let commit = item.as_ref().and_then(|item| item.commit_sha.clone());
            let sql = "SELECT id FROM cards WHERE state = 'open' AND kind = ?1 AND item_id IS ?2
                         AND commit_sha IS ?3 AND (kind = 'merge' OR question = ?4)";
            let args = params![kind.as_str(), asked.item, commit, question];
            let same: Option<i64> = tx.query_row(sql, args, |row| row.get(0)).optional()?;
            if let Some(id) = same {
                return Ok((self.card_in(tx, id)?, false));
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
            Ok((self.card_changed(tx, tx.last_insert_rowid())?, true))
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
            Record::open(tx, id)?;
            tx.execute(
                "UPDATE cards SET compose = 1, tries = 0, problem = NULL WHERE id = ?1",
                [id],
            )?;
            self.card_changed(tx, id)
        })
    }

    /// Takes the operator's answer. It is what authorizes a merge or applies a profile, and
    /// the one time a card reaches the orchestrator.
    pub fn resolve_card(&self, id: i64, answer: &Answer) -> Result<Card> {
        self.write(|tx| {
            let record = Record::open(tx, id)?;
            if let Some(why) = record.overtaken(tx)? {
                bail!("card c{id} no longer fits: {why}");
            }
            let resolution = self.resolution(&record, answer)?;
            settle(tx, id, State::Resolved, Some(&resolution), None)?;
            if let Some(suggestion) = record.suggestion_id {
                self.decide_profile(tx, suggestion, resolution.effect == Effect::Approve)?;
            }
            if record.kind == Kind::Merge && resolution.effect != Effect::Merge {
                self.take_back(tx, &record)?;
            }
            if let Some(line) = handed_back(tx, &record, &resolution)? {
                self.insert_chat(tx, "event", &line, false)?;
            }
            self.card_changed(tx, id)
        })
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
            Answer::Words(words) => {
                let words = words.trim();
                ensure!(!words.is_empty(), "an answer needs text");
                ensure!(
                    words.chars().count() <= WORDS_CHARS,
                    "an answer holds at most {WORDS_CHARS} characters"
                );
                // Words never merge or approve: only the option that says so does.
                let effect = match record.kind {
                    Kind::Profile => Effect::Reject,
                    _ => Effect::Answer,
                };
                let words = Some(self.redactor.redact(words));
                Ok(Resolution { label: None, words, effect })
            }
            Answer::Choice { label, revision } => {
                ensure!(
                    *revision == record.revision,
                    "card c{} changed while you were reading it; look again",
                    record.id
                );
                let choice = record.choices().into_iter().find(|choice| choice.label == *label);
                let choice = choice
                    .with_context(|| format!("card c{} has no option `{label}`", record.id))?;
                Ok(Resolution { label: Some(choice.label), words: None, effect: choice.effect })
            }
        }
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

    /// Closes the cards whose subject is gone, so that nobody spends thought on them.
    pub(crate) fn overtake_cards(&self) -> Result<()> {
        let gone = self.read(|conn| {
            let mut gone = Vec::new();
            for record in Record::select(conn, "state = 'open' AND item_id IS NOT NULL", [])? {
                if record.overtaken(conn)?.is_some() {
                    gone.push(record.id);
                }
            }
            Ok(gone)
        })?;
        for id in gone {
            self.write(|tx| {
                // The operator may have answered, or the item come back, since the look above.
                let record = Record::find(tx, id)?.filter(|card| card.state == State::Open);
                let Some(record) = record else { return Ok(()) };
                if let Some(why) = record.overtaken(tx)? {
                    settle(tx, id, State::Overtaken, None, Some(&why))?;
                    self.card_changed(tx, id)?;
                    // Everything else that overtakes a card, the orchestrator did or was told.
                    if record.pull_ended().as_ref() == Some(&why) {
                        let line = format!("{} no longer fits: {why}.", record.name());
                        self.insert_chat(tx, "event", &line, false)?;
                    }
                }
                Ok(())
            })?;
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
            let granted = this_commit && record.item_id == Some(item.id);
            let shown_from = record.evidence.and_then(|shown| shown.from);
            return Ok(granted.then_some(MergeVerdict::Granted { card, shown_from }));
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
            let label = Kind::Profile.fixed().iter().find(|(.., does)| *does == effect);
            let label = label.map(|(label, ..)| (*label).to_string());
            Resolution { label, words: None, effect }
        };
        match approved.map(decided) {
            Some(answer) => settle(tx, id, State::Resolved, Some(&answer), None)?,
            None => settle(tx, id, State::Withdrawn, None, None)?,
        }
        self.card_changed(tx, id).map(|_| ())
    }

    /// Saves the card agent's text as the card, or returns everything wrong with it.
    pub(crate) fn write_card(&self, id: i64, home: &Path, text: &str) -> Result<Card> {
        let draft: Draft = serde_json::from_str(&self.redactor.redact(text))
            .context("the card is not the JSON object described in your instructions")?;
        let record = self.read(|conn| Record::open(conn, id))?;
        let diff = evidence::pinned(home, &record)?.filter(|_| record.reach.is_some());
        let patch = diff.as_ref().map(|diff| Patch::parse(&diff.diff, !diff.truncated));
        let fixed: Vec<&str> = record.kind.fixed().iter().map(|(label, ..)| *label).collect();
        let (min_options, max_options) = record.kind.offers();
        let item = record.item_id.map(|id| self.item(id)).transpose()?;
        let shelf = |path: &str| assets::open(home, shelf_of(record.item_id), path);
        let said = |quote: &str| match &item {
            Some(item) => self.worker_said(item, quote),
            None => Ok(None),
        };
        let rules = Rules {
            fixed: &fixed,
            min_options,
            max_options,
            patch: patch.as_ref(),
            sources: Sources { shelf: &shelf, said: &said },
        };
        let body = draft
            .check(&rules)
            .map_err(|errors| anyhow::anyhow!("not saved:\n- {}", errors.join("\n- ")))?;
        self.write(|tx| {
            let now = Record::open(tx, id)?;
            ensure!(now.evidence == record.evidence, "the diff changed meanwhile; read it again");
            let item = now.item_id.map(|item| items::load(tx, item)).transpose()?.flatten();
            let seen = item.map(|item| serde_json::to_string(&Seen::of(&item))).transpose()?;
            let sql = "UPDATE cards SET body = ?2, seen = ?3, revision = revision + 1,
                         problem = NULL WHERE id = ?1";
            tx.execute(sql, params![id, serde_json::to_string(&body)?, seen])?;
            self.card_changed(tx, id)
        })
    }

    /// Finds `quote` in what the item's worker said, its report first.
    fn worker_said(&self, item: &Item, quote: &str) -> Result<Option<Source>> {
        if item.result.as_ref().is_some_and(|report| proof::holds(report, quote)) {
            return Ok(Some(Source::Report));
        }
        let log = self.item_log(item.id, None, LOG_SEARCHED)?;
        Ok(log.iter().any(|entry| proof::holds(&entry.text, quote)).then_some(Source::Log))
    }

    /// What a saved card still lacks, for its agent: a thin card is accepted, not passed over.
    pub(crate) fn card_gaps(&self, card: &Card, home: &Path) -> Result<Vec<String>> {
        let mut gaps = Vec::new();
        if card.about.is_none() {
            gaps.push("about: what this is, for an operator who has not heard of it".into());
        }
        let sides = card.options.iter().flat_map(|option| [&option.pros, &option.cons]);
        if sides.chain([&card.pros, &card.cons]).all(|side| side.is_empty()) {
            gaps.push("pros and cons: what speaks for it and what against".into());
        }
        // A profile card shows the change itself.
        if card.proof.is_empty() && card.kind != Kind::Profile {
            let shelf = assets::shelf(home, self, shelf_of(card.item_id))?;
            let visual = shelf.assets.iter().filter(|asset| asset.kind.is_visual()).count();
            gaps.push(match (proof::pairs(&shelf.assets).first(), visual) {
                (Some((before, after)), _) => {
                    format!("proof: the shelf has `{before}` and `{after}`")
                }
                (None, 0) => "proof: a picture from the pull request, a measurement or test \
                              output; the operator sees an empty place for it"
                    .into(),
                (None, _) => format!("proof: {visual} pictures or recordings are on the shelf"),
            });
        }
        let unread = card.facets.iter().filter(|facet| facet.level.is_none());
        let unread: Vec<_> = unread.map(|facet| facet.key).collect();
        if !unread.is_empty() {
            gaps.push(format!("facets not checked: {}", unread.join(", ")));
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
        assert!(matches!(role, "operator" | "agent" | "note"), "unknown card role {role}");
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
                return Ok(record.view(None, Vec::new(), None));
            }
            let stale = match record.suggestion_id {
                Some(id) => self
                    .suggested_profile_moved(conn, id)?
                    .then(|| "the profile changed since this was suggested".into()),
                None => record.item_moved(conn)?.or_else(|| record.pull_ended()),
            };
            let (work, blocks) = (work(conn, &record)?, waiting.on(&record));
            Ok(record.view(work, blocks, stale))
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
fn handed_back(conn: &Connection, record: &Record, answer: &Resolution) -> Result<Option<String>> {
    let id = record.id;
    let mut line = match (&answer.label, &answer.words) {
        (_, Some(words)) => {
            format!("{} answered in the operator's words: \"{words}\".", record.name())
        }
        // Aeon applied or dropped the profile itself, which chat says already.
        _ if record.kind == Kind::Profile => return Ok(None),
        (Some(label), None) => format!("{} answered: {label}.", record.name()),
        (None, None) => bail!("card c{id} has an answer without content"),
    };
    let next = match (answer.effect, record.item_id) {
        (Effect::Merge, Some(item)) => {
            let commit: String =
                record.commit_sha.as_deref().unwrap_or_default().chars().take(7).collect();
            format!(" The operator authorized merging {commit}: run `aeon merge {item}`.")
        }
        (Effect::Defer, _) => " Use your own judgement.".into(),
        _ if record.kind == Kind::Merge => " This is no authority to merge.".into(),
        _ => String::new(),
    };
    line.push_str(&next);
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

fn existing(conn: &Connection, id: i64) -> Result<Item> {
    items::load(conn, id)?.with_context(|| format!("no item #{id}"))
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
