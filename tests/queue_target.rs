mod common;

use aeon::model::{Delivery, ItemState};
use common::{World, git};

fn queue(world: &World, target: &str) -> (bool, String) {
    queue_with_key(world, target, "verification")
}

fn queue_with_key(world: &World, target: &str, key: &str) -> (bool, String) {
    world.aeon(&[
        "queue",
        "--repo",
        "demo",
        "--engine",
        "codex",
        "--model",
        "sol",
        "--effort",
        "low",
        "--title",
        "Verify",
        "--brief",
        "RUN: touch verified && git add verified && git commit -qm verified",
        "--key",
        key,
        "--onto",
        target,
    ])
}

#[tokio::test]
async fn an_invalid_target_leaves_the_queue_and_key_available_for_a_corrected_commit() {
    let world = World::new("queue-commit", Delivery::Local);
    let commit = git(&world.repo, &["rev-parse", "HEAD"]);
    let blob = git(&world.repo, &["rev-parse", "HEAD:README.md"]);
    for target in [
        "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
        &blob,
        "no-such-branch",
        "HEAD~1",
        "main",
        "#0",
    ] {
        let (ok, output) = queue(&world, target);
        assert!(!ok && output.contains("--onto") && output.contains(target), "{output}");
        assert!(world.store().items(true).unwrap().is_empty());
    }

    let (ok, output) = queue(&world, &commit[..10]);
    assert!(ok && output.starts_with("queued: #1"), "{output}");
    git(&world.repo, &["commit", "--allow-empty", "-qm", "advance the base"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let base = git(&world.repo, &["rev-parse", "HEAD"]);
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let column: String =
        db.query_row("SELECT onto FROM items WHERE id = 1", [], |row| row.get(0)).unwrap();
    assert_eq!(column, commit, "an older daemon must fail the item, not start it at the base");
    // An older CLI queues a commit as a branch name without checking it.
    let unchecked =
        world.queue("Old CLI", "RUN: touch verified", |new| new.onto = Some(commit.clone()));
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    let unchecked = world.wait_item(unchecked.id, ItemState::Failed).await;
    daemon.stop().await.unwrap();
    let error = unchecked.error.unwrap();
    assert!(error.contains(&format!("there is no branch `{commit}`")), "{error}");
    assert_eq!(item.start_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(item.branch.as_deref(), Some("aeon/1-verify"));
    assert_eq!(git(&world.repo, &["rev-parse", "aeon/1-verify^"]), commit);
    assert_eq!(git(&world.repo, &["rev-parse", "main"]), base);
}

#[test]
fn local_targets_queue_without_contacting_origin_and_branches_take_precedence() {
    let world = World::new("queue-offline", Delivery::Local);
    let commit = git(&world.repo, &["rev-parse", "HEAD"]);
    let hex_branch = &commit[..10];
    git(&world.repo, &["branch", hex_branch]);
    git(&world.repo, &["update-ref", "refs/remotes/origin/topic/review", &commit]);
    git(&world.repo, &["remote", "set-url", "origin", "/no-such-aeon-origin"]);
    for (index, target) in [hex_branch, "topic/review", &commit].into_iter().enumerate() {
        let (ok, output) = queue_with_key(&world, target, target);
        assert!(ok, "{output}");
        let item = world.store().item(index as i64 + 1).unwrap();
        if target == commit {
            assert_eq!(item.onto_commit.as_deref(), Some(target));
            assert_eq!(item.onto, None);
        } else {
            assert_eq!(item.onto.as_deref(), Some(target));
            assert_eq!(item.onto_commit, None);
        }
    }
}

#[tokio::test]
async fn a_new_origin_branch_can_queue_before_it_has_been_fetched() {
    let world = World::new("queue-unfetched-branch", Delivery::Local);
    git(
        &world.repo,
        &["config", "remote.origin.fetch", "+refs/heads/main:refs/remotes/origin/main"],
    );
    git(&world.remote, &["branch", "topic/new", "main"]);
    let (ok, output) = queue(&world, "topic/new");
    assert!(ok, "{output}");
    assert!(git(&world.repo, &["branch", "--list", "--all", "*topic/new"]).is_empty());
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(item.branch.as_deref(), Some("topic/new"));
    assert_eq!(item.start_sha, Some(git(&world.remote, &["rev-parse", "main"])));
}

#[test]
fn a_follow_up_can_name_a_queued_items_reserved_branch() {
    let world = World::new("queue-reserved-branch", Delivery::Local);
    let parent = world.queue("New Work", "go", |_| {});
    let (ok, output) = queue(&world, "aeon/1-new-work");
    assert_eq!(parent.branch, None);
    assert!(ok, "{output}");
    assert_eq!(world.store().item(2).unwrap().onto.as_deref(), Some("aeon/1-new-work"));
}
