mod common;

use std::fs;
use std::path::Path;

use aeon::model::{Delivery, Item, ItemState};
use common::{PR_URL, World, commit_brief, git, wait_for, worker_notes};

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
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn real_tau_resumes_the_same_claude_session() {
    let mut world = World::new("real-follow-up", Delivery::Pr);
    world.tau = std::env::var_os("AEON_TEST_TAU").expect("AEON_TEST_TAU is set").into();
    follow_up(world).await;
}

async fn follow_up(world: World) {
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let dir = first.worktree.as_deref().unwrap();
    wait_for("successful cleanup", || (!Path::new(dir).exists()).then_some(())).await;

    let message = format!("Also handle the empty case\n{}", commit_brief("empty"));
    let (ok, text) = world.aeon(&["retry", "1", "--message", &message]);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(second.attempt, 2);
    assert_eq!(second.tokens, 2 * first.tokens);
    assert_eq!(second.cost_usd, first.cost_usd.map(|cost| 2.0 * cost));
    assert_eq!(second.session, first.session);
    assert_eq!(second.branch, first.branch);
    assert_eq!(second.pr_url, first.pr_url);
    assert_eq!(second.start_sha, first.start_sha);
    assert_eq!(second.brief, first.brief);
    assert_eq!(worker_notes(second.result.as_deref().unwrap()), "added empty");
    let log = fs::read_to_string(format!("{dir}.prompts.log")).unwrap();
    let resumed = format!("session={} resumed=yes system=yes", first.session.unwrap());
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
    let (ok, text) = world.aeon(&["retry", "1", "--message", "RUN: echo fix > fix"]);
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
        let (ok, text) = world.aeon(&args);
        assert!(!ok && text.contains("--message"), "{args:?}: {text}");
    }
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    for state in ["CLOSED", "MERGED"] {
        fs::write(&status, open.replace("OPEN", state)).unwrap();
        let (ok, text) = world.aeon(&["retry", "1", "--message", "more"]);
        assert!(!ok && text.contains(state) && text.contains("aeon queue --onto"), "{text}");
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
    let (ok, text) = world.aeon(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let failed = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(failed.error.as_deref(), Some("follow-up failed: session not found"));
    assert_eq!(failed.result, first.result);
    let chat = world.store().chat(None, 20).unwrap();
    let event = chat.iter().rev().find(|m| m.role == "event").unwrap();
    assert!(event.text.starts_with("#1 \"Handle input\" follow-up failed"), "{}", event.text);
    assert_eq!(failed.session, first.session);
    assert_eq!(failed.attempt, 2);
    assert!(!world.aeon(&["retry", "1", "--fresh"]).0);
    assert_eq!(
        git(&world.remote, &["rev-parse", &first.branch.unwrap()]),
        first.commit_sha.unwrap()
    );
    daemon.stop().await.unwrap();
}

#[test]
fn a_message_requires_failure_or_success_and_a_saved_session() {
    let world = World::new("follow-up-no-session", Delivery::Local);
    let item = world.queue("No session", "Report", |_| {});
    let store = world.store();
    let args = ["retry", "1", "--message", "more"];
    let (ok, text) = world.aeon(&args);
    assert!(!ok && text.contains("requires a failed or succeeded item"), "{text}");

    assert!(store.start_item(item.id).unwrap());
    store.finish_item(item.id, ItemState::Succeeded, &Default::default()).unwrap();
    let (ok, text) = world.aeon(&args);
    assert!(!ok && text.contains("no saved session") && text.contains("aeon queue"), "{text}");
    assert_eq!(store.item(item.id).unwrap().state, ItemState::Succeeded);
}

#[tokio::test]
async fn a_pr_closed_after_queueing_stops_the_push_and_a_retry_keeps_the_commit() {
    let world = World::new("follow-up-closed", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    daemon.stop().await.unwrap();
    let message = commit_brief("second");
    let (ok, text) = world.aeon(&["retry", "1", "--message", &message]);
    assert!(ok, "{text}");
    assert!(!world.aeon(&["retry", "1", "--message", "replace request"]).0);
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    fs::write(&status, open.replace("OPEN", "CLOSED")).unwrap();

    let daemon = world.start().await;
    let failed = world.wait_item(1, ItemState::Succeeded).await;
    assert!(failed.error.unwrap().contains("CLOSED"));
    assert_eq!(failed.result, first.result);
    let branch = first.branch.unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", &branch]), first.commit_sha.unwrap());
    let tip = git(&world.repo, &["rev-parse", &branch]);
    assert_eq!(git(&world.repo, &["show", &format!("{tip}:second")]), "content");

    fs::write(&status, open).unwrap();
    let (ok, text) = world.aeon(&["retry", "1"]);
    assert!(ok, "{text}");
    let retried = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(retried.attempt, 3);
    assert_eq!(retried.commit_sha.as_deref(), Some(tip.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", &branch]), tip);
    let log = fs::read_to_string(format!("{}.prompts.log", retried.worktree.unwrap())).unwrap();
    assert_eq!(log.matches(&message).count(), 1, "{log}");
    assert!(log.contains("CLOSED"), "retry omitted the delivery failure: {log}");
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
    let (ok, text) = world.aeon(&["retry", "1", "--message", &commit_brief("empty")]);
    assert!(ok, "{text}");
    world.wait_item(1, ItemState::Succeeded).await;
    let (ok, text) = world.aeon(&["merge", "1", "--asked", original]);
    assert!(!ok && text.contains("merge refused"), "{text}");
    let asked = "Please merge item #1 now";
    store.post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    let (ok, text) = world.aeon(&["retry", "1", "--message", "more"]);
    assert!(!ok && text.contains("already merged"), "{text}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_failed_follow_up_keeps_the_delivered_pr_mergeable() {
    let world = World::new("follow-up-merge-after-failure", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let (ok, text) = world.aeon(&["retry", "1", "--message", "FAIL_RESUMED: session not found"]);
    assert!(ok, "{text}");
    let store = world.store();
    let item = wait_for("follow-up settlement", || {
        let item = store.item(1).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    let asked = "Please merge item #1 now";
    store.post_chat("operator", asked, true).unwrap();
    let (merged, message) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(merged, "{message}");
    assert_eq!(item.state, ItemState::Succeeded);
    assert_eq!(item.error.as_deref(), Some("follow-up failed: session not found"));
    assert_eq!(item.result, first.result);
    assert_eq!(item.commit_sha, first.commit_sha);
    assert!(!world.aeon(&["retry", "1"]).0);
}

#[tokio::test]
async fn a_dirty_delivery_refuses_a_message_before_queueing() {
    let world = World::new("follow-up-dirty", Delivery::Pr);
    let daemon = world.start().await;
    let brief = format!("{}\nRUN: echo keep > leftover", commit_brief("input"));
    world.queue("Handle input", &brief, |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "more"]);
    assert!(!ok && text.contains("resolve leftover changes"), "{text}");
    let item = world.store().item(1).unwrap();
    assert_eq!(item.state, ItemState::Succeeded);
    assert_eq!(item.attempt, 1);
    assert_eq!(item.result, first.result);
    assert_eq!(item.pr_url.as_deref(), Some(PR_URL));
}

#[tokio::test]
async fn cancelled_follow_ups_can_be_replaced_or_retried() {
    let world = World::new("follow-up-cancel", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    daemon.stop().await.unwrap();
    let store = world.store();
    for running in [false, true] {
        let before = store.undelivered_chat().unwrap().len();
        let (ok, text) = world.aeon(&["retry", "1", "--message", "never sent"]);
        assert!(ok, "{text}");
        assert_eq!(store.item(1).unwrap().result, first.result);
        if running {
            assert!(store.start_item(1).unwrap());
        }
        store.cancel_item(1).unwrap();
        if running {
            assert!(!store.set_shipping(1, "discard this").unwrap());
        }
        let item = store.item(1).unwrap();
        assert_eq!(item.state, ItemState::Succeeded);
        assert_eq!(item.error.as_deref(), Some("follow-up cancelled"));
        let pending = store.undelivered_chat().unwrap();
        assert_eq!(pending.len(), before + 1, "missing follow-up cancellation");
        let line = &pending.last().unwrap().text;
        assert!(line.starts_with("#1 \"Handle input\" follow-up cancelled"), "{line}");
        assert_eq!(item.result, first.result);
    }
    let (ok, text) = world.aeon(&["retry", "1", "--message", &commit_brief("replacement")]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(item.error, None);
    assert_eq!(worker_notes(item.result.as_deref().unwrap()), "added replacement");
    assert_eq!(item.pr_url, first.pr_url);
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn follow_up_usage_sums_run_totals_once_and_limits_each_run() {
    let world = World::new("follow-up-cost", Delivery::Pr);
    let daemon = world.start().await;
    let brief =
        format!("{}\nCOST: 0.25\nTOTAL_TOKENS: 450\nTOTAL_COST: 0.75", commit_brief("input"));
    world.queue("Handle input", &brief, |item| item.spend_limit_usd = Some(1.0));
    let first = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((first.tokens, first.cost_usd), (450, Some(0.75)));
    // Each priced Claude snapshot includes earlier worker turns. Helper totals restart each run.
    let lost_run = "OWN_TOKENS: 200\nCOST: 0.75\nEXIT";
    let (ok, text) = world.aeon(&["retry", "1", "--message", lost_run]);
    assert!(ok, "{text}");
    let lost = world.wait_item(1, ItemState::Succeeded).await;
    assert!(lost.error.unwrap().contains("without a result"));
    assert_eq!((lost.tokens, lost.cost_usd), (550, Some(1.25)));
    let message = "OWN_TOKENS: 300\nCOST: 1.0\nTOTAL_TOKENS: 400\nTOTAL_COST: 1.25\nSAY: checked";
    let (ok, text) = world.aeon(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let item = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((item.tokens, item.cost_usd), (750, Some(1.75)));
    assert_eq!(item.commit_sha, first.commit_sha);
    let result = item.result.as_deref().unwrap();
    assert!(result.starts_with("No new commit shipped."));
    assert_eq!(worker_notes(result), "checked");
    assert_eq!(item.error, None);
    let (ok, text) =
        world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 400\nCOST: 2.5\nSLEEP: 60"]);
    assert!(ok, "{text}");
    let limited = world.wait_item(1, ItemState::Succeeded).await;
    assert!(limited.error.unwrap().contains("spend limit"));
    assert_eq!(limited.result, item.result);
    assert_eq!((limited.tokens, limited.cost_usd), (850, Some(3.25)));
    let (ok, text) = world.aeon(&[
        "retry",
        "1",
        "--message",
        "OWN_TOKENS: 500\nFINAL_COST: 4.0\nSAY: finished over budget",
    ]);
    assert!(ok, "{text}");
    let completed = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(completed.error, None);
    let report = completed.result.as_deref().unwrap();
    assert_eq!(worker_notes(report), "finished over budget");
    let chat = world.store().chat(None, 1).unwrap();
    assert!(chat[0].text.contains("spend limit $1.00 reached at $1.50"), "{}", chat[0].text);
    assert_eq!((completed.tokens, completed.cost_usd), (950, Some(4.75)));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_changed_session_is_accepted_only_for_an_ordinary_retry() {
    let world = World::new("retry-session", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Resume", "RUN: echo file > input\nFAIL: rotate session", |_| {});
    let first = world.wait_item(1, ItemState::Failed).await;
    fs::write(world.home.join("rotate-session"), "yes").unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "Check the file"]);
    assert!(ok, "{text}");
    let failed = world.wait_item(1, ItemState::Failed).await;
    assert!(failed.error.unwrap().contains("different session"));
    assert_eq!(failed.session, first.session);
    assert!(failed.pr_url.is_none());
    let (ok, text) = world.aeon(&["retry", "1"]);
    assert!(ok, "{text}");
    let delivered = world.wait_item(1, ItemState::Succeeded).await;
    assert_ne!(delivered.session, first.session);
    assert_eq!(delivered.pr_url.as_deref(), Some(PR_URL));
    let (ok, text) = world.aeon(&["retry", "1", "--message", "SAY: wrong session"]);
    assert!(ok, "{text}");
    let refused = world.wait_item(1, ItemState::Succeeded).await;
    assert!(refused.error.unwrap().contains("different session"));
    assert_eq!(refused.session, delivered.session);
    assert_eq!(refused.result, delivered.result);
    daemon.stop().await.unwrap();
}
