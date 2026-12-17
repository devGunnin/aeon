mod common;

use std::{fs, path::Path};

use aeon::model::{Delivery, ItemState};
use common::{World, git, http, wait_for};

async fn notice(world: &World, id: i64, report: &str) -> String {
    let prefix = format!("[event] #{id} ");
    wait_for(report, || {
        world.orchestrator_prompts().into_iter().find_map(|prompt| {
            let (head, _) = prompt.split_once(&format!("\nWorker report:\n> {report}\n"))?;
            head.lines().find(|line| line.starts_with(&prefix)).map(str::to_owned)
        })
    })
    .await
}

#[tokio::test]
async fn a_retained_new_file_can_be_delivered_by_the_same_worker() {
    let world = World::new("local-delivery-retained", Delivery::Local);
    let refs = git(&world.remote, &["show-ref"]);
    let item = world.queue(
        "Write answer",
        "RUN: printf 'answer\\n' > answer.txt\nSAY: wrote answer",
        |_| {},
    );
    let daemon = world.start().await;
    let first = world.wait_item(item.id, ItemState::Succeeded).await;
    let event = notice(&world, item.id, "wrote answer").await;
    println!("Retained: {event}");
    assert!(event.contains("1 uncommitted file remains."), "{event}");
    assert!(event.contains("outside the branch tip"), "{event}");
    assert!(event.contains("`aeon show 1`"), "{event}");
    assert!(event.contains("If a commit is needed, use `aeon retry 1 --message TEXT`"), "{event}");

    let (ok, json) = world.aeon(&["show", "1"]);
    assert!(ok, "{json}");
    let shown: serde_json::Value = serde_json::from_str(&json).unwrap();
    let dir = shown["worktree"].as_str().unwrap();
    let worktree = Path::new(dir);
    let branch = first.branch.as_deref().unwrap();
    let base = first.start_sha.as_deref().unwrap();
    assert_eq!(git(&world.repo, &["rev-parse", branch]), base);
    assert_eq!(git(worktree, &["status", "--porcelain"]), "?? answer.txt");
    let unchanged = world.store().item(item.id).unwrap();
    assert_eq!((unchanged.state, unchanged.attempt), (ItemState::Succeeded, 1));
    assert_eq!(first.commit_sha, None);
    let (code, diff) = http(daemon.addr, "GET", "/api/items/1/diff", None).await;
    assert_eq!(code, 200);
    assert_eq!(diff["to"], "worktree");
    assert!(diff["diff"].as_str().unwrap().contains("+answer"), "{diff}");

    let message = "Commit the existing requested file locally.\n\
                   RUN: test \"$(cat answer.txt)\" = answer && git add answer.txt && git commit -qm answer\n\
                   SAY: committed answer";
    let (ok, result) = world.aeon(&["retry", "1", "--message", message]);
    assert!(ok, "{result}");
    let second = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(second.attempt, 2);
    assert_eq!(second.session, first.session);
    assert_eq!(second.branch, first.branch);
    assert_eq!(second.worktree, first.worktree);
    let sha = second.commit_sha.as_deref().unwrap();
    assert_eq!(git(&world.repo, &["rev-parse", branch]), sha);
    let patch = git(&world.repo, &["diff", base, sha]);
    assert!(patch.contains("new file mode") && patch.contains("+answer"), "{patch}");
    let event = notice(&world, item.id, "committed answer").await;
    println!("Recovered: {event}");
    assert!(event.contains(sha) && !event.contains("aeon retry"), "{event}");
    assert_eq!(git(&world.repo, &["rev-parse", "main"]), base);
    assert_eq!(git(&world.remote, &["show-ref"]), refs);
    assert!(world.gh_log().is_empty());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn local_completion_respects_reports_drafts_and_partial_work() {
    let world = World::new("local-delivery-controls", Delivery::Local);
    let daemon = world.start().await;
    let review = world.queue("Review", "SAY: already correct", |_| {});
    let review = world.wait_item(review.id, ItemState::Succeeded).await;
    let event = notice(&world, review.id, "already correct").await;
    println!("Report only: {event}");
    assert_eq!(review.commit_sha, None);
    assert!(!event.contains("aeon retry") && !event.contains("worktree"), "{event}");
    let dir = Path::new(review.worktree.as_deref().unwrap());
    wait_for("clean worktree removal", || (!dir.exists()).then_some(())).await;

    let draft = world.queue(
        "Draft",
        "Keep this draft uncommitted.\nRUN: echo draft > draft.txt\nSAY: kept the draft",
        |_| {},
    );
    let draft = world.wait_item(draft.id, ItemState::Succeeded).await;
    let event = notice(&world, draft.id, "kept the draft").await;
    println!("Explicit draft: {event}");
    let dir = draft.worktree.as_deref().unwrap();
    let prompt = fs::read_to_string(format!("{dir}.prompts.log")).unwrap();
    assert!(prompt.contains("Keep this draft uncommitted."), "{prompt}");
    assert!(prompt.contains("Honor draft and no-commit requests."), "{prompt}");
    assert!(event.contains("If a commit is needed"), "{event}");
    assert_eq!(draft.commit_sha, None);
    assert_eq!(git(Path::new(dir), &["status", "--porcelain"]), "?? draft.txt");

    let partial = world.queue(
        "Partial work",
        "RUN: echo ready > ready.txt && git add ready.txt && git commit -qm ready\n\
         RUN: echo staged > partial.txt && git add partial.txt && echo unstaged >> partial.txt && echo untracked > untracked.txt\n\
         SAY: committed the ready part",
        |_| {},
    );
    let partial = world.wait_item(partial.id, ItemState::Succeeded).await;
    let event = notice(&world, partial.id, "committed the ready part").await;
    println!("Partial work: {event}");
    let sha = partial.commit_sha.as_deref().unwrap();
    let dir = Path::new(partial.worktree.as_deref().unwrap());
    assert!(event.contains(sha) && event.contains("2 uncommitted files remain."), "{event}");
    assert!(event.contains("`aeon show 3`"), "{event}");
    assert_eq!(git(dir, &["diff", "--name-only", "HEAD^", "HEAD"]), "ready.txt");
    assert_eq!(git(dir, &["status", "--porcelain"]), "AM partial.txt\n?? untracked.txt");
    assert_eq!(git(dir, &["show", ":partial.txt"]), "staged");
    assert_eq!(fs::read_to_string(dir.join("partial.txt")).unwrap(), "staged\nunstaged\n");
    assert_eq!(fs::read_to_string(dir.join("untracked.txt")).unwrap(), "untracked\n");
    for id in [review.id, draft.id, partial.id] {
        let item = world.store().item(id).unwrap();
        assert_eq!((item.state, item.attempt), (ItemState::Succeeded, 1));
    }
    daemon.stop().await.unwrap();
}
