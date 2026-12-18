mod common;

use aeon::model::{Delivery, ItemState};
use common::{World, wait_for};

#[tokio::test]
async fn resumed_claude_worker_only_spends_the_increment() {
    let world = World::new("claude-session-spend", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Layout", "OWN_TOKENS: 1690954\nCOST: 0.03546514", |item| {
        item.spend_limit_usd = Some(0.04);
    });
    let first = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((first.tokens, first.cost_usd), (1_690_954, Some(0.03546514)));
    daemon.stop().await.unwrap();

    let follow_up = "OWN_TOKENS: 2004551\nCOST: 0.04138490\nSAY: updated";
    let (ok, text) = world.aeon(&["retry", "1", "--message", follow_up]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    println!("worker {} tokens, ${:.8}, {:?}", last.tokens, last.cost_usd.unwrap(), last.error);
    assert_eq!((last.tokens, last.cost_usd), (2_004_551, Some(0.04138490)));
    assert_eq!(last.error, None);
    let report = last.result.as_deref().unwrap();
    assert!(report.starts_with("No new commit."), "{report}");
    assert_eq!(common::worker_notes(report), "updated");
    assert!(!world.store().events(0, 100).unwrap().iter().any(|e| e.kind == "limit"));
}

/// The release benchmark's layout worker: Claude's counter omitted the timed-out run.
#[tokio::test]
async fn an_unsaved_interrupted_claude_run_is_counted_once_across_resumes() {
    let world = World::new("claude-unsaved-interruption", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Layout", "OWN_TOKENS: 26303338\nSLEEP: 30\nUNSAVED", |item| {
        item.time_limit_secs = Some(1);
    });
    let timed_out = world.wait_item(1, ItemState::Failed).await;
    assert_eq!(timed_out.tokens, 26_303_338);
    let (ok, text) = world.aeon(&["retry", "1"]);
    assert!(ok, "{text}");
    let retried = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(retried.tokens, 26_303_438, "the resumed counter restarts at 100");
    let follow_up = "OWN_TOKENS: 5834918\nCOST: 0.05";
    let (ok, text) = world.aeon(&["retry", "1", "--message", follow_up]);
    assert!(ok, "{text}");
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    println!("item total {} tokens", last.tokens);
    // The follow-up's counter covers the retry's 100 tokens but not the timed-out run.
    assert_eq!((last.tokens, last.cost_usd), (26_303_338 + 100 + 5_834_818, Some(0.05)));
}

#[tokio::test]
async fn claude_orchestrator_keeps_helpers_separate_across_resumes_and_rotation() {
    let world = World::new("claude-session-turns", Delivery::Local);
    let store = world.store();
    store.set_setting("max_session_turns", "3").unwrap();
    let daemon = world.start().await;
    let mut totals = Vec::new();
    for message in [
        "OWN_TOKENS: 44704\nCOST: 0.25\nTOTAL_TOKENS: 44724\nTOTAL_COST: 0.75",
        "OWN_TOKENS: 95100\nCOST: 0.375\nTOTAL_TOKENS: 95130\nTOTAL_COST: 0.5",
        "OWN_TOKENS: 95100\nCOST: 0.375",
        "OWN_TOKENS: 100\nCOST: 0.125",
    ] {
        store.post_chat("operator", message, false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
        let agent = &daemon.ctx.agents().unwrap()[0];
        totals.push((agent.tokens, agent.cost_usd.unwrap()));
    }
    daemon.stop().await.unwrap();
    assert_eq!(world.orchestrator_prompts().len(), 4);
    assert_eq!(totals, [(44_724, 0.75), (95_150, 1.0), (95_150, 1.0), (95_250, 1.125)]);
}

#[tokio::test]
async fn an_older_item_uses_the_workers_last_bus_result_without_helpers() {
    let world = World::new("legacy-claude", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "COST: 0.25\nTOTAL_TOKENS: 450\nTOTAL_COST: 0.75", |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute_batch("DROP TABLE claude_session_usage").unwrap();
    let previous = serde_json::json!({
        "type": "done", "status": "ok", "session": first.session, "id": "item-1",
        "tokens": {"input": 100}, "cost_usd": 0.25,
        "total_tokens": 450, "total_cost_usd": 0.75,
    });
    std::fs::write(world.home.join("bus.result"), previous.to_string()).unwrap();
    let (ok, text) = world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 200\nCOST: 0.5"]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((last.tokens, last.cost_usd), (550, Some(1.0)));
    assert_eq!(last.error, None);
}

#[tokio::test]
async fn a_turn_local_claude_token_fallback_still_has_cumulative_cost() {
    let world = World::new("claude-turn-local", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    let mut totals = Vec::new();
    for message in [
        "OWN_TOKENS: 100\nCOST: 0.25",
        "OWN_TOKENS: 25\nCOST: 0.375\nTOTAL_TOKENS: 30\nTOTAL_COST: 0.5",
        "OWN_TOKENS: 150\nCOST: 0.5",
    ] {
        store.post_chat("operator", message, false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
        let agent = &daemon.ctx.agents().unwrap()[0];
        totals.push((agent.tokens, agent.cost_usd.unwrap()));
    }
    daemon.stop().await.unwrap();
    assert_eq!(world.orchestrator_prompts().len(), 3);
    assert_eq!(totals, [(100, 0.25), (130, 0.5), (155, 0.625)]);
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn claude_message_usage_exposes_a_missing_model_total_on_resume() {
    let mut world = World::new("claude-no-model-total", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    std::fs::write(world.home.join("omit-model-usage"), "").unwrap();
    let daemon = world.start().await;
    world.queue("Work", "SAY: first", |_| {});
    let first = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((first.tokens, first.cost_usd), (304, Some(0.0125)));
    let (ok, text) = world.aeon(&["retry", "1", "--message", "SAY: next"]);
    assert!(ok, "{text}");
    let next = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((next.tokens, next.cost_usd), (608, Some(0.025)));
}

/// agy reports only each run's own tokens and no cost, so resumed runs simply add up.
#[tokio::test]
async fn resumed_agy_worker_adds_each_runs_own_tokens() {
    let world = World::new("agy-session-usage", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Review", "OWN_TOKENS: 120", |item| item.engine = "agy".into());
    let first = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((first.tokens, first.cost_usd), (120, None));

    let (ok, text) = world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 30"]);
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(last.session, first.session);
    assert_eq!((last.tokens, last.cost_usd), (150, None));
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let sql = "SELECT tokens FROM codex_session_usage WHERE item_id = 1";
    assert_eq!(db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap(), 150);
}

#[tokio::test]
async fn an_uncounted_orchestrator_turn_is_reported_and_not_resumed() {
    let world = World::new("orchestrator-uncounted", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    let mut totals = Vec::new();
    for message in [
        "Record the choice.\nOWN_TOKENS: 500\nCOST: 0.25\nTOTAL_TOKENS: 100\nSAY: Birch selected",
        "COST: 0.125\nSAY: next",
        "COST: 0.375\nSAY: last",
    ] {
        store.post_chat("operator", message, false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
        let agent = &daemon.ctx.agents().unwrap()[0];
        totals.push((agent.tokens, agent.cost_usd));
    }
    daemon.stop().await.unwrap();
    let chat = store.chat(None, 10).unwrap();
    let notices: Vec<_> = chat.iter().filter(|m| m.role == "system").collect();
    assert_eq!(notices.len(), 1, "{chat:?}");
    assert!(notices[0].text.contains("invalid agent or helper token count"));
    let replies: Vec<_> =
        chat.iter().filter(|m| m.role == "orchestrator").map(|m| m.text.as_str()).collect();
    assert_eq!(replies, ["Birch selected", "next", "last"]);
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[1].contains(" resumed= ") && prompts[1].contains("# Session start"));
    assert!(prompts[1].contains("operator: Record the choice."));
    assert!(prompts[1].contains("orchestrator: Birch selected"));
    assert!(prompts[2].contains(" resumed=yes "));
    assert_eq!(totals, [(500, Some(0.25)), (600, Some(0.375)), (700, Some(0.625))]);
}

#[tokio::test]
async fn a_cancelled_claude_run_records_the_cost_the_cli_saved_and_a_retry_adds_only_its_own() {
    let world = World::new("claude-cancelled-cost", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Stopped", "OWN_TOKENS: 18612945\nSAVED_COST: 9.75\nSLEEP: 30", |_| {});
    world.queue("Nothing saved", "SLEEP: 30", |_| {});
    let store = world.store();
    for id in [1, 2] {
        wait_for("usage", || (store.item(id).unwrap().tokens > 0).then_some(())).await;
        assert!(world.aeon(&["cancel", &id.to_string()]).0);
    }
    let stopped = world.wait_item(1, ItemState::Cancelled).await;
    assert_eq!((stopped.tokens, stopped.cost_usd), (18_612_945, Some(9.75)));
    let unknown = world.wait_item(2, ItemState::Cancelled).await;
    assert_eq!((unknown.tokens, unknown.cost_usd), (100, None));
    let says_so = |id| {
        let log = store.item_log(id, None, 100).unwrap();
        log.iter().any(|line| line.text.contains("the stopped run's cost is unknown"))
    };
    assert_eq!((says_so(1), says_so(2)), (false, true));

    // The resumed session's total includes the stopped run, as Claude Code reports it.
    assert!(world.aeon(&["retry", "1"]).0);
    let retried = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((retried.tokens, retried.cost_usd), (18_613_045, Some(9.75)));
    let (ok, text) = world.aeon(&["retry", "1", "--message", "OWN_TOKENS: 18613145\nCOST: 10"]);
    assert!(ok, "{text}");
    let last = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!((last.tokens, last.cost_usd), (18_613_145, Some(10.0)));
}

#[tokio::test]
async fn a_resumed_claude_worker_whose_cost_counter_restarted_is_charged_in_full() {
    let world = World::new("claude-restarted-counter", Delivery::Local);
    let daemon = world.start().await;
    world.queue("Long", "OWN_TOKENS: 500\nCOST: 10", |_| {});
    let mut costs = vec![world.wait_item(1, ItemState::Succeeded).await.cost_usd];
    for follow_up in ["OWN_TOKENS: 80\nCOST: 3.5", "OWN_TOKENS: 120\nCOST: 5"] {
        let (ok, text) = world.aeon(&["retry", "1", "--message", follow_up]);
        assert!(ok, "{text}");
        costs.push(world.wait_item(1, ItemState::Succeeded).await.cost_usd);
    }
    daemon.stop().await.unwrap();
    assert_eq!(costs, [Some(10.0), Some(13.5), Some(15.0)]);
}

#[tokio::test]
async fn the_usage_total_includes_each_orchestrator_turn_after_a_restart() {
    let world = World::new("orchestrator-spend", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    for message in ["OWN_TOKENS: 100\nCOST: 0.25", "OWN_TOKENS: 160\nCOST: 0.75"] {
        store.post_chat("operator", message, false).unwrap();
        wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    }
    daemon.stop().await.unwrap();
    let daemon = world.start().await;
    let usage = aeon::quota::overview(&store, 0, &[]).unwrap();
    daemon.stop().await.unwrap();
    let rows: Vec<_> = usage["spend"].as_array().unwrap().iter().collect();
    let spent: Vec<_> = rows.iter().map(|row| (&row["tokens"], &row["cost_usd"])).collect();
    assert_eq!(serde_json::json!(spent), serde_json::json!([[100, 0.25], [60, 0.5]]));
    assert!(rows.iter().all(|row| row["source"] == "orchestrator"), "{rows:?}");
}
