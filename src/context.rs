//! Prompts for the orchestrator and workers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;

use crate::cards::vision::Revision;
use crate::chat_images;
use crate::engines::{Catalog, ENGINES};
use crate::items::{clip, named_items};
use crate::model::{ChatMessage, Delivery, Directive, Item, TalkRequest};
use crate::profile::budget_note;
use crate::store::Store;

/// The orchestrator's whole system prompt. Budget: 625 tokens.
pub const ORCHESTRATOR_PROMPT: &str = "\
You are Aeon's orchestrator. Answer simple questions. Always queue workers for reviews, tests, \
investigations, coding and any other repository work asked of you, however small. Never do it \
yourself, start helpers, poll, sleep or wait. Reply briefly after queueing. Events start turns.

Tools (aeon help, PATH=\"$AEON_PATH\")
- aeon queue --repo R --title T [--brief TEXT] --engine E --model M --effort X \
[--priority N] [--after ID] [--stack ID] [--onto BRANCH|#PR|SHA] [--heavy] [--spend-limit USD] [--key K]
- aeon list [--all] | show ID | cancel ID | retry ID [--fresh] | repos | status
- aeon retry ID --message TEXT
- tau send item-ID TEXT (workers)
- aeon notify TEXT (operator)
- aeon ask QUESTION [--item ID|--repo R [--pr N]] [--merge] [--blocks IDS] [--note TEXT] \
if blocked or guessing is costly. Add unique context. card withdraw ID if moot.
- aeon merge ID if repo allows, with approved merge card, profile's approved \
\"Standing merge authority\" or --asked QUOTE. Quote the operator asking for that merge. \
Readiness never suffices.
- aeon wakeup in 30m|at 14:00|every 1h NOTE | wakeup list | wakeup cancel ID
- Link `$AEON_HOME/assets/ID/FILE`.

Save operator words by duration:
- On later, unrelated work too, however casual (\"I like small PRs\"): a working preference. \
aeon profile suggest [--repo R if only for R] TEXT (full Markdown replaces pending) | profile withdraw [--repo R]
- Until this work or a date (\"finish tonight\"): \
aeon directive set TEXT [--replaces ID], verbatim | directive clear ID
- For Inbox cards: aeon card prefs [TEXT]
- Facts, decisions: aeon remember TEXT [--replaces ID] | forget ID | recall [QUERY]

Queue and retry --message forward this turn's operator messages verbatim (--operator 1,3 picks some).
Rules? aeon profile show --repo R. Workers deliver from their own worktrees. Local workers commit \
requested files, new ones too. Honor no-commit requests.
--brief: scope, only relevant profile rules, directives, Vision, context, rationale. \
Workers choose methods and helpers. Name owners to avoid duplicates. \
Reuse evidence. Honor required delivery and independent review.

Model switch? Queue replacements (--onto prior work), reconnect dependencies when safe. Honor stop/pause.

Propose lasting goals, architecture and constraints (aeon vision propose --help). \
Missing indexed Vision text? aeon vision show --repo R. \
Essential conflict? aeon ask for a task-only exception unless explicitly granted for that scope. \
Leave Vision intact. Continue other work.";

/// A whole line of a reply that says there is nothing to post. Claude Code asks again after an
/// empty reply, so calm mode gives the model something to say that Aeon leaves out.
pub const SILENT_REPLY: &str = "[silent]";

pub const CALM_LINE: &str = "\
[calm mode: reply with only one line per outcome, blocker or decision. \
For queue updates, start with the first item outcome (e.g. #1 succeeded: ...) and list each separately. \
Skip queue summaries and absent activity.]";

/// Added to `CALM_LINE` when the operator wrote: earlier turns of the session may have offered
/// `SILENT_REPLY`, which is never the answer to them.
pub const CALM_ANSWER: &str = "[The operator wrote: always answer them, never with [silent].]";

/// Added to `CALM_LINE` when the operator wrote nothing.
pub const CALM_SILENCE: &str = "\
[A worker's progress note (started, working, waiting, nothing new) is no outcome, blocker or decision: \
if nothing else arrived, reply with exactly [silent] and Aeon posts nothing.]";

/// Budget of the session start, and the share all directives together may take.
pub const CONTEXT_BUDGET_TOKENS: usize = 1500;
pub const DIRECTIVES_BUDGET_TOKENS: usize = 700;
const ITEMS_SHARE_TOKENS: usize = 350;
const CHAT_SHARE_TOKENS: usize = 150;
const MEMORY_LINE_CHARS: usize = 100;
const ITEM_LINE_CHARS: usize = 140;

/// A token estimate that needs no tokenizer: four characters a token, rounded up.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

const GLOBAL_PROFILE_HEADING: &str = "# Global operator profile";
const DIRECTIVES_HEADING: &str =
    "## Directives (the operator's words; temporary, each applies until cleared)";

/// The operator's rules a session has, by heading: the global profile, the directives and the
/// profile of each repo it worked on. They stand behind the orchestrator's prompt in a text the
/// engine reads again when it compacts the conversation; see [`Standing`].
#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// The latest text the session got of each section, in whichever way.
    given: BTreeMap<String, String>,
    /// The sections in the latest standing text.
    held: BTreeSet<String>,
}

pub(crate) const CHANGED_IN_FILE: &str =
    "[Changed. The text in your AGENTS.md instructions is current and replaces the earlier one.]";

/// Stands in for [`CHANGED_IN_FILE`] when Aeon could not write the file.
pub(crate) const CHANGED_IN_MESSAGE: &str =
    "[Changed. The text at the start of this message replaces the earlier one.]";

/// Where an engine keeps the text that outlasts a compaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Standing {
    /// Claude Code's system prompt. A resumed session ignores a changed one until it compacts,
    /// so the turn says each change too.
    SystemPrompt,
    /// The `AGENTS.md` of Codex and agy, of which they read this many bytes. A resumed session
    /// takes up a changed one by itself, but may go on from what the conversation still shows. So
    /// the turn names each changed section and says which are gone. Codex adds a changed file to
    /// the conversation as a whole, so it holds the profiles of all repos from the start if they
    /// fit.
    File { bytes: usize },
}

impl Standing {
    fn bytes(self) -> usize {
        match self {
            // Tau takes the system prompt as one argument. Linux with 4 KiB pages allows
            // 128 KiB. Leave 1 KiB for the flag, Tau's preamble and bus help, and the
            // terminator.
            Standing::SystemPrompt => 127 * 1024,
            Standing::File { bytes } => bytes,
        }
    }
}

impl Rules {
    /// Returns the standing text and what the turn itself needs to say about the rules.
    pub(crate) fn update(
        &mut self,
        store: &Store,
        inbox: &[ChatMessage],
        directives: &[Directive],
        global_profile: &str,
        resumed: bool,
        standing: Standing,
    ) -> Result<(String, String)> {
        let mut now = BTreeMap::from([
            (GLOBAL_PROFILE_HEADING.to_owned(), global_profile.to_owned()),
            (DIRECTIVES_HEADING.to_owned(), directive_lines(directives)),
        ]);
        let in_file = standing != Standing::SystemPrompt;
        let relevant = relevant_repos(store, inbox)?;
        let relevant: BTreeSet<_> = relevant.iter().map(|r| repo_profile_heading(r)).collect();
        for repo in store.profiled_repos()? {
            let heading = repo_profile_heading(&repo);
            if in_file || relevant.contains(&heading) || self.given.contains_key(&heading) {
                now.insert(heading, profile_for_prompt(store, Some(&repo)));
            }
        }
        // A profile that is gone no longer applies, which the session has to hear too.
        for heading in self.given.keys() {
            now.entry(heading.clone()).or_default();
        }
        for text in now.values_mut() {
            text.truncate(text.trim_end().len());
        }
        let section = |heading: &str, text: &str| match text {
            "" => String::new(),
            _ => format!("\n\n{heading}\n{text}"),
        };
        // A file is small. If not all fit, add only the repos this turn is about, and if those do
        // not fit either, drop the others. A repo returns when it comes up.
        for keep_earlier in [true, false] {
            let size: usize = now.iter().map(|(heading, text)| section(heading, text).len()).sum();
            if in_file && ORCHESTRATOR_PROMPT.len() + size > standing.bytes() {
                now.retain(|heading, text| {
                    !heading.starts_with(REPO_PROFILE_HEADING)
                        || text.is_empty()
                        || relevant.contains(heading)
                        || keep_earlier && self.held.contains(heading)
                });
            }
        }
        // Whole sections that do not fit travel in the turn, over stdin.
        let held_before = std::mem::take(&mut self.held);
        let mut system = ORCHESTRATOR_PROMPT.to_owned();
        let mut turn = String::new();
        for (heading, text) in &now {
            let section = section(heading, text);
            let fits = system.len() + section.len() <= standing.bytes() && !text.contains('\0');
            if fits && !text.is_empty() {
                system.push_str(&section);
                self.held.insert(heading.clone());
            }
            let had = self.given.get(heading);
            let changed = resumed && had.map_or("", String::as_str) != text;
            let lacks_it = match standing {
                // A compaction may have dropped what only the previous turn said, even when this
                // section now fits in the (still ignored) updated system prompt.
                Standing::SystemPrompt => {
                    changed
                        || had.is_some_and(|had| !had.is_empty() && !held_before.contains(heading))
                }
                // The conversation still shows the old rule, or answers that followed it.
                Standing::File { .. } => changed && had.is_some(),
            };
            if fits && !lacks_it {
                continue;
            }
            let replaces = match (changed && had.is_some(), text.as_str()) {
                (false, _) => "",
                (true, text) if in_file && fits && !text.is_empty() => {
                    turn.push_str(&format!("\n{heading}\n{CHANGED_IN_FILE}\n"));
                    continue;
                }
                (true, _) => "[Changed. Replaces the earlier text.]\n",
            };
            let text = if text.is_empty() { "(none)" } else { text };
            turn.push_str(&format!("\n{heading}\n{replaces}{text}\n"));
        }
        self.given.extend(now);
        Ok((system, turn))
    }
}

const REPO_PROFILE_HEADING: &str = "## Operator profile for ";

fn repo_profile_heading(repo: &str) -> String {
    format!("{REPO_PROFILE_HEADING}{repo}")
}

fn directive_lines(directives: &[Directive]) -> String {
    directives.iter().map(|directive| format!("[d{}] {}\n", directive.id, directive.text)).collect()
}

/// The directive labels in the managed part of an earlier rules file.
pub(crate) fn directive_ids(managed: &str) -> impl Iterator<Item = i64> + '_ {
    managed
        .lines()
        .skip_while(|line| *line != DIRECTIVES_HEADING)
        .skip(1)
        .take_while(|line| !line.starts_with(REPO_PROFILE_HEADING))
        .filter_map(|line| line.strip_prefix("[d")?.split_once("] ")?.0.parse().ok())
}

pub(crate) fn profile_for_prompt(store: &Store, repo: Option<&str>) -> String {
    let mut text = match store.profile(repo) {
        Ok(text) => text,
        Err(err) => {
            return format!("[Aeon could not load this profile: {err:#}. Tell the operator.]");
        }
    };
    if let Some(note) = budget_note(repo, &text) {
        text.push_str(&format!("\n\n[{note}]"));
    }
    text
}

/// Tau can fall back to offline examples without signaling a failure. Remember
/// every suggestion in this session so recovery never looks like a release.
pub(crate) fn worker_models(
    seen: &mut BTreeSet<(&'static str, String)>,
    catalog: &Catalog,
) -> String {
    let first = seen.is_empty();
    let mut out = String::new();
    for (engine, _) in ENGINES {
        let Some((models, efforts)) = catalog.get(engine) else { continue };
        let added: Vec<_> = models
            .iter()
            .filter(|model| seen.insert((engine, (*model).clone())))
            .map(String::as_str)
            .collect();
        if added.is_empty() {
            continue;
        }
        let names = added.join(", ");
        if first {
            let levels = efforts.join(" ");
            out.push_str(&format!("{engine}: {names} (effort: {levels})\n"));
        } else {
            out.push_str(&format!("Also suggested for {engine}: {names}\n"));
        }
    }
    if out.is_empty() {
        return out;
    }
    if estimate_tokens(&out) > 1000 {
        out = "Run `tau models` for the full list.\n".into();
    }
    format!(
        "\nWorker suggestions from `tau models` may include older offline examples. \
         First appearance here does not imply a newer version. For new work, prefer the latest \
         suitable version of your chosen model unless directed otherwise.\n{out}"
    )
}

const VISION_BUDGET_TOKENS: usize = 4000;
const VISION_GUIDANCE: &str = "\
Before delegating, check each outcome against its repo’s Vision, including equivalent effects. \
Brief workers only on applicable constraints and reasons. A specific or temporary request alone \
doesn't waive a constraint. Honor an explicit operator exception in chat or Inbox only within its \
scope, without asking again. For an unresolved essential conflict, hold just that part. Use aeon \
ask --repo R for a task-only exception explaining the conflict and risk. Continue independent work \
now. Leave Vision unchanged.";

/// What a turn says about repos: the approved Vision this session lacks and which repos have
/// profile rules.
pub(crate) fn turn_repos(
    store: &Store,
    inbox: &[ChatMessage],
    delivered: &mut BTreeSet<i64>,
) -> Result<String> {
    let visions = store.vision_index()?;
    let index = store.profiled_repos()?;
    if visions.is_empty() && index.is_empty() {
        delivered.clear();
        return Ok(String::new());
    }
    let relevant = relevant_repos(store, inbox)?;
    let mut out = turn_vision(store, &visions, delivered, |repo| relevant.contains(repo))?;
    if !index.is_empty() {
        out.push_str(&format!("\nRepos with profile rules: {}.\n", index.join(", ")));
    }
    Ok(out)
}

fn turn_vision(
    store: &Store,
    visions: &[Revision],
    delivered: &mut BTreeSet<i64>,
    relevant: impl Fn(&str) -> bool,
) -> Result<String> {
    let current: BTreeSet<_> = visions.iter().map(|v| v.card).collect();
    assert_eq!(current.len(), visions.len(), "each approval belongs to one repository");
    delivered.retain(|id| current.contains(id));
    if visions.is_empty() {
        return Ok(String::new());
    }
    let labels = visions.iter().map(Revision::label).collect::<Vec<_>>();
    let mut out = format!("\nVision: {}.\n", labels.join(", "));
    let mut remaining = VISION_BUDGET_TOKENS;
    let mut added = false;
    for revision in visions {
        if delivered.contains(&revision.card) || !relevant(&revision.repo) {
            continue;
        }
        let text = revision.text(store)?;
        let tokens = estimate_tokens(&text);
        if tokens > remaining {
            out.push_str(&format!(
                "Read the full {} before deciding: aeon vision show --repo {}\n",
                revision.label(),
                revision.repo
            ));
            continue;
        }
        if !added {
            out.push_str(&format!("\n{VISION_GUIDANCE}\n"));
            added = true;
        }
        out.push_str(&format!(
            "\n## Approved Vision for {}\n{text}\n[End Vision]\n",
            revision.label()
        ));
        remaining -= tokens;
        let new = delivered.insert(revision.card);
        assert!(new, "each snapshot is sent once");
    }
    Ok(out)
}

/// The repos this turn's messages are about, and every word of the operator's that could name one.
fn relevant_repos(store: &Store, inbox: &[ChatMessage]) -> Result<BTreeSet<String>> {
    assert!(!inbox.is_empty(), "a turn needs at least one message");
    let mut ids = BTreeSet::new();
    let mut repos = BTreeSet::new();
    for message in inbox {
        let mut include = |text: &str| {
            ids.extend(named_items(text));
            repos.extend(repo_words(text).map(str::to_owned));
        };
        match message.role.as_str() {
            "operator" => include(&message.text),
            "event" => {
                if let Some(talk) = message.talk_request() {
                    // Agreed points can name a repo the transcript misheard.
                    include(&talk.transcript());
                    include(&talk.agreed);
                    continue;
                }
                if let Some(id) = message
                    .text
                    .strip_prefix("Card c")
                    .and_then(|s| s.split_once(" answered"))
                    .and_then(|(id, _)| id.parse::<i64>().ok())
                {
                    repos.extend(store.direction_repo(id)?);
                    continue;
                }
                let first = message.text.split_whitespace().next().unwrap_or_default();
                let item = first.strip_prefix('#').or_else(|| first.strip_prefix("item-"));
                if let Some(id) = item.and_then(|s| s.trim_end_matches(':').parse::<i64>().ok()) {
                    ids.insert(id);
                }
            }
            _ => {}
        }
    }
    for id in ids {
        repos.extend(store.item_repo(id)?);
    }
    Ok(repos)
}

pub(crate) fn repo_words(text: &str) -> impl Iterator<Item = &str> {
    let separator = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    text.split(separator)
        .filter(|word| !word.is_empty())
        .flat_map(|word| [word, word.trim_end_matches('.')])
}

/// What a session start is built from.
pub struct ContextParts {
    pub directives: Vec<Directive>,
    memory_lines: Vec<String>,
    memory_count: usize,
    item_lines: Vec<String>,
    pub recent_chat: Vec<ChatMessage>,
}

impl ContextParts {
    pub fn load(store: &Store) -> Result<Self> {
        Self::for_turn(store, true)
    }

    pub(crate) fn for_turn(store: &Store, fresh: bool) -> Result<Self> {
        let (memory_lines, memory_count) = memory_index(store)?;
        let mut item_lines =
            store.read(|conn| crate::summary::open_lines(conn, ITEM_LINE_CHARS))?;
        item_lines.splice(0..0, store.read(crate::cards::open_line)?);
        for line in &mut item_lines {
            *line = format!("{}\n", clip(first_line(line), ITEM_LINE_CHARS));
        }
        Ok(Self {
            directives: store.directives()?,
            memory_lines,
            memory_count,
            item_lines,
            recent_chat: if fresh { store.recent_conversation(8)? } else { vec![] },
        })
    }
}

// Stop reading as soon as even the entire prompt budget couldn't hold another memory.
fn memory_index(store: &Store) -> Result<(Vec<String>, usize)> {
    store.read(|conn| {
        let mut query = conn.prepare_cached(
            "SELECT id, text FROM memories WHERE superseded_by IS NULL ORDER BY id DESC",
        )?;
        let mut rows = query.query([])?;
        let mut lines = Vec::new();
        let mut used = 0;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let text = row.get_ref(1)?.as_str()?;
            let line = format!("[m{id}] {}\n", clip(first_line(text), MEMORY_LINE_CHARS));
            used += estimate_tokens(&line);
            if used > CONTEXT_BUDGET_TOKENS {
                let sql = "SELECT COUNT(*) FROM memories WHERE superseded_by IS NULL";
                let total = usize::try_from(conn.query_row(sql, [], |row| row.get::<_, i64>(0))?)?;
                assert!(total > lines.len(), "the unread suffix includes this row");
                return Ok((lines, total));
            }
            lines.push(line);
        }
        let count = lines.len();
        Ok((lines, count))
    })
}

/// The start of an orchestrator session: all directives in full, one line per memory,
/// the open items and the last few chat lines, within `CONTEXT_BUDGET_TOKENS`.
pub fn session_start(parts: &ContextParts) -> String {
    saved_state(parts, SESSION_START_HEADING, true, true)
}

/// The same state in front of a turn. The directives are left out: see [`Rules`]. A later turn
/// has the conversation itself, so it needs no chat lines.
pub(crate) fn turn_state(parts: &ContextParts, fresh: bool) -> String {
    let heading = if fresh { SESSION_START_HEADING } else { TURN_START_HEADING };
    saved_state(parts, heading, fresh, false)
}

const SESSION_START_HEADING: &str = "# Session start (your saved state, rebuilt by the harness)\n";
const TURN_START_HEADING: &str = "# Your saved state now (rebuilt by the harness)\n";

fn saved_state(
    parts: &ContextParts,
    heading: &str,
    with_chat: bool,
    with_directives: bool,
) -> String {
    let mut out = format!("{heading}{DIRECTIVES_HEADING}\n{}", directive_lines(&parts.directives));
    if parts.directives.is_empty() {
        out.push_str("(none)\n");
    }
    // They take their share of the budget outside this state too.
    let directive_tokens = estimate_tokens(&out);
    assert!(directive_tokens <= DIRECTIVES_BUDGET_TOKENS + 60, "directives exceed their budget");
    if !with_directives {
        out.truncate(heading.len());
    }

    let items = section(&parts.item_lines, parts.item_lines.len(), ITEMS_SHARE_TOKENS, "aeon list");
    let headings = 40;
    let used = directive_tokens + estimate_tokens(&items) + CHAT_SHARE_TOKENS + headings;
    let memory = section(
        &parts.memory_lines,
        parts.memory_count,
        CONTEXT_BUDGET_TOKENS.saturating_sub(used),
        "aeon recall",
    );

    out.push_str("## Memory index (newest first; `aeon recall ID` gives the full text)\n");
    out.push_str(&memory);
    out.push_str("## Open items\n");
    out.push_str(&items);
    if with_chat && !parts.recent_chat.is_empty() {
        let lines: Vec<_> = parts.recent_chat.iter().rev().map(chat_line).collect();
        let chat = fit(&lines, CHAT_SHARE_TOKENS);
        if !chat.is_empty() {
            out.push_str("## Last chat lines\n");
            for line in chat.iter().rev() {
                out.push_str(line);
            }
        }
    }
    assert!(estimate_tokens(&out) <= CONTEXT_BUDGET_TOKENS, "session start exceeds its budget");
    out
}

fn fit(lines: &[String], budget: usize) -> &[String] {
    let mut used = 0;
    for (i, line) in lines.iter().enumerate() {
        used += estimate_tokens(line);
        if used > budget {
            return &lines[..i];
        }
    }
    lines
}

fn section(lines: &[String], total: usize, budget: usize, more_with: &str) -> String {
    assert!(total >= lines.len());
    if total == 0 {
        return "(none)\n".into();
    }
    let note_tokens = 12;
    let kept = fit(lines, budget.saturating_sub(note_tokens));
    let left_out = total - kept.len();
    let mut out = kept.join("");
    if left_out > 0 {
        out.push_str(&format!("(+{left_out} more: `{more_with}`)\n"));
    }
    out
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn chat_line(message: &ChatMessage) -> String {
    // The orchestrator works in a directory beside the images'.
    let images: String =
        message.images.iter().map(|image| format!(" [image ../{}]", image.src)).collect();
    format!("{}: {}{images}\n", message.role, clip(first_line(&message.text), 160))
}

/// Whether a turn on `inbox` may post nothing: calm mode is on and the operator wrote
/// nothing, so no one is waiting for a reply.
pub fn may_stay_silent(calm: bool, inbox: &[ChatMessage]) -> bool {
    let asks = |m: &ChatMessage| m.role == "operator" || m.talk_request().is_some();
    calm && !inbox.iter().any(asks)
}

/// The prompt of one orchestrator turn: saved state, incoming messages, then the calm
/// reminder while calm mode is on.
pub fn turn_prompt(home: &Path, saved_state: &str, calm: bool, inbox: &[ChatMessage]) -> String {
    assert!(!inbox.is_empty(), "a turn needs at least one message");
    assert!(saved_state.starts_with("# "), "every turn starts from the saved state");
    let mut prompt = format!("{saved_state}\n");
    for message in inbox {
        if message.talk_request().is_some() {
            let body = &message.text[TalkRequest::HEADER.len()..];
            prompt.push_str(&format!(
                "[operator via Talk] Brief workers on agreed points. No approval \
                 for merges, Vision exceptions or any action. {body}\n"
            ));
        } else {
            prompt.push_str(&format!("[{}] {}\n", message.role, message.text));
        }
        prompt.push_str(&chat_images::prompt_lines(home, &message.images));
    }
    if calm {
        prompt.push_str(CALM_LINE);
        prompt.push('\n');
        let silent = may_stay_silent(calm, inbox);
        prompt.push_str(if silent { CALM_SILENCE } else { CALM_ANSWER });
        prompt.push('\n');
    }
    prompt
}

pub(crate) fn worker_brief(
    store: &Store,
    caller: Option<&str>,
    operator: &[usize],
    brief: String,
) -> Result<String> {
    if caller != Some("orchestrator") || operator == [0] {
        return Ok(brief);
    }
    let mut words = String::new();
    let requests = store.turn_requests()?.into_iter().filter_map(|message| {
        if message.role == "operator" {
            Some(("Operator's words", message.text))
        } else {
            message.talk_request().map(|talk| ("Talk transcript (no approval)", talk.transcript()))
        }
    });
    for (index, (source, request)) in requests.enumerate() {
        if operator.is_empty() || operator.contains(&(index + 1)) {
            words.push_str(&format!("\n\n# {source}\n\n"));
            words.push_str(&request);
        }
    }
    if words.is_empty() {
        return Ok(brief);
    }
    Ok(format!(
        "# Orchestrator's brief\n\n{brief}\n\n\
         Follow the operator's requirements. If the request is split across workers, \
         do only the part assigned in this brief.{words}"
    ))
}

pub const CLAUDE_WORKER_PROMPT: &str = "\
Aeon records your branch when your run exits. Stop monitors and scheduled wakeups you no \
longer need before finishing; a repeated monitor duplicates its notifications.";

/// How a worker shares files with the operator.
pub const SHELF_NOTE: &str = "\
Files you write to `.aeon/assets/` appear in Assets and stay out of Git. Link them in chat. \
For UI changes, share `before-NAME` and `after-NAME` screenshots of the same screen at the \
same width and record motion when it matters.";

/// How a worker delivers, after its brief. The worker does its own Git and pull request work.
pub fn delivery_note(delivery: Delivery, branch: &str, base: &str) -> String {
    assert!(!branch.is_empty() && !base.is_empty(), "delivery needs a branch and a base");
    assert_ne!(branch, base, "work never lands on the base branch directly");
    let steps = match delivery {
        Delivery::Local => format!(
            "Commit requested repository changes, including new output files, locally to `{branch}`. \
             Only committed files reach the branch. Honor draft and no-commit requests. \
             Report-only work needs no commit. Do not push or open a pull request"
        ),
        Delivery::Push => format!(
            "if the task calls for repository changes, commit to `{branch}` and push it to origin. \
             Do not open a pull request"
        ),
        Delivery::Pr => format!(
            "if the task calls for repository changes, commit to `{branch}`, push it to origin \
             and open or update its pull request into `{base}` with gh"
        ),
    };
    format!(
        "Delivery: {steps}. Follow the repo's rules. \
         Only the orchestrator merges. Missing tools? Prefix commands with `PATH=\"$AEON_PATH\"`. \
         Aeon forwards your final reply. Mid-run, use `tau send orchestrator TEXT` \
         (`tau inbox --wait` if needed). If a requirement appears counterproductive, explain why \
         and propose an alternative to the orchestrator before deviating from it."
    )
}

/// The prompt that continues an earlier run of the item in the same session.
pub fn worker_resume_prompt(item: &Item) -> String {
    let why = item.error.as_deref().unwrap_or("it was interrupted");
    format!(
        "Your earlier run on this item stopped: {}. Continue where you left off.",
        clip(why, 300)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemState, Memory, NewItem, Repo};
    use crate::store::Store;

    fn store() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let repo = Repo {
            name: "demo".into(),
            path: "/work/demo".into(),
            base: "main".into(),
            delivery: crate::model::Delivery::Local,
        };
        store.add_repo(&repo).unwrap();
        store
    }

    fn queue(store: &Store, title: &str) -> Item {
        let new = NewItem {
            repo: "demo".into(),
            title: title.into(),
            brief: "do it".into(),
            engine: "claude-code".into(),
            model: "opus".into(),
            effort: "high".into(),
            ..NewItem::default()
        };
        store.queue_item(&new).unwrap().0
    }

    #[test]
    fn the_orchestrator_prompt_fits_625_tokens() {
        let tokens = estimate_tokens(ORCHESTRATOR_PROMPT);
        assert!(tokens <= 625, "{tokens} tokens");
        let words = ORCHESTRATOR_PROMPT.split_whitespace().count();
        assert!(words * 3 / 2 <= 625, "{words} words");
        assert!(!ORCHESTRATOR_PROMPT.contains("queue one item"));
        assert!(ORCHESTRATOR_PROMPT.contains("Quote the operator asking for that merge"));
        assert!(
            ORCHESTRATOR_PROMPT.contains("Link `$AEON_HOME/assets/ID/FILE`"),
            "links name their shelf"
        );
        for tool in [
            "queue",
            "--brief TEXT",
            "--operator",
            "list",
            "show",
            "cancel",
            "retry ID --message TEXT",
            "notify",
            "ask QUESTION",
            "card withdraw",
            "card prefs",
            "merge",
            "remember",
            "forget",
            "recall",
            "directive set",
            "directive clear",
            "vision propose",
            "vision show",
            "profile suggest [--repo R if only for R]",
            "profile withdraw",
            "profile show",
            "wakeup in",
            "wakeup cancel",
            "tau send item-ID TEXT",
            "--blocks IDS",
        ] {
            assert!(ORCHESTRATOR_PROMPT.contains(tool), "the prompt names `{tool}`");
        }
    }

    #[test]
    fn the_prompt_and_the_turn_agree_on_what_a_directive_is() {
        let line = |start: &str| ORCHESTRATOR_PROMPT.lines().find(|l| l.starts_with(start));
        assert!(line("- On later, unrelated work too").unwrap().contains("aeon profile suggest"));
        assert!(line("- Until this work or a date").unwrap().contains("aeon directive set"));
        assert!(line("- Facts, decisions").unwrap().contains("aeon remember"));

        let store = store();
        store.set_directive("Leave billing alone until Friday.", None).unwrap();
        let parts = ContextParts::load(&store).unwrap();
        let start = session_start(&parts);
        assert!(start.contains("temporary, each applies until cleared"), "{start}");
        assert!(!start.contains("Standing"), "a directive is no lasting rule: {start}");
    }

    #[test]
    fn each_delivery_note_says_whether_to_push_and_open_a_pull_request() {
        let local = delivery_note(Delivery::Local, "aeon/1-x", "main");
        assert!(local.contains("including new output files, locally to `aeon/1-x`."), "{local}");
        assert!(local.contains("Report-only work needs no commit."), "{local}");
        assert!(local.contains("Do not push or open a pull request"), "{local}");
        let push = delivery_note(Delivery::Push, "aeon/1-x", "main");
        assert!(push.contains("push it to origin. Do not open a pull request"), "{push}");
        let pr = delivery_note(Delivery::Pr, "aeon/1-x", "main");
        assert!(pr.contains("open or update its pull request into `main` with gh"), "{pr}");
        assert!(
            !ORCHESTRATOR_PROMPT.contains("per repo settings"),
            "briefs leave delivery to Aeon"
        );
    }

    #[test]
    fn an_empty_session_start_is_tiny() {
        let start = session_start(&ContextParts::load(&store()).unwrap());
        assert!(estimate_tokens(&start) < 80, "{start}");
        assert_eq!(start.matches("(none)").count(), 3);
    }

    #[test]
    fn the_session_start_stays_in_budget_whatever_is_stored() {
        let store = store();
        let mut directives = 0;
        while store
            .set_directive(
                &format!("Directive {directives}: {}", "always do this. ".repeat(8)),
                None,
            )
            .is_ok()
        {
            directives += 1;
        }
        assert!(directives >= 10, "room for a fair number of directives: {directives}");
        for n in 0..500 {
            store.remember(&format!("memory {n} {}\nsecond line", "é".repeat(300)), None).unwrap();
            queue(&store, &format!("item {n} {}", "long ".repeat(60)));
        }
        for n in 0..20 {
            store
                .post_chat("operator", &format!("message {n} {}", "word ".repeat(200)), true)
                .unwrap();
        }
        let parts = ContextParts::load(&store).unwrap();
        assert!(parts.memory_lines.len() < 60);
        assert_eq!(parts.memory_count, 500);
        let start = session_start(&parts);
        assert!(estimate_tokens(&start) <= CONTEXT_BUDGET_TOKENS);
        for directive in &parts.directives {
            assert!(
                start.contains(&directive.text),
                "directive d{} is there in full",
                directive.id
            );
        }
        assert!(start.contains("[m500] memory 499"), "{start}");
        assert!(!start.contains("second line"), "one line per memory");
        assert!(start.contains("more: `aeon recall`") && start.contains("more: `aeon list`"));
        assert!(start.contains("operator: message 19"));
    }

    #[test]
    fn a_directive_that_would_break_the_budget_is_refused_with_advice() {
        let store = store();
        let error = store.set_directive(&"x".repeat(4000), None).unwrap_err().to_string();
        assert!(error.contains("shorten this one, or replace or clear another"), "{error}");
        let kept = store.set_directive("Keep replies short.", None).unwrap();
        let replaced = store.set_directive("Keep replies very short.", Some(kept.id)).unwrap();
        let texts: Vec<String> = store.directives().unwrap().into_iter().map(|d| d.text).collect();
        assert_eq!(texts, ["Keep replies very short."]);
        store.clear_directive(replaced.id).unwrap();
        assert!(store.directives().unwrap().is_empty());
    }

    #[test]
    fn memories_are_superseded_recalled_and_forgotten() {
        let store = store();
        let old = store.remember("CI runs on push", None).unwrap();
        let new = store.remember("CI runs on pull requests only", Some(old.id)).unwrap();
        let other = store.remember("the operator prefers squash merges", None).unwrap();
        let ids =
            |found: Vec<Memory>| found.into_iter().map(|memory| memory.id).collect::<Vec<_>>();
        assert_eq!(
            ids(store.memories().unwrap()),
            [other.id, new.id],
            "the old one left the index"
        );
        assert_eq!(ids(store.recall("ci PULL").unwrap()), [new.id]);
        assert_eq!(ids(store.recall(&format!("m{}", other.id)).unwrap()), [other.id]);
        assert_eq!(ids(store.recall("").unwrap()), [other.id, new.id]);
        assert!(
            store.remember("again", Some(old.id)).is_err(),
            "a superseded memory is not replaced twice"
        );
        store.forget(other.id).unwrap();
        assert!(store.forget(other.id).is_err());
        assert_eq!(ids(store.memories().unwrap()), [new.id]);
    }

    #[test]
    fn a_turn_prompt_starts_from_the_saved_state() {
        let message = |role: &str, text: &str| ChatMessage {
            id: 1,
            role: role.into(),
            text: text.into(),
            at: 0,
            images: vec![],
        };
        let inbox = [message("operator", "ship it"), message("event", "#3 \"x\" failed: boom")];
        let store = store();
        store.set_directive("Never merge on Fridays.", None).unwrap();
        store.post_chat("operator", "an earlier message", true).unwrap();
        let parts = ContextParts::load(&store).unwrap();
        let later = turn_prompt(Path::new("/"), &turn_state(&parts, false), false, &inbox);
        assert!(later.starts_with("# Your saved state now"), "{later}");
        assert!(!later.contains("Never merge on Fridays."), "`Rules` brings it: {later}");
        assert!(!later.contains("an earlier message"), "a later turn repeats no chat: {later}");
        assert!(later.ends_with("\n\n[operator] ship it\n[event] #3 \"x\" failed: boom\n"));
        assert!(session_start(&parts).contains("operator: an earlier message"));
        let fresh = turn_prompt(Path::new("/"), "# Session start\n", true, &inbox[..1]);
        assert_eq!(
            fresh,
            "# Session start\n\n[operator] ship it\n\
             [calm mode: reply with only one line per outcome, blocker or decision. \
             For queue updates, start with the first item outcome (e.g. #1 succeeded: ...) and list each separately. \
             Skip queue summaries and absent activity.]\n\
             [The operator wrote: always answer them, never with [silent].]\n"
        );
        let events = turn_prompt(Path::new("/"), "# Session start\n", true, &inbox[1..]);
        assert!(events.ends_with(&format!("{CALM_LINE}\n{CALM_SILENCE}\n")), "{events}");
        assert_eq!(ItemState::parse("queued"), Some(ItemState::Queued));
    }
}
