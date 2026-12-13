//! The orchestrator's follow-up with a finished worker, in the worker's own session.

mod common;

use std::fs;
use std::process::{Child, Command, Stdio};

use agora::model::{Delivery, FollowUp, Item, ItemState};
use common::{World, agora_bin, git, wait_for};

/// The orchestrator's next replies, one line each; `\n` breaks lines inside a reply.
fn replies(world: &World, lines: &[&str]) {
    fs::write(world.home.join("follow-ups"), format!("{}\n", lines.join("\n"))).unwrap();
}

/// What the fake Pneuma was sent in `item`'s worktree: a header and a prompt per run.
fn worker_runs(item: &Item) -> Vec<(String, String)> {
    let log = format!("{}.prompts.log", item.worktree.as_deref().unwrap());
    let logged = fs::read_to_string(log).unwrap();
    logged
        .split("=== ")
        .skip(1)
        .map(|run| {
            let (header, prompt) = run.split_once('\n').unwrap();
            (header.to_string(), prompt.to_string())
        })
        .collect()
}

fn orchestrator_runs(world: &World) -> Vec<String> {
    let log = fs::read_to_string(world.home.join("follow-ups.log")).unwrap_or_default();
    log.split("=== ").skip(1).map(str::to_string).collect()
}

async fn succeeded(world: &World, title: &str, brief: &str) -> Item {
    let item = world.queue(title, brief, |_| {});
    world.wait_item(item.id, ItemState::Succeeded).await
}

fn shipped_file(world: &World, item: &Item, file: &str) -> String {
    let branch = item.branch.as_deref().unwrap();
    git(&world.remote, &["show", &format!("{branch}:{file}")])
}

#[tokio::test(flavor = "multi_thread")]
async fn the_orchestrator_follows_up_in_the_workers_own_session() {
    let world = World::new("followup", Delivery::Push);
    let message = "Please commit your work.\nRUN: git add -A && git commit -qm 'feat: add x'\n\
                   SAY: committed x.txt";
    replies(&world, &[&message.replace('\n', "\\n")]);
    let brief = "RUN: echo x > x.txt\n\nSAY: edited x.txt\n";
    let daemon = world.start().await;
    let item = succeeded(&world, "Add an example file", brief).await;
    daemon.stop().await.unwrap();

    let runs = worker_runs(&item);
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert_eq!(runs[0].1, format!("{brief}\n"), "the first message is the brief, byte for byte");
    let session = |header: &str| header.split(' ').next().unwrap().to_string();
    assert_eq!(session(&runs[1].0), session(&runs[0].0), "the same session");
    assert!(runs[1].0.contains("resumed=yes"), "{}", runs[1].0);
    assert_eq!(runs[1].1, format!("{message}\n"), "the orchestrator's words, verbatim");

    let asked = orchestrator_runs(&world);
    assert_eq!(asked.len(), 2, "{asked:#?}");
    for expected in [brief, "delivery push", "## The worker's reply\nedited x.txt", "files: 1"] {
        assert!(asked[0].contains(expected), "missing {expected:?}: {}", asked[0]);
    }
    assert!(asked[1].contains("resumed=yes"), "one discussion per item: {}", asked[1]);
    assert!(asked[1].contains("## The worker's reply\ncommitted x.txt"), "{}", asked[1]);
    assert!(asked[1].contains("feat: add x\nUncommitted files: 0"), "{}", asked[1]);

    assert_eq!(item.result.as_deref(), Some("committed x.txt"));
    let branch = item.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["log", "-1", "--format=%s", branch]), "feat: add x");
    let expected = FollowUp {
        limit: 3,
        exchanges: 1,
        first_tokens: 100,
        first_cost_usd: None,
        worker_tokens: 100,
        worker_cost_usd: None,
        orchestrator_tokens: 20,
        orchestrator_cost_usd: None,
    };
    assert_eq!((item.follow_up, item.tokens), (Some(expected), 220));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_commit_from_the_follow_up_agora_still_commits() {
    let world = World::new("followup-fallback", Delivery::Push);
    let daemon = world.start().await;

    replies(&world, &["Anything left?\\nSAY: nothing left"]);
    let quiet = succeeded(&world, "No commit", "RUN: echo one > one.txt\nSAY: edited").await;
    assert_eq!(quiet.result.as_deref(), Some("nothing left"));
    assert_eq!(shipped_file(&world, &quiet, "one.txt"), "one");

    replies(&world, &["Commit it.\\nFAIL: the engine broke"]);
    let broken = succeeded(&world, "Failed follow-up", "RUN: echo two > two.txt\nSAY: ok").await;
    let report = broken.result.as_deref().unwrap();
    assert_eq!(report, "ok\n\n[agora] the follow-up run failed: the engine broke");
    assert_eq!(shipped_file(&world, &broken, "two.txt"), "two");

    replies(&world, &["Commit it.\\nEXIT"]);
    let dead = succeeded(&world, "Dead follow-up", "RUN: echo 4 > 4.txt\nSAY: ok").await;
    let record = dead.follow_up.unwrap();
    assert_eq!((record.worker_tokens, dead.tokens), (100, 210), "what it streamed counts");

    // The same, when the lost run's usage event carries a cost, on either side.
    let priced = "Commit it.\\nCOST: 3\\nUSED_OUTPUT: 120\\nEXIT";
    for (title, reply, worker, orchestrator) in
        [("Priced worker", priced, 200, 10), ("Priced orchestrator", "DIE", 0, 10)]
    {
        replies(&world, &[reply]);
        let item = world.queue(title, &format!("RUN: echo p > {worker}.txt\nSAY: ok"), |new| {
            new.spend_limit_usd = Some(2.0);
        });
        let lost = world.wait_item(item.id, ItemState::Succeeded).await;
        let record = lost.follow_up.unwrap();
        let spent = (record.worker_tokens, record.orchestrator_tokens);
        assert_eq!((spent, lost.cost_usd), ((worker, orchestrator), Some(3.0)), "{title}");
        let report = lost.result.unwrap();
        assert!(report.ends_with("spend limit $2.00 reached at $3.00"), "{report}");
    }

    replies(&world, &["Commit it.\\nCOST: 3"]);
    let item = world.queue("Costly follow-up", "RUN: echo 3 > 3.txt\nSAY: ok", |new| {
        new.spend_limit_usd = Some(2.0);
    });
    let costly = world.wait_item(item.id, ItemState::Succeeded).await;
    let report = costly.result.as_deref().unwrap();
    assert!(report.ends_with("[agora] spend limit $2.00 reached at $3.00"), "{report}");
    assert_eq!(shipped_file(&world, &costly, "3.txt"), "3");
    let events = world.store().events(0, 1000).unwrap();
    assert!(events.iter().any(|e| e.kind == "limit" && e.item_id == Some(costly.id)));
    daemon.stop().await.unwrap();
}

/// Runs an item whose first turn cost $0.50 until its spend limit ends the follow-up.
async fn over_limit_after_a_priced_first_turn(world: &World, title: &str, limit: f64) -> Item {
    let item = world.queue(title, "COST: 0.5\nSAY: ok", |new| {
        new.spend_limit_usd = Some(limit);
    });
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    let report = done.result.as_deref().unwrap();
    let note = format!("spend limit ${limit:.2} reached at ");
    assert!(report.contains(&note), "{title}: {report}");
    done
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_priced_worker_follow_up_is_counted_in_full_after_a_priced_first_turn() {
    let world = World::new("followup-lost-worker", Delivery::Local);
    replies(&world, &["Commit it.\\nCOST: 3\\nUSED_OUTPUT: 1220\\nEXIT"]);
    let daemon = world.start().await;
    let item = over_limit_after_a_priced_first_turn(&world, "Lost worker", 3.2).await;
    daemon.stop().await.unwrap();

    let record = item.follow_up.unwrap();
    assert_eq!((record.first_tokens, record.first_cost_usd), (100, Some(0.5)));
    assert_eq!((record.worker_tokens, record.worker_cost_usd), (1300, Some(3.0)));
    assert_eq!((item.tokens, item.cost_usd), (1410, Some(3.5)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_priced_orchestrator_follow_up_is_counted_in_full_after_a_priced_exchange() {
    let world = World::new("followup-lost-orchestrator", Delivery::Local);
    replies(&world, &["Keep going.\\nPRICE: 0.5\\nSAY: more", "DIE"]);
    let daemon = world.start().await;
    let item = over_limit_after_a_priced_first_turn(&world, "Lost orchestrator", 3.7).await;
    daemon.stop().await.unwrap();

    let record = item.follow_up.unwrap();
    assert_eq!((record.orchestrator_tokens, record.orchestrator_cost_usd), (20, Some(3.5)));
    assert_eq!((item.tokens, item.cost_usd), (220, Some(4.0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_or_cancelled_run_gets_no_follow_up() {
    let world = World::new("followup-failed", Delivery::Local);
    let daemon = world.start().await;
    let failed = world.queue("Fails", "FAIL: boom", |_| {});
    let failed = world.wait_item(failed.id, ItemState::Failed).await;
    let dead = world.queue("Dies", "EXIT", |_| {});
    let dead = world.wait_item(dead.id, ItemState::Failed).await;
    let slow = world.queue("Cancelled", "SLEEP: 60", |_| {});
    let running = world.wait_item(slow.id, ItemState::Running).await;
    wait_for("the worker to start", || world.store().item(running.id).unwrap().session.map(|_| ()))
        .await;
    world.store().cancel_item(slow.id).unwrap();
    let cancelled = world.wait_item(slow.id, ItemState::Cancelled).await;
    daemon.stop().await.unwrap();

    assert_eq!(orchestrator_runs(&world), Vec::<String>::new());
    for item in [failed, dead, cancelled] {
        assert_eq!(worker_runs(&item).len(), 1, "{}", item.title);
        let record = item.follow_up.expect("the mode is recorded for every run");
        assert_eq!((record.limit, record.exchanges), (3, 0));
        assert!(item.tokens > 0, "{} ran", item.title);
        assert_eq!(record.first_tokens, item.tokens, "{}", item.title);
    }
}

/// A daemon of this test's own, killed however the test ends.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        self.0.kill().and_then(|()| self.0.wait()).expect("could not stop the test's daemon");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_stops_the_orchestrator_left_in_the_middle_of_a_follow_up() {
    let world = World::new("followup-killed", Delivery::Local);
    replies(&world, &["HANG"]);
    let store = world.store();
    let item = world.queue("Survives a crash", "SAY: done", |_| {});
    let mut serve = Command::new(agora_bin());
    serve.arg("--home").arg(&world.home).args(["serve", "--port", "0", "--pneuma"]);
    let first = KillOnDrop(serve.arg(&world.pneuma).stdout(Stdio::null()).spawn().unwrap());
    wait_for("the orchestrator's follow-up", || {
        (!orchestrator_runs(&world).is_empty()).then_some(())
    })
    .await;
    let reviewer = wait_for("its process to be recorded", || {
        let pid = store.item(item.id).unwrap().pid? as i32;
        let cmdline = fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
        cmdline.contains("/orchestrator\0").then_some(pid)
    })
    .await;
    drop(first);
    assert!(agora::pneuma::is_alive(reviewer), "the run outlives its daemon");

    let daemon = world.start().await;
    world.wait_item(item.id, ItemState::Succeeded).await;
    assert!(!agora::pneuma::is_alive(reviewer), "the stale orchestrator was stopped");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orchestrator_that_keeps_asking_is_cut_off_at_the_limit() {
    let world = World::new("followup-limit", Delivery::Local);
    replies(&world, &["Keep going.\\nSAY: more"; 6]);
    let daemon = world.start().await;
    let item = succeeded(&world, "Endless", "SAY: done").await;
    daemon.stop().await.unwrap();

    assert_eq!(worker_runs(&item).len(), 4, "the brief and three follow-ups");
    assert_eq!(orchestrator_runs(&world).len(), 3, "no orchestrator run past the limit");
    assert_eq!(item.follow_up.unwrap().exchanges, 3);
    let note = "more\n\n[agora] delivered after the follow-up limit of 3 exchange(s)";
    assert_eq!(item.result.as_deref(), Some(note));
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_ups_can_be_turned_off() {
    let world = World::new("followup-off", Delivery::Local);
    world.store().set_setting("follow_up_limit", "0").unwrap();
    assert!(world.store().set_setting("follow_up_limit", "-1").is_err());
    let daemon = world.start().await;
    let item = succeeded(&world, "Alone", "SAY: done").await;
    daemon.stop().await.unwrap();

    assert_eq!(orchestrator_runs(&world), Vec::<String>::new());
    assert_eq!(worker_runs(&item).len(), 1);
    let record = item.follow_up.unwrap();
    assert_eq!((record.limit, record.exchanges, record.first_tokens), (0, 0, 100));
}
