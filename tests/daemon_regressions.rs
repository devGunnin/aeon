mod common;

use std::sync::Arc;
use std::time::Duration;

use aeon::context::ORCHESTRATOR_PROMPT;
use aeon::items::outcome_line;
use aeon::model::{Delivery, ItemState};
use common::{World, http, wait_for};
use futures_util::StreamExt;
use serde_json::json;

#[tokio::test]
async fn shutdown_releases_idle_websocket_clients() {
    let world = World::new("shutdown-socket", Delivery::Local);
    let daemon = world.start().await;
    let ctx = Arc::downgrade(&daemon.ctx);
    let url = format!("ws://{}/api/ws", daemon.addr);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let greeting = socket.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(greeting.contains("hello"));
    daemon.stop().await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(1),
        wait_for("release", || (ctx.strong_count() == 0).then_some(())),
    )
    .await
    .expect("idle socket kept daemon state alive");
}

#[tokio::test]
async fn changing_engines_starts_a_new_session_with_the_system_prompt() {
    let world = World::new("engine-change", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    for (engine, model) in [
        ("claude-code", "opus"),
        ("codex", "gpt-6.3-astra"),
        ("agy", "gemini-4-neon"),
        ("claude-code", "opus"),
    ] {
        store
            .set_settings(&[("orchestrator_engine", engine), ("orchestrator_model", model)])
            .unwrap();
        store.post_chat("operator", "hello", false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    }
    daemon.stop().await.unwrap();
    let runs = world.orchestrator_prompts();
    assert_eq!(runs.len(), 4);
    for (run, system) in runs.iter().zip(world.orchestrator_systems()) {
        assert!(run.contains("resumed= "), "{run}");
        assert!(run.contains("# Session start"));
        assert_eq!(system.matches(ORCHESTRATOR_PROMPT).count(), 1, "{system}");
    }
    let file = world.home.join("orchestrator/AGENTS.md");
    assert!(!file.exists(), "Claude Code has a system prompt instead");
}

#[tokio::test]
async fn codex_orchestrator_counts_prior_turns_and_helpers_once() {
    let world = World::new("codex-usage", Delivery::Local);
    let store = world.store();
    store
        .set_settings(&[("orchestrator_engine", "codex"), ("orchestrator_model", "gpt-6.3-astra")])
        .unwrap();
    let daemon = world.start().await;
    for total in ["TOTAL_TOKENS: 120", "TOTAL_TOKENS: 150\nSESSION_TOTAL", "TOTAL_TOKENS: 100"] {
        store.post_chat("operator", &format!("hello\n{total}"), false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    }
    let tokens = daemon.ctx.agents().unwrap()[0].tokens;
    daemon.stop().await.unwrap();
    assert_eq!(world.orchestrator_prompts().len(), 3);
    assert_eq!(tokens, 120 + 50 + 100, "second turn repeats 100 earlier tokens");
}

#[tokio::test]
async fn agy_orchestrator_resumes_and_adds_each_turn() {
    let world = World::new("agy-orchestrator", Delivery::Local);
    let store = world.store();
    store
        .set_settings(&[("orchestrator_engine", "agy"), ("orchestrator_model", "gemini-4-neon")])
        .unwrap();
    let daemon = world.start().await;
    for tokens in ["OWN_TOKENS: 120", "OWN_TOKENS: 30"] {
        store.post_chat("operator", &format!("hello\n{tokens}"), false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    }
    let agent = daemon.ctx.agents().unwrap().remove(0);
    daemon.stop().await.unwrap();
    let runs = world.orchestrator_prompts();
    assert_eq!(runs.len(), 2);
    assert!(runs[0].contains("resumed= "), "{}", runs[0]);
    assert!(runs[1].contains("resumed=yes "), "{}", runs[1]);
    assert_eq!((agent.tokens, agent.cost_usd), (150, None));
}

#[test]
fn invalid_limits_cannot_silently_disable_the_guard() {
    let world = World::new("invalid-guards", Delivery::Local);
    for limit in ["--spend-limit=NaN", "--spend-limit=inf", "--spend-limit=-1", "--time-limit=-1"] {
        let (ok, msg) = world.aeon(&[
            "queue", "--repo", "demo", "--title", "work", "--brief", "go", "--engine", "codex",
            "--model", "m", "--effort", "low", limit,
        ]);
        assert!(!ok, "{limit}: {msg}");
        assert!(msg.contains(limit.split('=').next().unwrap()), "{msg}");
    }
    assert!(world.store().items(true).unwrap().is_empty());
}

#[test]
fn outcome_uses_a_bounded_single_line_title_and_leaves_details_in_show() {
    let world = World::new("outcome-title", Delivery::Local);
    let title = format!("{}\nsecond line", "界".repeat(4000));
    let id = world.queue(&title, "work", |_| {}).id;
    let item = world.store().cancel_item(id).unwrap();
    let line = outcome_line(&item);
    assert_eq!(item.title, title);
    assert!(line.chars().count() < 250 && line.lines().count() == 1);
    assert!(line.ends_with("cancelled (aeon show 1)"));
}

#[tokio::test]
async fn status_counts_history_and_lists_only_open_items_in_priority_order() {
    let world = World::new("status-summary", Delivery::Local);
    let store = world.store();
    store.set_setting("max_agents", "0").unwrap();
    let first = world.queue("low", "go", |_| {});
    world.queue("high", "go", |new| new.priority = 1);
    let last = world.queue("finished", "go", |_| {});
    assert_eq!(store.cancel_item(last.id).unwrap().state, ItemState::Cancelled);
    let daemon = world.start().await;
    wait_for("waiting reason", || store.item(first.id).unwrap().waiting).await;
    let (code, body) = http(daemon.addr, "GET", "/api/status", None).await;
    daemon.stop().await.unwrap();
    assert_eq!(code, 200);
    assert_eq!(
        body["items"],
        json!({"queued":2,"running":0,"shipping":0,"blocked":0,"cancelled":1,"succeeded":0,"failed":0})
    );
    let text = body["text"].as_str().unwrap();
    assert!(
        text.starts_with("Queue: 2 queued, 1 cancelled. Calm mode off.\n#2 queued demo \"high\"")
    );
    assert!(text.ends_with("#1 queued demo \"low\" (agent cap reached (0 of 0))"));
}

#[tokio::test]
async fn replay_skips_old_writes_but_records_new_helper_registrations() {
    let world = World::new("bus-replay-writes", Delivery::Local);
    let journal = world.home.join("bus.jsonl");
    let registration = |id| {
        let event = json!({"type":"register","job":{
            "id":id,"parent":"item-1","engine":"codex","model":"m","effort":"high"
        }});
        format!("{event}\n")
    };
    std::fs::write(&journal, registration("first")).unwrap();
    let store = world.store();
    let daemon = world.start().await;
    wait_for("first note", || store.item_log(1, None, 5).unwrap().pop()).await;
    daemon.stop().await.unwrap();

    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE writes (pos INTEGER);
        CREATE TRIGGER track_cursor BEFORE INSERT ON bus_cursor
        BEGIN INSERT INTO writes VALUES (NEW.position); END;",
    )
    .unwrap();
    let mut log = std::fs::read_to_string(&journal).unwrap();
    log.push_str(&registration("second"));
    std::fs::write(&journal, log).unwrap();
    let daemon = world.start().await;
    wait_for("second note", || (store.item_log(1, None, 5).unwrap().len() == 2).then_some(()))
        .await;
    daemon.stop().await.unwrap();
    let writes: i64 = db.query_row("SELECT COUNT(*) FROM writes", [], |row| row.get(0)).unwrap();
    assert_eq!(writes, 1);
    assert!(store.item_log(1, None, 1).unwrap()[0].text.contains("second"));
}

#[tokio::test]
async fn recovery_starts_the_turn_budget_over() {
    let world = World::new("lost-session-budget", Delivery::Local);
    let store = world.store();
    store.set_setting("max_session_turns", "2").unwrap();
    let daemon = world.start().await;
    for text in ["first", "FAIL_RESUMED: session lost", "next"] {
        store.post_chat("operator", text, false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    }
    daemon.stop().await.unwrap();
    let runs = world.orchestrator_prompts();
    assert_eq!(runs.len(), 4);
    assert!(runs[2].contains("# Session start"));
    assert!(runs[3].contains("resumed=yes"), "replacement session still has a turn left");
}

#[tokio::test]
async fn recent_bounds_only_the_finished_items_and_keeps_queue_order() {
    let world = World::new("recent-items", Delivery::Local);
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    // The oldest item is still open, and the one finished last was not queued last.
    for (state, finished_at) in [
        ("blocked", Some(1)),
        ("succeeded", Some(40)),
        ("failed", Some(20)),
        ("cancelled", Some(30)),
        ("blocked", None),
    ] {
        let id =
            world.queue(state, "work", |new| new.priority = i64::from(state == "cancelled")).id;
        // Waiting on the failed item keeps the blocked ones open while the daemon runs.
        let sql = "UPDATE items SET state = ?2, finished_at = ?3,
                     depends_on = IIF(?2 = 'blocked', '[3]', '[]') WHERE id = ?1";
        db.execute(sql, (id, state, finished_at)).unwrap();
    }
    let daemon = world.start().await;
    for (query, expected) in [
        ("", vec![1, 5]),
        ("?all=true", vec![4, 1, 2, 3, 5]),
        ("?recent=0", vec![1, 5]),
        ("?recent=1", vec![1, 2, 5]),
        ("?recent=2", vec![4, 1, 2, 5]),
        ("?recent=50", vec![4, 1, 2, 3, 5]),
    ] {
        let (status, body) = http(daemon.addr, "GET", &format!("/api/items{query}"), None).await;
        let items = body["items"].as_array().unwrap();
        let ids: Vec<_> = items.iter().map(|item| item["id"].as_i64().unwrap()).collect();
        assert_eq!((status, ids), (200, expected), "{query}");
    }
    daemon.stop().await.unwrap();
}
