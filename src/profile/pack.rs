//! Portable profiles. A pack carries the operator's preferences to someone else, or to another
//! machine of theirs, and never a permission: no merge authority, no limit, no origin, nothing
//! that runs. Read back, a pack is untrusted data from its first byte to its last.
//!
//! Importing changes documents, taste-level settings, memories and Inbox proposals, and nothing
//! about how items are queued or agents run.

mod format;
mod lines;
mod restore;
mod tar;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::files::remove_markdown;
use super::{authority, profile_event, write_markdown};
use crate::cards::{PREFERENCES_BYTES, PREFERENCES_EVENT, vision};
use crate::engines;
use crate::memory::MEMORY_MAX_CHARS;
use crate::store::{Store, append_event, now, setting, validate_setting};

pub(crate) use format::Kind;
use format::{Documents, Pack, TASTE, role};
pub(crate) use lines::Line;
use lines::Union;
pub(crate) use restore::Restore;

/// A profile pack is a few hundred KB at most; past this a file is something else.
pub(crate) const MAX_PACK_BYTES: usize = 16 * 1024 * 1024;
/// Settings takes any `u32`; from a pack, a huge one would quietly end session refreshes.
const MAX_PACK_SESSION_TURNS: u32 = 1000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    /// Adds what is new. Removes no line, and leaves settings alone.
    #[default]
    Merge,
    /// Replaces each part the pack holds, settings included.
    Overwrite,
    /// Guided setup's: its draft brings the global and card preferences and the agents' models,
    /// so the pack adds the rest as a merge would, and sets the other taste-level settings.
    Setup,
}

/// A document a pack can change.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "part", content = "repo", rename_all = "snake_case")]
pub(crate) enum Doc {
    Global,
    Cards,
    Repo(String),
}

impl Doc {
    fn label(&self) -> String {
        match self {
            Doc::Global => "Global preferences".into(),
            Doc::Cards => "Card preferences".into(),
            Doc::Repo(repo) => format!("Preferences for `{repo}`"),
        }
    }
}

/// What an import would do to one document.
struct DocPlan {
    doc: Doc,
    before: String,
    existed: bool,
    union: Union,
    /// What an overwrite writes.
    target: String,
    /// The pack's text spoke to merge authority, and that was left out.
    authority: bool,
    merge_problem: Option<String>,
    overwrite_problem: Option<String>,
}

impl DocPlan {
    /// The text `mode` writes, if it changes anything and may.
    fn result(&self, mode: Mode) -> Option<&str> {
        let (text, problem) = match mode {
            Mode::Overwrite => (&self.target, &self.overwrite_problem),
            Mode::Merge | Mode::Setup => (&self.union.merged, &self.merge_problem),
        };
        (problem.is_none() && *text != self.before).then_some(text.as_str())
    }

    fn outcome(&self, mode: Mode) -> Outcome {
        let problem =
            if mode == Mode::Overwrite { &self.overwrite_problem } else { &self.merge_problem };
        let changes = self.result(mode).is_some();
        let (added, removed) =
            if changes { self.union.counts(mode == Mode::Overwrite) } else { (0, 0) };
        Outcome { added, removed, changes, problem: problem.clone() }
    }
}

struct SettingPlan {
    key: &'static str,
    /// As stored: `None` is the default.
    stored: Option<String>,
    yours: String,
    theirs: Option<String>,
    problem: Option<String>,
}

impl SettingPlan {
    fn changes(&self) -> bool {
        self.problem.is_none() && self.theirs.as_ref().is_some_and(|theirs| *theirs != self.yours)
    }

    fn applies(&self, mode: Mode) -> bool {
        match mode {
            Mode::Merge => false,
            Mode::Overwrite => self.changes(),
            Mode::Setup => self.changes() && role(self.key).is_none(),
        }
    }
}

struct VisionPlan {
    repo: String,
    path: String,
    version: i64,
    text: String,
    state: VisionState,
}

/// What a pack's Vision is to this machine's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum VisionState {
    /// Differs from the approved Vision: goes to the Inbox.
    Proposed,
    /// Says what the approved Vision says.
    Approved,
    /// An open Inbox proposal on the same version already says it.
    Waiting,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct MemoryRow {
    pub id: i64,
    pub text: String,
    pub created_at: i64,
}

struct MemoryPlan {
    in_pack: usize,
    new: Vec<String>,
    /// The operator's memories the pack does not hold: an overwrite removes them.
    gone: Vec<MemoryRow>,
    invalid: Vec<String>,
}

struct Plan {
    docs: Vec<DocPlan>,
    settings: Vec<SettingPlan>,
    visions: Vec<VisionPlan>,
    memories: Option<MemoryPlan>,
    skipped: BTreeSet<String>,
    fingerprint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Sums {
    pub added: usize,
    pub removed: usize,
    pub documents: usize,
    pub settings: usize,
    pub proposals: usize,
    pub skipped: usize,
    pub memories_added: usize,
    pub memories_removed: usize,
}

impl Plan {
    fn applies(&self, doc: &DocPlan, mode: Mode) -> bool {
        mode != Mode::Setup || matches!(doc.doc, Doc::Repo(_))
    }

    fn proposals(&self) -> impl Iterator<Item = &VisionPlan> {
        self.visions.iter().filter(|vision| vision.state == VisionState::Proposed)
    }

    fn sums(&self, mode: Mode) -> Sums {
        let mut sums = Sums::default();
        for doc in self.docs.iter().filter(|doc| self.applies(doc, mode)) {
            let outcome = doc.outcome(mode);
            if outcome.changes {
                sums.documents += 1;
                sums.added += outcome.added;
                sums.removed += outcome.removed;
            }
        }
        sums.settings = self.settings.iter().filter(|setting| setting.applies(mode)).count();
        sums.proposals = self.proposals().count();
        sums.skipped = self.skipped.len();
        if let Some(memories) = &self.memories {
            sums.memories_added = memories.new.len();
            if mode == Mode::Overwrite {
                sums.memories_removed = memories.gone.len();
            }
        }
        sums
    }
}

/// What the preview shows of a document.
#[derive(Debug, Serialize)]
struct Part {
    part: &'static str,
    repo: Option<String>,
    existed: bool,
    lines: Vec<Line>,
    authority: bool,
    merge: Outcome,
    overwrite: Outcome,
}

#[derive(Debug, Serialize)]
struct Outcome {
    added: usize,
    removed: usize,
    changes: bool,
    problem: Option<String>,
}

#[derive(Debug, Serialize)]
struct SettingView {
    key: &'static str,
    yours: String,
    theirs: Option<String>,
    problem: Option<String>,
    changed: bool,
}

#[derive(Debug, Serialize)]
struct VisionView {
    repo: String,
    state: VisionState,
}

#[derive(Debug, Serialize)]
struct MemoryView {
    in_pack: usize,
    new: usize,
    removed: usize,
    invalid: Vec<String>,
}

/// Everything an import would do, in each mode, before any of it is done.
#[derive(Debug, Serialize)]
pub(crate) struct Preview {
    name: String,
    kind: Kind,
    exported_at: Option<String>,
    aeon: Option<String>,
    parts: Vec<Part>,
    settings: Vec<SettingView>,
    engines: BTreeMap<&'static str, String>,
    visions: Vec<VisionView>,
    memories: Option<MemoryView>,
    skipped: Vec<String>,
    /// Keys the pack held that no pack may set.
    ignored: Vec<String>,
    /// Files in the pack that are not part of one.
    unread: Vec<String>,
    more_unread: usize,
    sums: BTreeMap<&'static str, Sums>,
    /// The pack's own global and card preferences, which guided setup starts its draft from.
    seed: BTreeMap<&'static str, String>,
    fingerprint: String,
}

/// What the export dialog lists.
#[derive(Serialize)]
pub(crate) struct Contents {
    names: BTreeMap<&'static str, String>,
    global: bool,
    repos: Vec<String>,
    cards: usize,
    visions: Vec<String>,
    settings: BTreeMap<String, Value>,
    engines: BTreeMap<&'static str, String>,
    memories: usize,
}

#[derive(Debug, Serialize)]
pub(crate) struct Imported {
    pub restore: Option<Restore>,
    pub sums: Sums,
    pub proposals: Vec<String>,
}

impl Store {
    /// The operator's profile as a pack file: its name and bytes.
    pub(crate) fn export_pack(&self, kind: Kind) -> Result<(String, Vec<u8>)> {
        let at = now();
        let pack = self.gather(kind, at)?;
        format::write(&pack, u64::try_from(at).unwrap_or(0))
    }

    pub(crate) fn pack_contents(&self) -> Result<Contents> {
        let at = now();
        let pack = self.gather(Kind::Migration, at)?;
        let docs = &pack.documents;
        let name = |kind: Kind| {
            let day = format::timestamp(at);
            format!("{}-{}.tar", kind.stem(), &day[..10])
        };
        Ok(Contents {
            names: [("share", name(Kind::Share)), ("migration", name(Kind::Migration))].into(),
            global: docs.global.is_some(),
            repos: docs.repos.keys().cloned().collect(),
            cards: docs.cards.as_deref().map_or(0, |text| words(text).count()),
            visions: docs.visions.keys().cloned().collect(),
            settings: pack.settings,
            engines: pack.engines,
            memories: docs.memories.len(),
        })
    }

    fn gather(&self, kind: Kind, at: i64) -> Result<Pack> {
        // Merge authority stays here: a pack carries none, even of the operator's own.
        let plain = |text: String| {
            let (text, _) = authority::without_authority(&text);
            (!text.trim().is_empty()).then_some(text)
        };
        let global = plain(self.profile(None)?);
        let cards = plain(self.card_preferences()?);
        let mut repos = BTreeMap::new();
        for repo in self.profiled_repos()? {
            if let Some(text) = plain(self.profile(Some(&repo))?) {
                repos.insert(repo, text);
            }
        }
        let mut visions = BTreeMap::new();
        for repo in self.repos()? {
            let vision = self.vision(&repo.name, false)?;
            if vision.version > 0 {
                visions.insert(repo.name, vision.text);
            }
        }
        let mut settings = BTreeMap::new();
        for key in TASTE {
            settings.insert(key.to_string(), json!(self.setting(key)?));
        }
        let engines = [
            ("orchestrator", self.setting("orchestrator_engine")?),
            ("card", self.setting("card_engine")?),
        ]
        .into();
        let memories = match kind {
            Kind::Share => Vec::new(),
            Kind::Migration => {
                self.memories()?.into_iter().rev().map(|memory| memory.text).collect()
            }
        };
        Ok(Pack {
            kind,
            exported_at: Some(format::timestamp(at)),
            aeon: Some(env!("CARGO_PKG_VERSION").into()),
            settings,
            engines,
            documents: Documents { global, cards, repos, visions, memories },
            ignored: Vec::new(),
            unread: Vec::new(),
            more_unread: 0,
        })
    }

    /// What importing `bytes` would do, in each mode. Reads only.
    pub(crate) fn preview_pack(&self, name: &str, bytes: &[u8]) -> Result<Preview> {
        let pack = format::read(bytes)?;
        let plan = self.read(|conn| self.plan(conn, &pack, bytes))?;
        let sums = [
            ("merge", plan.sums(Mode::Merge)),
            ("overwrite", plan.sums(Mode::Overwrite)),
            ("setup", plan.sums(Mode::Setup)),
        ]
        .into();
        let mut seed = BTreeMap::new();
        for doc in &plan.docs {
            match doc.doc {
                Doc::Global => seed.insert("global", doc.target.clone()),
                Doc::Cards => seed.insert("cards", doc.target.clone()),
                Doc::Repo(_) => None,
            };
        }
        let parts = plan
            .docs
            .iter()
            .map(|doc| Part {
                part: match doc.doc {
                    Doc::Global => "global",
                    Doc::Cards => "cards",
                    Doc::Repo(_) => "repo",
                },
                repo: match &doc.doc {
                    Doc::Repo(repo) => Some(repo.clone()),
                    _ => None,
                },
                existed: doc.existed,
                lines: doc.union.lines.clone(),
                authority: doc.authority,
                merge: doc.outcome(Mode::Merge),
                overwrite: doc.outcome(Mode::Overwrite),
            })
            .collect();
        let settings = plan
            .settings
            .iter()
            .map(|setting| SettingView {
                key: setting.key,
                yours: setting.yours.clone(),
                theirs: setting.theirs.clone(),
                problem: setting.problem.clone(),
                changed: setting.changes(),
            })
            .collect();
        let visions = plan
            .visions
            .iter()
            .map(|vision| VisionView { repo: vision.repo.clone(), state: vision.state })
            .collect();
        let memories = plan.memories.as_ref().map(|memories| MemoryView {
            in_pack: memories.in_pack,
            new: memories.new.len(),
            removed: memories.gone.len(),
            invalid: memories.invalid.clone(),
        });
        Ok(Preview {
            name: format::clip(name),
            kind: pack.kind,
            exported_at: pack.exported_at,
            aeon: pack.aeon,
            parts,
            settings,
            engines: pack.engines,
            visions,
            memories,
            skipped: plan.skipped.into_iter().collect(),
            ignored: pack.ignored,
            unread: pack.unread,
            more_unread: pack.more_unread,
            sums,
            seed,
            fingerprint: plan.fingerprint,
        })
    }

    /// Does what the preview showed. `fingerprint` is the preview's: a profile that changed
    /// since is refused, so what lands is what was read. Setup's import adds only, so it has none.
    pub(crate) fn import_pack(
        &self,
        name: &str,
        bytes: &[u8],
        mode: Mode,
        fingerprint: Option<&str>,
    ) -> Result<Imported> {
        let pack = format::read(bytes)?;
        let name = format::clip(name);
        let written = RefCell::new(Vec::new());
        let imported = self.write(|tx| {
            let plan = self.plan(tx, &pack, bytes)?;
            if mode != Mode::Setup {
                ensure!(
                    fingerprint == Some(plan.fingerprint.as_str()),
                    "your profile changed since this preview: read the pack again before importing"
                );
            }
            self.apply(tx, &plan, mode, &name, &written)
        });
        imported.map_err(|err| put_back(err, written.into_inner()))
    }

    fn plan(&self, conn: &Connection, pack: &Pack, bytes: &[u8]) -> Result<Plan> {
        let sql = "SELECT name FROM repos";
        let mut query = conn.prepare(sql)?;
        let registered: BTreeSet<String> =
            query.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        let docs = &pack.documents;
        let mut skipped = BTreeSet::new();
        let mut plans = Vec::new();
        if let Some(text) = &docs.global {
            plans.push(self.plan_doc(Doc::Global, text)?);
        }
        for (repo, text) in &docs.repos {
            if registered.contains(repo) {
                plans.push(self.plan_doc(Doc::Repo(repo.clone()), text)?);
            } else {
                skipped.insert(repo.clone());
            }
        }
        if let Some(text) = &docs.cards {
            plans.push(self.plan_doc(Doc::Cards, text)?);
        }
        let mut visions = Vec::new();
        for (repo, text) in &docs.visions {
            let Some((path, version, approved)) = vision::approved(conn, repo)? else {
                skipped.insert(repo.clone());
                continue;
            };
            let text = self.redactor.redact(text);
            if text.trim().is_empty() {
                continue;
            }
            let state = if text == approved {
                VisionState::Approved
            } else if proposal_waiting(conn, repo, &path, version, &text)? {
                VisionState::Waiting
            } else {
                VisionState::Proposed
            };
            visions.push(VisionPlan { repo: repo.clone(), path, version, text, state });
        }
        let memories = match pack.kind {
            Kind::Migration => Some(self.plan_memories(conn, &docs.memories)?),
            Kind::Share => None,
        };
        let settings = plan_settings(conn, pack)?;

        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        registered.hash(&mut hasher);
        for doc in &plans {
            (&doc.doc, &doc.before, doc.existed).hash(&mut hasher);
        }
        for setting in &settings {
            (setting.key, &setting.stored).hash(&mut hasher);
        }
        for vision in &visions {
            (&vision.repo, &vision.path, vision.version).hash(&mut hasher);
        }
        if let Some(memories) = &memories {
            (&memories.new, memories.gone.iter().map(|row| row.id).collect::<Vec<_>>())
                .hash(&mut hasher);
        }
        let fingerprint = format!("{:016x}", hasher.finish());
        Ok(Plan { docs: plans, settings, visions, memories, skipped, fingerprint })
    }

    fn plan_doc(&self, doc: Doc, text: &str) -> Result<DocPlan> {
        let path = self.doc_path(&doc);
        let before = self.read_markdown(&path)?;
        let existed = std::fs::symlink_metadata(&path).is_ok();
        let (theirs, authority) = authority::without_authority(&self.redactor.redact(text));
        let grant = match doc {
            Doc::Repo(_) => authority::grant(&before).map(|(_, span)| span),
            Doc::Global | Doc::Cards => None,
        };
        let target = match &grant {
            Some(span) => with_section(&theirs, &before, span.clone()),
            None => theirs,
        };
        let union = lines::union(&before, &target, grant);
        let (mut merge_problem, mut overwrite_problem) = (None, None);
        if matches!(doc, Doc::Repo(_)) {
            // Belt and braces: whatever the text, what grants a merge stays exactly as it was.
            let granted = authority::granted(&before);
            let why = "it would change the standing merge authority you gave for this repository, \
                       so it is left as it is";
            if authority::granted(&union.merged) != granted {
                merge_problem = Some(why.to_string());
            }
            if authority::granted(&target) != granted {
                overwrite_problem = Some(why.to_string());
            }
        }
        if doc == Doc::Cards {
            merge_problem = merge_problem.or_else(|| too_long(&union.merged));
            overwrite_problem = overwrite_problem.or_else(|| too_long(&target));
        }
        Ok(DocPlan {
            doc,
            before,
            existed,
            union,
            target,
            authority,
            merge_problem,
            overwrite_problem,
        })
    }

    fn plan_memories(&self, conn: &Connection, stated: &[String]) -> Result<MemoryPlan> {
        let current = current_memories(conn)?;
        let have: HashSet<&str> = current.iter().map(|memory| memory.text.as_str()).collect();
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();
        let mut invalid = Vec::new();
        for (at, text) in stated.iter().enumerate() {
            let text = self.redactor.redact(text.trim());
            if text.is_empty() {
                invalid.push(format!("memory {} is empty", at + 1));
            } else if text.chars().count() > MEMORY_MAX_CHARS {
                invalid.push(format!(
                    "memory {} is longer than {MEMORY_MAX_CHARS} characters",
                    at + 1
                ));
            } else if seen.insert(text.clone()) {
                wanted.push(text);
            }
        }
        let new: Vec<String> =
            wanted.iter().filter(|text| !have.contains(text.as_str())).cloned().collect();
        let gone = current.into_iter().filter(|memory| !seen.contains(&memory.text)).collect();
        Ok(MemoryPlan { in_pack: wanted.len(), new, gone, invalid })
    }

    fn apply(
        &self,
        tx: &Transaction,
        plan: &Plan,
        mode: Mode,
        name: &str,
        written: &RefCell<Vec<(PathBuf, Option<String>)>>,
    ) -> Result<Imported> {
        let mut point = restore::Point { name: name.to_string(), mode, ..Default::default() };
        for setting in plan.settings.iter().filter(|setting| setting.applies(mode)) {
            let value = setting.theirs.as_deref().expect("a setting that applies has a value");
            put_setting(tx, setting.key, Some(value))?;
            point.settings.push(restore::SettingChange {
                key: setting.key.to_string(),
                before: setting.stored.clone(),
                after: value.to_string(),
            });
        }
        if let Some(memories) = &plan.memories {
            for text in &memories.new {
                let sql = "INSERT INTO memories (text, created_at) VALUES (?1, ?2)";
                tx.execute(sql, params![text, now()])?;
                let id = tx.last_insert_rowid();
                append_event(tx, "memory", None, json!({ "what": "remembered", "id": id }))?;
                point.memories_added.push(id);
            }
            if mode == Mode::Overwrite {
                for memory in &memories.gone {
                    let removed = tx.execute("DELETE FROM memories WHERE id = ?1", [memory.id])?;
                    ensure!(removed == 1, "memory m{} changed during the import", memory.id);
                    let data = json!({ "what": "forgotten", "id": memory.id });
                    append_event(tx, "memory", None, data)?;
                    point.memories_removed.push(memory.clone());
                }
            }
        }
        for vision in plan.proposals() {
            let draft = vision::Draft {
                path: vision.path.clone(),
                base: vision.version,
                text: Some(vision.text.clone()),
                restore: None,
                rationale: format!("Imported from the profile pack {name}."),
                tradeoffs: "The approved Vision stays in force until you decide here.".into(),
            };
            let card = self.propose_vision_in(tx, &vision.repo, draft, "operator")?;
            point.proposals.push(restore::Proposal { repo: vision.repo.clone(), card: card.id });
        }
        let mut files = Vec::new();
        for doc in plan.docs.iter().filter(|doc| plan.applies(doc, mode)) {
            let Some(text) = doc.result(mode) else { continue };
            match &doc.doc {
                Doc::Global => profile_event(tx, None)?,
                Doc::Repo(repo) => profile_event(tx, Some(repo))?,
                Doc::Cards => append_event(tx, PREFERENCES_EVENT, None, json!({}))?,
            }
            point.docs.push(restore::DocChange {
                doc: doc.doc.clone(),
                before: doc.existed.then(|| doc.before.clone()),
                after: text.to_string(),
            });
            files.push((self.doc_path(&doc.doc), text, doc.existed.then(|| doc.before.clone())));
        }
        point.sums = plan.sums(mode);
        let restore = match mode {
            Mode::Setup => {
                restore::clear(tx)?;
                None
            }
            Mode::Merge | Mode::Overwrite => Some(restore::save(tx, &point)?),
        };
        append_event(tx, "profile", None, json!({ "repo": null, "import": mode }))?;
        // Last, so that a failure before them leaves every file as it was.
        for (path, text, before) in files {
            written.borrow_mut().push((path.clone(), before));
            write_markdown(&path, text)?;
        }
        let proposals = point.proposals.iter().map(|proposal| proposal.repo.clone()).collect();
        Ok(Imported { restore, sums: point.sums, proposals })
    }

    fn doc_path(&self, doc: &Doc) -> PathBuf {
        match doc {
            Doc::Global => self.profile_path(None),
            Doc::Repo(repo) => self.profile_path(Some(repo)),
            Doc::Cards => self.card_preferences_path(),
        }
    }
}

fn plan_settings(conn: &Connection, pack: &Pack) -> Result<Vec<SettingPlan>> {
    let mut plans = Vec::with_capacity(TASTE.len());
    for key in TASTE {
        let sql = "SELECT value FROM settings WHERE key = ?1";
        let stored = conn.query_row(sql, [key], |row| row.get(0)).optional()?;
        let yours = setting(conn, key)?;
        let (theirs, problem) = match pack.settings.get(key) {
            None => (None, None),
            Some(value) => check_setting(conn, pack, key, value)?,
        };
        plans.push(SettingPlan { key, stored, yours, theirs, problem });
    }
    Ok(plans)
}

/// A setting from a pack, and why it cannot be used here, if it cannot.
fn check_setting(
    conn: &Connection,
    pack: &Pack,
    key: &str,
    value: &Value,
) -> Result<(Option<String>, Option<String>)> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return Ok((None, Some("the pack's value is not text".into()))),
    };
    let valid = match validate_setting(key, &text) {
        Ok(valid) => valid,
        Err(err) => {
            let err = format!("{err:#}");
            let why = match err.strip_prefix(&format!("setting `{key}` ")) {
                Some(rule) => format!("it {rule}"),
                None => err,
            };
            return Ok((Some(format::clip(&text)), Some(why)));
        }
    };
    if key == "max_session_turns"
        && valid.parse::<u32>().is_ok_and(|turns| turns > MAX_PACK_SESSION_TURNS)
    {
        let why = format!("it must be at most {MAX_PACK_SESSION_TURNS} to come from a pack");
        return Ok((Some(valid), Some(why)));
    }
    let Some(role) = role(key) else { return Ok((Some(valid), None)) };
    // A model or effort means something only on the engine it was chosen for.
    let here = setting(conn, role.setting())?;
    let problem = match pack.engine(role) {
        None => Some("the pack does not say which engine it was chosen for".into()),
        Some(engine) if engine != here => {
            Some(format!("chosen for {engine}; here it runs on {here}"))
        }
        Some(_) if key.ends_with("_model") => engines::pair_problem(&here, &valid),
        Some(_) => None,
    };
    Ok((Some(valid), problem))
}

pub(super) fn put_setting(tx: &Transaction, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => {
            let sql = "INSERT INTO settings (key, value) VALUES (?1, ?2)
                       ON CONFLICT(key) DO UPDATE SET value = excluded.value";
            tx.execute(sql, [key, value])?;
        }
        None => {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        }
    }
    append_event(tx, "setting", None, json!({ "key": key, "value": setting(tx, key)? }))
}

fn proposal_waiting(
    conn: &Connection,
    repo: &str,
    path: &str,
    base: i64,
    text: &str,
) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM cards JOIN vision_proposals ON card_id = cards.id
               WHERE kind = 'vision' AND state = 'open' AND cards.repo = ?1 AND path = ?2
               AND base = ?3 AND text = ?4 AND restore IS NULL)";
    Ok(conn.query_row(sql, params![repo, path, base, text], |row| row.get(0))?)
}

fn current_memories(conn: &Connection) -> Result<Vec<MemoryRow>> {
    let sql = "SELECT id, text, created_at FROM memories WHERE superseded_by IS NULL ORDER BY id";
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map([], |row| {
        Ok(MemoryRow { id: row.get(0)?, text: row.get(1)?, created_at: row.get(2)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The pack's text, then the operator's grant as it stands, so that an overwrite keeps it whole.
fn with_section(theirs: &str, before: &str, span: Range<usize>) -> String {
    let section: Vec<&str> = before.lines().skip(span.start).take(span.len()).collect();
    let mut text = theirs.trim_end().to_string();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&section.join("\n"));
    text.push('\n');
    text
}

fn too_long(text: &str) -> Option<String> {
    (text.len() > PREFERENCES_BYTES).then(|| {
        format!(
            "card preferences hold at most {} KB, and this would make them {} KB",
            PREFERENCES_BYTES / 1024,
            text.len().div_ceil(1024)
        )
    })
}

/// Lines with words on them.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.trim().is_empty())
}

/// `err`, once every file written before it is as it was. One that cannot be is named.
fn put_back(err: anyhow::Error, written: Vec<(PathBuf, Option<String>)>) -> anyhow::Error {
    let mut stuck = Vec::new();
    for (path, before) in written.into_iter().rev() {
        let restored = match &before {
            Some(text) => write_markdown(&path, text),
            None => remove_markdown(&path),
        };
        if let Err(failure) = restored {
            stuck.push(format!("{failure:#}"));
        }
    }
    if stuck.is_empty() {
        return err;
    }
    anyhow::anyhow!("{err:#}; and these could not be put back as they were: {}", stuck.join("; "))
}
