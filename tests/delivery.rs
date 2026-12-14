mod common;

use std::fs;
use std::path::Path;

use agora::model::{Delivery, ItemState};
use common::{World, git, wait_for};
use serde_json::Value;

#[tokio::test]
async fn delivery_supersedes_the_workers_earlier_git_status() {
    let world = World::new("delivery-notes", Delivery::Pr);
    let note = "Tests passed. Changes are uncommitted in the working copy.";
    let brief = format!("RUN: echo fixed > source.txt\nSAY: {note}");
    world.queue("Fix source", &brief, |_| {});
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    let prompt = wait_for("delivery event", || world.orchestrator_prompts().pop()).await;
    daemon.stop().await.unwrap();

    let branch = item.branch.as_deref().unwrap();
    let head = git(&world.remote, &["rev-parse", branch]);
    assert_eq!(item.commit_sha.as_deref(), Some(head.as_str()));
    assert_eq!(git(&world.remote, &["show", &format!("{head}:source.txt")]), "fixed");
    let (ok, show) = world.agora(&["show", "1"]);
    assert!(ok, "{show}");
    let shown: Value = serde_json::from_str(&show).unwrap();
    let result = shown["result"].as_str().unwrap();
    let event = prompt.lines().find(|line| line.starts_with("[event] #1 ")).unwrap();
    println!("remote={head}\n{event}\nresult={result}");
    let summary = format!("Shipped {head}. No uncommitted files remain.");
    assert!(event.contains(&summary), "{event}");
    assert!(!event.contains(note));
    assert!(result.starts_with(&summary), "{result}");
    assert!(result.ends_with(&format!("Worker notes before shipping\n\n{note}")));
    assert!(world.gh_log().contains(result));
}

#[tokio::test]
async fn delivery_skips_generated_outputs_beside_source_and_assets() {
    let world = World::new("delivery-outputs", Delivery::Push);
    let brief = r#"RUN: mkdir -p pkg/__pycache__ js/node_modules/lib core/target/debug build assets
RUN: echo code > pkg/source.py && echo docs > README.md && printf '\000\001' > assets/icon.png
RUN: touch pkg/__pycache__/source.pyc js/node_modules/lib/index.js core/target/debug/app build/app.js Main.class standalone.o"#;
    world.queue("Ship code", brief, |_| {});
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    let head = item.commit_sha.as_deref().unwrap();
    let files = git(&world.remote, &["ls-tree", "-r", "--name-only", head]);
    println!("remote={head}\n{files}");
    assert_eq!(files, "README.md\nassets/icon.png\npkg/source.py");
    assert_eq!(git(&world.remote, &["show", &format!("{head}:README.md")]), "docs");
    let dir = Path::new(item.worktree.as_deref().unwrap());
    assert!(dir.join("pkg/__pycache__/source.pyc").is_file());
    assert!(item.result.unwrap().contains("Excluded 6 untracked build or cache files."));
}

#[tokio::test]
async fn delivery_with_only_generated_outputs_keeps_the_files_without_a_commit() {
    let world = World::new("delivery-cache-only", Delivery::Pr);
    world.queue("Run checks", "RUN: mkdir .cache && echo data > .cache/test", |_| {});
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(item.commit_sha, None);
    assert!(world.gh_log().is_empty());
    let dir = Path::new(item.worktree.as_deref().unwrap());
    assert_eq!(fs::read_to_string(dir.join(".cache/test")).unwrap(), "data\n");
    assert!(item.result.unwrap().contains("Excluded 1 untracked build or cache file."));
}

#[tokio::test]
async fn delivery_counts_changes_left_by_a_pre_push_hook() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("delivery-hook", Delivery::Pr);
    let hook = world.repo.join(".git/hooks/pre-push");
    fs::write(&hook, "#!/bin/sh\necho log > hook.log\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    world.queue("Ship", "RUN: echo code > src.txt\nSAY: Worktree clean", |_| {});
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    let result = item.result.unwrap();
    let path = item.worktree.unwrap();
    assert!(Path::new(&path).join("hook.log").exists());
    assert!(result.contains("1 uncommitted file remains."), "{result}");
    assert!(result.contains(&path));
    let calls = world.gh_log();
    assert!(calls.contains("1 uncommitted file remains."), "{calls}");
    assert!(!calls.contains(&path));
}

#[tokio::test]
async fn delivery_follow_up_reuses_the_branch_when_only_outputs_remain() {
    let world = World::new("delivery-resume", Delivery::Pr);
    let brief = "RUN: mkdir -p pkg/__pycache__ && touch pkg/__pycache__/a.pyc
RUN: echo one > first && git add first && git commit -qm first";
    world.queue("Start", brief, |_| {});
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let dir = Path::new(first.worktree.as_deref().unwrap());
    assert!(dir.join("pkg/__pycache__/a.pyc").exists());
    let result = first.result.as_deref().unwrap();
    println!("first delivery: {result}");
    let retry = ["retry", "1", "--message", "RUN: echo two > second"];
    let (ok, text) = world.agora(&retry);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    assert!(
        result
            .starts_with(&format!("Shipped {}. Excluded 1", first.commit_sha.as_deref().unwrap()))
    );
    assert_eq!(second.error, None);
    assert_eq!(second.branch, first.branch);
    assert_eq!(second.worktree, first.worktree);
    assert_eq!(second.session, first.session);
    let head = git(&world.remote, &["rev-parse", second.branch.as_deref().unwrap()]);
    assert_eq!(second.commit_sha.as_deref(), Some(head.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", &format!("{head}^")]), first.commit_sha.unwrap());
    let files = git(&world.remote, &["ls-tree", "-r", "--name-only", &head]);
    println!("follow-up={head}\n{files}");
    assert_eq!(files, "README.md\nfirst\nsecond");
    assert!(dir.join("pkg/__pycache__/a.pyc").exists());

    fs::write(dir.join("draft"), "work").unwrap();
    let (ok, error) = world.agora(&retry);
    assert!(!ok && error.contains("resolve leftover changes"), "{error}");
    fs::remove_file(dir.join("draft")).unwrap();
    git(dir, &["add", "-f", "pkg/__pycache__/a.pyc"]);
    let (ok, error) = world.agora(&retry);
    assert!(!ok && error.contains("resolve leftover changes"), "{error}");
}
