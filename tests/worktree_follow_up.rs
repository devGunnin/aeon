mod common;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
};

use aeon::model::{Delivery, Item, ItemState};
use common::{PR_URL, SELECTED_PR_URL, World, commit_brief, git, pr_brief, wait_for};

fn queue_on_pr(world: &World, pr: &str, title: &str, brief: &str) {
    let (ok, output) = world.aeon(&[
        "queue",
        "--onto",
        pr,
        "--repo",
        "demo",
        "--title",
        title,
        "--brief",
        brief,
        "--engine",
        "claude-code",
        "--model",
        "opus",
        "--effort",
        "high",
    ]);
    assert!(ok, "{output}");
    assert!(output.starts_with("queued: #"), "{output}");
}

async fn run_queued_item(world: &World, id: i64) -> Item {
    let store = world.store();
    assert_eq!(store.item(id).unwrap().state, ItemState::Queued);
    let daemon = world.start().await;
    let item = wait_for("the item to settle", || {
        let item = store.item(id).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    item
}

/// Records what a new worker finds in its tree, apart from Aeon's own link to the asset shelf.
async fn run_follow_up(world: &World, pr: &str, task: &str) -> Item {
    let brief = format!(
        "RUN: status=$(git status --porcelain --ignored --untracked-files=all -- . ':!/.aeon') \
         && printf '%s' \"$status\" > \"$AEON_HOME/follow-up-status\"\n{task}"
    );
    queue_on_pr(world, pr, "Follow up", &brief);
    run_queued_item(world, 2).await
}

fn assert_follow_up_shipped(world: &World, item: &Item, branch: &str, start: &str, pr_url: &str) {
    assert_eq!(item.state, ItemState::Succeeded, "{:?}", item.error);
    assert_eq!(item.branch.as_deref(), Some(branch));
    assert_eq!(item.start_sha.as_deref(), Some(start));
    assert_eq!(item.pr_url.as_deref(), Some(pr_url));
    let status = fs::read_to_string(world.home.join("follow-up-status")).unwrap();
    assert!(status.is_empty(), "the follow-up started with local changes: {status}");
    let commit = item.commit_sha.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", &format!("refs/heads/{branch}")]), commit);
    assert_eq!(git(&world.remote, &["rev-parse", &format!("{commit}^")]), start);
    assert_eq!(git(&world.remote, &["diff", "--name-only", start, commit]), "follow-up.txt");
    assert_eq!(git(&world.remote, &["show", &format!("{commit}:follow-up.txt")]), "content");
}

// The daemon runs in the test process and reads Cargo's environment. Run these
// fixtures in isolated child processes instead of mutating the environment of
// the parallel test runner. Keep the fixture outside the host's checkout/home
// so ancestor .cargo configuration cannot accidentally disable caching either.
#[cfg(target_os = "linux")]
fn isolated_cargo_world(test: &str, fixture: &str, delivery: Delivery) -> Option<World> {
    const FIXTURE_ENV: &str = "AEON_TEST_ISOLATED_CARGO_ROOT";
    if let Some(root) = std::env::var_os(FIXTURE_ENV) {
        return Some(World::new_in(Path::new(&root), fixture, delivery));
    }
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Path::new("/tmp").join(format!("aeon-cargo-test-{}-{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let cargo_home = root.join("cargo-home");
    fs::create_dir(&cargo_home).unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(FIXTURE_ENV, &root)
        .env("CARGO_HOME", &cargo_home)
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "isolated Cargo fixture {} failed:\n{}\n{}",
        root.display(),
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(root).unwrap();
    None
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn private_intermediate_cache_retires_without_removing_shipped_output() {
    let Some(world) = isolated_cargo_world(
        "private_intermediate_cache_retires_without_removing_shipped_output",
        "onto-after-ignored-build",
        Delivery::Pr,
    ) else {
        return;
    };
    fs::write(world.repo.join(".git/info/exclude"), "/target/\n").unwrap();
    fs::write(
        world.repo.join("Cargo.toml"),
        "[package]\nname = 'demo'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    fs::create_dir(world.repo.join("src")).unwrap();
    fs::write(world.repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    let lock = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(&world.repo)
        .status()
        .unwrap();
    assert!(lock.success());
    git(&world.repo, &["add", "Cargo.toml", "Cargo.lock", "src/main.rs"]);
    git(&world.repo, &["commit", "-qm", "add a dependency-free Cargo project"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let brief = format!(
        "{}\nRUN: CARGO_TARGET_DIR=target cargo build --locked --offline --quiet \
         && test -x target/debug/demo && git check-ignore target/debug/demo > \"$AEON_HOME/ignored-artifact\"",
        pr_brief("initial.txt")
    );
    world.queue("Ship a change with build output", &brief, |_| {});
    let shipped = run_queued_item(&world, 1).await;
    assert_eq!(shipped.state, ItemState::Succeeded, "{:?}", shipped.error);
    assert_eq!(shipped.pr_url.as_deref(), Some(PR_URL));
    let branch = shipped.branch.as_deref().unwrap();
    let commit = shipped.commit_sha.as_deref().unwrap();
    assert_eq!(
        git(&world.remote, &["diff-tree", "--no-commit-id", "--name-only", "-r", commit]),
        "initial.txt"
    );
    assert_eq!(
        fs::read_to_string(world.home.join("ignored-artifact")).unwrap().trim(),
        "target/debug/demo"
    );
    let path = Path::new(shipped.worktree.as_deref().unwrap());
    assert!(path.join("target/debug/demo").is_file());
    let chat = world.store().chat(None, 100).unwrap();
    assert_eq!(
        chat.iter()
            .filter(|message| message.text.contains("kept worktree")
                && message.text.contains("MiB on disk"))
            .count(),
        1
    );
    assert!(world.home.join("cargo-intermediates/1/output").is_dir());

    let follow_up = run_follow_up(&world, "#7", &commit_brief("follow-up.txt")).await;
    assert!(path.join("target/debug/demo").is_file());
    assert_follow_up_shipped(&world, &follow_up, branch, commit, PR_URL);
    rusqlite::Connection::open(world.home.join("aeon.db"))
        .unwrap()
        .execute("UPDATE items SET finished_at = finished_at - 172800 WHERE id = 1", [])
        .unwrap();
    let daemon = world.start().await;
    wait_for("old managed cache is reclaimed", || {
        (!world.home.join("cargo-intermediates/1").exists()
            && fs::read_dir(world.home.join("cargo-intermediates"))
                .unwrap()
                .all(|entry| !entry.unwrap().file_name().to_string_lossy().starts_with("trash-")))
        .then_some(())
    })
    .await;
    daemon.stop().await.unwrap();
    assert!(Command::new(path.join("target/debug/demo")).status().unwrap().success());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn concurrent_workers_get_distinct_build_caches_and_a_symlink_swap_is_kept() {
    let Some(world) = isolated_cargo_world(
        "concurrent_workers_get_distinct_build_caches_and_a_symlink_swap_is_kept",
        "cargo-build-slots",
        Delivery::Local,
    ) else {
        return;
    };
    fs::create_dir(world.repo.join("companion")).unwrap();
    fs::write(world.repo.join("companion/Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
    git(&world.repo, &["add", "companion/Cargo.toml"]);
    git(&world.repo, &["commit", "-qm", "add Cargo workspace"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    world.store().set_settings(&[("max_agents", "2"), ("max_load", "10000")]).unwrap();
    let first = world.queue(
        "First",
        "RUN: printf '%s' \"$CARGO_BUILD_BUILD_DIR\" > \"$AEON_HOME/first-slot\"\nSLEEP: 2",
        |_| {},
    );
    let second = world.queue(
        "Second",
        "RUN: printf '%s' \"$CARGO_BUILD_BUILD_DIR\" > \"$AEON_HOME/second-slot\"\nSLEEP: 2",
        |_| {},
    );
    let daemon = world.start().await;
    world.wait_item(first.id, ItemState::Succeeded).await;
    world.wait_item(second.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let first_slot = fs::read_to_string(world.home.join("first-slot")).unwrap();
    let second_slot = fs::read_to_string(world.home.join("second-slot")).unwrap();
    assert_eq!(
        first_slot,
        world.home.join("cargo-intermediates/1/output/{workspace-path-hash}").to_str().unwrap()
    );
    assert_eq!(
        second_slot,
        world.home.join("cargo-intermediates/2/output/{workspace-path-hash}").to_str().unwrap()
    );
    let slot = world.home.join("cargo-intermediates/3");
    let outside = world.home.join("private");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("asset"), "keep").unwrap();
    symlink(&outside, &slot).unwrap();
    let third = world.queue("Third", "RUN: test -z \"$CARGO_BUILD_BUILD_DIR\"", |_| {});
    let done = run_queued_item(&world, third.id).await;
    assert_eq!(done.state, ItemState::Succeeded, "{:?}", done.error);
    assert!(
        world
            .store()
            .chat(None, 20)
            .unwrap()
            .iter()
            .any(|message| message.text.contains("Cargo cache unavailable"))
    );
    assert_eq!(fs::read_to_string(outside.join("asset")).unwrap(), "keep");
    assert_eq!(fs::read_link(&slot).unwrap(), outside);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn explicit_cargo_build_dir_and_non_rust_repos_are_left_alone() {
    let Some(world) = isolated_cargo_world(
        "explicit_cargo_build_dir_and_non_rust_repos_are_left_alone",
        "cargo-config-defaults",
        Delivery::Local,
    ) else {
        return;
    };
    world.queue("Non Rust", "RUN: test -z \"$CARGO_BUILD_BUILD_DIR\"", |_| {});
    let done = run_queued_item(&world, 1).await;
    assert_eq!(done.state, ItemState::Succeeded, "{:?}", done.error);
    assert!(!world.home.join("cargo-intermediates").exists());
    fs::write(
        world.repo.join("Cargo.toml"),
        "[package]\nname = 'demo'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    fs::create_dir(world.repo.join("src")).unwrap();
    fs::write(world.repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::create_dir(world.repo.join(".cargo")).unwrap();
    fs::write(world.repo.join(".cargo/config.toml"), "[build]\nbuild-dir = 'custom-build'\n")
        .unwrap();
    git(&world.repo, &["add", "Cargo.toml", "src/main.rs", ".cargo/config.toml"]);
    git(&world.repo, &["commit", "-qm", "configure Cargo build-dir"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    world.queue("Configured Rust", "RUN: test -z \"$CARGO_BUILD_BUILD_DIR\" && cargo build --offline --quiet && (test -d custom-build/debug || test -d target/debug/deps)", |_| {});
    let done = run_queued_item(&world, 2).await;
    assert_eq!(done.state, ItemState::Succeeded, "{:?}", done.error);
    assert!(!world.home.join("cargo-intermediates").exists());
    // This fixture contains an explicit Cargo config. Do not leave it inside
    // target/tmp, where a later Aeon worker would correctly detect the config.
    fs::remove_dir_all(&world.root).unwrap();
}

#[tokio::test]
async fn a_new_item_on_the_pr_preserves_real_edits_in_a_previously_kept_worktree() {
    let world = World::new("onto-preserves-kept-edits", Delivery::Pr);
    world.queue("Ship initial change", &pr_brief("initial.txt"), |_| {});
    let shipped = run_queued_item(&world, 1).await;
    assert_eq!(shipped.state, ItemState::Succeeded, "{:?}", shipped.error);
    assert_eq!(shipped.pr_url.as_deref(), Some(PR_URL));
    let branch = shipped.branch.as_deref().unwrap();
    let commit = shipped.commit_sha.as_deref().unwrap();
    let path = Path::new(shipped.worktree.as_deref().unwrap());
    // Recreate the worktree already recorded on a shipped item from before the upgrade.
    git(&world.repo, &["worktree", "add", path.to_str().unwrap(), branch]);
    fs::write(world.repo.join(".git/info/exclude"), "local.conf\n").unwrap();
    fs::write(path.join("README.md"), "staged version\n").unwrap();
    git(path, &["add", "README.md"]);
    fs::write(path.join("README.md"), "working copy\n").unwrap();
    fs::write(path.join("draft.txt"), "untracked draft\n").unwrap();
    fs::write(path.join("local.conf"), "private config\n").unwrap();
    let status_args = ["status", "--porcelain", "--ignored", "--untracked-files=all"];
    assert_eq!(git(path, &status_args), "MM README.md\n?? draft.txt\n!! local.conf");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), commit);

    let follow_up = run_follow_up(&world, "#7", &commit_brief("follow-up.txt")).await;
    assert_eq!(git(path, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(path, &status_args), "MM README.md\n?? draft.txt\n!! local.conf");
    assert_eq!(git(path, &["show", ":README.md"]), "staged version");
    assert_eq!(fs::read_to_string(path.join("README.md")).unwrap(), "working copy\n");
    assert_eq!(fs::read_to_string(path.join("draft.txt")).unwrap(), "untracked draft\n");
    assert_eq!(fs::read_to_string(path.join("local.conf")).unwrap(), "private config\n");
    assert_follow_up_shipped(&world, &follow_up, branch, commit, PR_URL);
}

fn select_feature_pr(world: &World) -> String {
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    world.selected_pr("main", false);
    git(&world.remote, &["rev-parse", "refs/heads/feature"])
}

async fn cancel_first_item(world: &World) -> Item {
    queue_on_pr(world, "#12", "Cancel this item", "SLEEP: 60");
    let daemon = world.start().await;
    let store = world.store();
    wait_for("the first worker to start", || store.item(1).unwrap().session).await;
    let (ok, output) = world.aeon(&["cancel", "1"]);
    assert!(ok, "{output}");
    let cancelled = world.wait_item(1, ItemState::Cancelled).await;
    daemon.stop().await.unwrap();

    let path = Path::new(cancelled.worktree.as_deref().unwrap());
    assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
    assert_eq!(git(path, &["status", "--porcelain", "--ignored"]), "");
    cancelled
}

#[tokio::test]
async fn a_clean_cancelled_worktree_does_not_block_a_new_item_on_the_pr() {
    let world = World::new("onto-after-cancelled-item", Delivery::Pr);
    let commit = select_feature_pr(&world);
    let cancelled = cancel_first_item(&world).await;
    assert_eq!(cancelled.start_sha.as_deref(), Some(commit.as_str()));
    let follow_up = run_follow_up(&world, "#12", &commit_brief("follow-up.txt")).await;
    assert_follow_up_shipped(&world, &follow_up, "feature", &commit, SELECTED_PR_URL);
    assert_eq!(world.store().item(1).unwrap().state, ItemState::Cancelled);
}

fn fail_the_resumed_worker(world: &mut World) {
    symlink(&world.tau, world.bin.join("tau-fixture")).unwrap();
    world.tau = world.bin.join("tau-resume");
    fs::write(
        &world.tau,
        r#"#!/bin/sh
set -eu
fixture="$(dirname "$0")/tau-fixture"
if [ "$1" = run ] && [ "$AEON_AGENT" = worker ]; then
    for arg do
        case "$arg" in
            --resume=*)
                {
                    cat
                    printf '\nRUN: { %s; } > "$AEON_HOME/resumed-git-state"\n' \
                        'git symbolic-ref HEAD && git rev-parse HEAD && git ls-files -u && git rev-parse --revs-only MERGE_HEAD'
                    printf 'FAIL: stopped after resume\n'
                } | "$fixture" "$@"
                exit ;;
        esac
    done
fi
exec "$fixture" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&world.tau, fs::Permissions::from_mode(0o700)).unwrap();
}

fn select_conflicting_pr(world: &World) -> (String, String) {
    git(&world.repo, &["switch", "-qc", "merge-side"]);
    fs::write(world.repo.join("README.md"), "merge side\n").unwrap();
    git(&world.repo, &["commit", "-qam", "Edit README on the merge side"]);
    let merge_head = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["switch", "-q", "main"]);
    fs::write(world.repo.join("README.md"), "PR side\n").unwrap();
    git(&world.repo, &["commit", "-qam", "Edit README on the PR side"]);
    let tip = select_feature_pr(world);
    let base = git(&world.repo, &["merge-base", &tip, &merge_head]);
    assert_ne!(base, tip);
    assert_ne!(base, merge_head);
    (tip, merge_head)
}

#[tokio::test]
async fn a_new_item_releases_an_unmerged_worktree_and_retry_restores_it_for_the_worker() {
    let mut world = World::new("onto-after-unresolved-merge", Delivery::Pr);
    let (tip, merge_head) = select_conflicting_pr(&world);
    fail_the_resumed_worker(&mut world);
    queue_on_pr(
        &world,
        "#12",
        "Merge and stop",
        "RUN: git -c rerere.enabled=false merge --no-edit merge-side\nFAIL: unresolved merge",
    );
    let first = run_queued_item(&world, 1).await;
    assert_eq!(first.state, ItemState::Failed);
    assert_eq!(first.error.as_deref(), Some("unresolved merge"));
    let path = Path::new(first.worktree.as_deref().unwrap());
    let stages = git(path, &["ls-files", "-u", "--", "README.md"]);
    assert_eq!(stages.lines().count(), 3, "{stages}");
    assert_eq!(git(path, &["rev-parse", "MERGE_HEAD"]), merge_head);
    assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/feature");

    let review = run_follow_up(
        &world,
        "#12",
        "RUN: git rev-parse HEAD > \"$AEON_HOME/review-head\"\nSAY: reviewed the pull request",
    )
    .await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    assert_eq!(review.start_sha.as_deref(), Some(tip.as_str()));
    assert_eq!(review.commit_sha.as_deref(), Some(tip.as_str()), "the reviewed head is recorded");
    assert_eq!(fs::read_to_string(world.home.join("review-head")).unwrap().trim(), tip);
    assert_eq!(fs::read_to_string(world.home.join("follow-up-status")).unwrap(), "");
    assert_eq!(git(path, &["rev-parse", "--symbolic-full-name", "HEAD"]), "HEAD");
    assert_eq!(git(path, &["ls-files", "-u"]), stages);
    assert_eq!(git(path, &["rev-parse", "MERGE_HEAD"]), merge_head);

    let (ok, output) = world.aeon(&["retry", "1"]);
    assert!(ok, "{output}");
    let retried = run_queued_item(&world, 1).await;
    assert_eq!(retried.state, ItemState::Failed);
    assert_eq!(retried.error.as_deref(), Some("stopped after resume"));
    assert_eq!(retried.session, first.session);
    assert_eq!(retried.worktree, first.worktree);
    assert_eq!(
        fs::read_to_string(world.home.join("resumed-git-state")).unwrap().trim(),
        format!("refs/heads/feature\n{tip}\n{stages}\n{merge_head}")
    );
}

#[tokio::test]
async fn a_clean_succeeded_worktree_with_an_initialized_submodule_allows_a_new_item() {
    let world = World::new("onto-after-initialized-submodule", Delivery::Pr);
    let submodule_tip = git(&world.remote, &["rev-parse", "refs/heads/main"]);
    git(
        &world.repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            world.remote.to_str().unwrap(),
            "dependency",
        ],
    );
    git(&world.repo, &["commit", "-qm", "Add dependency submodule"]);
    let tip = select_feature_pr(&world);
    queue_on_pr(
        &world,
        "#12",
        "Initialize the submodule",
        "RUN: git -c protocol.file.allow=always submodule update --init",
    );
    let first = run_queued_item(&world, 1).await;
    assert_eq!(first.state, ItemState::Succeeded, "{:?}", first.error);
    assert_eq!(first.commit_sha.as_deref(), Some(tip.as_str()));
    let path = Path::new(first.worktree.as_deref().unwrap());
    let dependency = path.join("dependency");
    assert!(dependency.join(".git").is_file());
    assert_eq!(git(path, &["status", "--porcelain", "--ignored", "--ignore-submodules=none"]), "");
    assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
    let removal = Command::new("git")
        .args(["worktree", "remove"])
        .arg(path)
        .current_dir(&world.repo)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&removal.stderr);
    assert!(!removal.status.success(), "native Git removed the initialized submodule");
    assert!(stderr.contains("submodules"), "{stderr}");

    let follow_up = run_follow_up(&world, "#12", &commit_brief("follow-up.txt")).await;
    assert_follow_up_shipped(&world, &follow_up, "feature", &tip, SELECTED_PR_URL);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&dependency, &["rev-parse", "HEAD"]), submodule_tip);
}

#[tokio::test]
async fn an_ordinary_retry_reclaims_the_failed_items_worktree_and_session() {
    let mut world = World::new("retry-parked-dirty-item", Delivery::Pr);
    let commit = select_feature_pr(&world);
    fail_the_resumed_worker(&mut world);
    let brief = "RUN: echo staged > README.md && git add README.md && echo unstaged > README.md\n\
                 FAIL: first attempt stopped";
    queue_on_pr(&world, "#12", "Make edits and stop", brief);
    let first = run_queued_item(&world, 1).await;
    assert_eq!(first.state, ItemState::Failed);
    assert_eq!(first.error.as_deref(), Some("first attempt stopped"));
    let session = first.session.as_deref().unwrap();
    let path = Path::new(first.worktree.as_deref().unwrap());
    assert_eq!(git(path, &["status", "--porcelain"]), "MM README.md");

    fs::write(world.repo.join(".git/info/exclude"), "/target/\n").unwrap();
    fs::create_dir_all(path.join("target/nested/assets")).unwrap();
    fs::write(path.join("target/CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n")
        .unwrap();
    fs::write(path.join("target/nested/assets/report"), "keep").unwrap();
    fs::create_dir(path.join("target/bare.git")).unwrap();
    git(&path.join("target/bare.git"), &["init", "--bare", "-q"]);
    rusqlite::Connection::open(world.home.join("aeon.db"))
        .unwrap()
        .execute("UPDATE items SET finished_at = finished_at - 172800 WHERE id = 1", [])
        .unwrap();
    queue_on_pr(
        &world,
        "#12",
        "Follow up",
        "RUN: git status --porcelain --ignored --untracked-files=all -- . ':!/.aeon' > \"$AEON_HOME/follow-up-status\"\nSAY: reviewed the pull request",
    );
    let dependent =
        world.queue("Waiting dependent", "SAY: waiting", |new| new.depends_on = vec![1]);
    let stacked = world.queue("Waiting stack", "SAY: waiting", |new| new.stack_on = Some(1));
    let review = run_queued_item(&world, 2).await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    assert_eq!(review.start_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(review.commit_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(fs::read_to_string(world.home.join("follow-up-status")).unwrap(), "");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(path, &["status", "--porcelain"]), "MM README.md");
    assert_eq!(fs::read_to_string(path.join("target/nested/assets/report")).unwrap(), "keep");
    assert!(path.join("target/bare.git/HEAD").is_file());

    let moved = world.home.join("retained-target");
    fs::rename(path.join("target"), &moved).unwrap();
    symlink(&moved, path.join("target")).unwrap();
    let (ok, output) = world.aeon(&["retry", "1"]);
    assert!(ok, "{output}");
    let retried = run_queued_item(&world, 1).await;
    assert_eq!(retried.error.as_deref(), Some("stopped after resume"));
    assert_eq!(retried.state, ItemState::Failed);
    assert_eq!((retried.attempt, retried.session.as_deref()), (2, Some(session)));
    assert_eq!(retried.worktree, first.worktree);
    assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
    assert_eq!(git(path, &["show", ":README.md"]), "staged");
    assert_eq!(fs::read_to_string(path.join("README.md")).unwrap(), "unstaged\n");
    assert_eq!(fs::read_to_string(path.join("target/nested/assets/report")).unwrap(), "keep");
    assert!(path.join("target/bare.git/HEAD").is_file());
    assert_eq!(fs::read_link(path.join("target")).unwrap(), moved);
    assert!(world.store().item(dependent.id).unwrap().state.is_open());
    assert!(world.store().item(stacked.id).unwrap().state.is_open());
    assert_eq!(git(&world.remote, &["rev-parse", "refs/heads/feature"]), commit);
}

#[tokio::test]
async fn a_locked_aeon_worktree_keeps_its_branch() {
    let world = World::new("onto-locked-worktree", Delivery::Pr);
    let commit = select_feature_pr(&world);
    let cancelled = cancel_first_item(&world).await;
    let path = cancelled.worktree.as_deref().unwrap();
    git(&world.repo, &["worktree", "lock", "--reason", "keep this checkout", path]);
    let follow_up = run_follow_up(&world, "#12", &commit_brief("follow-up.txt")).await;
    assert_eq!(follow_up.state, ItemState::Failed);
    assert!(follow_up.session.is_none(), "the follow-up should fail before starting its worker");
    assert_eq!(git(Path::new(path), &["symbolic-ref", "HEAD"]), "refs/heads/feature");
    assert!(
        git(&world.repo, &["worktree", "list", "--porcelain"])
            .contains("locked keep this checkout")
    );
    assert_eq!(git(&world.remote, &["rev-parse", "refs/heads/feature"]), commit);
}

#[tokio::test]
async fn a_manually_created_worktree_keeps_its_branch_and_edits() {
    let world = World::new("onto-manual-worktree", Delivery::Pr);
    let commit = select_feature_pr(&world);
    let path = world.root.join("manual-worktree");
    git(
        &world.repo,
        &["worktree", "add", "-b", "feature", path.to_str().unwrap(), "origin/feature"],
    );
    fs::write(path.join("draft.txt"), "local notes\n").unwrap();
    queue_on_pr(&world, "#12", "Work on feature", &commit_brief("follow-up.txt"));
    let follow_up = run_queued_item(&world, 1).await;
    assert_eq!(follow_up.state, ItemState::Failed);
    assert!(follow_up.session.is_none(), "the follow-up should fail before starting its worker");
    assert_eq!(git(&path, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
    assert_eq!(fs::read_to_string(path.join("draft.txt")).unwrap(), "local notes\n");
    assert_eq!(git(&world.remote, &["rev-parse", "refs/heads/feature"]), commit);
}

#[tokio::test]
async fn a_deleted_aeon_worktree_does_not_block_a_new_item_on_the_pr() {
    let world = World::new("onto-after-deleted-worktree", Delivery::Pr);
    let commit = select_feature_pr(&world);
    let cancelled = cancel_first_item(&world).await;
    let manual = world.root.join("deleted-manual-worktree");
    git(&world.repo, &["worktree", "add", "-q", "-b", "manual", manual.to_str().unwrap()]);
    fs::remove_dir_all(&manual).unwrap();
    fs::remove_dir_all(cancelled.worktree.as_deref().unwrap()).unwrap();
    let listed = git(&world.repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("prunable").count(), 2, "{listed}");

    let follow_up = run_follow_up(&world, "#12", &commit_brief("follow-up.txt")).await;
    assert_follow_up_shipped(&world, &follow_up, "feature", &commit, SELECTED_PR_URL);
    let listed = git(&world.repo, &["worktree", "list", "--porcelain"]);
    assert!(listed.contains("branch refs/heads/manual"), "{listed}");
    assert!(!listed.contains(cancelled.worktree.as_deref().unwrap()), "{listed}");
}
