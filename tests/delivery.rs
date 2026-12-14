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
    let summary =
        format!("Shipped {head}. Git reports no uncommitted changes (ignored files excluded).");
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
RUN: touch pkg/__pycache__/source.pyc js/node_modules/lib/index.js core/target/debug/lib.rlib build/app.tsbuildinfo Main.class standalone.o"#;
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
RUN: echo one > first && touch fixture.pyc && git add -f first fixture.pyc && git commit -qm first";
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
    assert_eq!(files, "README.md\nfirst\nfixture.pyc\nsecond");
    assert!(dir.join("pkg/__pycache__/a.pyc").exists());

    fs::write(dir.join("draft"), "work").unwrap();
    let (ok, error) = world.agora(&retry);
    assert!(!ok && error.contains("resolve leftover changes"), "{error}");
    fs::remove_file(dir.join("draft")).unwrap();
    git(dir, &["add", "-f", "pkg/__pycache__/a.pyc"]);
    let (ok, error) = world.agora(&retry);
    assert!(!ok && error.contains("resolve leftover changes"), "{error}");
}

#[tokio::test]
async fn ambiguous_names_ship_and_block_reuse_beside_bytecode() {
    let world = World::new("delivery-real-files", Delivery::Push);
    let brief = "RUN: mkdir -p src/build src/target coverage dist assets gradle/wrapper
RUN: mv README.md src/build/README.md
RUN: touch src/target/mod.rs coverage/index.ts dist/package-lock.json cache.pyc
RUN: touch assets/model.obj assets/protein.pdb gradle/wrapper/gradle-wrapper.jar";
    world.queue("Keep real files", brief, |_| {});
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let dir = Path::new(first.worktree.as_deref().unwrap());
    let head = first.commit_sha.as_deref().unwrap();
    let files = git(&world.remote, &["ls-tree", "-r", "--name-only", head]);
    assert_eq!(
        files,
        [
            "assets/model.obj",
            "assets/protein.pdb",
            "coverage/index.ts",
            "dist/package-lock.json",
            "gradle/wrapper/gradle-wrapper.jar",
            "src/build/README.md",
            "src/target/mod.rs",
        ]
        .join("\n")
    );
    assert_eq!(git(dir, &["status", "--porcelain"]), "?? cache.pyc");

    fs::write(dir.join("src/build/next.rs"), "new work").unwrap();
    let (ok, text) = world.agora(&["retry", "1", "--message", "more"]);
    assert!(!ok && text.contains("resolve leftover changes"), "{text}");
}

#[tokio::test]
async fn a_remote_reset_after_validation_stops_a_follow_up_push() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("delivery-reset", Delivery::Pr);
    world.queue("Start", "RUN: touch first cache.pyc", |_| {});
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
export PATH=${PATH#*:}
root=$(dirname "$0")/..
if [ "$1" = push ]; then
    branch=$(cat "$root/gh-branch")
    git --git-dir="$root/remote.git" update-ref "refs/heads/$branch" main
fi
exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let (ok, text) = world.agora(&["retry", "1", "--message", "RUN: touch second"]);
    assert!(ok, "{text}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let branch = first.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", branch]), first.start_sha.unwrap());
    assert_eq!(second.commit_sha, first.commit_sha);
    assert!(second.error.unwrap().contains("git push"));
}

#[tokio::test]
async fn a_failed_status_after_push_keeps_the_delivery_and_worktree() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("delivery-status-failed", Delivery::Pr);
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
export PATH=${PATH#*:}
if [ "$1" = status ] && [ -e after-push ]; then echo 'status unavailable' >&2; exit 1; fi
if [ "$1" = push ]; then git "$@"; touch after-push; exit 0; fi
exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    world.queue("Push", "RUN: touch first", |_| {});
    let daemon = world.start().await;
    let item = wait_for("settled", || {
        let item = world.store().item(1).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    let head = git(&world.remote, &["rev-parse", item.branch.as_deref().unwrap()]);
    assert_eq!(item.commit_sha.as_deref(), Some(head.as_str()));
    assert_eq!(item.state, ItemState::Succeeded);
    assert!(item.pr_url.is_some());
    assert!(Path::new(&item.worktree.unwrap()).join("after-push").exists());
    let result = item.result.unwrap();
    assert!(result.contains("Could not verify remaining changes"), "{result}");
    assert!(result.contains("status unavailable"), "{result}");
}

#[tokio::test]
async fn queued_follow_up_rechecks_the_worktree_and_the_local_head() {
    let world = World::new("delivery-queued", Delivery::Local);
    world.queue("Start", "RUN: touch first cache.pyc", |_| {});
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let dir = Path::new(first.worktree.as_deref().unwrap());
    let retry = ["retry", "1", "--message", "RUN: touch resumed"];
    let (ok, text) = world.agora(&retry);
    assert!(ok, "{text}");
    fs::write(dir.join("first"), "local edit").unwrap();
    let daemon = world.start().await;
    let refused = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert!(refused.error.unwrap().contains("resolve leftover changes"));
    assert_eq!(fs::read_to_string(dir.join("first")).unwrap(), "local edit");
    assert!(!dir.join("resumed").exists());

    git(dir, &["restore", "first"]);
    let (ok, text) = world.agora(&retry);
    assert!(ok, "{text}");
    git(dir, &["commit", "--allow-empty", "-qm", "independent work"]);
    let tip = git(dir, &["rev-parse", "HEAD"]);
    let daemon = world.start().await;
    let refused = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert!(refused.error.unwrap().contains("moved since delivery"));
    assert_eq!(refused.commit_sha, first.commit_sha);
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), tip);
    assert!(!dir.join("resumed").exists());
}

#[tokio::test]
async fn delivery_distinguishes_ignored_local_files_from_shipped_changes() {
    let world = World::new("delivery-ignored-local", Delivery::Pr);
    world.queue("Ship", "RUN: echo local.conf > .gitignore && echo private > local.conf", |_| {});
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    let warning = wait_for("kept worktree event", || {
        world
            .store()
            .chat(None, 50)
            .unwrap()
            .into_iter()
            .find(|entry| entry.text.contains("kept worktree"))
    })
    .await;
    daemon.stop().await.unwrap();

    let dir = Path::new(item.worktree.as_deref().unwrap());
    assert_eq!(fs::read_to_string(dir.join("local.conf")).unwrap(), "private\n");
    let head = item.commit_sha.unwrap();
    assert_eq!(
        git(&world.remote, &["diff-tree", "--no-commit-id", "--name-only", "-r", &head]),
        ".gitignore"
    );
    let result = item.result.unwrap();
    assert!(result.contains("ignored files excluded"), "{result}\n{}", warning.text);
    assert!(world.gh_log().contains("ignored files excluded"));
    assert!(warning.text.contains("ignored"), "{}", warning.text);
}
