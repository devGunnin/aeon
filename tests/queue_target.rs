mod common;

use aeon::model::{Delivery, ItemState};
use common::{World, git, http, wait_for};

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

#[tokio::test]
async fn commit_targets_reserve_their_own_branches_in_priority_order() {
    let world = World::new("queue-commit-lock", Delivery::Local);
    let store = world.store();
    store.set_settings(&[("max_agents", "2"), ("max_load", "100000")]).unwrap();
    let commit = git(&world.repo, &["rev-parse", "HEAD"]);
    for title in ["First", "Second"] {
        let (ok, output) = world.aeon(&[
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
            title,
            "--brief",
            "SLEEP: 60",
            "--onto",
            &commit,
        ]);
        assert!(ok, "{output}");
    }
    let lower = world.queue("Lower priority", "SLEEP: 60", |new| new.priority = -1);
    let follow_up = world.queue("Same destination", "SLEEP: 60", |new| {
        new.priority = -2;
        new.onto = Some("aeon/1-first".into());
    });
    let daemon = world.start().await;
    wait_for("two prepared workers", || {
        let items = store.items(false).unwrap();
        (items
            .iter()
            .filter(|item| item.state == ItemState::Running && item.branch.is_some())
            .count()
            == 2
            && store.item(follow_up.id).unwrap().waiting.is_some())
        .then_some(())
    })
    .await;
    let (_, status) = http(daemon.addr, "GET", "/api/status", None).await;
    println!("{}", status["text"].as_str().unwrap());
    let first = store.item(1).unwrap();
    let second = store.item(2).unwrap();
    let lower = store.item(lower.id).unwrap();
    if second.state != ItemState::Running {
        daemon.stop().await.unwrap();
        panic!(
            "second commit target was held: {:?}, lower priority: {:?}",
            second.waiting, lower.state
        );
    }
    assert_eq!(first.branch.as_deref(), Some("aeon/1-first"));
    assert_eq!(second.branch.as_deref(), Some("aeon/2-second"));
    assert_eq!(first.start_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(second.start_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(second.waiting, None);
    assert_eq!(lower.state, ItemState::Queued);
    assert_eq!(lower.waiting.as_deref(), Some("agent cap reached (2 of 2)"));

    store.set_setting("max_agents", "4").unwrap();
    let branch_reason = "#1 is working on the same branch";
    wait_for("the real branch hold", || {
        (store.item(follow_up.id).unwrap().waiting.as_deref() == Some(branch_reason)).then_some(())
    })
    .await;
    world.wait_item(lower.id, ItemState::Running).await;
    let (_, status) = http(daemon.addr, "GET", "/api/status", None).await;
    println!("{}", status["text"].as_str().unwrap());
    assert!(status["text"].as_str().unwrap().contains(branch_reason));
    daemon.stop().await.unwrap();
}
