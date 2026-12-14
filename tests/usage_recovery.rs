mod common;

use std::fs;
use std::path::Path;

use agora::model::{Delivery, ItemState};
use agora::pneuma;
use agora::shell::Shell;
use common::{World, agora_bin, fake_dir, wait_for};
use serde_json::json;

#[tokio::test]
#[ignore = "needs AGORA_TEST_PNEUMA with R7"]
async fn a_lost_proxy_recovers_the_completed_helpers_usage_once() {
    let mut world = World::new("lost-proxy-usage", Delivery::Local);
    world.pneuma = std::env::var_os("AGORA_TEST_PNEUMA").unwrap().into();
    let brief = "RUN: pneuma run --engine claude-code --model opus --effort low 'SAY: done' \
                 && touch helper-done && sleep 20";
    let item = world.queue("Recover", brief, |new| new.spend_limit_usd = Some(0.01));
    let store = world.store();
    let daemon = world.start().await;
    let proxy = wait_for("completed helper", || {
        let running = store.item(item.id).unwrap();
        let dir = Path::new(running.worktree.as_ref()?);
        (dir.join("helper-done").exists() && running.session.is_some()).then_some(running.pid?)
    })
    .await;
    pneuma::signal(proxy as i32, libc::SIGKILL);
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    daemon.stop().await.unwrap();
    assert_eq!((failed.tokens, failed.cost_usd), (304, Some(0.0125)));
    assert!(failed.commit_sha.is_none());
    let events = store.events(0, 100).unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "limit").count(), 1);
}

#[tokio::test]
#[ignore = "needs AGORA_TEST_PNEUMA with R7"]
async fn restart_recovers_the_completed_helpers_usage_before_resuming() {
    let mut world = World::new("lost-daemon-usage", Delivery::Local);
    world.pneuma = std::env::var_os("AGORA_TEST_PNEUMA").unwrap().into();
    let brief = "RUN: pneuma run --engine claude-code --model opus --effort low 'SAY: done' \
                 && touch helper-done && sleep 20";
    let item = world.queue("Resume", brief, |_| {});
    let store = world.store();
    let path = Shell::with_path_prefix(&[fake_dir()]).unwrap().path.unwrap();
    let mut first = tokio::process::Command::new(agora_bin())
        .arg("--home")
        .arg(&world.home)
        .args(["serve", "--port", "0", "--pneuma"])
        .arg(&world.pneuma)
        .env("PATH", path)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for("completed helper", || {
        let running = store.item(item.id).unwrap();
        let dir = Path::new(running.worktree.as_ref()?);
        (dir.join("helper-done").exists() && running.session.is_some()).then_some(())
    })
    .await;
    first.kill().await.unwrap();

    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(done.attempt, 2);
    assert_eq!((done.tokens, done.cost_usd), (608, Some(0.025)));
}

fn interrupted_run(name: &str, cost: Option<f64>) -> World {
    let world = World::new(name, Delivery::Local);
    let store = world.store();
    store.set_setting("max_agents", "0").unwrap();
    let item = world.queue("Reconcile", "go", |new| new.spend_limit_usd = Some(0.2));
    assert!(store.start_item(item.id).unwrap());
    let db = rusqlite::Connection::open(world.home.join("agora.db")).unwrap();
    db.execute_batch(
        "UPDATE items SET session = 'session', tokens = 125, cost_usd = 1.25 WHERE id = 1;
         INSERT INTO running_usage VALUES (1, 1, 100, 1.0, 0);",
    )
    .unwrap();
    let done = json!({"type":"done","status":"cancelled","session":"session","id":"item-1",
        "tokens":{"input":25},"total_tokens":30,"total_cost_usd":cost});
    fs::write(world.home.join("bus.result"), done.to_string()).unwrap();
    world
}

#[tokio::test]
async fn an_unpriced_result_keeps_the_interrupted_runs_known_spend() {
    let world = interrupted_run("lost-price", None);
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (130, Some(1.25)));
    assert_eq!(result.state, ItemState::Failed);
    assert!(result.error.unwrap().contains("spend limit"));
}

#[tokio::test]
async fn cancellation_during_recovery_keeps_the_totals_and_wakes_once() {
    let world = interrupted_run("late-recovery-cancel", Some(0.25));
    let hold = world.home.join("bus.hold");
    fs::write(&hold, "").unwrap();
    let daemon = world.start().await;
    wait_for("result request", || world.home.join("bus.waiting").exists().then_some(())).await;
    let store = world.store();
    assert!(store.cancel_item(1).unwrap().cancel_requested);
    fs::remove_file(hold).unwrap();
    daemon.stop().await.unwrap();
    let result = store.item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (130, Some(1.25)));
    assert_eq!(result.state, ItemState::Cancelled);
    let inbox = store.undelivered_chat().unwrap();
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].text.contains("cancelled"));
}

#[tokio::test]
async fn a_partial_lifetime_reading_cannot_lower_the_codex_baseline() {
    let world = interrupted_run("partial-codex-usage", Some(0.25));
    let db = rusqlite::Connection::open(world.home.join("agora.db")).unwrap();
    db.execute_batch(
        "UPDATE items SET engine = 'codex' WHERE id = 1;
         UPDATE running_usage SET session_tokens = 100 WHERE item_id = 1;",
    )
    .unwrap();
    let path = world.home.join("bus.result");
    let mut done: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    done["warning"] = json!("incomplete: token counts include the session's earlier runs");
    fs::write(path, done.to_string()).unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!(result.tokens, 105, "only the five helper tokens are new");
    let sql = "SELECT tokens FROM codex_session_usage WHERE item_id = 1";
    let baseline: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(baseline, 100, "a later complete reading would count old tokens again");
}

#[tokio::test]
async fn recovering_a_priced_claude_result_uses_the_pre_run_session_checkpoint() {
    let world = interrupted_run("interrupted-claude", Some(0.6875));
    let db = rusqlite::Connection::open(world.home.join("agora.db")).unwrap();
    // At launch the item included 20 helper tokens and $0.50 of helper costs.
    db.execute_batch(
        "UPDATE running_usage SET session_tokens = 80 WHERE item_id = 1;
         UPDATE items SET cost_usd = 1.125 WHERE id = 1;
         INSERT INTO claude_session_usage VALUES (1, 'session', 105, 0.625, 0.5);",
    )
    .unwrap();
    let path = world.home.join("bus.result");
    let mut done: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    done["tokens"]["input"] = json!(105);
    done["total_tokens"] = json!(110);
    done["cost_usd"] = json!(0.625);
    fs::write(path, done.to_string()).unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (130, Some(1.1875)));
    assert_eq!(result.state, ItemState::Queued, "this run spent less than $0.20");
}
