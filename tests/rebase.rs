mod common;

use agora::model::{Delivery, Item, ItemState};
use common::{PR_URL, World, commit_brief, git, wait_for};

fn queue_review(world: &World, target: &str, brief: &str) {
    let (ok, output) = world.agora(&[
        "queue", "--repo", "demo", "--title", "Review", "--onto", target, "--brief", brief,
        "--engine", "codex", "--model", "sol", "--effort", "medium",
    ]);
    assert!(ok, "{output}");
}

async fn settled(world: &World, id: i64) -> Item {
    let store = world.store();
    wait_for("item delivery", || {
        let item = store.item(id).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await
}

async fn review(world: &World, brief: &str) -> (Item, Item) {
    review_feature(world, &commit_brief("feature.txt"), brief).await
}

async fn review_feature(world: &World, feature: &str, brief: &str) -> (Item, Item) {
    let daemon = world.start().await;
    world.queue("Feature", feature, |_| {});
    let original = world.wait_item(1, ItemState::Succeeded).await;
    let tree = std::path::Path::new(original.worktree.as_deref().unwrap());
    wait_for("feature branch released", || (!tree.exists()).then_some(())).await;
    assert_eq!(original.pr_url.as_deref(), Some(PR_URL));
    std::fs::write(world.repo.join("README.md"), "updated main\n").unwrap();
    git(&world.repo, &["commit", "-qam", "advance main"]);
    git(&world.repo, &["push", "origin", "main"]);

    queue_review(world, "#7", brief);
    let review = settled(world, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(review.start_sha, original.commit_sha);
    assert_eq!(review.branch, original.branch);
    (original, review)
}

#[tokio::test]
async fn a_pushed_rebase_ships_and_only_the_review_can_merge_it() {
    let commands =
        "echo fixed > feature.txt && git commit -qam 'review fix' && git rebase origin/main";
    check_pushed_review("pushed-rebase", commands).await;
}

#[tokio::test]
async fn a_fix_committed_after_the_rebase_is_the_reviewed_merge_head() {
    let commands =
        "git rebase origin/main && echo fixed > feature.txt && git commit -qam 'review fix'";
    check_pushed_review("pushed-rebase-then-fix", commands).await;
}

async fn check_pushed_review(test: &str, commands: &str) {
    let world = World::new(test, Delivery::Pr);
    let brief = format!(
        "RUN: {commands} && git push --force-with-lease origin HEAD && \
         git rev-parse HEAD > \"$AGORA_HOME/reviewed-head\"\nSAY: MERGE-READY"
    );
    let (original, review) = review(&world, &brief).await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    let pushed = std::fs::read_to_string(world.home.join("reviewed-head")).unwrap();
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(head, pushed.trim());
    assert_eq!(world.store().item(original.id).unwrap().commit_sha, original.commit_sha);
    assert_eq!(review.commit_sha.as_ref(), Some(&head));
    assert_eq!(review.pr_url.as_deref(), Some(PR_URL));
    assert_ne!(Some(&head), original.commit_sha.as_ref());
    assert_eq!(git(&world.remote, &["show", &format!("{head}^:feature.txt")]), "content");
    assert_eq!(git(&world.remote, &["show", &format!("{head}:feature.txt")]), "fixed");
    assert_eq!(git(&world.remote, &["show", &format!("{head}:README.md")]), "updated main");
    assert_eq!(
        git(&world.remote, &["rev-parse", &format!("{head}~2")]),
        git(&world.repo, &["rev-parse", "main"])
    );

    let asked = "Please merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, stale) = world.agora(&["merge", "1", "--asked", asked]);
    assert!(!ok && stale.contains("moved since the item shipped"), "{stale}");
    assert!(!world.gh_log().contains("pr merge"));

    let asked = "Please merge item #2";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, merged) = world.agora(&["merge", "2", "--asked", asked]);
    assert!(ok, "{merged}");
    assert_eq!(merged, format!("merged {PR_URL}"));
    let log = world.gh_log();
    let merges: Vec<_> = log.lines().filter(|line| line.starts_with("pr merge ")).collect();
    assert_eq!(merges, [format!("pr merge {PR_URL} --squash --match-head-commit {head}")]);
}

#[tokio::test]
async fn an_unpublished_rebase_ships_but_a_later_push_blocks_merge() {
    let world = World::new("local-rebase", Delivery::Pr);
    let (original, review) = review(&world, "RUN: git rebase origin/main").await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    let branch = review.branch.as_deref().unwrap();
    let head = git(&world.remote, &["rev-parse", branch]);
    assert_ne!(original.commit_sha, review.commit_sha);
    assert_eq!(review.commit_sha.as_deref(), Some(head.as_str()));
    assert_eq!(git(&world.remote, &["show", &format!("{head}:feature.txt")]), "content");

    git(&world.repo, &["switch", branch]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "unreviewed"]);
    git(&world.repo, &["push", "origin", branch]);
    let asked = "Please merge item #2";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, error) = world.agora(&["merge", "2", "--asked", asked]);
    assert!(!ok && error.contains("moved since the item shipped"), "{error}");
    assert!(!world.gh_log().contains("pr merge"));
}

#[tokio::test]
async fn a_reset_to_unrelated_work_on_the_current_base_is_refused() {
    let world = World::new("unrelated-rewrite", Delivery::Pr);
    let brief = "RUN: git reset --hard origin/main && git commit --allow-empty -qm unrelated";
    let (original, review) = review(&world, brief).await;
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("retained the pull request changes"));
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn a_rebase_onto_a_stale_tracking_branch_is_refused() {
    let world = World::new("stale-rebase", Delivery::Pr);
    let brief = "RUN: git rebase origin/main && \
                 next=$(git commit-tree origin/main^{tree} -p origin/main -m upstream) && \
                 git push origin $next:main && git update-ref refs/remotes/origin/main HEAD^";
    let (original, review) = review(&world, brief).await;
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("current pull request base"));
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn a_replayed_patch_on_top_of_unrelated_work_is_not_a_rebase_onto_main() {
    let world = World::new("wrong-rebase-base", Delivery::Pr);
    let brief = "RUN: start=$(git rev-parse HEAD) && git reset --hard origin/main && \
                 echo unrelated > other && git add other && git commit -qm other && \
                 git cherry-pick \"$start\" && git push --force-with-lease origin HEAD";
    let (original, review) = review(&world, brief).await;
    let branch = original.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:other")]), "unrelated");
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:feature.txt")]), "content");
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("retained the pull request changes"));
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn a_push_between_pr_validation_and_delivery_is_never_overwritten() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("rebase-lease", Delivery::Pr);
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
export PATH=${PATH#*:}
root=$(dirname "$0")/..
if [ "$1" = push ] && [ -f "$root/gh-branch" ]; then
    branch=$(cat "$root/gh-branch")
    parent=$(git rev-parse "origin/$branch")
    other=$(git commit-tree "$parent^{tree}" -p "$parent" -m concurrent)
    git push origin "$other:refs/heads/$branch"
fi
exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let (original, review) = review(&world, "RUN: git rebase origin/main").await;
    let branch = original.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["log", "-1", "--format=%s", branch]), "concurrent");
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("git push"));
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn a_head_pushed_before_delivery_cannot_become_the_lease() {
    let world = World::new("rebase-moved-pr", Delivery::Pr);
    let brief = "RUN: git commit --allow-empty -qm concurrent && git push origin HEAD && \
                 git reset --hard HEAD^ && git rebase origin/main";
    let (original, review) = review(&world, brief).await;
    let branch = original.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["log", "-1", "--format=%s", branch]), "concurrent");
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("moved since delivery"));
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn even_a_clean_replay_on_the_wrong_branch_is_refused() {
    let world = World::new("rebase-switched-branch", Delivery::Pr);
    let brief = "RUN: git switch -c elsewhere && git rebase origin/main";
    let (original, review) = review(&world, brief).await;
    assert_eq!(review.state, ItemState::Failed);
    assert!(review.error.unwrap().contains("refs/heads/elsewhere"));
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
    assert!(review.commit_sha.is_none());
}

#[tokio::test]
async fn a_resolved_conflict_keeps_the_feature_and_allows_review_fixes() {
    let world = World::new("resolved-rebase", Delivery::Pr);
    let feature = format!(
        "{}\nRUN: echo feature > README.md && git commit -qam docs",
        commit_brief("feature.txt")
    );
    let brief = "RUN: git rebase origin/main || (echo resolved > README.md && git add README.md && GIT_EDITOR=true git rebase --continue)\n\
                 RUN: echo fixed > feature.txt && git commit -qam fix";
    let (_, review) = review_feature(&world, &feature, brief).await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    let head = git(&world.remote, &["rev-parse", review.branch.as_deref().unwrap()]);
    assert_eq!(Some(&head), review.commit_sha.as_ref());
    assert_eq!(git(&world.remote, &["show", &format!("{head}:README.md")]), "resolved");
    assert_eq!(git(&world.remote, &["show", &format!("{head}:feature.txt")]), "fixed");
}

async fn interrupted_rebase(world: &World) -> (Item, String) {
    let daemon = world.start().await;
    world.queue("Feature", &commit_brief("feature.txt"), |_| {});
    let original = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    git(&world.repo, &["commit", "--allow-empty", "-qm", "advance"]);
    git(&world.repo, &["push", "origin", "main"]);
    let (ok, text) = world.agora(&["retry", "1", "--message", "Update the PR"]);
    assert!(ok, "{text}");
    let store = world.store();
    assert!(store.start_item(1).unwrap());
    let dir = original.worktree.as_deref().unwrap();
    let branch = original.branch.as_deref().unwrap();
    git(&world.repo, &["worktree", "add", dir, branch]);
    git(std::path::Path::new(dir), &["rebase", "origin/main"]);
    let head = git(&world.repo, &["rev-parse", branch]);
    assert_ne!(Some(&head), original.commit_sha.as_ref());
    assert!(store.set_shipping_at(1, "Reviewed", Some(&head)).unwrap());

    // Stop after the push, before the worker records success.
    let shell = agora::shell::Shell::with_path_prefix(std::slice::from_ref(&world.bin)).unwrap();
    let repo = store.repo("demo").unwrap();
    let item = store.item(1).unwrap();
    agora::ship::ship(&store, &shell, &repo, &item, "Reviewed").await.unwrap();
    assert_eq!(git(&world.remote, &["rev-parse", branch]), head);
    (item, head)
}

#[tokio::test]
async fn a_restart_cannot_adopt_a_later_push_even_if_the_checkout_matches() {
    let world = World::new("rebase-recovery-moved", Delivery::Pr);
    let (item, reviewed) = interrupted_rebase(&world).await;
    let dir = std::path::Path::new(item.worktree.as_deref().unwrap());
    git(dir, &["commit", "--allow-empty", "-qm", "after review"]);
    git(dir, &["push", "origin", "HEAD"]);
    let moved = git(&world.remote, &["rev-parse", item.branch.as_deref().unwrap()]);
    assert_ne!(reviewed, moved);

    let daemon = world.start().await;
    let recovered = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(recovered.commit_sha, item.commit_sha, "adopted {moved}");
    assert!(recovered.error.unwrap().contains("moved after review"));
    let asked = "Please merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.agora(&["merge", "1", "--asked", asked]);
    assert!(!ok && text.contains("moved since the item shipped"), "{text}");
    assert!(!world.gh_log().contains("pr merge"));
}

#[tokio::test]
async fn an_already_pushed_rebase_survives_restart_and_advancing_main() {
    let world = World::new("rebase-recovery", Delivery::Pr);
    let (item, head) = interrupted_rebase(&world).await;
    git(&world.repo, &["commit", "--allow-empty", "-qm", "advance again"]);
    git(&world.repo, &["push", "origin", "main"]);
    let daemon = world.start().await;
    let recovered = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(recovered.error, None);
    assert_eq!(recovered.commit_sha, Some(head));
    assert_eq!(recovered.attempt, item.attempt);
}

#[tokio::test]
async fn a_stack_cannot_publish_a_superseded_parent() {
    let world = World::new("rebase-stack", Delivery::Pr);
    let (parent, review) = review(&world, "RUN: git rebase origin/main").await;
    assert_eq!(review.state, ItemState::Succeeded);
    world.queue("Child", &commit_brief("child.txt"), |new| new.stack_on = Some(parent.id));
    let daemon = world.start().await;
    let child = settled(&world, 3).await;
    daemon.stop().await.unwrap();
    assert_eq!(child.state, ItemState::Failed, "shipped {:?}", child.commit_sha);
    assert!(child.error.unwrap().contains("stack parent"));
    assert!(git(&world.remote, &["branch", "--list", "agora/3-*"]).is_empty());
}

#[tokio::test]
async fn a_pr_with_unpublished_local_work_keeps_its_remote_lease() {
    let world = World::new("ahead-rebase", Delivery::Pr);
    git(&world.repo, &["switch", "-c", "feature"]);
    std::fs::write(world.repo.join("one"), "published").unwrap();
    git(&world.repo, &["add", "one"]);
    git(&world.repo, &["commit", "-qm", "feature"]);
    git(&world.repo, &["push", "origin", "feature"]);
    std::fs::write(world.repo.join("two"), "local").unwrap();
    git(&world.repo, &["add", "two"]);
    git(&world.repo, &["commit", "-qm", "local"]);
    let local = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["switch", "main"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "advance parent"]);
    git(&world.repo, &["push", "origin", "main:parent"]);
    world.selected_pr("parent", false);
    queue_review(&world, "#12", "RUN: git rebase origin/parent");
    let daemon = world.start().await;
    let review = settled(&world, 1).await;
    daemon.stop().await.unwrap();
    assert_eq!(review.start_sha, Some(local));
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    assert_eq!(git(&world.remote, &["show", "feature:one"]), "published");
    assert_eq!(git(&world.remote, &["show", "feature:two"]), "local");
    assert_eq!(
        git(&world.remote, &["rev-parse", "feature~2"]),
        git(&world.remote, &["rev-parse", "parent"])
    );
}

#[tokio::test]
async fn a_lease_cannot_be_redirected_to_another_origin() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("rebase-destination", Delivery::Pr);
    let wrapper = world.bin.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
export PATH=${PATH#*:}
root=$(dirname "$0")/..
if [ "$1" = push ] && [ -f "$root/gh-branch" ]; then
    git clone -q --bare "$root/remote.git" "$root/mirror.git"
    git remote set-url --push origin "$root/mirror.git"
fi
exec git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let (original, review) = review(&world, "RUN: git rebase origin/main").await;
    let branch = original.branch.as_deref().unwrap();
    let mirror = git(&world.root.join("mirror.git"), &["rev-parse", branch]);
    assert_eq!(Some(mirror), original.commit_sha);
    assert_eq!(Some(git(&world.remote, &["rev-parse", branch])), review.commit_sha);
}

#[tokio::test]
async fn skipping_the_conflicted_pr_and_only_replaying_a_fix_is_refused() {
    let world = World::new("rebase-skip-pr", Delivery::Pr);
    let feature = "RUN: echo feature > README.md && git commit -qam docs";
    let brief = "RUN: echo unrelated > extra && git add extra && git commit -qm unrelated && \
                 git rebase --onto origin/main HEAD^";
    let (original, review) = review_feature(&world, feature, brief).await;
    assert_eq!(review.state, ItemState::Failed, "shipped {:?}", review.commit_sha);
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
}

#[tokio::test]
async fn restoring_the_old_remote_head_does_not_revive_an_older_delivery() {
    let world = World::new("rebase-rollback", Delivery::Pr);
    let (original, review) = review(&world, "RUN: git rebase origin/main").await;
    assert_eq!(review.state, ItemState::Succeeded);
    let old = original.commit_sha.unwrap();
    let branch = original.branch.unwrap();
    git(&world.repo, &["push", "--force", "origin", &format!("{old}:refs/heads/{branch}")]);
    let asked = "Please merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.agora(&["merge", "1", "--asked", asked]);
    assert!(!ok && text.contains("moved since the item shipped"), "{text}");
    assert!(!world.gh_log().contains("pr merge"));
}

async fn check_rebased_without_git_rebase(test: &str, brief: &str) {
    let world = World::new(test, Delivery::Pr);
    let (original, review) = review(&world, brief).await;
    assert_eq!(review.state, ItemState::Succeeded, "{:?}", review.error);
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(review.commit_sha.as_ref(), Some(&head));
    assert_eq!(git(&world.remote, &["show", &format!("{head}:feature.txt")]), "content");
    assert_eq!(
        git(&world.remote, &["rev-parse", &format!("{head}^")]),
        git(&world.repo, &["rev-parse", "main"])
    );
}

#[tokio::test]
async fn a_pull_rebase_ships() {
    check_rebased_without_git_rebase("pull-rebase", "RUN: git pull -q --rebase origin main").await;
}

#[tokio::test]
async fn a_reset_and_cherry_pick_onto_the_base_ships() {
    let brief = "RUN: start=$(git rev-parse HEAD) && git reset --hard origin/main && \
                 git cherry-pick \"$start\"";
    check_rebased_without_git_rebase("reset-cherry-pick", brief).await;
}

#[tokio::test]
async fn a_cherry_pick_that_drops_a_pr_commit_is_refused() {
    let world = World::new("cherry-pick-lost-commit", Delivery::Pr);
    let feature = format!(
        "{}\nRUN: echo second > second.txt && git add second.txt && git commit -qm second",
        commit_brief("feature.txt")
    );
    let brief = "RUN: start=$(git rev-parse HEAD) && git reset --hard origin/main && \
                 git cherry-pick \"$start^\"";
    let (original, review) = review_feature(&world, &feature, brief).await;
    assert_eq!(review.state, ItemState::Failed, "shipped {:?}", review.commit_sha);
    assert!(review.error.unwrap().contains("retained the pull request changes"));
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
}

#[tokio::test]
async fn a_merge_that_discards_the_base_changes_is_refused() {
    let world = World::new("ours-merge", Delivery::Pr);
    let brief = "RUN: copy=$(git commit-tree HEAD^{tree} -p HEAD^ -m copy) && git reset --hard $copy && \
                 git merge -q -s ours --no-edit origin/main";
    let (original, review) = review(&world, brief).await;
    assert_eq!(review.state, ItemState::Failed, "shipped {:?}", review.commit_sha);
    assert!(review.error.unwrap().contains("retained the pull request changes"));
    let head = git(&world.remote, &["rev-parse", original.branch.as_deref().unwrap()]);
    assert_eq!(Some(head), original.commit_sha);
}
