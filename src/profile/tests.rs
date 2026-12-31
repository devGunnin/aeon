use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::chat::operator_says;
use crate::context::{
    ContextParts, ORCHESTRATOR_PROMPT, Rules, Standing, may_stay_silent, profile_for_prompt,
    session_start, turn_repos, turn_state,
};
use crate::model::{Delivery, NewItem, Repo, TalkRequest};

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let temp = std::env::temp_dir();
        loop {
            let seq = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let path = temp.join(format!("aeon-profile-{}-{seq}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("could not create a profile fixture: {err}"),
            }
        }
    }

    fn open(&self) -> Store {
        Store::open(&self.0.join("aeon.db")).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove profile fixture: {err}");
        }
    }
}

fn add_repo(store: &Store, name: &str) {
    let repo = Repo {
        name: name.into(),
        path: "/some/repo".into(),
        base: "main".into(),
        delivery: Delivery::Local,
    };
    store.add_repo(&repo).unwrap();
}

#[test]
fn profile_budgets_are_advisory_to_the_orchestrator() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "demo");
    for (repo, max) in [(None, 6000), (Some("demo"), 4000)] {
        let original = "é".repeat(max);
        assert!(budget_note(repo, &original).is_none());
        let oversized = format!("{original}a");
        store.set_profile(repo, &oversized, None).unwrap();
        assert_eq!(store.profile(repo).unwrap(), oversized);
        let prompt = profile_for_prompt(&store, repo);
        assert!(prompt.starts_with(&oversized));
        assert!(prompt.ends_with(&format!("condense it toward {}.]", max / 4)));
    }
    assert!(store.profile_suggestions().unwrap().is_empty());
    assert!(store.profile(Some("../global")).is_err());
}

#[test]
fn ask_mode_points_to_the_card_and_waits_for_the_operator() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "demo");
    assert_eq!(store.setting(MODE).unwrap(), "ask");
    let text = "Never merge.\nRun the tests before pushing.\n";
    let request = store.post_chat("operator", "Save my repo preferences.", false).unwrap();
    store.suggest_profile(Some("demo"), text, false).unwrap();
    assert!(store.profile_suggestions().unwrap().is_empty());
    store.answer_chat(request.id, "orchestrator", Some("I prepared a suggestion.")).unwrap();
    let [proposal]: [Suggestion; 1] = store.profile_suggestions().unwrap().try_into().unwrap();
    assert!(proposal.diff.contains("+Run the tests before pushing."));
    assert!(proposal.diff.contains("+Never merge."));
    let pointer =
        format!("Profile suggestion #{} for `demo` profile is in the Inbox.", proposal.id);
    assert_eq!(store.chat(None, 1).unwrap()[0].text, pointer);
    assert!(!home.0.join("profile/repos/demo.md").exists());

    // Simulate restarting before the operator answered.
    drop(store);
    let store = home.open();
    // Chat is no second place to answer.
    assert_eq!(operator_says(&store, "yes").unwrap().len(), 1);
    assert!(!home.0.join("profile/repos/demo.md").exists());
    store.resolve_profile(proposal.id, true).unwrap();
    assert!(store.chat(None, 1).unwrap()[0].text.starts_with("Updated"));
    assert_eq!(fs::read_to_string(home.0.join("profile/repos/demo.md")).unwrap(), text);
    assert!(store.profile_suggestions().unwrap().is_empty());
}

#[test]
fn rejecting_a_suggestion_keeps_the_profile() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "demo");
    store.set_profile(Some("demo"), "Existing text\n", None).unwrap();
    store.suggest_profile(Some("demo"), "Replacement\n", true).unwrap();
    let id = store.profile_suggestions().unwrap()[0].id;
    store.resolve_profile(id, false).unwrap();
    assert_eq!(store.profile(Some("demo")).unwrap(), "Existing text\n");
    assert!(store.profile_suggestions().unwrap().is_empty());
    assert!(store.resolve_profile(id, true).is_err());
}

#[test]
fn a_new_suggestion_replaces_only_that_profiles_pending_one() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "demo");
    store.suggest_profile(Some("demo"), "Repo rule\n", true).unwrap();
    store.suggest_profile(None, "First\n", true).unwrap();
    let old = store.profile_suggestions().unwrap()[1].id;
    store.suggest_profile(None, "Second\n", true).unwrap();
    let [repo, global]: [Suggestion; 2] = store.profile_suggestions().unwrap().try_into().unwrap();
    assert_eq!(repo.repo.as_deref(), Some("demo"));
    assert!(global.diff.contains("+Second"));
    assert!(store.resolve_profile(old, true).is_err());
    let withdrawn = format!("Withdrew profile suggestion #{old} for global profile.");
    assert!(store.chat(None, 10).unwrap().iter().any(|line| line.text == withdrawn));
}

#[test]
fn withdrawing_drops_the_pending_suggestion() {
    let home = Home::new();
    let store = home.open();
    assert!(store.withdraw_profile(None).is_err());
    store.suggest_profile(None, "Unannounced\n", false).unwrap();
    store.withdraw_profile(None).unwrap();
    store.write(|tx| store.announce_profile_suggestions(tx)).unwrap();
    assert!(store.chat(None, 10).unwrap().is_empty(), "the operator never saw it");

    store.suggest_profile(None, "Announced\n", true).unwrap();
    store.withdraw_profile(None).unwrap();
    assert!(store.profile_suggestions().unwrap().is_empty());
    assert!(store.chat(None, 1).unwrap()[0].text.starts_with("Withdrew profile suggestion"));
}

#[test]
fn auto_mode_survives_restart_and_updates_with_one_chat_line() {
    let home = Home::new();
    let store = home.open();
    assert!(store.set_setting(MODE, "maybe").is_err());
    store.set_setting(MODE, "auto").unwrap();
    drop(store);
    let store = home.open();
    assert_eq!(store.setting(MODE).unwrap(), "auto");
    store.suggest_profile(None, "Keep replies short.\n", false).unwrap();
    assert_eq!(
        fs::read_to_string(home.0.join("profile/global.md")).unwrap(),
        "Keep replies short.\n"
    );
    assert!(store.profile_suggestions().unwrap().is_empty());
    let chat = store.chat(None, 10).unwrap();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].text, "Updated global profile.");
}

#[test]
fn a_stale_suggestion_does_not_overwrite_a_manual_edit() {
    let home = Home::new();
    let store = home.open();
    store.set_profile(None, "Before\n", None).unwrap();
    store.suggest_profile(None, "Suggested\n", true).unwrap();
    let id = store.profile_suggestions().unwrap()[0].id;
    fs::write(home.0.join("profile/global.md"), "Manual edit\n").unwrap();
    assert!(store.set_profile(None, "Old web draft\n", Some("Before\n")).is_err());
    assert!(store.resolve_profile(id, true).unwrap_err().to_string().contains("changed since"));
    assert_eq!(store.profile(None).unwrap(), "Manual edit\n");
    assert_eq!(store.profile_suggestions().unwrap()[0].id, id);
}

#[test]
fn a_suggestion_made_before_an_interrupted_turn_is_announced_once() {
    let home = Home::new();
    let store = home.open();
    store.suggest_profile(None, "Remember the release notes.\n", false).unwrap();
    assert!(store.chat(None, 10).unwrap().is_empty());
    drop(store);

    let store = home.open();
    store.write(|tx| store.announce_profile_suggestions(tx)).unwrap();
    store.write(|tx| store.announce_profile_suggestions(tx)).unwrap();
    assert_eq!(store.chat(None, 10).unwrap().len(), 1);
    assert_eq!(store.profile_suggestions().unwrap().len(), 1);
}

fn message(role: &str, text: &str) -> ChatMessage {
    ChatMessage { id: 1, role: role.into(), text: text.into(), at: 0, images: vec![] }
}

#[test]
fn the_turn_loads_one_or_three_touched_repos_and_indexes_the_rest() {
    let home = Home::new();
    let store = home.open();
    for name in ["api", "docs", "tools", "web"] {
        add_repo(&store, name);
        store.set_profile(Some(name), &format!("{name} rule contents"), None).unwrap();
    }
    let new = NewItem {
        repo: "tools".into(),
        title: "Docs update".into(),
        brief: "Fix it".into(),
        engine: "claude-code".into(),
        model: "haiku".into(),
        effort: "low".into(),
        ..NewItem::default()
    };
    let (item, _) = store.queue_item(&new).unwrap();
    let mut delivered = Default::default();
    let mut context = |messages: &[ChatMessage]| {
        let (rules, _) = Rules::default()
            .update(&store, messages, &[], "", false, Standing::SystemPrompt)
            .unwrap();
        turn_repos(&store, messages, &mut delivered).unwrap()
            + rules.strip_prefix(ORCHESTRATOR_PROMPT).unwrap()
    };
    let one = context(&[message("operator", "Queue a change in web.")]);
    let inbox = [
        message("operator", "Queue changes in web and api."),
        message("event", &format!("#{} docs update finished", item.id)),
    ];
    let three = context(&inbox);
    let other = context(&[message("operator", "Anything else?")]);

    assert!(one.contains("web rule contents"));
    assert_eq!(one.matches("rule contents").count(), 1);
    for repo in ["api", "tools", "web"] {
        assert!(three.contains(&format!("{repo} rule contents")));
    }
    assert_eq!(three.matches("rule contents").count(), 3);
    let index = "Repos with profile rules: api, docs, tools, web.";
    assert!(one.contains(index) && three.contains(index));
    assert_eq!(other.trim(), index);
    let parts = ContextParts::load(&store).unwrap();
    assert!(!session_start(&parts).contains("rule contents"));
    assert!(!turn_state(&parts, false).contains("rule contents"));
}

#[test]
fn global_profile_uses_a_fixed_system_position_across_repo_turns() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "demo");
    store.set_profile(None, "Keep status replies short.", None).unwrap();
    store.set_profile(Some("demo"), "Only demo gets this.", None).unwrap();
    let global = profile_for_prompt(&store, None);
    let system = |text: &str| {
        let global = profile_for_prompt(&store, None);
        Rules::default()
            .update(
                &store,
                &[message("operator", text)],
                &[],
                &global,
                false,
                Standing::SystemPrompt,
            )
            .unwrap()
            .0
    };
    let demo = system("Queue for demo");
    let system = system("hello");
    let profile_offset = ORCHESTRATOR_PROMPT.len() + "\n\n# Global operator profile\n".len();
    assert_eq!(&system[..ORCHESTRATOR_PROMPT.len()], ORCHESTRATOR_PROMPT);
    assert_eq!(&system[profile_offset..], global);
    assert_eq!(demo, format!("{system}\n\n## Operator profile for demo\nOnly demo gets this."));
}

#[test]
fn a_rule_is_always_in_the_system_prompt_and_in_a_turn_only_when_the_session_lacks_it() {
    let home = Home::new();
    let store = home.open();
    for name in ["api", "web"] {
        add_repo(&store, name);
        store.set_profile(Some(name), &format!("{name} rule"), None).unwrap();
    }
    let directive = store.set_directive("Finish tonight.", None).unwrap();
    let mut rules = Rules::default();
    let mut turn = |global: &str, text: &str, resumed: bool| {
        let directives = store.directives().unwrap();
        let inbox = [message("operator", text)];
        rules.update(&store, &inbox, &directives, global, resumed, Standing::SystemPrompt).unwrap()
    };

    let (system, said) = turn("Be brief.", "Change web", false);
    assert!(system.starts_with(ORCHESTRATOR_PROMPT) && said.is_empty(), "{said}");
    for rule in ["Be brief.", "Finish tonight.", "web rule"] {
        assert_eq!(system.matches(rule).count(), 1, "{system}");
    }
    assert!(!system.contains("api rule"));
    // Nothing changed: the same system prompt, and nothing to say.
    assert_eq!(turn("Be brief.", "Go on with web", true), (system, String::new()));

    // Another repo comes up. The system prompt keeps web's rules for the next compaction.
    let (system, said) = turn("Be brief.", "Change api", true);
    assert_eq!(said, "\n## Operator profile for api\napi rule\n");
    assert!(system.contains("api rule") && system.contains("web rule"), "{system}");

    // Each changed rule is said once, also for a repo this turn is not about.
    store.set_profile(Some("web"), "new web rule", None).unwrap();
    store.set_profile(Some("api"), "", None).unwrap();
    store.clear_directive(directive.id).unwrap();
    let (system, said) = turn("Be thorough.", "Anything else?", true);
    let replaced = "[Changed. Replaces the earlier text.]\n";
    for (heading, text) in [
        ("# Global operator profile", "Be thorough."),
        ("each applies until cleared)", "(none)"),
        ("## Operator profile for web", "new web rule"),
        ("## Operator profile for api", "(none)"),
    ] {
        assert!(said.contains(&format!("{heading}\n{replaced}{text}\n")), "{said}");
    }
    assert!(!system.contains("Finish tonight.") && !system.contains("api rule"), "{system}");
    assert!(system.contains("Be thorough.") && system.contains("new web rule"), "{system}");
    assert_eq!(turn("Be thorough.", "Anything else?", true).1, "");
}

#[test]
fn rules_that_outgrow_one_argument_follow_the_turn_until_they_fit_again() {
    let home = Home::new();
    let store = home.open();
    add_repo(&store, "web");
    let large = "é".repeat(66_000);
    store.set_profile(Some("web"), &large, None).unwrap();
    let mut rules = Rules::default();
    let mut turn = |global: &str, resumed: bool| {
        let inbox = [message("operator", "web")];
        rules.update(&store, &inbox, &[], global, resumed, Standing::SystemPrompt).unwrap()
    };
    for resumed in [false, true] {
        let (system, said) = turn("Be brief.", resumed);
        assert!(system.contains("Be brief.") && !system.contains(&large));
        assert_eq!(said.matches(&large).count(), 1);
        assert!(!said.contains("[Changed."));
    }
    // Neither section alone is too large. Together they no longer fit.
    let half = "x".repeat(66_000);
    store.set_profile(Some("web"), &half, None).unwrap();
    let (system, said) = turn(&"y".repeat(66_000), true);
    assert!(!system.contains(&half) && said.contains(&half) && said.contains("[Changed."));
    let (system, said) = turn("Be brief.", true);
    assert!(system.contains(&half) && said.contains(&half));
    assert_eq!(turn("Be brief.", true).1, "");
    store.set_profile(Some("web"), &large, None).unwrap();
    assert!(turn("Be brief.", true).1.contains(&large));
    store.set_profile(Some("web"), "", None).unwrap();
    assert!(turn("Be brief.", true).1.ends_with("(none)\n"));
}

#[test]
fn a_file_holds_every_rule_that_fits_and_the_turn_says_only_the_rest() {
    let home = Home::new();
    let store = home.open();
    for name in ["api", "web"] {
        add_repo(&store, name);
        store.set_profile(Some(name), &format!("{name} rule"), None).unwrap();
    }
    let bytes = ORCHESTRATOR_PROMPT.len() + 5000;
    let mut rules = Rules::default();
    let mut turn = |global: &str, text: &str, resumed: bool| {
        let inbox = [message("operator", text)];
        let standing = Standing::File { bytes };
        let (file, said) = rules.update(&store, &inbox, &[], global, resumed, standing).unwrap();
        assert!(file.starts_with(ORCHESTRATOR_PROMPT) && file.len() <= bytes);
        (file, said)
    };
    // Codex adds a changed file to the conversation as a whole, so a new repo must not change it.
    let first = turn("Be brief.", "web", false);
    assert!(first.0.contains("web rule") && first.0.contains("api rule") && first.1.is_empty());
    assert_eq!(turn("Be brief.", "api", true), first);
    // The engine takes up a changed file by itself. The turn only says that the rule changed.
    let (file, said) = turn("Be thorough.", "Anything else?", true);
    assert!(file.contains("Be thorough.") && !file.contains("Be brief."));
    assert!(
        said.contains("[Changed. The text in your AGENTS.md") && !said.contains("Be thorough.")
    );
    assert_eq!(turn("Be thorough.", "Anything else?", true), (file, String::new()));

    // Both repos no longer fit. The one that this turn is not about makes room.
    let (api, web) = ("api".repeat(1000), "web".repeat(1000));
    store.set_profile(Some("api"), &api, None).unwrap();
    store.set_profile(Some("web"), &web, None).unwrap();
    let (file, said) = turn("", "web", true);
    assert!(file.contains(&web) && !file.contains(&api) && !said.contains(&web), "{said}");
    assert!(
        said.contains("# Global operator profile\n[Changed. Replaces the earlier text.]\n(none)")
    );
    assert_eq!(turn("", "Anything else?", true), (file, String::new()));
    let (file, said) = turn("", "api and web", true);
    assert!(file.contains(&api) && !file.contains(&web), "{file}");
    assert!(said.contains("## Operator profile for api\n[Changed. The text in your AGENTS.md"));
    assert!(said.ends_with(&format!("\n## Operator profile for web\n{web}\n")), "{said}");
    // Only the conversation holds web's old rules. Turns that are not about web change nothing
    // about that: once they are gone, a turn has to say so.
    assert_eq!(turn("", "Anything else?", true).1, "");
    store.set_profile(Some("web"), "", None).unwrap();
    let gone = "\n## Operator profile for web\n[Changed. Replaces the earlier text.]\n(none)\n";
    assert_eq!(turn("", "api and web", true).1, gone);
    assert_eq!(turn("", "api and web", true).1, "");
}

#[test]
fn a_turns_state_lacks_only_the_directives() {
    let home = Home::new();
    let store = home.open();
    store.set_directive("Finish tonight.", None).unwrap();
    for n in 0..60 {
        store.remember(&format!("memory {n} {}", "word ".repeat(20)), None).unwrap();
    }
    let parts = ContextParts::load(&store).unwrap();
    let full = session_start(&parts);
    let (heading, _) = full.split_once("## Directives").unwrap();
    let (_, memory) = full.split_once("## Memory index").unwrap();
    assert_eq!(turn_state(&parts, true), format!("{heading}## Memory index{memory}"));
    assert!(turn_state(&parts, false).ends_with(&format!("## Memory index{memory}")));
}

#[test]
fn only_relevant_approved_vision_is_delivered_once_per_revision() {
    use crate::cards::{Answer, vision::Draft};

    let home = Home::new();
    let store = home.open();
    add_repo(&store, "web");
    add_repo(&store, "api");
    let inbox = [message("operator", "Work on web")];
    let mut delivered = Default::default();
    let mut context =
        |messages: &[ChatMessage]| turn_repos(&store, messages, &mut delivered).unwrap();
    assert_eq!(context(&inbox), "");
    let mut index = String::new();
    for base in [0, 1] {
        let draft = Draft {
            base,
            path: "/some/repo".into(),
            text: Some(format!("Long-term architecture {base}")),
            restore: None,
            rationale: "Make offline work possible".into(),
            tradeoffs: "Larger installs".into(),
        };
        let card = store.propose_vision("web", draft, "orchestrator").unwrap();
        assert_eq!(context(&inbox), index);
        let approval = Answer::Vision {
            label: "Approve".into(),
            repo: "web".into(),
            base,
            revision: card.revision,
        };
        store.resolve_card(card.id, &approval).unwrap();
        index = format!("\nVision: web@{}/c{}.\n", base + 1, card.id);
        let unrelated = [message("operator", "Work on api")];
        assert_eq!(context(&unrelated), index);
        let first = context(&inbox);
        assert!(first.starts_with(&index));
        assert_eq!(first.matches(&format!("Long-term architecture {base}")).count(), 1);
        assert_eq!(first.matches("Long-term architecture").count(), 1);
        assert!(!first.contains("Larger installs"));
        assert!(crate::context::estimate_tokens(&first) < 180);
        assert_eq!(context(&inbox), index);
        assert_eq!(store.vision("api", false).unwrap().text, "");
    }
}

fn add_approved_vision(store: &Store, repo: &str, text: String) {
    use crate::cards::{Answer, vision::Draft};

    add_repo(store, repo);
    let draft = Draft {
        base: 0,
        path: "/some/repo".into(),
        text: Some(text),
        restore: None,
        rationale: "Offline access".into(),
        tradeoffs: "Larger installs".into(),
    };
    let card = store.propose_vision(repo, draft, "operator").unwrap();
    let approval = Answer::Vision {
        label: "Approve".into(),
        repo: repo.into(),
        base: 0,
        revision: card.revision,
    };
    store.resolve_card(card.id, &approval).unwrap();
}

#[test]
fn vision_conflict_rules_reach_the_orchestrator_without_inline_text() {
    let home = Home::new();
    let store = home.open();
    add_approved_vision(&store, "api", "Use local data. ".repeat(1100));
    let turn = |request| {
        let inbox = [message("operator", request)];
        turn_repos(&store, &inbox, &mut Default::default()).unwrap()
    };
    let oversized = turn("Change api.");
    assert!(oversized.contains("aeon vision show --repo api"));
    assert!(!oversized.contains("Use local data."));
    let unnamed = turn("Choose the right repository.");
    assert_eq!(unnamed, "\nVision: api@1/c1.\n");

    let system = ORCHESTRATOR_PROMPT;
    assert!(system.contains("aeon vision show --repo R"));
    assert!(system.contains("aeon ask for a task-only exception"));
    assert!(system.contains("explicitly granted for that scope"));
    assert!(system.contains("Leave Vision intact") && system.contains("Continue other work"));
}

#[test]
fn a_multi_repo_turn_defers_whole_documents_that_do_not_fit() {
    let home = Home::new();
    let store = home.open();
    for repo in ["api", "web", "web-old"] {
        let text = format!("# {repo}\n{}\nEnd of {repo}.", "Use local data. ".repeat(600));
        add_approved_vision(&store, repo, text);
    }

    let inbox = [message("operator", "Compare api and web.")];
    let mut delivered = Default::default();
    let mut turn = || turn_repos(&store, &inbox, &mut delivered).unwrap();
    let first = turn();
    assert!(first.contains("End of api.") && !first.contains("# web"));
    assert!(first.contains("aeon vision show --repo web\n"));
    let next = turn();
    assert!(next.contains("End of web.") && !next.contains("# api"));
    assert!(!next.contains("# web-old"));
    assert_eq!(turn(), "\nVision: api@1/c1, web@1/c2, web-old@1/c3.\n");
}

#[test]
fn a_talk_request_brings_the_context_of_a_typed_one() {
    let home = Home::new();
    let store = home.open();
    add_approved_vision(&store, "web", "Pages stay small.".into());
    let request = TalkRequest {
        words: vec!["Build the kettle page on the site.".into()],
        agreed: "Build it in web.".into(),
    };
    // A retry quotes the event's lines and adds a note.
    let retried = request.event_text().replace('\n', "\n> ") + "\n[system] Check existing work.";
    for text in [request.event_text(), retried] {
        let inbox = [message("event", &text)];
        let said = turn_repos(&store, &inbox, &mut Default::default()).unwrap();
        assert!(said.contains("Pages stay small."), "{said}");
        assert!(!may_stay_silent(true, &inbox));
    }
    let event = request.event_text();
    let imitation = event.replacen(TalkRequest::HEADER, "From Talk. A helper said:\n", 1);
    for other in [imitation, format!("item-1: {event}"), format!("[operator via Talk] {event}")] {
        let inbox = [message("event", &other)];
        assert!(may_stay_silent(true, &inbox));
        assert!(
            !turn_repos(&store, &inbox, &mut Default::default())
                .unwrap()
                .contains("Pages stay small.")
        );
    }
    assert!(message("operator", &event).talk_request().is_none());

    // A later, unrelated turn must not replay the transcript as operator chat.
    let start = || session_start(&ContextParts::load(&store).unwrap());
    let before = start();
    store.post_chat("event", &event, true).unwrap();
    assert_eq!(start(), before);
}
