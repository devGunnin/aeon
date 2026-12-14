mod common;

use std::fs;
use std::path::Path;

use agora::model::{Delivery, Item, ItemState};
use common::{World, commit_brief, git, wait_for};

async fn failed_commit(world: &World) -> Item {
    world.queue("Parent", &commit_brief("initial"), |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let request = format!("{}\nFAIL: tests failed", commit_brief("partial"));
    let (ok, text) = world.agora(&["retry", "1", "--message", &request]);
    assert!(ok, "{text}");
    let failed = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(first.commit_sha, failed.commit_sha);
    assert!(failed.error.unwrap().contains("tests failed"));
    first
}

#[tokio::test]
async fn stacking_does_not_ship_a_failed_follow_up() {
    let world = World::new("stack-after-failure", Delivery::Push);
    let daemon = world.start().await;
    let parent = failed_commit(&world).await;
    world.queue("Child", &commit_brief("child"), |item| item.stack_on = Some(1));
    let child = world.wait_item(2, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let files = git(&world.remote, &["ls-tree", "--name-only", &child.branch.unwrap()]);
    assert_eq!(files, "README.md\nchild\ninitial");
    assert_eq!(child.start_sha, parent.commit_sha);
}

#[tokio::test]
async fn local_merge_only_merges_the_last_success() {
    let world = World::new("local-after-failure", Delivery::Local);
    let daemon = world.start().await;
    let parent = failed_commit(&world).await;
    daemon.stop().await.unwrap();
    let asked = "Merge item #1 now";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.agora(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    assert_eq!(git(&world.repo, &["rev-parse", "main"]), parent.commit_sha.unwrap());
    assert!(!world.repo.join("partial").exists());
    assert!(Path::new(&parent.worktree.unwrap()).join("partial").is_file());
}

#[tokio::test]
async fn a_missing_session_does_not_block_a_new_worker_on_the_pr() {
    let world = World::new("follow-up-new-worker", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Parent", &commit_brief("initial"), |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let (ok, text) = world.agora(&["retry", "1", "--message", "FAIL_RESUMED: no session"]);
    assert!(ok, "{text}");
    let failed = world.wait_item(1, ItemState::Succeeded).await;
    assert!(failed.error.unwrap().contains("no session"));
    let brief = commit_brief("replacement");
    let (ok, text) = world.agora(&[
        "queue",
        "--onto",
        "#7",
        "--repo",
        "demo",
        "--title",
        "New worker",
        "--brief",
        &brief,
        "--engine",
        "claude-code",
        "--model",
        "opus",
        "--effort",
        "high",
    ]);
    assert!(ok, "{text}");
    let store = world.store();
    let next = wait_for("new worker", || {
        let item = store.item(2).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(next.state, ItemState::Succeeded, "{:?}", next.error);
    assert_eq!(next.start_sha, first.commit_sha);
    assert_eq!(next.pr_url, first.pr_url);
}

#[tokio::test]
async fn report_only_follow_up_cannot_replace_the_report_after_merge() {
    let world = World::new("follow-up-no-change", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Parent", &commit_brief("initial"), |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let (ok, text) = world.agora(&["retry", "1", "--message", "SAY: all good"]);
    assert!(ok, "{text}");
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    fs::write(&status, open.replace("OPEN", "MERGED")).unwrap();
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(last.result, first.result);
    assert!(last.error.unwrap().contains("MERGED"));
}

#[tokio::test]
async fn resumed_codex_lifetime_usage_excludes_prior_worker_but_keeps_helpers() {
    let world = World::new("follow-up-lifetime", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "TOTAL_TOKENS: 350\nTOTAL_COST: 0.5", |item| {
        item.engine = "codex".into();
    });
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((first.tokens, first.cost_usd), (350, Some(0.5)));
    let message = "SESSION_TOTAL\nTOTAL_TOKENS: 150\nTOTAL_COST: 0.25";
    let (ok, text) = world.agora(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(last.session, first.session);
    // 100 lifetime worker tokens and 250 + 50 helper tokens.
    assert_eq!((last.tokens, last.cost_usd), (400, Some(0.75)));
}

#[tokio::test]
async fn restart_continues_an_acknowledged_request_once() {
    let world = World::new("follow-up-interrupted", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Parent", &commit_brief("initial"), |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let message = format!("{}\nOWN_TOKENS: 200\nCOST: 0.5\nSLEEP: 60", commit_brief("second"));
    let (ok, text) = world.agora(&["retry", "1", "--message", &message]);
    assert!(ok, "{text}");
    let branch = first.branch.as_deref().unwrap();
    let tip = wait_for("the follow-up commit", || {
        let head = git(&world.repo, &["rev-parse", branch]);
        (Some(&head) != first.commit_sha.as_ref()).then_some(head)
    })
    .await;
    daemon.stop().await.unwrap();
    let stopped = world.store().item(1).unwrap();
    assert_eq!(stopped.state, ItemState::Queued);
    assert_eq!((stopped.tokens, stopped.cost_usd), (200, Some(0.5)));
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(last.session, first.session);
    assert_eq!(last.attempt, 3);
    assert_eq!((last.tokens, last.cost_usd), (300, Some(0.5)));
    assert_eq!(git(&world.remote, &["rev-parse", branch]), tip);
    let log = fs::read_to_string(format!("{}.prompts.log", last.worktree.unwrap())).unwrap();
    assert_eq!(log.matches(&message).count(), 1, "{log}");
}

#[tokio::test]
async fn a_report_only_selected_pr_still_checks_the_head_before_resuming() {
    let world = World::new("follow-up-selected-head", Delivery::Pr);
    git(&world.repo, &["push", "origin", "main:refs/heads/feature"]);
    world.selected_pr("main", false);
    let (ok, text) = world.agora(&[
        "queue",
        "--onto",
        "#12",
        "--repo",
        "demo",
        "--title",
        "Review",
        "--brief",
        "SAY: reviewed",
        "--engine",
        "claude-code",
        "--model",
        "opus",
        "--effort",
        "high",
    ]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(first.commit_sha, None);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "new work"]);
    git(&world.repo, &["push", "origin", "main:refs/heads/feature"]);
    let (ok, text) = world.agora(&["retry", "1", "--message", "Update it"]);
    assert!(!ok && text.contains("moved"), "{text}");
    assert_eq!(world.store().item(1).unwrap().state, ItemState::Succeeded);
}

#[tokio::test]
async fn final_helper_usage_is_durable_before_pneuma_exits() {
    use std::time::Duration;

    let world = World::new("follow-up-delayed-exit", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "COST: 0.25", |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let message = "TOTAL_TOKENS: 500\nTOTAL_COST: 1.5\nHOLD_AFTER_DONE";
    let (ok, text) = world.agora(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    wait_for("result", || world.home.join("done").exists().then_some(())).await;
    let store = world.store();
    let observed = tokio::time::timeout(
        Duration::from_secs(2),
        wait_for("helper usage", || (store.item(1).unwrap().tokens == 500).then_some(())),
    )
    .await;
    let during = store.item(1).unwrap();
    fs::write(world.home.join("release"), "").unwrap();
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(first.tokens, 100);
    assert_eq!((during.tokens, during.cost_usd), (500, Some(1.75)));
    observed.expect("the result must be stored before process exit");
    assert_eq!((last.tokens, last.cost_usd), (500, Some(1.75)));
}

#[tokio::test]
async fn restart_after_push_finishes_shipping_without_another_worker() {
    let world = World::new("follow-up-already-pushed", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Parent", &commit_brief("initial"), |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let (ok, text) = world.agora(&["retry", "1", "--message", "Amend the change"]);
    assert!(ok, "{text}");
    let store = world.store();
    assert!(store.start_item(1).unwrap());
    let dir = first.worktree.as_deref().unwrap();
    let branch = first.branch.as_deref().unwrap();
    git(&world.repo, &["worktree", "add", dir, branch]);
    git(Path::new(dir), &["commit", "--allow-empty", "-qm", "follow up"]);
    assert!(store.set_shipping(1, "Updated the change").unwrap());
    git(Path::new(dir), &["push", "origin", branch]);
    let pushed = git(&world.remote, &["rev-parse", branch]);
    let shipping = store.item(1).unwrap();
    assert_eq!(shipping.state, ItemState::Shipping);
    assert!(!world.agora(&["cancel", "1"]).0);
    assert!(!world.agora(&["retry", "1", "--fresh"]).0);

    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(last.attempt, shipping.attempt);
    assert_eq!(last.tokens, shipping.tokens);
    assert_eq!(last.commit_sha.as_deref(), Some(pushed.as_str()));
    let result = last.result.as_deref().unwrap();
    assert!(result.starts_with(&format!("Shipped {pushed}.")));
    assert_eq!(common::worker_notes(result), shipping.result.as_deref().unwrap());
    assert_eq!(last.error, None);
    assert_eq!(world.gh_log().matches("pr create ").count(), 1);
}
