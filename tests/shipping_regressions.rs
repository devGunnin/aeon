mod common;

use std::fs;

use aeon::items::Outcome;
use aeon::model::{Delivery, Item, ItemState};
use aeon::shell::Shell;
use aeon::ship;
use serde_json::json;

use common::{PR_URL, World, git, script};

const BRANCH: &str = "delivery/feature";
const BASE: &str = "release";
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
    ship::ship(&shell, &repo, item).await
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
async fn a_local_commit_is_recorded_and_leftover_files_are_counted() {
    let world = World::new("record-local", Delivery::Local);
    let item = work(&world, "main");
    let head = commit(&world);
    fs::write(world.repo.join("untracked.txt"), "keep me").unwrap();

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    assert!(!shipped.can_clean_up(), "the worktree keeps the uncommitted file");
    let summary = shipped.summary(BRANCH);
    assert!(summary.contains("1 uncommitted file remains"), "{summary}");
    assert!(!summary.contains("aeon retry"), "nothing is missing: {summary}");
}

#[tokio::test]
async fn an_unpushed_branch_is_a_note_not_a_failure() {
    let world = World::new("record-unpushed", Delivery::Push);
    let item = work(&world, "main");
    let head = commit(&world);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()), "the work is recorded");
    let summary = shipped.summary(BRANCH);
    assert!(summary.contains(&format!("origin's `{BRANCH}` is missing")), "{summary}");
    assert!(summary.contains("The work is kept."), "{summary}");

    git(&world.repo, &["push", "-q", "origin", &format!("HEAD:refs/heads/x/refs/heads/{BRANCH}")]);
    let summary = deliver(&world, &item).await.unwrap().summary(BRANCH);
    assert!(summary.contains(&format!("origin's `{BRANCH}` is missing")), "{summary}");

    git(&world.repo, &["push", "-q", "origin", BRANCH]);
    let summary = deliver(&world, &item).await.unwrap().summary(BRANCH);
    assert_eq!(summary, format!("Recorded {head} on `{BRANCH}`."));
}

#[tokio::test]
async fn a_missing_or_stale_pull_request_is_a_note() {
    let world = World::new("record-pr", Delivery::Pr);
    let mut item = work(&world, BASE);
    let head = commit(&world);
    git(&world.repo, &["push", "-q", "origin", BRANCH]);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!((shipped.commit.as_deref(), shipped.pr_url.as_deref()), (Some(head.as_str()), None));
    let summary = shipped.summary(BRANCH);
    assert!(summary.contains(&format!("No open pull request for `{BRANCH}`")), "{summary}");

    item.pr_url = Some(PR_URL.into());
    let retry = deliver(&world, &item).await.unwrap();
    assert!(retry.pr_url.is_none());
    assert!(retry.summary(BRANCH).contains(&format!("Previously recorded pull request: {PR_URL}")));

    let stale = json!([{"url": PR_URL, "headRefOid": item.start_sha}]);
    fs::write(world.root.join("gh-list.json"), stale.to_string()).unwrap();
    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.pr_url.as_deref(), Some(PR_URL));
    assert!(shipped.summary(BRANCH).contains("Not pushed: pull request"));

    let current = json!([{"url": PR_URL, "headRefOid": head}]);
    fs::write(world.root.join("gh-list.json"), current.to_string()).unwrap();
    let summary = deliver(&world, &item).await.unwrap().summary(BRANCH);
    assert_eq!(summary, format!("Recorded {head} on `{BRANCH}`. Pull request {PR_URL}."));
    let list = world.gh_log().lines().last().unwrap().to_owned();
    assert!(list.contains(&format!("--head {BRANCH} ")), "{list}");
}

#[tokio::test]
async fn work_left_on_another_branch_is_reported() {
    let world = World::new("record-other-branch", Delivery::Local);
    let item = work(&world, "main");
    git(&world.repo, &["switch", "-qc", "unrelated"]);
    let head = commit(&world);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()));
    let summary = shipped.summary(BRANCH);
    assert!(summary.contains("on `unrelated`, not on the item's branch"), "{summary}");
}

const ALIAS: &str = "git@github-work:owner/demo.git";
const BROKEN_SSH: &str = "echo 'Bad owner or permissions on /etc/ssh/ssh_config.d/x' >&2\nexit 255";

/// Points origin at an alias and answers `ssh` with `body`.
fn ssh_alias(world: &World, body: &str) {
    script(&world.bin.join("ssh"), &format!("#!/bin/sh\nset -eu\n{body}\n"));
    git(&world.repo, &["remote", "set-url", "origin", ALIAS]);
}

/// The repositories that `gh pr list` was asked about.
fn listed_repos(world: &World) -> Vec<String> {
    let log = world.gh_log();
    let lists = log.lines().filter(|line| line.starts_with("pr list "));
    let repo = |line: &str| line.split_once("--repo ")?.1.split_whitespace().next().map(Into::into);
    lists.map(|line| repo(line).unwrap()).collect()
}

fn open_pr_at(world: &World, head: &str) {
    let open = json!([{"url": PR_URL, "headRefOid": head}]);
    fs::write(world.root.join("gh-list.json"), open.to_string()).unwrap();
}

#[tokio::test]
async fn an_ssh_alias_is_resolved_for_the_pr_lookup() {
    let world = World::new("record-ssh-alias", Delivery::Pr);
    let item = work(&world, BASE);
    let head = commit(&world);
    ssh_alias(&world, "[ \"$*\" = '-G -- git@github-work' ]\necho 'hostname git.work.test'");
    open_pr_at(&world, &head);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(listed_repos(&world), ["git.work.test/owner/demo"]);
}

#[tokio::test]
async fn an_ssh_origin_records_only_a_pull_request_at_the_workers_commit() {
    for (name, ssh, host) in [
        ("answers", "echo 'hostname git.personal.test'", "git.personal.test"),
        ("broken", BROKEN_SSH, "github-work"),
    ] {
        let world = World::new(&format!("record-ssh-{name}"), Delivery::Pr);
        let item = work(&world, BASE);
        let head = commit(&world);
        ssh_alias(&world, ssh);

        open_pr_at(&world, item.start_sha.as_deref().unwrap());
        let shipped = deliver(&world, &item).await.unwrap();
        assert!(shipped.pr_url.is_none(), "it can belong to another host's repository");
        let summary = shipped.summary(BRANCH);
        let missing = format!("No open pull request for `{BRANCH}` is at {head}.");
        assert!(summary.contains(&missing), "{summary}");
        assert_eq!(listed_repos(&world), [&format!("{host}/owner/demo"), "owner/demo"]);

        open_pr_at(&world, &head);
        let shipped = deliver(&world, &item).await.unwrap();
        assert_eq!(
            shipped.summary(BRANCH),
            format!("Recorded {head} on `{BRANCH}`. Pull request {PR_URL}.")
        );
    }
}

#[tokio::test]
async fn a_failed_lookup_is_not_reported_as_a_missing_pull_request() {
    let world = World::new("record-gh-login", Delivery::Pr);
    let item = work(&world, BASE);
    let head = commit(&world);
    ssh_alias(&world, "echo 'hostname github.com'");
    let token = "ghp_0123456789abcdefghijABCDEFGHIJ";
    let gh = format!("#!/bin/sh\necho 'gh login required for {token}' >&2\nexit 4\n");
    script(&world.bin.join("gh"), &gh);

    let shipped = deliver(&world, &item).await.unwrap();
    assert_eq!(shipped.commit.as_deref(), Some(head.as_str()), "the work is recorded");
    let summary = shipped.summary(BRANCH);
    assert_eq!(summary.matches("gh login required").count(), 1, "{summary}");
    assert!(summary.contains("`aeon retry 1 --message TEXT`"), "{summary}");
    assert!(!summary.contains(token) && !summary.contains("No open pull request"), "{summary}");
}

/// An origin that Git reaches with its own SSH command, which serves the test's remote and logs
/// its arguments. Asked for its settings, it names `host`; plain `ssh` names another.
fn ssh_transport(world: &World, host: &str) {
    ssh_alias(world, "echo 'hostname git.personal.test'");
    let log = world.root.join("transport.log");
    let body = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\ncase \" $* \" in *' -G '*) echo 'hostname {host}'; exit ;; esac\n\
         exec git upload-pack '{}'\n",
        log.display(),
        world.remote.display()
    );
    let transport = world.root.join("work-ssh");
    script(&transport, &body);
    git(&world.repo, &["config", "core.sshCommand", transport.to_str().unwrap()]);
    // Git would ask it for its settings too, to learn which options it takes.
    git(&world.repo, &["config", "ssh.variant", "simple"]);
}

#[tokio::test]
async fn no_run_asks_the_configured_ssh_command_for_a_host() {
    let world = World::new("record-fresh-retry", Delivery::Pr);
    ssh_transport(&world, "git.second.test");
    open_pr_at(&world, &git(&world.repo, &["rev-parse", "HEAD"]));
    let item = world.queue("Retry", "FAIL: the first run", |_| {});
    let daemon = world.start().await;
    world.wait_item(item.id, ItemState::Failed).await;
    let brief = "RUN: git commit --allow-empty -qm work";
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute("UPDATE items SET brief = ?1", [brief]).unwrap();

    let (ok, said) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{said}");
    let item = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert!(item.commit_sha.is_some() && item.commit_sha != item.start_sha);
    assert_eq!(item.pr_url, None, "another commit's pull request: {:?}", item.result);
    assert_eq!(listed_repos(&world), ["git.personal.test/owner/demo", "owner/demo"]);
    let asked = fs::read_to_string(world.root.join("transport.log")).unwrap();
    assert!(asked.contains("git-upload-pack") && !asked.contains("-G"), "{asked}");
}

#[test]
fn a_pull_request_number_needs_origins_very_branch_at_its_commit() {
    let world = World::new("select-exact-ref", Delivery::Pr);
    let start = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.remote, &["branch", "feature", &start]);
    world.selected_pr("main", false);
    let selected = world.root.join("gh-selected.json");
    let pr = fs::read_to_string(&selected).unwrap().replace("@PR_HEAD@", &start);
    fs::write(&selected, &pr).unwrap();
    let gh = format!("#!/bin/sh\ncat '{}'\n", selected.display());
    script(&world.bin.join("gh"), &gh);
    ssh_transport(&world, "git.second.test");
    let queue = ["queue", "--repo", "demo", "--title", "Follow up", "--onto", "#12"];
    let queue = [&queue[..], &["--engine", "codex", "--model", "sol", "--effort", "low"]].concat();
    let ask = ["ask", "Second review?", "--repo", "demo", "--pr", "12"];
    let refused = |why: &str| {
        for command in [&queue[..], &ask[..]] {
            let (ok, said) = world.aeon(command);
            assert!(!ok && said.contains("but origin's `feature` is not"), "{why}: {said}");
        }
    };

    fs::write(&selected, pr.replace(&start, &"0".repeat(40))).unwrap();
    refused("another commit");
    fs::write(&selected, &pr).unwrap();
    git(&world.remote, &["branch", "-D", "feature"]);
    git(&world.remote, &["update-ref", "refs/heads/archive/refs/heads/feature", &start]);
    refused("another branch whose ref ends the same");

    git(&world.remote, &["branch", "feature", &start]);
    for command in [&queue[..], &ask[..]] {
        let (ok, said) = world.aeon(command);
        assert!(ok, "{said}");
    }
    let asked = fs::read_to_string(world.root.join("transport.log")).unwrap();
    assert!(!asked.contains("-G"), "{asked}");
}

#[test]
fn only_new_work_supersedes_the_head_of_a_kept_pull_request() {
    let world = World::new("kept-pr-head", Delivery::Pr);
    let author = work(&world, BASE);
    let reviewer = world.queue("Review and fix", "Fix it on the pull request", |_| {});
    let store = world.store();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    // Returns the head that Aeon holds for the pull request after a run of the item.
    let deliver = |item: &Item, commit: &str, pr_url: Option<&str>| -> String {
        db.execute("UPDATE items SET state = 'running' WHERE id = ?1", [item.id]).unwrap();
        let outcome = Outcome {
            commit_sha: Some(commit.into()),
            pr_url: pr_url.map(Into::into),
            ..Outcome::default()
        };
        store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
        let sql = "SELECT head FROM shipped_pr_heads WHERE url = ?1";
        db.query_row(sql, [PR_URL], |row| row.get(0)).unwrap()
    };

    assert_eq!(deliver(&author, "a", Some(PR_URL)), "a");
    assert_eq!(deliver(&reviewer, "b", Some(PR_URL)), "b");
    assert_eq!(deliver(&author, "a", None), "b", "an answer without a commit delivers nothing");
    assert_eq!(deliver(&author, "c", None), "c", "newer work, not on the pull request yet");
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
    ship::merge(&world.store(), &shell, item.id, Some(ASKED), None).await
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
    merge_refused("merge-open-stale", "OPEN", true, "not the recorded").await;
}

#[tokio::test]
async fn an_already_merged_pr_with_a_different_head_is_refused() {
    merge_refused("merge-merged-stale", "MERGED", true, "not the recorded").await;
}

fn review_report(world: &World, head: &str) -> Item {
    let review = world.queue("Independent review", "Review this PR", |_| {});
    let store = world.store();
    assert!(store.start_item(review.id).unwrap());
    store
        .finish_item(
            review.id,
            ItemState::Succeeded,
            &Outcome {
                result: Some(format!(
                    "No new commit.\n\n### Worker report\n\nMerge-ready at `{head}`"
                )),
                ..Outcome::default()
            },
        )
        .unwrap()
}

#[tokio::test]
async fn an_independently_reviewed_head_can_merge_without_an_author_rerun() {
    let world = World::new("merge-reviewed-head", Delivery::Pr);
    let (item, authored) = merge_setup(&world, "OPEN", false);
    let reviewed = commit(&world);
    assert_ne!(authored, reviewed);
    let status = json!({"state": "OPEN", "headRefOid": reviewed, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();

    let review = review_report(&world, &reviewed);
    let review_id = review.id.to_string();
    let args = ["merge", "1", "--reviewed-by", &review_id];
    let (ok, said) = world.aeon(&args);
    assert!(!ok && said.contains("no merge card"), "{said}");
    assert!(!world.gh_log().contains("pr merge "));

    let (ok, said) = world.aeon(&[&args[..], &["--asked", ASKED]].concat());
    assert!(ok, "{said}");
    assert!(
        said.contains(&format!(
            "head {reviewed}, review item #{} matched worker report: Merge-ready at `{reviewed}`",
            review.id
        )),
        "{said}"
    );
    assert!(world.gh_log().contains(&format!("--match-head-commit {reviewed}")));
    let store = world.store();
    let merged = store.item(item.id).unwrap();
    assert!(merged.merged_at.is_some());
    assert_eq!(merged.commit_sha, Some(authored));
    assert_eq!(merged.attempt, item.attempt);
    let event = store.events(0, 100).unwrap().into_iter().find(|e| e.kind == "merge").unwrap();
    assert_eq!(event.item_id, Some(item.id));
    assert_eq!(event.data["reviewed_head"], reviewed);
    assert_eq!(event.data["reviewed_by"], review.id);
    assert_eq!(event.data["asked"], ASKED);
}

#[tokio::test]
async fn a_head_changed_after_review_is_refused_without_touching_the_delivery() {
    let world = World::new("merge-stale-review", Delivery::Pr);
    let (item, authored) = merge_setup(&world, "OPEN", false);
    let reviewed = commit(&world);
    let review = review_report(&world, &reviewed);
    let changed = commit(&world);
    let status = json!({"state": "OPEN", "headRefOid": changed, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();

    let (ok, said) =
        world.aeon(&["merge", "1", "--reviewed-by", &review.id.to_string(), "--asked", ASKED]);
    assert!(!ok && said.contains(&changed), "{said}");
    assert!(said.contains("queue a review of"), "{said}");
    assert!(!world.gh_log().contains("pr merge "));
    let kept = world.store().item(item.id).unwrap();
    assert!(kept.merged_at.is_none());
    assert_eq!(kept.commit_sha, Some(authored));
    assert_eq!(kept.state, ItemState::Succeeded);
}

#[tokio::test]
async fn standing_authority_cannot_merge_an_unreviewed_head_copied_from_a_refusal() {
    let world = World::new("repro-unreviewed", Delivery::Pr);
    let (item, _) = merge_setup(&world, "OPEN", false);
    let grant = "# Repo profile: demo

## Standing merge authority

Merge without asking: yes
";
    world.store().set_profile(Some("demo"), grant, None).unwrap();
    let pushed = commit(&world);
    let status = json!({"state": "OPEN", "headRefOid": pushed, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    let (ok, said) = world.aeon(&["merge", "1"]);
    assert!(!ok && said.contains(&pushed) && said.contains("queue a review of"), "{said}");
    let review = review_report(&world, &pushed[..7]);
    let pending = world.queue("Pending review", "Review the PR", |_| {});
    let failed = world.queue("Failed review", "Review the PR", |_| {});
    let store = world.store();
    assert!(store.start_item(failed.id).unwrap());
    store
        .finish_item(
            failed.id,
            ItemState::Failed,
            &Outcome {
                result: Some(format!(
                    "No new commit.\n\n### Worker report\n\nMerge-ready at {pushed}"
                )),
                ..Outcome::default()
            },
        )
        .unwrap();
    let mut other_repo = store.repo("demo").unwrap();
    other_repo.name = "other".into();
    store.add_repo(&other_repo).unwrap();
    let other =
        world.queue("Wrong repo review", "Review the PR", |item| item.repo = "other".into());
    assert!(store.start_item(other.id).unwrap());
    store
        .finish_item(
            other.id,
            ItemState::Succeeded,
            &Outcome {
                result: Some(format!(
                    "No new commit.\n\n### Worker report\n\nMerge-ready at {pushed}"
                )),
                ..Outcome::default()
            },
        )
        .unwrap();
    for id in [item.id, review.id, pending.id, failed.id, other.id, 999] {
        let (ok, said) = world.aeon(&["merge", "1", "--reviewed-by", &id.to_string()]);
        assert!(!ok && said.contains("queue a review of") && said.contains(&pushed), "{said}");
    }
    let (ok, _) = world.aeon(&["merge", "1", "--reviewed-head", &pushed]);
    assert!(!ok);
    assert!(!world.gh_log().contains("pr merge "));
    assert!(world.store().item(item.id).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn merging_a_reviewers_recorded_head_marks_both_deliveries_merged() {
    let world = World::new("merge-reviewed-delivery", Delivery::Pr);
    let (item, _) = merge_setup(&world, "OPEN", false);
    let head = commit(&world);
    let review = world.queue("Independent review", "Review the PR", |_| {});
    let store = world.store();
    assert!(store.start_item(review.id).unwrap());
    store
        .finish_item(
            review.id,
            ItemState::Succeeded,
            &Outcome {
                commit_sha: Some(head.clone()),
                pr_url: Some(PR_URL.into()),
                ..Outcome::default()
            },
        )
        .unwrap();
    let status = json!({"state": "OPEN", "headRefOid": head, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    let (ok, said) =
        world.aeon(&["merge", "1", "--reviewed-by", &review.id.to_string(), "--asked", ASKED]);
    assert!(ok, "{said}");
    assert!(store.item(item.id).unwrap().merged_at.is_some());
    assert!(store.item(review.id).unwrap().merged_at.is_some());
    assert!(
        said.contains(&format!(
            "head {head}, review item #{} matched recorded commit {head}",
            review.id
        )),
        "{said}"
    );
}

#[tokio::test]
async fn a_retargeted_pr_merges_and_says_where_it_went() {
    let world = World::new("merge-retargeted", Delivery::Pr);
    let (item, head) = merge_setup(&world, "OPEN", false);
    let status = json!({"state": "OPEN", "headRefOid": head, "baseRefName": "main"});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();

    let merged = merge(&world, &item).await.unwrap();
    assert_eq!(merged, format!("merged {PR_URL} into `main` (the item started from `{BASE}`)"));
    assert!(world.gh_log().contains(&format!("--match-head-commit {head}")));
    assert!(world.store().item(item.id).unwrap().merged_at.is_some());
}

#[tokio::test]
async fn a_pr_item_without_a_recorded_pr_gets_the_next_step() {
    let world = World::new("merge-no-pr", Delivery::Pr);
    let item = work(&world, BASE);
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let outcome = Outcome { commit_sha: Some(commit(&world)), ..Outcome::default() };
    let item = store.finish_item(item.id, ItemState::Succeeded, &outcome).unwrap();
    store.post_chat("operator", ASKED, true).unwrap();

    let err = merge(&world, &item).await.expect_err("there is no pull request to merge");
    assert!(err.to_string().contains("aeon retry 1 --message"), "{err:#}");
    assert_eq!(git(&world.repo, &["rev-parse", "refs/heads/main"]), item.start_sha.unwrap());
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
async fn review_readiness_forwarded_into_chat_is_not_operator_consent() {
    let world = World::new("r666-readiness", Delivery::Pr);
    let (item, _) = merge_setup(&world, "OPEN", false);
    let store = world.store();
    let head = commit(&world);
    let status = json!({"state": "OPEN", "headRefOid": head, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    let review = review_report(&world, &head);
    let report = review.result.clone().unwrap();
    store.post_chat("orchestrator", &report, true).unwrap();
    for asked in [report.as_str(), "Merge-ready at"] {
        let id = review.id.to_string();
        let (ok, said) = world.aeon(&["merge", "1", "--reviewed-by", &id, "--asked", asked]);
        assert!(!ok && said.contains("operator"), "{said}");
    }
    assert!(!world.gh_log().contains("pr merge "));
    assert!(store.item(item.id).unwrap().merged_at.is_none());
}

/// Re-review #682, documents a limit by design: a review whose own words only quote another
/// item's delivery note, and say the head was not reviewed, still passes Aeon's SHA check.
/// Only the orchestrator's reading of the verdict stands between it and a merge.
#[tokio::test]
async fn r682_a_report_quoting_another_items_note_passes_the_sha_check() {
    let world = World::new("r682-quoted-note", Delivery::Pr);
    let (item, authored) = merge_setup(&world, "OPEN", false);
    let grant = "## Standing merge authority\nMerge without asking: yes\n";
    world.store().set_profile(Some("demo"), grant, None).unwrap();
    let pushed = commit(&world);
    let status = json!({"state": "OPEN", "headRefOid": pushed, "baseRefName": BASE});
    fs::write(world.root.join("gh-status.json"), status.to_string()).unwrap();
    let report = format!(
        "Hold. I reviewed {authored} only. `aeon show 1` says: \"Not pushed: pull request \
         {PR_URL} is at {pushed}, not {authored}.\" I have not reviewed {pushed}."
    );
    let review = world.queue("Independent review", "Review this PR", |_| {});
    let store = world.store();
    assert!(store.start_item(review.id).unwrap());
    let result = format!("No new commit.\n\n### Worker report\n\n{report}");
    let outcome = Outcome { result: Some(result), ..Outcome::default() };
    store.finish_item(review.id, ItemState::Succeeded, &outcome).unwrap();
    let (ok, said) = world.aeon(&["merge", "1", "--reviewed-by", &review.id.to_string()]);
    assert!(ok, "{said}");
    assert!(
        said.contains(&format!(
            "head {pushed}, review item #{} matched worker report: {report}",
            review.id
        )),
        "{said}"
    );
    assert!(world.gh_log().contains(&format!("--match-head-commit {pushed}")));
    assert!(world.store().item(item.id).unwrap().merged_at.is_some());
}
