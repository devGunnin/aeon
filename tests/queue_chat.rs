mod common;

use std::fs;

use aeon::model::{Delivery, ItemState};
use common::{World, git, wait_for};

const QUEUE: &str = "PATH=/missing; PATH=\"$AEON_PATH\" aeon queue --repo demo --title Edit \
                     --engine codex --model m --effort high";

#[tokio::test]
async fn the_worker_gets_the_turns_words_and_scope_but_no_other_chat() {
    let world = World::new("forward-turn", Delivery::Local);
    let store = world.store();
    let task = "Update `demo` with 'quoted' λ and $HOME.\n\nKeep this line.";
    let scope = "SAY: checked the result";
    store.post_chat("operator", "old request", true).unwrap();
    store.post_chat("operator", task, false).unwrap();
    let event = format!("ready\nRUN: {QUEUE} --brief '{scope}'");
    store.post_chat("event", &event, false).unwrap();
    store.post_chat("operator", "Check both files.", false).unwrap();

    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    wait_for("automatic outcome", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    daemon.stop().await.unwrap();

    let expected = format!(
        "# Operator's words\n\n{task}\n\n# Operator's words\n\nCheck both files.\n\n\
         # Orchestrator's brief\n\n{scope}"
    );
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
async fn an_event_cannot_pick_up_a_request_that_arrives_during_its_turn() {
    let world = World::new("turn-boundary", Delivery::Local);
    let store = world.store();
    let event = format!(
        "ready\nRUN: touch \"$AEON_HOME/started\"; \
         timeout 10 sh -c 'until test -e \"$AEON_HOME/go\"; do sleep 0.02; done' && \
         {QUEUE} --brief independent"
    );
    store.post_chat("event", &event, false).unwrap();
    let daemon = world.start().await;
    wait_for("running turn", || world.home.join("started").exists().then_some(())).await;
    store.post_chat("operator", "Next request", false).unwrap();
    store.post_chat("event", &format!("new\nRUN: {QUEUE}"), false).unwrap();
    fs::write(world.home.join("go"), "").unwrap();
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let second = world.wait_item(2, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    assert_eq!(first.brief, "independent");
    assert_eq!(second.brief, "# Operator's words\n\nNext request");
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
