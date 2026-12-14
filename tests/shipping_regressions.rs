mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use agora::diff::item_diff;
use agora::items::Outcome;
use agora::model::{Delivery, Item, ItemState};
use agora::shell::Shell;
use agora::ship;
use serde_json::{Value, json};

use common::{PR_URL, World, git};

const BRANCH: &str = "delivery/feature";
const BASE: &str = "release";
const SAME_REPO_URL: &str = "https://example.test/owner/demo/pull/8";
const FOREIGN_PR_URL: &str = "https://example.test/owner/demo/pull/9";
const ASKED: &str = "Please merge item #1";

fn work(world: &World, base: &str) -> Item {
    let start = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["checkout", "-q", "-b", BRANCH]);
    let item = world.queue("Deliver a change", "Make a change and ship it", |_| {});
    let store = world.store();
    store.set_workspace(item.id, BRANCH, base, &start, world.repo.to_str().unwrap()).unwrap();
    let item = store.item(item.id).unwrap();
    assert_eq!(item.start_sha.as_deref(), Some(start.as_str()));
    assert_eq!(item.branch.as_deref(), Some(BRANCH));
    item
}

fn commit(world: &World) -> String {
    git(&world.repo, &["commit", "--allow-empty", "-q", "-m", "make a change"]);
    git(&world.repo, &["rev-parse", "HEAD"])
}

async fn deliver(world: &World, item: &Item) -> anyhow::Result<ship::Shipped> {
    let repo = world.store().repo("demo").unwrap();
    let shell = Shell::with_path_prefix(std::slice::from_ref(&world.bin)).unwrap();
    ship::ship(&world.store(), &shell, &repo, item, "").await
}

#[tokio::test]
async fn push_merge_leaves_ahead_local_base_commits_unpublished() {
    let world = World::new("push-merge-ahead", Delivery::Push);
    let item = work(&world, "main");
    let shipped = commit(&world);
    git(&world.repo, &["push", "origin", BRANCH]);
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome { commit_sha: Some(shipped.clone()), ..Outcome::default() };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();

    git(&world.repo, &["checkout", "main"]);
    git(&world.repo, &["merge", "--ff-only", &shipped]);
    let extra = commit(&world);
    assert_ne!(extra, shipped);
    store.post_chat("operator", ASKED, true).unwrap();

    merge(&world, &item).await.unwrap();
    assert_eq!(git(&world.repo, &["rev-parse", "refs/heads/main"]), extra);
    assert_eq!(git(&world.remote, &["rev-parse", "refs/heads/main"]), shipped);
    assert!(store.item(item.id).unwrap().merged_at.is_some());
}

#[tokio::test]
async fn local_merge_checks_branches_even_when_tags_share_their_names() {
    let world = World::new("local-merge-ambiguous-refs", Delivery::Local);
    let item = work(&world, "main");
    let shipped = commit(&world);
    git(&world.repo, &["tag", BRANCH, &shipped]);
    let advanced = commit(&world);
    assert_ne!(advanced, shipped);
    git(&world.repo, &["checkout", "main"]);
    let base = git(&world.repo, &["rev-parse", "HEAD"]);
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome { commit_sha: Some(shipped.clone()), ..Outcome::default() };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
    store.post_chat("operator", ASKED, true).unwrap();

    let error = merge(&world, &item).await.unwrap_err();
    assert!(error.to_string().contains("moved since"), "{error:#}");
    assert_eq!(git(&world.repo, &["rev-parse", "HEAD"]), base);
    assert!(store.item(item.id).unwrap().merged_at.is_none());

    git(&world.repo, &["branch", "-f", BRANCH, &shipped]);
    git(&world.repo, &["tag", "main", &base]);
    merge(&world, &item).await.unwrap();
    assert_eq!(git(&world.repo, &["rev-parse", "HEAD"]), shipped);
    assert!(store.item(item.id).unwrap().merged_at.is_some());
}

#[tokio::test]
async fn identity_walk_uses_push_destination_and_fresh_refs() {
    let world = World::new("identity-push-url", Delivery::Push);
    let push_repo = world.root.join("push.git");
    let push_url = push_repo.to_str().unwrap();
    git(&world.root, &["clone", "-q", "--bare", "remote.git", push_url]);
    let item = work(&world, "main");
    git(
        &world.repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "foreign work",
            "--author=Foreign <foreign@example.test>",
        ],
    );
    let foreign = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["push", "origin", "HEAD:refs/heads/upstream-work"]);
    assert_eq!(git(&world.repo, &["rev-parse", "origin/upstream-work"]), foreign);
    let head = commit(&world);
    git(&world.repo, &["remote", "set-url", "--push", "origin", push_url]);

    let error = deliver(&world, &item).await.expect_err("only the fetch remote has foreign work");
    assert!(error.to_string().contains("identity refusal"), "{error:#}");
    assert!(git(&push_repo, &["branch", "--list", BRANCH]).is_empty());

    git(&world.repo, &["push", push_url, &format!("{foreign}:refs/heads/shared")]);
    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    assert_eq!(git(&push_repo, &["rev-parse", BRANCH]), head);

    git(&push_repo, &["branch", "-D", BRANCH, "shared"]);
    let error = deliver(&world, &item).await.expect_err("the push remote no longer has it");
    assert!(error.to_string().contains("identity refusal"), "{error:#}");

    let missing_repo = world.root.join("missing.git");
    git(&world.repo, &["remote", "set-url", "--push", "origin", missing_repo.to_str().unwrap()]);
    let error = deliver(&world, &item).await.expect_err("the push destination cannot be verified");
    assert!(
        error.to_string().contains("could not verify the origin push destination"),
        "{error:#}"
    );
}

#[tokio::test]
async fn identity_walk_accepts_published_history_when_the_remote_tip_advances() {
    let world = World::new("identity-advanced-remote", Delivery::Push);
    let upstream = world.root.join("upstream");
    git(&world.root, &["clone", "-q", "remote.git", "upstream"]);
    git(&upstream, &["config", "user.name", "Upstream Contributor"]);
    git(&upstream, &["config", "user.email", "upstream@example.test"]);
    git(&upstream, &["commit", "--allow-empty", "-qm", "published upstream history"]);
    let start = git(&upstream, &["rev-parse", "HEAD"]);
    git(&upstream, &["push", "origin", "main"]);
    git(&world.repo, &["pull", "--ff-only", "origin", "main"]);
    assert_eq!(git(&world.repo, &["rev-parse", "refs/remotes/origin/main"]), start);

    let item = work(&world, "main");
    let head = commit(&world);
    git(&upstream, &["commit", "--allow-empty", "-qm", "advance main during the item"]);
    let advanced = git(&upstream, &["rev-parse", "HEAD"]);
    git(&upstream, &["push", "origin", "main"]);
    let local_tip =
        Shell::default().ask("git", &world.repo, &["cat-file", "-e", &advanced]).await.unwrap();
    assert!(local_tip.is_none(), "the worktree should not have the new main tip");

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", BRANCH]), head);
    assert_eq!(git(&world.repo, &["rev-parse", "refs/remotes/origin/main"]), start);
}

#[tokio::test]
async fn agora_commits_untracked_work_once_and_honors_git_ignore() {
    let world = World::new("shipping-untracked-only", Delivery::Local);
    let exclude = world.repo.join(".git/info/exclude");
    fs::write(exclude, "ignored.txt\n").unwrap();
    let item = work(&world, "main");
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(world.repo.join("untracked.txt"), "keep me").unwrap();
    fs::write(world.repo.join("ignored.txt"), "ignore me").unwrap();
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "");

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.uncommitted, 0);
    assert_eq!(git(&world.repo, &["show", "HEAD:untracked.txt"]), "keep me");
    assert_eq!(git(&world.repo, &["ls-files", "ignored.txt"]), "");
    let parent = git(&world.repo, &["rev-parse", "HEAD^"]);
    assert_eq!(item.start_sha.as_deref(), Some(parent.as_str()));
    assert_eq!(deliver(&world, &item).await.unwrap(), shipped, "delivery may restart");
}

#[tokio::test]
async fn agora_commits_the_staged_version_and_preserves_other_edits() {
    let world = World::new("shipping-staged-version", Delivery::Local);
    let item = work(&world, "main");
    let staged = world.repo.join("staged.txt");
    fs::write(&staged, "staged version").unwrap();
    git(&world.repo, &["add", "staged.txt"]);
    fs::remove_file(staged).unwrap();
    fs::write(world.repo.join("untracked.txt"), "leave me").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(git(&world.repo, &["show", "HEAD:staged.txt"]), "staged version");
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "D staged.txt\n?? untracked.txt");
    assert_eq!(shipped.uncommitted, 2);
}

#[tokio::test]
async fn a_hidden_staged_gitlink_keeps_other_edits_out_of_the_commit() {
    let world = World::new("shipping-staged-gitlink", Delivery::Local);
    let item = work(&world, "main");
    let link = format!("160000,{},module", item.start_sha.as_deref().unwrap());
    fs::create_dir(world.repo.join("module")).unwrap();
    git(&world.repo, &["update-index", "--add", "--cacheinfo", &link]);
    git(&world.repo, &["config", "diff.ignoreSubmodules", "all"]);
    fs::write(world.repo.join("untracked.txt"), "leave me").unwrap();
    assert!(git(&world.repo, &["diff", "--cached", "--raw"]).is_empty());
    assert!(
        git(&world.repo, &["diff", "--cached", "--raw", "--ignore-submodules=none"])
            .ends_with("module")
    );

    let shipped = deliver(&world, &item).await.unwrap();
    assert!(git(&world.repo, &["ls-tree", "HEAD", "module"]).starts_with("160000 commit "));
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "?? untracked.txt");
    assert_eq!(shipped.uncommitted, 1);
}

#[tokio::test]
async fn a_truncated_tracked_diff_skips_untracked_git_commands() {
    let world = World::new("diff-tracked-cap", Delivery::Local);
    let item = work(&world, "main");
    world.store().cancel_item(item.id).unwrap();
    let readme = "changed line\n".repeat(50_000);
    assert!(readme.len() > 512 * 1024);
    fs::write(world.repo.join("README.md"), readme).unwrap();
    fs::write(world.repo.join("untracked.txt"), "untracked contents").unwrap();
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
if [ "$1" = --no-optional-locks ] && [ "${2:-}" = ls-files ]; then
    echo 'unexpected untracked-file scan' >&2
    exit 1
fi
PATH=${PATH#*:} exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

    let daemon = world.start().await;
    let diff = item_diff(&daemon.ctx, item.id).await;
    daemon.stop().await.unwrap();
    let diff = diff.unwrap();
    assert!(diff.truncated);
    assert!(diff.diff.starts_with("diff --git a/README.md b/README.md\n"));
    assert!(diff.diff.ends_with("+changed line\n"));
    assert!(diff.diff.len() <= 512 * 1024);
}

#[tokio::test]
async fn a_new_files_mode_matches_git_when_only_the_group_can_execute_it() {
    let world = World::new("diff-group-executable", Delivery::Local);
    let item = work(&world, "main");
    world.store().cancel_item(item.id).unwrap();
    let script = world.repo.join("run");
    fs::write(&script, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o654)).unwrap();
    git(&world.repo, &["add", "run"]);
    let staged = git(&world.repo, &["diff", "--cached", "--summary"]);
    assert_eq!(staged, "create mode 100644 run");
    git(&world.repo, &["reset", "-q", "HEAD", "--", "run"]);

    let daemon = world.start().await;
    let diff = item_diff(&daemon.ctx, item.id).await;
    daemon.stop().await.unwrap();
    let diff = diff.unwrap();
    assert!(!diff.truncated);
    assert!(diff.diff.contains("\nnew file mode 100644\n"), "{}", diff.diff);
}

#[tokio::test]
async fn agora_refuses_an_unrelated_clone_at_the_saved_worktree_path() {
    let world = World::new("shipping-replaced-worktree", Delivery::Push);
    let mut item = work(&world, "main");
    git(&world.root, &["clone", "-q", "remote.git", "replacement"]);
    let replacement = world.root.join("replacement");
    for key in ["user.name", "user.email"] {
        git(&replacement, &["config", key, &git(&world.repo, &["config", key])]);
    }
    git(&replacement, &["checkout", "-qb", BRANCH]);
    fs::write(replacement.join("work.txt"), "keep me").unwrap();
    item.worktree = Some(replacement.to_str().unwrap().into());

    let error = deliver(&world, &item).await.unwrap_err();
    assert!(
        error.to_string().contains("does not belong to the registered repository"),
        "{error:#}"
    );
    let head = git(&replacement, &["rev-parse", "HEAD"]);
    assert_eq!(item.start_sha.as_deref(), Some(head.as_str()));
    assert_eq!(git(&replacement, &["status", "--porcelain"]), "?? work.txt");
    assert!(git(&world.remote, &["branch", "--list", BRANCH]).is_empty());
}

#[tokio::test]
async fn switching_to_the_base_cannot_redirect_agoras_commit() {
    let world = World::new("shipping-switched-branch", Delivery::Local);
    let item = work(&world, "main");
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
export PATH=${PATH#*:}
if [ "$1" = update-ref ]; then
    git checkout -q main
fi
exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(world.repo.join("work.txt"), "keep me").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(git(&world.repo, &["branch", "--show-current"]), "main");
    assert_eq!(item.start_sha.unwrap(), git(&world.repo, &["rev-parse", "main"]));
    assert_eq!(shipped.commit.unwrap(), git(&world.repo, &["rev-parse", BRANCH]));
    assert_eq!(git(&world.repo, &["show", &format!("{BRANCH}:work.txt")]), "keep me");
}

#[tokio::test]
async fn recovery_waits_for_commit_publication_before_reading_status() {
    let world = World::new("shipping-recovery-lock", Delivery::Push);
    let item = work(&world, "main");
    fs::write(world.repo.join("work.txt"), "pending delivery").unwrap();
    git(&world.repo, &["add", "work.txt"]);
    let tree = git(&world.repo, &["write-tree"]);
    let start = item.start_sha.as_deref().unwrap();
    let pending = git(&world.repo, &["commit-tree", &tree, "-p", start, "-m", "pending delivery"]);
    let lock = fs::File::create(world.repo.join(".git/agora-delivery.lock")).unwrap();
    lock.lock().unwrap();

    let wrapper = world.bin.join("git");
    let read_status = world.root.join("status-was-read");
    let text = format!(
        "#!/bin/sh\nif [ \"$1\" = status ]; then touch '{}'; fi\nPATH=${{PATH#*:}} exec git \"$@\"\n",
        read_status.display()
    );
    fs::write(&wrapper, text).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let mut delivery = Box::pin(deliver(&world, &item));
    assert!(tokio::time::timeout(Duration::from_millis(300), &mut delivery).await.is_err());
    assert!(!read_status.exists(), "recovery must read status while holding the delivery lock");
    git(&world.repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &pending, start]);
    drop(lock);

    let shipped = tokio::time::timeout(Duration::from_secs(3), delivery).await.unwrap().unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(pending.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", BRANCH]), pending);
}

#[tokio::test]
async fn agora_leaves_edits_when_detaching_would_skip_branch_hooks() {
    let world = World::new("shipping-branch-hooks", Delivery::Push);
    let item = work(&world, "main");
    let hooks = world.root.join("branch-hooks");
    fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let config = world.root.join("branch.config");
    git(
        &world.repo,
        &["config", "--file", config.to_str().unwrap(), "core.hooksPath", hooks.to_str().unwrap()],
    );
    git(
        &world.repo,
        &["config", &format!("includeIf.onbranch:{BRANCH}.path"), config.to_str().unwrap()],
    );
    assert_eq!(git(&world.repo, &["rev-parse", "--git-path", "hooks"]), hooks.to_str().unwrap());
    fs::write(world.repo.join("work.txt"), "keep me").unwrap();

    let error = deliver(&world, &item).await.unwrap_err();
    assert!(error.to_string().contains("configuration or hooks differ"), "{error:#}");
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "?? work.txt");
    assert!(git(&world.remote, &["branch", "--list", BRANCH]).is_empty());
}

#[tokio::test]
async fn a_failed_commit_hook_preserves_the_work_and_prevents_push() {
    let world = World::new("shipping-commit-hook", Delivery::Push);
    let item = work(&world, "main");
    let hooks = world.repo.join(".git/hooks");
    git(&world.repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let hook = hooks.join("pre-commit");
    fs::write(&hook, "#!/bin/sh\necho 'fixture hook refused the commit' >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(world.repo.join("work.txt"), "keep me").unwrap();

    let error = deliver(&world, &item).await.unwrap_err();
    assert!(format!("{error:#}").contains("fixture hook refused the commit"), "{error:#}");
    assert_eq!(fs::read_to_string(world.repo.join("work.txt")).unwrap(), "keep me");
    let head = git(&world.repo, &["rev-parse", "HEAD"]);
    assert_eq!(item.start_sha.as_deref(), Some(head.as_str()));
    assert!(git(&world.remote, &["branch", "--list", BRANCH]).is_empty());
}

#[tokio::test]
async fn agora_leaves_a_merge_in_progress_for_the_worker_to_resolve() {
    let world = World::new("shipping-in-progress", Delivery::Local);
    git(&world.repo, &["checkout", "-qb", "other"]);
    fs::write(world.repo.join("other.txt"), "other branch").unwrap();
    git(&world.repo, &["add", "other.txt"]);
    git(&world.repo, &["commit", "-qm", "add a file on another branch"]);
    git(&world.repo, &["checkout", "-q", "main"]);
    let item = work(&world, "main");
    git(&world.repo, &["merge", "--no-ff", "--no-commit", "other"]);
    fs::write(world.repo.join("worker.txt"), "keep me").unwrap();

    let error = deliver(&world, &item).await.unwrap_err();
    assert!(error.to_string().contains("Git operation in progress (MERGE_HEAD)"), "{error:#}");
    assert_eq!(
        git(&world.repo, &["rev-parse", "MERGE_HEAD"]),
        git(&world.repo, &["rev-parse", "other"])
    );
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "A  other.txt\n?? worker.txt");
}

#[tokio::test]
async fn untracked_file_is_reported_alongside_a_shipped_commit() {
    let world = World::new("shipping-untracked-and-commit", Delivery::Local);
    let item = work(&world, "main");
    let head = commit(&world);
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(world.repo.join("untracked.txt"), "keep me").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    assert_eq!(shipped.uncommitted, 1, "the worker uses this count to keep the worktree");
}

async fn pr_delivery(test: &str, legacy_url: &str, list: Value, expected_url: &str) {
    let world = World::new(test, Delivery::Pr);
    let item = work(&world, BASE);
    let head = commit(&world);
    git(&world.repo, &["remote", "add", "upstream", "git@example.test:parent/demo.git"]);
    fs::write(world.root.join("gh-legacy-url"), legacy_url).unwrap();
    fs::write(world.root.join("gh-list.json"), list.to_string()).unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    assert_eq!(shipped.pr_url.as_deref(), Some(expected_url));
    let gh = world.gh_log();
    let list = gh.lines().find(|line| line.starts_with("pr list ")).expect("scoped PR lookup");
    let origin = world.remote.display();
    for flag in [
        "--state open",
        &format!("--base {BASE}"),
        &format!("--head {BRANCH}"),
        &format!("--repo {origin}"),
    ] {
        assert!(list.contains(flag), "{list} is missing {flag}");
    }
    let create = gh.lines().find(|line| line.starts_with("pr create "));
    assert_eq!(create.is_some(), expected_url == PR_URL, "{gh}");
    if let Some(create) = create {
        assert!(create.contains(&format!("--repo {origin}")), "{create}");
        assert!(create.contains(&format!("--base {BASE}")), "{create}");
    }
}

fn candidate(url: &str, state: &str, base: &str, head: &str, fork: bool) -> Value {
    json!({
        "url": url, "state": state, "baseRefName": base, "headRefName": head,
        "isCrossRepository": fork,
    })
}

#[tokio::test]
async fn a_closed_pr_is_not_reused() {
    let closed = candidate(FOREIGN_PR_URL, "CLOSED", BASE, BRANCH, false);
    pr_delivery("shipping-closed-pr", FOREIGN_PR_URL, json!([closed]), PR_URL).await;
}

#[tokio::test]
async fn a_merged_pr_is_not_reused() {
    let merged = candidate(FOREIGN_PR_URL, "MERGED", BASE, BRANCH, false);
    pr_delivery("shipping-merged-pr", FOREIGN_PR_URL, json!([merged]), PR_URL).await;
}

#[tokio::test]
async fn an_open_pr_for_another_base_is_not_reused() {
    let wrong_base = candidate(FOREIGN_PR_URL, "OPEN", "main", BRANCH, false);
    pr_delivery("shipping-wrong-base", FOREIGN_PR_URL, json!([wrong_base]), PR_URL).await;
}

#[tokio::test]
async fn an_open_pr_from_a_fork_is_not_reused() {
    let fork = candidate(FOREIGN_PR_URL, "OPEN", BASE, BRANCH, true);
    pr_delivery("shipping-fork-pr", FOREIGN_PR_URL, json!([fork]), PR_URL).await;
}

#[tokio::test]
async fn the_open_pr_from_origin_is_reused() {
    let candidates = json!([
        candidate(FOREIGN_PR_URL, "OPEN", BASE, "unrelated-feature", false),
        candidate(FOREIGN_PR_URL, "OPEN", BASE, BRANCH, true),
        candidate(SAME_REPO_URL, "OPEN", BASE, BRANCH, false),
    ]);
    pr_delivery("shipping-reuse-pr", FOREIGN_PR_URL, candidates, SAME_REPO_URL).await;
}

#[tokio::test]
async fn an_ssh_alias_is_resolved_for_pr_lookup_and_creation() {
    let world = World::new("shipping-ssh-alias", Delivery::Pr);
    let item = work(&world, BASE);
    let head = commit(&world);
    let remote = "git@github-work:owner/demo.git";
    let ssh = world.bin.join("ssh");
    fs::write(
        &ssh,
        format!(
            r#"#!/bin/sh
set -eu
case "$1" in
    -G)
        [ "$*" = '-G -- git@github-work' ]
        echo 'hostname github.com' ;;
    *git-upload-pack*)
        exec git-upload-pack '{}'
        ;;
    *)
        exec git-receive-pack '{}'
        ;;
esac
"#,
            world.remote.display(),
            world.remote.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    git(&world.repo, &["config", "ssh.variant", "simple"]);
    git(&world.repo, &["remote", "set-url", "--push", "origin", remote]);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", BRANCH]), head);
    assert_eq!(shipped.pr_url.as_deref(), Some(PR_URL));
    let gh = world.gh_log();
    for command in ["pr list ", "pr create "] {
        let line = gh.lines().find(|line| line.starts_with(command)).unwrap();
        let repo = line.split_once("--repo ").and_then(|(_, args)| args.split_whitespace().next());
        assert_eq!(repo, Some("github.com/owner/demo"), "{line}");
    }
}

fn merge_setup(world: &World, state: &str, wrong_head: bool) -> (Item, String) {
    let item = work(world, BASE);
    let head = commit(world);
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome {
        commit_sha: Some(head.clone()),
        pr_url: Some(PR_URL.into()),
        ..Outcome::default()
    };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
    assert_eq!(item.commit_sha.as_deref(), Some(head.as_str()));
    store.post_chat("operator", ASKED, true).unwrap();
    let pr_head = if wrong_head { item.start_sha.as_deref().unwrap() } else { &head };
    let status = json!({"state": state, "headRefOid": pr_head, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    (item, head)
}

async fn merge(world: &World, item: &Item) -> anyhow::Result<String> {
    let shell = Shell::with_path_prefix(std::slice::from_ref(&world.bin)).unwrap();
    ship::merge(&world.store(), &shell, item.id, ASKED).await
}

async fn merge_refused(test: &str, state: &str, wrong_head: bool, reason: &str) {
    let world = World::new(test, Delivery::Pr);
    let (item, _) = merge_setup(&world, state, wrong_head);

    let err = merge(&world, &item).await.expect_err("merge should be refused");
    assert!(err.to_string().contains(reason), "{err:#}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn a_closed_pr_is_refused_even_with_the_shipped_head() {
    merge_refused("merge-closed-unchanged", "CLOSED", false, "CLOSED").await;
}

#[tokio::test]
async fn an_open_pr_with_a_different_head_is_refused_before_merge() {
    merge_refused("merge-open-stale", "OPEN", true, "moved since").await;
}

#[tokio::test]
async fn an_already_merged_pr_with_a_different_head_is_refused() {
    merge_refused("merge-merged-stale", "MERGED", true, "moved since").await;
}

async fn retargeted_merge_is_refused(state: &str) {
    let world = World::new(&format!("merge-retargeted-{state}"), Delivery::Pr);
    let (item, head) = merge_setup(&world, state, false);
    let status = json!({"state": state, "headRefOid": head, "baseRefName": "maintenance"});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();

    let err = merge(&world, &item).await.expect_err("merge into maintenance must be refused");
    let message = err.to_string();
    assert!(message.contains("maintenance") && message.contains(BASE), "{message}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn an_open_pr_with_a_different_base_is_refused_before_merge() {
    retargeted_merge_is_refused("OPEN").await;
}

#[tokio::test]
async fn an_already_merged_pr_with_a_different_base_is_refused() {
    retargeted_merge_is_refused("MERGED").await;
}

#[tokio::test]
async fn a_changed_base_after_gh_merge_is_not_recorded() {
    let world = World::new("merge-retargeted-during-merge", Delivery::Pr);
    let (item, head) = merge_setup(&world, "OPEN", false);
    let status = json!({"state": "MERGED", "headRefOid": head, "baseRefName": "maintenance"});
    fs::write(world.root.join("gh-after-merge.json"), status.to_string()).unwrap();

    let err = merge(&world, &item).await.expect_err("the merge landed on maintenance");
    let message = err.to_string();
    assert!(message.contains("maintenance") && message.contains(BASE), "{message}");
    assert!(world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn an_already_merged_pr_at_the_shipped_head_is_recorded_without_gh_merge() {
    let world = World::new("merge-merged-unchanged", Delivery::Pr);
    let (item, _) = merge_setup(&world, "MERGED", false);

    assert_eq!(merge(&world, &item).await.unwrap(), format!("merged {PR_URL}"));
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(item.id).unwrap().merged_at.is_some());
}

#[tokio::test]
async fn changing_delivery_cannot_bypass_a_shipped_pull_requests_merge_guard() {
    let world = World::new("merge-delivery-changed", Delivery::Pr);
    let (item, _) = merge_setup(&world, "CLOSED", false);
    let store = world.store();
    let mut repo = store.repo("demo").unwrap();
    repo.delivery = Delivery::Local;
    store.add_repo(&repo).unwrap();

    let err = merge(&world, &item).await.expect_err("the shipped PR is closed");
    assert!(err.to_string().contains("CLOSED"), "{err:#}");
    assert!(store.item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn a_queued_merge_is_not_recorded_until_confirmed() {
    let world = World::new("merge-queued-pr", Delivery::Pr);
    let (item, head) = merge_setup(&world, "OPEN", false);
    let status = json!({"state": "OPEN", "headRefOid": head, "baseRefName": BASE});
    fs::write(world.root.join("gh-after-merge.json"), status.to_string()).unwrap();

    let err = merge(&world, &item).await.expect_err("a queued merge is still open");
    assert!(err.to_string().contains("still OPEN"), "{err:#}");
    assert!(world.gh_log().contains(&format!("--match-head-commit {head}")));
    assert!(world.store().item(item.id).unwrap().merged_at.is_none());

    let status = json!({"state": "MERGED", "headRefOid": head, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    assert_eq!(merge(&world, &item).await.unwrap(), format!("merged {PR_URL}"));
    assert_eq!(world.gh_log().matches("pr merge ").count(), 1);
    assert!(world.store().item(item.id).unwrap().merged_at.is_some());
}

#[tokio::test]
async fn local_merge_does_not_overwrite_ignored_files_in_the_operator_checkout() {
    let world = World::new("merge-ignored", Delivery::Local);
    let item = work(&world, "main");
    let config = world.repo.join("local.conf");
    fs::write(&config, "new version").unwrap();
    git(&world.repo, &["add", "local.conf"]);
    let shipped = commit(&world);
    git(&world.repo, &["switch", "main"]);
    fs::write(world.repo.join(".git/info/exclude"), "local.conf\n").unwrap();
    fs::write(&config, "operator version").unwrap();
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome { commit_sha: Some(shipped), ..Outcome::default() };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
    store.post_chat("operator", ASKED, true).unwrap();

    let result = merge(&world, &item).await;
    assert_eq!(fs::read_to_string(config).unwrap(), "operator version");
    assert!(result.is_err());
    assert_eq!(git(&world.repo, &["rev-parse", "HEAD"]), item.start_sha.unwrap());
    assert!(store.item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn a_report_only_delivery_checks_the_branch_before_cleanup() {
    let world = World::new("report-on-unrelated", Delivery::Local);
    let item = work(&world, "main");
    git(&world.repo, &["switch", "-qc", "unrelated"]);
    let error = deliver(&world, &item).await.unwrap_err();
    assert!(error.to_string().contains("unrelated"), "{error:#}");
    assert_eq!(git(&world.repo, &["branch", "--show-current"]), "unrelated");
}

#[tokio::test]
async fn changing_the_registered_base_cannot_redirect_a_local_merge() {
    let world = World::new("merge-retarget", Delivery::Local);
    let item = work(&world, "main");
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome { commit_sha: Some(commit(&world)), ..Outcome::default() };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
    git(&world.repo, &["switch", "-qc", "release", "main"]);
    let mut repo = store.repo("demo").unwrap();
    repo.base = "release".into();
    store.add_repo(&repo).unwrap();
    store.post_chat("operator", ASKED, true).unwrap();

    let result = merge(&world, &item).await;
    assert_eq!(git(&world.repo, &["rev-parse", "release"]), item.start_sha.unwrap());
    assert!(result.unwrap_err().to_string().contains("base"));
    assert!(store.item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn implicit_staging_preserves_tracked_outputs_and_git_path_semantics() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let world = World::new("shipping-tracked-build", Delivery::Local);
    let dir = &world.repo;
    fs::create_dir(dir.join("dist")).unwrap();
    fs::create_dir(dir.join("source")).unwrap();
    fs::write(dir.join("dist/tracked.pyc"), "old").unwrap();
    fs::write(dir.join("dist/removed.pyc"), "old").unwrap();
    fs::write(dir.join("source/code"), "code").unwrap();
    fs::write(dir.join("dist/entry"), "old").unwrap();
    git(dir, &["add", "-f", "dist", "source"]);
    git(dir, &["commit", "-qm", "track distribution"]);
    let item = work(&world, "main");

    fs::write(dir.join("dist/tracked.pyc"), "new").unwrap();
    fs::remove_file(dir.join("dist/removed.pyc")).unwrap();
    fs::write(dir.join("dist/untracked.pyc"), "generated").unwrap();
    fs::remove_file(dir.join("dist/entry")).unwrap();
    fs::create_dir(dir.join("dist/entry")).unwrap();
    fs::write(dir.join("dist/entry/new"), "replacement").unwrap();
    fs::rename(dir.join("source"), dir.join("saved")).unwrap();
    symlink("saved", dir.join("source")).unwrap();
    fs::write(dir.join(":(glob)*\nfile"), "literal").unwrap();
    fs::write(dir.join(OsStr::from_bytes(b"code-\xff.rs")), "raw").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.uncommitted, 1);
    assert_eq!(git(dir, &["status", "--porcelain"]), "?? dist/untracked.pyc");
    assert_eq!(git(dir, &["show", "HEAD:dist/tracked.pyc"]), "new");
    assert_eq!(git(dir, &["ls-files", "dist"]), "dist/entry/new\ndist/tracked.pyc");
    assert_eq!(git(dir, &["show", "HEAD:source"]), "saved");
    assert_eq!(git(dir, &["show", "HEAD::(glob)*\nfile"]), "literal");
    assert_eq!(git(dir, &["-c", "core.quotePath=true", "ls-files", "code-*"]), r#""code-\377.rs""#);
}

#[tokio::test]
async fn explicit_staging_can_include_a_distribution_file() {
    let world = World::new("shipping-explicit-build", Delivery::Local);
    let item = work(&world, "main");
    fs::create_dir(world.repo.join("dist")).unwrap();
    fs::write(world.repo.join("dist/site.class"), "published").unwrap();
    git(&world.repo, &["add", "-f", "dist/site.class"]);
    fs::write(world.repo.join("dist/other.class"), "generated").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.uncommitted, 1);
    assert_eq!(git(&world.repo, &["ls-files", "dist"]), "dist/site.class");
    assert_eq!(git(&world.repo, &["show", "HEAD:dist/site.class"]), "published");
}

#[tokio::test]
async fn a_failed_implicit_add_leaves_no_partial_selection_for_retry() {
    let world = World::new("shipping-atomic", Delivery::Local);
    let dir = &world.repo;
    fs::write(dir.join("tracked.pyc"), "original").unwrap();
    git(dir, &["add", "-f", "tracked.pyc"]);
    git(dir, &["commit", "-qm", "tracked output"]);
    let item = work(&world, "main");
    fs::write(dir.join(".git/info/attributes"), "tracked.pyc filter=broken\n").unwrap();
    git(dir, &["config", "add.ignoreErrors", "true"]);
    git(dir, &["config", "filter.broken.required", "true"]);
    git(dir, &["config", "filter.broken.clean", "false"]);
    fs::write(dir.join("tracked.pyc"), "edited output").unwrap();
    fs::write(dir.join("cache.pyc"), "cache").unwrap();
    fs::write(dir.join("code"), "source").unwrap();

    let err = deliver(&world, &item).await.unwrap_err();
    assert!(format!("{err:#}").contains("filter"), "{err:#}");
    fs::remove_file(dir.join(".git/info/attributes")).unwrap();
    assert_eq!(git(dir, &["diff", "--cached", "--name-only"]), "");
    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.uncommitted, 1);
    assert_eq!(git(dir, &["show", "HEAD:tracked.pyc"]), "edited output");
    assert_eq!(git(dir, &["show", "HEAD:code"]), "source");
}
