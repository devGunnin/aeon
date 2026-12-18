mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use aeon::model::{Delivery, ItemState};
use aeon::shell::Shell;
use aeon::tau;
use common::{World, aeon_bin, fake_dir, git, wait_for, worker_notes};
use serde_json::json;

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn a_lost_proxy_recovers_the_completed_helpers_usage_once() {
    let mut world = World::new("lost-proxy-usage", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    let brief = "RUN: tau run --engine claude-code --model opus --effort low 'SAY: done' \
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
    tau::signal(proxy as i32, libc::SIGKILL);
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    daemon.stop().await.unwrap();
    assert_eq!((failed.tokens, failed.cost_usd), (304, Some(0.0125)));
    assert!(failed.commit_sha.is_none());
    let events = store.events(0, 100).unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "limit").count(), 1);
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn restart_recovers_the_completed_helpers_usage_before_resuming() {
    let mut world = World::new("lost-daemon-usage", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    let brief = "RUN: tau run --engine claude-code --model opus --effort low 'SAY: done' \
                 && touch helper-done && sleep 20";
    let item = world.queue("Resume", brief, |_| {});
    let store = world.store();
    let path = Shell::with_path_prefix(&[fake_dir()]).unwrap().path.unwrap();
    let mut first = tokio::process::Command::new(aeon_bin())
        .arg("--home")
        .arg(&world.home)
        .args(["serve", "--port", "0", "--tau"])
        .arg(&world.tau)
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
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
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
async fn recovery_prices_a_stopped_resume_with_no_new_live_cost() {
    let world = interrupted_run("stopped-resume-cost", None);
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch(
        "UPDATE items SET cost_usd = 1.0 WHERE id = 1;
         UPDATE running_usage SET session_tokens = 100 WHERE item_id = 1;
         INSERT INTO claude_session_usage VALUES (1, 'session', 125, 0.5, 0.5);",
    )
    .unwrap();
    let dir = world.home.join("claude/projects/work");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("session.jsonl"),
        r#"{"type":"cost-state","sessionId":"session","totalCostUSD":0.75}"#,
    )
    .unwrap();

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
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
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
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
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

#[tokio::test]
async fn recovery_keeps_the_tokens_missing_from_the_claude_counter() {
    let world = interrupted_run("interrupted-unreported", Some(0.6875));
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    // 60 of the 80 session tokens at launch came from a stopped run Claude never saved.
    db.execute_batch(
        "UPDATE running_usage SET session_tokens = 80 WHERE item_id = 1;
         UPDATE items SET cost_usd = 1.125 WHERE id = 1;
         INSERT INTO claude_session_usage VALUES (1, 'session', 105, 0.625, 0.5);
         INSERT INTO claude_unreported_usage VALUES (1, 'session', 85, 60);",
    )
    .unwrap();
    let path = world.home.join("bus.result");
    let mut done: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    done["tokens"]["input"] = json!(45);
    done["total_tokens"] = json!(50);
    done["cost_usd"] = json!(0.625);
    fs::write(path, done.to_string()).unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (130, Some(1.1875)));
    assert_eq!(result.state, ItemState::Queued);
}

fn append_result(world: &World, id: &str, done: &serde_json::Value) {
    use std::io::Write;

    let journal = world.home.join("bus.jsonl");
    let mut file = fs::OpenOptions::new().create(true).append(true).open(journal).unwrap();
    let job = json!({"id":id,"engine":"claude-code","model":"opus","effort":"low"});
    writeln!(file, "{}", json!({"type":"register","job":job})).unwrap();
    writeln!(file, "{}", json!({"type":"finished","id":id,"done":done,"ts":1})).unwrap();
}

fn worker_result(session: &str, status: &str, tokens: i64, cost: Option<f64>) -> serde_json::Value {
    json!({"type":"done","id":"item-1","session":session,"status":status,"tokens":{"input":tokens},
           "cost_usd":cost,"total_tokens":tokens + 5})
}

#[tokio::test]
async fn interrupted_upgrade_replays_only_prior_own_session_usage() {
    let world = interrupted_run("legacy-interrupted", Some(0.6875));
    append_result(&world, "item-1", &worker_result("older", "ok", 100, Some(1.0)));
    append_result(&world, "item-1", &worker_result("session", "ok", 80, Some(0.5)));
    append_result(&world, "item-1", &worker_result("session", "cancelled", 5, None));
    let mut current = worker_result("session", "cancelled", 105, Some(0.625));
    current["total_cost_usd"] = json!(0.6875);
    append_result(&world, "item-1", &current);
    append_result(&world, "helper", &worker_result("session", "ok", 90, Some(0.875)));
    fs::write(world.home.join("bus.result"), current.to_string()).unwrap();

    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let item = world.store().item(1).unwrap();
    assert_eq!((item.tokens, item.cost_usd), (125, Some(1.1875)));
    assert_eq!(item.state, ItemState::Queued);
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let sql = "SELECT tokens, cost_usd, prior_cost_usd FROM claude_session_usage WHERE item_id=1";
    let saved: (i64, f64, f64) =
        db.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(saved, (105, 0.625, 0.5));
}

#[tokio::test]
async fn missing_legacy_history_charges_the_result_and_seeds_an_own_checkpoint() {
    let world = interrupted_run("legacy-no-history", Some(0.375));
    let mut current = worker_result("session", "cancelled", 40, Some(0.25));
    current["total_cost_usd"] = json!(0.375);
    append_result(&world, "item-1", &current);
    fs::write(world.home.join("bus.result"), current.to_string()).unwrap();

    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let item = world.store().item(1).unwrap();
    assert_eq!((item.tokens, item.cost_usd), (145, Some(1.375)));
    assert_eq!(item.state, ItemState::Failed);
    assert!(item.error.unwrap().contains("spend limit"));
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let sql = "SELECT tokens, cost_usd FROM claude_session_usage WHERE item_id=1";
    let saved: (i64, f64) = db.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(saved, (40, 0.25));
    let sql = "SELECT COUNT(*) FROM item_log WHERE item_id=1 AND text LIKE '%zero prior usage%'";
    assert_eq!(db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 1);
}

#[tokio::test]
async fn legacy_follow_up_recovers_earlier_spend_after_an_unpriced_stop() {
    let world = World::new("legacy-unpriced", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "COST: 0.125\nTOTAL_TOKENS: 450\nTOTAL_COST: 0.75", |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    let session = first.session.unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch("DELETE FROM claude_session_usage").unwrap();
    append_result(&world, "item-1", &worker_result(&session, "ok", 80, Some(0.125)));
    let last = worker_result(&session, "cancelled", 20, None);
    append_result(&world, "item-1", &last);
    fs::write(world.home.join("bus.result"), last.to_string()).unwrap();

    let (ok, text) = world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 120\nCOST: 0.1875"]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((item.tokens, item.cost_usd), (470, Some(0.8125)));
    assert_eq!(item.error, None);
}

#[tokio::test]
async fn several_legacy_runs_can_end_with_a_priced_turn_local_token_report() {
    let world = World::new("legacy-turn-local", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "COST: 0.25\nTOTAL_TOKENS: 250", |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    let session = first.session.unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch(
        "DELETE FROM claude_session_usage;
         UPDATE items SET attempt=2, tokens=275, cost_usd=0.375 WHERE id=1;",
    )
    .unwrap();
    append_result(&world, "item-1", &worker_result(&session, "ok", 100, Some(0.25)));
    let last = worker_result(&session, "ok", 25, Some(0.375));
    append_result(&world, "item-1", &last);
    fs::write(world.home.join("bus.result"), last.to_string()).unwrap();

    let (ok, text) = world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 150\nCOST: 0.5"]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((item.tokens, item.cost_usd), (300, Some(0.5)));
    assert_eq!(item.attempt, 3);
}

#[tokio::test]
async fn legacy_codex_checkpoint_combines_turns_and_flagged_cumulative_reports() {
    let world = World::new("legacy-codex", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "TOTAL_TOKENS: 250", |item| item.engine = "codex".into());
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    let session = first.session.unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch("DELETE FROM codex_session_usage").unwrap();
    append_result(&world, "item-1", &worker_result(&session, "ok", 80, None));
    let mut cumulative = worker_result(&session, "ok", 90, None);
    cumulative["warning"] =
        json!("record missing: token counts include the session's earlier runs");
    append_result(&world, "item-1", &cumulative);
    append_result(&world, "item-1", &worker_result(&session, "ok", 10, None));

    let message = "SESSION_TOTAL\nOWN_TOKENS: 125\nTOTAL_TOKENS: 140";
    let (ok, text) = world.aeon(&["retry", "1", "--message", message]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((item.tokens, item.cost_usd), (290, None));
    let events: Vec<_> =
        world.store().chat(None, 20).unwrap().into_iter().filter(|m| m.role == "event").collect();
    assert_eq!(events.len(), 2);
    assert!(events[1].text.contains(cumulative["warning"].as_str().unwrap()), "{events:?}");
    let sql = "SELECT tokens FROM codex_session_usage WHERE item_id=1";
    assert_eq!(db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 125);
}

#[tokio::test]
async fn an_unavailable_bus_result_does_not_erase_a_live_limit_trip() {
    let world = interrupted_run("lost-limit", None);
    fs::remove_file(world.home.join("bus.result")).unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch(
        "UPDATE running_usage SET session_tokens = 100;
         INSERT INTO claude_session_usage VALUES (1, 'session', 125, 1.25, 1.0);",
    )
    .unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (125, Some(1.25)));
    assert_eq!(result.state, ItemState::Failed);
    assert!(result.error.unwrap().contains("spend limit"));
}

#[tokio::test]
async fn a_resumed_run_that_exactly_reaches_the_spend_limit_is_stopped() {
    let world = interrupted_run("resumed-exact-limit", Some(0.3));
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch(
        "UPDATE running_usage SET cost_usd = 0.2, session_tokens = 100;
         UPDATE items SET cost_usd = 0.3, spend_limit_usd = 0.1;
         INSERT INTO claude_session_usage VALUES (1, 'session', 125, 0.3, 0.2);",
    )
    .unwrap();
    let mut done = worker_result("session", "cancelled", 125, Some(0.3));
    done["total_cost_usd"] = json!(0.3);
    fs::write(world.home.join("bus.result"), done.to_string()).unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    let result = world.store().item(1).unwrap();
    assert_eq!((result.tokens, result.cost_usd), (130, Some(0.3)));
    assert_eq!(result.state, ItemState::Failed);
    assert!(result.error.unwrap().contains("spend limit"));
}

fn lost_client_world(name: &str) -> World {
    let mut world = World::new(name, Delivery::Local);
    std::os::unix::fs::symlink(&world.tau, world.bin.join("tau-fake-serve")).unwrap();
    world.tau = world.bin.join("tau");
    let script = r#"#!/bin/sh
set -eu
[ "$1" = serve ] || [ "${AEON_AGENT:-}" != worker ] && exec tau-fake-serve "$@"
cwd=.
while [ $# -gt 0 ]; do
  case $1 in
    --cwd) cwd=$2; shift 2 ;;
    *) shift ;;
  esac
done
cat >/dev/null
cd "$cwd"
echo "content" > recovered.txt
git add recovered.txt && git commit -qm "add recovered.txt"
printf '%s\n' '{"type":"session","id":"s-recovered"}'
printf '%s\n' '{"type":"usage","input":120,"cost_usd":0.4}'
exit 3
"#;
    fs::write(&world.tau, script).unwrap();
    fs::set_permissions(&world.tau, fs::Permissions::from_mode(0o755)).unwrap();
    let done = json!({
        "type": "done", "id": "item-1", "status": "ok", "session": "s-recovered",
        "tokens": {"input": 120}, "total_tokens": 150,
        "cost_usd": 0.4, "total_cost_usd": 0.5,
        "final_text": "verified report"
    });
    fs::write(world.home.join("bus.result"), done.to_string()).unwrap();
    world
}

#[tokio::test]
async fn a_recovered_completed_worker_result_ships_and_keeps_checks() {
    let world = lost_client_world("recover-worker-ok");
    let item = world.queue("Recover worker", "go", |new| new.spend_limit_usd = Some(0.25));
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((done.tokens, done.cost_usd), (150, Some(0.5)));
    assert!(done.commit_sha.is_some(), "verified worker commit should be shipped");
    let report = done.result.as_deref().unwrap();
    assert_eq!(worker_notes(report), "verified report");
    let store = world.store();
    let events = store.events(0, 100).unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "limit").count(), 1);
    let chat = store.chat(None, 20).unwrap();
    let outcome = chat.iter().find(|m| m.role == "event").expect("outcome chat event");
    assert!(outcome.text.contains("spend limit $0.25 reached at $0.50"), "{}", outcome.text);
}

#[tokio::test]
async fn a_recovered_completed_worker_still_honors_cancellation() {
    let world = lost_client_world("recover-worker-cancel");
    let hold = world.home.join("bus.hold");
    fs::write(&hold, "").unwrap();
    let item = world.queue("Cancel recovered worker", "go", |_| {});
    let daemon = world.start().await;
    wait_for("bus wait", || world.home.join("bus.waiting").exists().then_some(())).await;
    let store = world.store();
    assert!(store.cancel_item(item.id).unwrap().cancel_requested);
    fs::remove_file(hold).unwrap();
    let cancelled = world.wait_item(item.id, ItemState::Cancelled).await;
    daemon.stop().await.unwrap();
    assert_eq!((cancelled.tokens, cancelled.cost_usd), (150, Some(0.5)));
    assert_eq!(cancelled.commit_sha, None);
    let chat = store.chat(None, 20).unwrap();
    let outcome = chat.iter().find(|m| m.role == "event").expect("outcome chat event");
    assert!(outcome.text.contains("cancelled"), "{}", outcome.text);
}

/// An interrupted item #1 whose agent committed, then finished `ok` on the bus.
fn completed_before_restart(name: &str, cost: f64) -> (World, String) {
    let world = interrupted_run(name, Some(cost));
    let store = world.store();
    let branch = "aeon/1-reconcile";
    let dir = world.home.join("worktrees/demo/1");
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    let start = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["worktree", "add", "-b", branch, dir.to_str().unwrap(), &start]);
    fs::write(dir.join("finished.txt"), "done\n").unwrap();
    git(&dir, &["add", "finished.txt"]);
    git(&dir, &["commit", "-qm", "finish before restart"]);
    let head = git(&dir, &["rev-parse", "HEAD"]);
    store.set_workspace(1, branch, "main", &start, dir.to_str().unwrap()).unwrap();
    let done = json!({
        "type": "done", "status": "ok", "session": "session", "id": "item-1",
        "tokens": {"input": 25}, "total_tokens": 30, "total_cost_usd": cost,
        "final_text": "finished before restart"
    });
    fs::write(world.home.join("bus.result"), done.to_string()).unwrap();
    (world, head)
}

#[tokio::test]
async fn restart_recovery_settles_a_completed_worker_without_requeueing() {
    let (world, head) = completed_before_restart("restart-completed-ok", 0.25);
    let daemon = world.start().await;
    let settled = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(settled.attempt, 1, "completed run must not be requeued");
    assert_eq!((settled.tokens, settled.cost_usd), (130, Some(1.25)));
    assert_eq!(settled.commit_sha.as_deref(), Some(head.as_str()));
    assert_eq!(worker_notes(settled.result.as_deref().unwrap()), "finished before restart");
    let store = world.store();
    let events = store.events(0, 100).unwrap();
    assert!(!events.iter().any(|e| e.data["what"] == "requeued"));
    assert_eq!(events.iter().filter(|e| e.kind == "limit").count(), 1);
    let chat = store.chat(None, 20).unwrap();
    let outcome = chat.iter().find(|m| m.role == "event").expect("outcome chat event");
    assert!(outcome.text.contains("spend limit $0.20 reached at $0.25"), "{}", outcome.text);
}

#[tokio::test]
async fn restart_recovery_keeps_the_delivery_notes_and_reports_the_spend() {
    let (world, head) = completed_before_restart("restart-completed-elsewhere", 0.25);
    git(&world.home.join("worktrees/demo/1"), &["checkout", "-q", "-b", "elsewhere"]);
    let daemon = world.start().await;
    let settled = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((settled.attempt, settled.commit_sha.as_deref()), (1, Some(head.as_str())));
    let chat = world.store().chat(None, 20).unwrap();
    let outcome = chat.iter().find(|m| m.role == "event").expect("outcome chat event");
    assert!(outcome.text.contains("not on the item's branch"), "{}", outcome.text);
    assert!(outcome.text.contains("The work is kept."), "{}", outcome.text);
    assert!(outcome.text.contains("spend limit $0.20 reached at $0.25"), "{}", outcome.text);
}

#[tokio::test]
async fn restart_recovery_keeps_a_cancel_of_a_completed_run() {
    let (world, _) = completed_before_restart("restart-completed-cancel", 0.15);
    assert!(world.store().cancel_item(1).unwrap().cancel_requested);
    let daemon = world.start().await;
    let cancelled = world.wait_item(1, ItemState::Cancelled).await;
    daemon.stop().await.unwrap();
    assert_eq!((cancelled.attempt, cancelled.commit_sha), (1, None));
}
