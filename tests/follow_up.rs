mod common;

use std::fs;
use std::path::Path;

use agora::model::{Delivery, Item, ItemState};
use common::{PR_URL, World, commit_brief, git, wait_for};

async fn delivered(world: &World) -> Item {
    world.queue("Handle input", &commit_brief("input"), |_| {});
    let item = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(item.attempt, 1);
    assert!(item.session.is_some());
    assert_eq!(item.pr_url.as_deref(), Some(PR_URL));
    item
}

#[tokio::test]
async fn message_resumes_the_worker_and_pushes_to_the_same_pr() {
    follow_up(World::new("follow-up", Delivery::Pr)).await;
}

#[tokio::test]
#[ignore = "needs AGORA_TEST_PNEUMA with R7"]
async fn real_pneuma_resumes_the_same_claude_session() {
    let mut world = World::new("real-follow-up", Delivery::Pr);
    world.pneuma = std::env::var_os("AGORA_TEST_PNEUMA").expect("AGORA_TEST_PNEUMA is set").into();
    follow_up(world).await;
}

async fn follow_up(world: World) {
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let dir = first.worktree.as_deref().unwrap();
    wait_for("successful cleanup", || (!Path::new(dir).exists()).then_some(())).await;

    let message = format!("Also handle the empty case\n{}", commit_brief("empty"));
    let (ok, text) = world.agora(&["retry", "1", "--message", &message]);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(second.attempt, 2);
    assert_eq!(second.session, first.session);
    assert_eq!(second.branch, first.branch);
    assert_eq!(second.pr_url, first.pr_url);
    assert_eq!(second.start_sha, first.start_sha);
    assert_eq!(second.brief, first.brief);
    assert_eq!(second.result.as_deref(), Some("added empty"));
    let log = fs::read_to_string(format!("{dir}.prompts.log")).unwrap();
    let resumed = format!("session={} resumed=yes", first.session.unwrap());
    assert!(log.contains(&resumed) && log.contains(&message), "{log}");
    assert_eq!(log.matches("RUN: echo content > input").count(), 1, "{log}");

    let branch = first.branch.unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", &branch]), second.commit_sha.unwrap());
    assert_eq!(
        git(&world.remote, &["rev-parse", &format!("{branch}^")]),
        first.commit_sha.unwrap()
    );
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:empty")]), "content");
    assert_eq!(world.gh_log().matches("pr create ").count(), 1);
}

#[tokio::test]
async fn follow_up_during_cleanup_auto_commits_from_the_last_delivery() {
    let world = World::new("follow-up-cleanup", Delivery::Pr);
    world.delay_worktree_removal();
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let (ok, text) = world.agora(&["retry", "1", "--message", "RUN: echo fix > fix"]);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    assert_ne!(second.commit_sha, first.commit_sha);
    assert_eq!(git(&world.remote, &["show", &format!("{}:fix", first.branch.unwrap())]), "fix");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn refuses_invalid_requests_and_closed_or_merged_prs_without_requeueing() {
    let world = World::new("follow-up-refusals", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    daemon.stop().await.unwrap();
    for args in [
        vec!["retry", "1"],
        vec!["retry", "1", "--fresh"],
        vec!["retry", "1", "--message", "  "],
        vec!["retry", "1", "--message", "more", "--fresh"],
    ] {
        let (ok, text) = world.agora(&args);
        assert!(!ok && text.contains("--message"), "{args:?}: {text}");
    }
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    for state in ["CLOSED", "MERGED"] {
        fs::write(&status, open.replace("OPEN", state)).unwrap();
        let (ok, text) = world.agora(&["retry", "1", "--message", "more"]);
        assert!(!ok && text.contains(state) && text.contains("agora queue --onto"), "{text}");
    }
    let item = world.store().item(1).unwrap();
    assert_eq!(item.state, ItemState::Succeeded);
    assert_eq!(item.attempt, 1);
    assert_eq!(item.commit_sha, first.commit_sha);
    assert_eq!(item.result, first.result);
}

#[tokio::test]
async fn a_lost_session_fails_without_pushing_or_starting_a_fresh_worker() {
    let world = World::new("follow-up-lost", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let message = "RUN: echo partial > partial\nFAIL_RESUMED: session not found";
    let (ok, text) = world.agora(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let failed = world.wait_item(1, ItemState::Failed).await;
    assert!(failed.error.unwrap().contains("session not found"));
    assert_eq!(failed.session, first.session);
    assert_eq!(failed.attempt, 2);
    assert!(!world.agora(&["retry", "1", "--fresh"]).0);
    assert_eq!(
        git(&world.remote, &["rev-parse", &first.branch.unwrap()]),
        first.commit_sha.unwrap()
    );
    daemon.stop().await.unwrap();
}

#[test]
fn a_follow_up_requires_success_and_a_saved_session() {
    let world = World::new("follow-up-no-session", Delivery::Local);
    let item = world.queue("No session", "Report", |_| {});
    let store = world.store();
    let args = ["retry", "1", "--message", "more"];
    let (ok, text) = world.agora(&args);
    assert!(!ok && text.contains("requires a succeeded item"), "{text}");

    assert!(store.start_item(item.id).unwrap());
    store.finish_item(item.id, ItemState::Succeeded, &Default::default()).unwrap();
    let (ok, text) = world.agora(&args);
    assert!(!ok && text.contains("no saved session") && text.contains("agora queue"), "{text}");
    assert_eq!(store.item(item.id).unwrap().state, ItemState::Succeeded);
}

#[tokio::test]
async fn a_pr_closed_after_queueing_stops_the_push_and_a_retry_keeps_the_commit() {
    let world = World::new("follow-up-closed", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    daemon.stop().await.unwrap();
    let message = commit_brief("second");
    let (ok, text) = world.agora(&["retry", "1", "--message", &message]);
    assert!(ok, "{text}");
    assert!(!world.agora(&["retry", "1", "--message", "replace request"]).0);
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    fs::write(&status, open.replace("OPEN", "CLOSED")).unwrap();

    let daemon = world.start().await;
    let failed = world.wait_item(1, ItemState::Failed).await;
    assert!(failed.error.unwrap().contains("CLOSED"));
    let branch = first.branch.unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", &branch]), first.commit_sha.unwrap());
    let tip = git(&world.repo, &["rev-parse", &branch]);
    assert_eq!(git(&world.repo, &["show", &format!("{tip}:second")]), "content");

    fs::write(&status, open).unwrap();
    let (ok, text) = world.agora(&["retry", "1"]);
    assert!(ok, "{text}");
    let retried = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(retried.attempt, 3);
    assert_eq!(retried.commit_sha.as_deref(), Some(tip.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", &branch]), tip);
    let log = fs::read_to_string(format!("{}.prompts.log", retried.worktree.unwrap())).unwrap();
    assert_eq!(log.matches(&message).count(), 1, "{log}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_previous_merge_request_does_not_authorize_a_later_follow_up() {
    let world = World::new("follow-up-merge", Delivery::Pr);
    let daemon = world.start().await;
    let store = world.store();
    let original = "Merge the first change";
    store.post_chat("operator", original, true).unwrap();
    delivered(&world).await;
    store.post_chat("operator", "Also handle the empty case", true).unwrap();
    let (ok, text) = world.agora(&["retry", "1", "--message", &commit_brief("empty")]);
    assert!(ok, "{text}");
    world.wait_item(1, ItemState::Succeeded).await;
    let (ok, text) = world.agora(&["merge", "1", "--asked", original]);
    assert!(!ok && text.contains("merge refused"), "{text}");
    let asked = "Please merge item #1 now";
    store.post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.agora(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    let (ok, text) = world.agora(&["retry", "1", "--message", "more"]);
    assert!(!ok && text.contains("already merged"), "{text}");
    daemon.stop().await.unwrap();
}
