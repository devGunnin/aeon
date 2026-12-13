//! The orchestrator's prompts and the message for resuming an interrupted worker.

use std::collections::BTreeSet;

use anyhow::Result;

use crate::items::{clip, named_items};
use crate::model::{ChatMessage, Directive, Item, Memory, Repo};
use crate::profile::budget_note;
use crate::store::Store;

/// The orchestrator's whole system prompt. Budget: 600 tokens.
pub const ORCHESTRATOR_PROMPT: &str = "\
You are Agora's orchestrator, the one agent the operator talks to. You turn what they ask \
into work items that worker agents carry out, and you keep the operator informed. You live \
in one long conversation: each message is the operator's words or news from the queue.

Your tools are the `agora` command in your shell (`agora help` shows every option):
- agora queue --repo R --title T --brief TEXT --engine E --model M --effort X \
[--priority N] [--after ID] [--stack ID] [--onto BRANCH|#PR] [--heavy] [--time-limit SECS] \
[--spend-limit USD] [--key K]
- agora list [--all] | show ID | cancel ID | retry ID [--fresh] | repos | status
- agora notify TEXT: message the operator now, before your reply.
- agora merge ID --asked QUOTE: only when the operator asked for that merge in chat; \
QUOTE is their words.
- agora remember TEXT [--replaces ID] | forget ID | recall [QUERY]
- agora directive set TEXT [--replaces ID] | directive clear ID
- Suggest lasting operator rules (including repo rules like never merge) with `agora profile suggest [--repo R] TEXT`. Give the full revised Markdown and keep it concise.
- Before queueing, read repo rules with `agora profile show --repo R` and put the relevant rules in the brief.
- agora context: your directives, memory index and open items again.

Each item gets one worker agent in its own git worktree. The brief is all the worker \
knows: say what is wanted and why, and leave the how to it. Choose the repo, engine, model \
and effort for every item. Use `pneuma send item-ID TEXT` for updates. The harness pushes a \
finished item and opens its pull request.

You forget whatever you do not save. Remember facts and decisions that will matter again. \
Use directives for temporary instructions in the operator's words. \
Every turn starts with your directives, memory index and open items as saved now; \
`agora context` prints them again.

Your last message of a turn is your reply to the operator. Keep it short.";

/// The orchestrator's role when it follows up with a worker whose run finished.
pub const FOLLOW_UP_PROMPT: &str = "\
You are Agora's orchestrator, following up with a worker you briefed. Its turn has ended and \
you decide whether the item is done. Your final message is sent to the worker verbatim, in its \
own session, and its answer comes back to you: write to it as to a colleague, briefly. Ask for \
what this item still needs, judged from the brief, the rules and what it said, such as a \
commit, evidence, work it left unfinished, a review, or answer its question. Do not reopen \
finished work or ask it to re-check what it already checked. After you are done Agora itself \
pushes and opens the pull request, taking the worker's last message as the report; edits \
nobody committed get a generic commit, so the worker's own is better. When nothing more is \
needed, reply with exactly DELIVERED and nothing else.";

pub const CALM_LINE: &str = "\
[calm mode: reply with only one line per outcome, blocker or decision. \
For queue updates, start with the first item outcome (e.g. #1 succeeded: ...) and list each separately. \
Skip queue summaries and absent activity.]";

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

pub(crate) fn system_prompt(global_profile: &str) -> String {
    with_global_profile(ORCHESTRATOR_PROMPT, global_profile)
}

pub(crate) fn follow_up_system(global_profile: &str) -> String {
    with_global_profile(FOLLOW_UP_PROMPT, global_profile)
}

fn with_global_profile(role: &str, global_profile: &str) -> String {
    let mut prompt = role.to_string();
    if !global_profile.trim().is_empty() {
        prompt.push_str("\n\n# Global operator profile\n");
        prompt.push_str(global_profile);
    }
    prompt
}

pub(crate) fn profile_for_prompt(store: &Store, repo: Option<&str>) -> String {
    let mut text = match store.profile(repo) {
        Ok(text) => text,
        Err(err) => {
            return format!("[Agora could not load this profile: {err:#}. Tell the operator.]");
        }
    };
    if let Some(note) = budget_note(repo, &text) {
        text.push_str(&format!("\n\n[{note}]"));
    }
    text
}

pub(crate) fn turn_repo_profiles(store: &Store, inbox: &[ChatMessage]) -> Result<String> {
    assert!(!inbox.is_empty(), "a turn needs at least one message");
    let index = store.profiled_repos()?;
    if index.is_empty() {
        return Ok(String::new());
    }
    let repos = touched_repos(store, inbox)?;
    let mentioned: BTreeSet<_> = inbox
        .iter()
        .filter(|message| message.role == "operator")
        .flat_map(|message| repo_words(&message.text))
        .collect();
    let mut out = format!("\nRepos with profile rules: {}.\n", index.join(", "));
    for repo in index {
        if repos.contains(&repo) || mentioned.contains(repo.as_str()) {
            let profile = profile_for_prompt(store, Some(&repo));
            if !profile.trim().is_empty() {
                out.push_str(&format!("\n## Operator profile for {repo}\n{profile}\n"));
            }
        }
    }
    Ok(out)
}

fn touched_repos(store: &Store, inbox: &[ChatMessage]) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    for message in inbox {
        match message.role.as_str() {
            "operator" => ids.extend(named_items(&message.text)),
            "event" => {
                let first = message.text.split_whitespace().next().unwrap_or_default();
                let item = first.strip_prefix('#').or_else(|| first.strip_prefix("item-"));
                if let Some(id) = item.and_then(|s| s.trim_end_matches(':').parse::<i64>().ok()) {
                    ids.insert(id);
                }
            }
            _ => {}
        }
    }
    let mut repos = BTreeSet::new();
    for id in ids {
        repos.extend(store.item_repo(id)?);
    }
    Ok(repos)
}

fn repo_words(text: &str) -> impl Iterator<Item = &str> {
    let separator = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    text.split(separator)
        .filter(|word| !word.is_empty())
        .flat_map(|word| [word, word.trim_end_matches('.')])
}

/// What a session start is built from.
pub struct ContextParts {
    pub directives: Vec<Directive>,
    pub memories: Vec<Memory>,
    pub open_items: Vec<Item>,
    pub recent_chat: Vec<ChatMessage>,
}

impl ContextParts {
    pub fn load(store: &Store) -> Result<ContextParts> {
        Ok(ContextParts {
            directives: store.directives()?,
            memories: store.memories()?,
            open_items: store.items(false)?,
            recent_chat: store.recent_conversation(8)?,
        })
    }
}

/// The start of an orchestrator session: all directives in full, one line per memory,
/// the open items and the last few chat lines, within `CONTEXT_BUDGET_TOKENS`.
pub fn session_start(parts: &ContextParts) -> String {
    saved_state(parts, "# Session start (your saved state, rebuilt by the harness)\n", true)
}

/// The same state in front of a later turn of a session, so that it also survives
/// whatever the engine compacts away. The conversation itself is still there.
pub fn turn_start(parts: &ContextParts) -> String {
    saved_state(parts, "# Your saved state now (rebuilt by the harness)\n", false)
}

fn saved_state(parts: &ContextParts, heading: &str, with_chat: bool) -> String {
    let mut out = String::from(heading);
    out.push_str("## Standing directives (the operator's words; they always apply)\n");
    for directive in &parts.directives {
        out.push_str(&format!("[d{}] {}\n", directive.id, directive.text));
    }
    if parts.directives.is_empty() {
        out.push_str("(none)\n");
    }
    let directive_tokens = estimate_tokens(&out);
    assert!(directive_tokens <= DIRECTIVES_BUDGET_TOKENS + 60, "directives exceed their budget");

    let item_lines: Vec<String> = parts.open_items.iter().map(item_line).collect();
    let items = section(&item_lines, ITEMS_SHARE_TOKENS, "agora list");
    let chat_lines: Vec<String> = parts.recent_chat.iter().rev().map(chat_line).collect();
    let mut chat = fit(&chat_lines, CHAT_SHARE_TOKENS).0;
    chat.reverse();
    let headings = 40;
    let used = directive_tokens + estimate_tokens(&items) + CHAT_SHARE_TOKENS + headings;
    let memory_lines: Vec<String> = parts.memories.iter().map(memory_line).collect();
    let memory = section(&memory_lines, CONTEXT_BUDGET_TOKENS.saturating_sub(used), "agora recall");

    out.push_str("## Memory index (newest first; `agora recall ID` gives the full text)\n");
    out.push_str(&memory);
    out.push_str("## Open items\n");
    out.push_str(&items);
    if with_chat && !chat.is_empty() {
        out.push_str("## Last chat lines\n");
        out.push_str(&chat.join(""));
    }
    assert!(estimate_tokens(&out) <= CONTEXT_BUDGET_TOKENS, "session start exceeds its budget");
    out
}

/// The lines that fit `budget` tokens, in order, and how many did not.
fn fit(lines: &[String], budget: usize) -> (Vec<String>, usize) {
    let mut used = 0;
    let mut kept = Vec::new();
    for line in lines {
        used += estimate_tokens(line);
        if used > budget {
            break;
        }
        kept.push(line.clone());
    }
    let left_out = lines.len() - kept.len();
    (kept, left_out)
}

fn section(lines: &[String], budget: usize, more_with: &str) -> String {
    if lines.is_empty() {
        return "(none)\n".into();
    }
    let note_tokens = 12;
    let (kept, left_out) = fit(lines, budget.saturating_sub(note_tokens));
    let mut out = kept.join("");
    if left_out > 0 {
        out.push_str(&format!("(+{left_out} more: `{more_with}`)\n"));
    }
    out
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn memory_line(memory: &Memory) -> String {
    format!("[m{}] {}\n", memory.id, clip(first_line(&memory.text), MEMORY_LINE_CHARS))
}

fn item_line(item: &Item) -> String {
    let mut line = format!("#{} {} {} \"{}\"", item.id, item.state.as_str(), item.repo, item.title);
    if let Some(note) = item.waiting.as_ref().or(item.activity.as_ref()) {
        line.push_str(&format!(" ({note})"));
    }
    format!("{}\n", clip(first_line(&line), ITEM_LINE_CHARS))
}

fn chat_line(message: &ChatMessage) -> String {
    format!("{}: {}\n", message.role, clip(first_line(&message.text), 160))
}

/// The prompt of one orchestrator turn: saved state, incoming messages, then the calm
/// reminder while calm mode is on.
pub fn turn_prompt(saved_state: &str, calm: bool, inbox: &[ChatMessage]) -> String {
    assert!(!inbox.is_empty(), "a turn needs at least one message");
    assert!(saved_state.starts_with("# "), "every turn starts from the saved state");
    let mut prompt = format!("{saved_state}\n");
    for message in inbox {
        prompt.push_str(&format!("[{}] {}\n", message.role, message.text));
    }
    if calm {
        prompt.push_str(CALM_LINE);
        prompt.push('\n');
    }
    prompt
}

/// The first follow-up prompt of a run: the saved state, the item and the worker's reply.
pub(crate) fn follow_up_opening(
    store: &Store,
    item: &Item,
    repo: &Repo,
    reply: &str,
    git_state: &str,
) -> Result<String> {
    assert!(!item.brief.is_empty(), "an item has a brief");
    let mut prompt = session_start(&ContextParts::load(store)?);
    let profile = profile_for_prompt(store, Some(&repo.name));
    if !profile.trim().is_empty() {
        prompt.push_str(&format!("\n## Operator profile for {}\n{profile}\n", repo.name));
    }
    prompt.push_str(&format!(
        "\n## Item #{} \"{}\"\nRepo {} (base {}, delivery {}), worktree {}\n\n## Brief\n{}\n\n",
        item.id,
        item.title,
        repo.name,
        repo.base,
        repo.delivery.as_str(),
        item.worktree.as_deref().unwrap_or("unknown"),
        item.brief,
    ));
    prompt.push_str(&follow_up_reply(reply, git_state));
    Ok(prompt)
}

/// What the orchestrator reads for each reply of the worker.
pub(crate) fn follow_up_reply(reply: &str, git_state: &str) -> String {
    assert!(!git_state.is_empty(), "the worktree's state is described");
    let reply = if reply.trim().is_empty() { "(no reply)" } else { reply };
    format!("## The worker's reply\n{reply}\n\n## Its worktree now\n{git_state}\n")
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
    use crate::model::{ItemState, NewItem};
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
    fn the_orchestrator_prompt_fits_600_tokens() {
        let tokens = estimate_tokens(ORCHESTRATOR_PROMPT);
        assert!(tokens <= 600, "{tokens} tokens");
        let words = ORCHESTRATOR_PROMPT.split_whitespace().count();
        assert!(words * 3 / 2 <= 600, "{words} words");
        for tool in [
            "queue",
            "list",
            "show",
            "cancel",
            "retry",
            "notify",
            "merge",
            "remember",
            "forget",
            "recall",
            "directive set",
            "directive clear",
            "profile suggest",
            "profile show",
        ] {
            assert!(ORCHESTRATOR_PROMPT.contains(tool), "the prompt names `{tool}`");
        }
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
        assert!(start.contains("more: `agora recall`") && start.contains("more: `agora list`"));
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
        };
        let inbox = [message("operator", "ship it"), message("event", "#3 \"x\" failed: boom")];
        let store = store();
        store.set_directive("Never merge on Fridays.", None).unwrap();
        store.post_chat("operator", "an earlier message", true).unwrap();
        let parts = ContextParts::load(&store).unwrap();
        let later = turn_prompt(&turn_start(&parts), false, &inbox);
        assert!(later.starts_with("# Your saved state now"), "{later}");
        assert!(later.contains("[d1] Never merge on Fridays."), "{later}");
        assert!(!later.contains("an earlier message"), "a later turn repeats no chat: {later}");
        assert!(later.ends_with("\n\n[operator] ship it\n[event] #3 \"x\" failed: boom\n"));
        assert!(session_start(&parts).contains("operator: an earlier message"));
        let fresh = turn_prompt("# Session start\n", true, &inbox[..1]);
        assert_eq!(
            fresh,
            "# Session start\n\n[operator] ship it\n\
             [calm mode: reply with only one line per outcome, blocker or decision. \
             For queue updates, start with the first item outcome (e.g. #1 succeeded: ...) and list each separately. \
             Skip queue summaries and absent activity.]\n"
        );
        assert_eq!(ItemState::parse("queued"), Some(ItemState::Queued));
    }
}
