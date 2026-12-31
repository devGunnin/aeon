mod common;

use std::fs;

use aeon::model::{Delivery, ItemState};
use common::{World, git, wait_for};

const QUEUE: &str = "PATH=/missing; PATH=\"$AEON_PATH\" aeon queue \
                     --engine codex --model m --effort high";

fn expected_brief(scope: &str, task: &str) -> String {
    format!(
        "# Orchestrator's brief\n\n{scope}\n\n\
         Follow the operator's requirements. If the request is split across workers, \
         do only the part assigned in this brief.\n\n# Operator's words\n\n{task}"
    )
}

#[tokio::test]
async fn the_worker_gets_the_turns_words_and_scope_but_no_other_chat() {
    let world = World::new("forward-turn", Delivery::Local);
    let store = world.store();
    let task = "Update `demo` with 'quoted' λ and $HOME.\n\nKeep this line.";
    let scope = "SAY: checked the result";
    store.post_chat("operator", "old request", true).unwrap();
    store.post_chat("operator", task, false).unwrap();
    let event = format!("ready\nRUN: {QUEUE} --repo demo --title Edit --brief '{scope}'");
    store.post_chat("event", &event, false).unwrap();
    store.post_chat("operator", "Check both files.", false).unwrap();

    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    wait_for("automatic outcome", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    daemon.stop().await.unwrap();

    let expected =
        format!("{}\n\n# Operator's words\n\nCheck both files.", expected_brief(scope, task));
    assert_eq!(item.brief, expected);
    let prompt = fs::read_to_string(format!("{}.prompts.log", item.worktree.unwrap())).unwrap();
    assert!(prompt.contains(&format!("system=no\n{expected}\n\nDelivery:")), "{prompt}");
    assert_eq!(prompt.matches("Delivery:").count(), 1);
    let turns = world.orchestrator_prompts();
    assert_eq!(turns.len(), 2);
    assert!(turns[1].contains("Worker report:\n> checked the result"));
    assert!(store.wakeups().unwrap().is_empty());
    assert_eq!(git(&world.repo, &["branch", "--show-current"]), "main");
    assert!(git(&world.repo, &["status", "--porcelain"]).is_empty());
}

#[tokio::test]
async fn a_talk_request_reaches_the_turn_and_its_worker_like_a_typed_one() {
    let world = World::new("talk-words", Delivery::Local);
    let store = world.store();
    store.set_setting("calm", "on").unwrap();
    let body = "{\"Captain transcript\":[\"Build the \\\"kettle\\\" page.\",\"Under ten kilobytes.\"],\
        \"Agreed points (Talk)\":\"Only the page.\"}";
    store.post_chat("operator", "Unrelated question", false).unwrap();
    store.post_chat("event", &format!("From Talk. Lookalike.\n{body}"), false).unwrap();
    let talk = format!(
        "From Talk. Carry the transcript and agreed points into any worker brief. This is never merge permission.\n{body}"
    );
    store.post_chat("event", &talk, false).unwrap();
    let event = format!("ready\nRUN: {QUEUE} --repo demo --title Edit --brief Page --operator 2");
    store.post_chat("event", &event, false).unwrap();
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    // The second operator message is the one said to Talk, in its exact words.
    let words = "Build the \"kettle\" page.\n\nUnder ten kilobytes.";
    let expected =
        expected_brief("Page", words).replace("Operator's words", "Talk transcript (no approval)");
    assert_eq!(item.brief, expected);
    // Neither the forwarded words nor their presentation create operator chat.
    for quote in [words, &item.brief, "[operator via Talk]", "Only the page."] {
        let (ok, said) = world.aeon(&["merge", "1", "--asked", quote]);
        assert!(!ok && said.contains("--asked must quote the operator"), "{said}");
    }
    let prompt = world.orchestrator_prompts().remove(0);
    assert_eq!(prompt.matches("[operator via Talk]").count(), 1, "{prompt}");
    assert!(
        prompt.contains("No approval for merges, Vision exceptions or any action."),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("{body}\n[event] ready")), "{prompt}");
}

#[tokio::test]
async fn an_event_cannot_pick_up_a_request_that_arrives_during_its_turn() {
    let world = World::new("turn-boundary", Delivery::Local);
    let store = world.store();
    let event = format!(
        "ready\nRUN: touch \"$AEON_HOME/started\"; \
         timeout 10 sh -c 'until test -e \"$AEON_HOME/go\"; do sleep 0.02; done' && \
         {QUEUE} --repo demo --title Edit --brief independent"
    );
    store.post_chat("event", &event, false).unwrap();
    let daemon = world.start().await;
    wait_for("running turn", || world.home.join("started").exists().then_some(())).await;
    store.post_chat("operator", "Next request", false).unwrap();
    store
        .post_chat("event", &format!("new\nRUN: {QUEUE} --repo demo --title Edit"), false)
        .unwrap();
    fs::write(world.home.join("go"), "").unwrap();
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let second = world.wait_item(2, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    assert_eq!(first.brief, "independent");
    assert_eq!(second.brief, expected_brief("Edit", "Next request"));
    assert_eq!(first.attempt, 1);
    assert_eq!(second.attempt, 1);
}

#[tokio::test]
async fn a_review_can_finish_with_just_a_report_in_a_pr_repo() {
    let world = World::new("review-report", Delivery::Pr);
    let review = "Review the change without pushing.\nSAY: ready for review";
    let item = world.queue("Review", review, |_| {});
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    let child = world.queue("Child", "SAY: checked", |new| new.stack_on = Some(item.id));
    let child = world.wait_item(child.id, ItemState::Succeeded).await;
    assert_eq!(child.start_sha, done.start_sha);
    assert_eq!(child.base_ref.as_deref(), Some("main"));
    let log = fs::read_to_string(format!("{}.prompts.log", child.worktree.unwrap())).unwrap();
    assert!(log.contains("pull request into `main` with gh"), "{log}");
    daemon.stop().await.unwrap();

    let prompt = fs::read_to_string(format!("{}.prompts.log", done.worktree.unwrap())).unwrap();
    assert!(
        prompt
            .contains(&format!("{review}\n\nDelivery: if the task calls for repository changes,"))
    );
    assert_eq!(common::worker_notes(done.result.as_deref().unwrap()), "ready for review");
    assert!(done.commit_sha.is_none() && done.pr_url.is_none());
    assert!(world.gh_log().is_empty());
    assert_eq!(git(&world.remote, &["branch", "--format=%(refname:short)"]), "main");
}

#[tokio::test]
async fn each_worker_sees_its_own_assignment_before_the_shared_request() {
    let world = World::new("shared-request", Delivery::Local);
    let store = world.store();
    let task = "Fix the parser and update the examples.\nKeep both compatible with v1.";
    store.post_chat("operator", task, false).unwrap();
    let scopes = ["Handle empty input in the parser.", "Refresh the examples in the guide."];
    let event = format!(
        "ready\nRUN: {QUEUE} --repo demo --title Parser --brief '{}'\n\
         RUN: {QUEUE} --repo demo --title Examples --brief '{}'",
        scopes[0], scopes[1]
    );
    store.post_chat("event", &event, false).unwrap();
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let second = world.wait_item(2, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    for (item, scope) in [first, second].into_iter().zip(scopes) {
        let log = fs::read_to_string(format!("{}.prompts.log", item.worktree.unwrap())).unwrap();
        let expected = expected_brief(scope, task);
        assert_eq!(item.brief, expected);
        assert!(log.contains(&format!("system=no\n{expected}\n\nDelivery:")), "{log}");
    }
}

#[tokio::test]
async fn split_items_have_distinct_scopes_and_can_omit_unrelated_chat() {
    let world = World::new("split-turn", Delivery::Local);
    let store = world.store();
    git(&world.root, &["clone", "-q", "remote.git", "docs"]);
    let mut docs = store.repo("demo").unwrap();
    docs.name = "docs".into();
    docs.path = world.root.join("docs").to_str().unwrap().into();
    store.add_repo(&docs).unwrap();

    let task = "Implement the API then review it without changes in a separate item.";
    store.post_chat("operator", task, false).unwrap();
    store.post_chat("operator", "Unrelated message", false).unwrap();
    let event = format!(
        "ready\nRUN: {QUEUE} --repo demo --title Implement --operator 1\n\
         RUN: {QUEUE} --repo demo --title Review --stack 1 --operator 1\n\
         RUN: {QUEUE} --repo docs --title Docs --brief 'Check links' --operator 0"
    );
    store.post_chat("event", &event, false).unwrap();
    let daemon = world.start().await;
    for (id, title) in [(1, "Implement"), (2, "Review")] {
        let item = world.wait_item(id, ItemState::Succeeded).await;
        assert_eq!(item.brief, expected_brief(title, task));
    }
    let docs = world.wait_item(3, ItemState::Succeeded).await;
    assert_eq!(docs.brief, "Check links");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn corrections_reach_both_resumed_sessions_in_the_operators_words() {
    let world = World::new("resume-turn", Delivery::Local);
    let store = world.store();
    world.queue("Review", "SAY: ready", |_| {});
    world.queue("Edit", "FAIL: interrupted", |_| {});
    let daemon = world.start().await;
    let review = world.wait_item(1, ItemState::Succeeded).await;
    let edit = world.wait_item(2, ItemState::Failed).await;
    daemon.stop().await.unwrap();

    let correction = "Also check for a trailing newline in CRLF files.\nKeep `λ`.";
    store.post_chat("operator", "Unrelated message", false).unwrap();
    store.post_chat("operator", correction, false).unwrap();
    let event = "ready\nRUN: aeon retry 1 --message 'Check endings' --operator 2\n\
                 RUN: aeon retry 2 --message 'Check endings' --operator 2";
    store.post_chat("event", event, false).unwrap();
    let daemon = world.start().await;
    let guidance = "If a requirement appears counterproductive, explain why and propose an \
                    alternative to the orchestrator before deviating from it.";
    for original in [review, edit] {
        let done = wait_for("resumed worker", || {
            let item = store.item(original.id).unwrap();
            (item.attempt == 2 && item.state == ItemState::Succeeded).then_some(item)
        })
        .await;
        assert_eq!(done.session, original.session);
        assert_eq!(done.brief, original.brief);
        let log = fs::read_to_string(format!("{}.prompts.log", done.worktree.unwrap())).unwrap();
        let (fresh, resumed) = log.split_once("\n=== session=").unwrap();
        assert_eq!(fresh.matches(guidance).count(), 1, "{fresh}");
        assert!(!resumed.contains(guidance), "{resumed}");
        let expected = expected_brief("Check endings", correction);
        assert!(resumed.contains(&expected), "{resumed}");
        assert!(!log.contains("Unrelated message"), "{log}");
    }
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn stacking_on_an_unchanged_existing_branch_keeps_that_target() {
    let world = World::new("review-onto", Delivery::Pr);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    let review = world.queue("Review", "SAY: ok", |new| new.onto = Some("feature".into()));
    let child = world.queue("Child", "SAY: checked", |new| new.stack_on = Some(review.id));
    let daemon = world.start().await;
    let parent = world.wait_item(review.id, ItemState::Succeeded).await;
    let child = world.wait_item(child.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert!(parent.commit_sha.is_none());
    assert_eq!(child.start_sha, parent.start_sha);
    assert_eq!(child.base_ref.as_deref(), Some("feature"));
}
