mod common;

use std::fs;
use std::path::Path;

use aeon::model::{Delivery, Item, ItemState};
use common::{PR_URL, SELECTED_PR_URL, World, commit_brief, git, pr_brief, wait_for, worker_notes};
use serde_json::json;

async fn delivered(world: &World) -> Item {
    world.queue("Handle input", &pr_brief("input"), |_| {});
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
async fn follow_up_during_cleanup_resumes_from_the_last_delivery() {
    let world = World::new("follow-up-cleanup", Delivery::Pr);
    world.delay_worktree_removal();
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let (ok, text) = world.aeon(&["retry", "1", "--message", &commit_brief("fix")]);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    assert_ne!(second.commit_sha, first.commit_sha);
    assert_eq!(git(&world.remote, &["show", &format!("{}:fix", first.branch.unwrap())]), "content");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn refuses_invalid_requests_without_requeueing() {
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
async fn a_failed_lookup_keeps_the_recorded_pull_request() {
    let world = World::new("follow-up-gh-down", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    fs::write(world.root.join("gh-list.json"), "HTTP 502").unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "SAY: an answer"]);
    assert!(ok, "{text}");
    let answered = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((answered.attempt, answered.commit_sha), (2, first.commit_sha));
    assert_eq!(answered.pr_url, first.pr_url);
    assert!(answered.result.unwrap().contains("Could not check origin"));
}

#[tokio::test]
async fn an_unchanged_follow_up_does_not_redirect_to_another_pull_request() {
    let world = World::new("follow-up-other-pr", Delivery::Pr);
    git(&world.repo, &["push", "origin", "main:refs/heads/feature"]);
    let brief = "RUN: git commit --allow-empty -qm extra && git push -q origin HEAD:refs/heads/separate\n\
                 RUN: gh pr create --head separate --base main --title work --body work";
    let item = world.queue("Separate change", brief, |new| new.onto = Some("feature".into()));
    let daemon = world.start().await;
    let first = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(first.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(first.branch.as_deref(), Some("feature"));
    git(&world.repo, &["push", "origin", "feature"]);
    let list = world.root.join("gh-list.json");
    let other =
        json!({"url": SELECTED_PR_URL, "headRefName": "feature", "headRefOid": first.commit_sha});
    let original =
        json!({"url": PR_URL, "headRefName": "separate", "headRefOid": first.commit_sha});
    fs::write(&list, json!([other, original]).to_string()).unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "SAY: an answer"]);
    assert!(ok, "{text}");
    let answered = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(answered.pr_url, first.pr_url);
    assert!(answered.result.unwrap().contains(&format!("Pull request {PR_URL}.")));

    // The original PR moves. Another PR still points at the delivered commit.
    git(&world.repo, &["push", "--force", "origin", "main:refs/heads/separate"]);
    let original = json!({"url": PR_URL, "headRefName": "separate", "headRefOid": first.start_sha});
    fs::write(&list, json!([other, original]).to_string()).unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "SAY: another answer"]);
    assert!(ok, "{text}");
    let answered = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((answered.attempt, answered.commit_sha), (3, first.commit_sha));
    assert_eq!(answered.pr_url, first.pr_url);
    let result = answered.result.unwrap();
    assert!(
        result.contains("queue a review onto that PR") && result.contains("The work is kept."),
        "{result}"
    );
    let asked = "Merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(!ok && text.contains("not the recorded"), "{text}");
    assert!(!world.gh_log().contains("pr merge "));
}

/// A kept check firing: the PR was closed under the worker, so Aeon keeps the commit and says
/// what is missing; the orchestrator's message has the worker open a new one.
#[tokio::test]
async fn a_pr_closed_under_a_follow_up_is_a_note_the_orchestrator_resolves() {
    let world = World::new("follow-up-closed", Delivery::Pr);
    let daemon = world.start().await;
    let first = delivered(&world).await;
    let status = world.root.join("gh-status.json");
    let open = fs::read_to_string(&status).unwrap();
    fs::write(&status, open.replace("OPEN", "CLOSED")).unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", &commit_brief("second")]);
    assert!(ok, "{text}");
    let noted = world.wait_item(1, ItemState::Succeeded).await;
    let branch = first.branch.unwrap();
    let tip = git(&world.remote, &["rev-parse", &branch]);
    assert_eq!(noted.commit_sha.as_deref(), Some(tip.as_str()), "the work is kept and pushed");
    assert!(noted.pr_url.is_none(), "the previous PR does not carry this commit");
    let event = world.store().chat(None, 20).unwrap().into_iter().rev().find(|m| m.role == "event");
    let event = event.unwrap().text;
    assert!(event.contains(&format!("No open pull request for `{branch}`.")), "{event}");
    assert!(event.contains("The work is kept."), "{event}");

    let fix = "RUN: gh pr create --head \"$(git branch --show-current)\" --base main --title again --body again";
    let (ok, text) = world.aeon(&["retry", "1", "--message", fix]);
    assert!(ok, "{text}");
    let fixed = wait_for("the reopened pull request", || {
        let item = world.store().item(1).unwrap();
        (item.state == ItemState::Succeeded && item.attempt == 3).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(fixed.commit_sha.as_deref(), Some(tip.as_str()));
    assert_eq!(fixed.pr_url.as_deref(), Some(PR_URL));
    assert!(!fixed.result.unwrap().contains("No open pull request"));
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
    let recorded = format!("Recorded {}", first.commit_sha.as_deref().unwrap());
    assert!(result.starts_with(&recorded), "a later run records the same head: {result}");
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
    let chat = world.store().chat(None, 20).unwrap();
    let event = chat.iter().rev().find(|m| m.role == "event").unwrap();
    assert!(event.text.contains("spend limit $1.00 reached at $1.50"), "{}", event.text);
    assert_eq!((completed.tokens, completed.cost_usd), (950, Some(4.75)));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_changed_session_is_accepted_only_for_an_ordinary_retry() {
    let world = World::new("retry-session", Delivery::Pr);
    let daemon = world.start().await;
    world.queue("Resume", &format!("{}\nFAIL: rotate session", pr_brief("input")), |_| {});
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
