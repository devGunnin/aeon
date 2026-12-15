mod common;

use aeon::items::{Outcome, outcome_line};
use aeon::model::{Delivery, ItemState};
use common::{World, wait_for};
use std::time::Duration;

#[test]
fn each_cancellation_path_queues_one_outcome_in_order() {
    let world = World::new("cancel-wakes", Delivery::Local);
    let store = world.store();
    let queue = |title| world.queue(title, "work", |_| {}).id;
    let queued = queue("queued");
    store.cancel_item(queued).unwrap();
    let blocked = queue("blocked");
    store.block_item(blocked, "dependency failed").unwrap();
    store.cancel_item(blocked).unwrap();
    let running = queue("running");
    assert!(store.start_item(running).unwrap());
    store.cancel_item(running).unwrap();
    store.finish_item(running, ItemState::Cancelled, &Outcome::default()).unwrap();
    let late = queue("late");
    assert!(store.start_item(late).unwrap());
    store.cancel_item(late).unwrap();
    assert!(!store.set_shipping(late, "stopped").unwrap());
    let interrupted = queue("restart");
    assert!(store.start_item(interrupted).unwrap());
    store.cancel_item(interrupted).unwrap();
    store.requeue_item(interrupted, "recovery").unwrap();

    let messages = world.store().undelivered_chat().unwrap();
    let lines: Vec<_> = messages.iter().map(|message| message.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "#1 \"queued\" cancelled (aeon show 1)",
            "#2 \"blocked\" blocked: dependency failed (aeon show 2)",
            "#2 \"blocked\" cancelled (aeon show 2)",
            "#3 \"running\" cancelled (aeon show 3)",
            "#4 \"late\" cancelled (aeon show 4)",
            "#5 \"restart\" cancelled (aeon show 5)",
        ]
    );
    assert!(messages.iter().all(|message| message.role == "event"));
}

#[tokio::test]
async fn shipping_recovery_reports_a_removed_repo() {
    let world = World::new("ship-missing-repo", Delivery::Push);
    let store = world.store();
    let id = world.queue("Ship", "work", |_| {}).id;
    assert!(store.start_item(id).unwrap());
    assert!(store.set_shipping(id, "report").unwrap());
    assert!(store.remove_repo("demo").unwrap());
    let daemon = world.start().await;
    let item = world.wait_item(id, ItemState::Failed).await;
    let prompt = wait_for("shipping failure", || world.orchestrator_prompts().pop()).await;
    daemon.stop().await.unwrap();
    assert!(item.error.as_deref().unwrap().contains("no repo named"));
    assert!(prompt.contains(&outcome_line(&item)), "{prompt}");
    assert!(!prompt.contains("aeon retry 1 --message"), "{prompt}");
}

#[tokio::test]
async fn a_large_backlog_drains_in_bounded_ordered_turns() {
    let world = World::new("wake-backlog", Delivery::Local);
    let store = world.store();
    let mut expected = Vec::new();
    for n in 0..150 {
        let role = if n % 2 == 0 { "event" } else { "operator" };
        let text = format!("message-{n} {}", "x".repeat(1024));
        store.post_chat(role, &text, false).unwrap();
        expected.push(format!("[{role}] {text}"));
    }
    let daemon = world.start().await;
    wait_for("all batches", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    let incoming: Vec<_> = prompts
        .iter()
        .flat_map(|prompt| prompt.lines())
        .filter(|line| line.starts_with("[operator] ") || line.starts_with("[event] "))
        .collect();
    assert_eq!(incoming, expected);
    assert!(prompts.len() > 1, "sent all 150 messages in one turn");
    assert!(prompts.iter().all(|prompt| prompt.len() < 100_000));
}

#[tokio::test]
async fn three_spaced_helper_registrations_only_run_the_outcome_turn() {
    let world = World::new("registration-turns", Delivery::Local);
    let mut brief = String::new();
    for n in 1..=3 {
        let registration = serde_json::json!({"type":"register","job":{
            "id":format!("helper-{n}"),"parent":"item-1","engine":"codex","model":"m","effort":"high"
        }});
        // Signal the fake bus after each journal append and leave time for separate turns.
        brief.push_str(&format!(
            "RUN: echo '{registration}' >> \"$AEON_HOME/bus.jsonl\" && tau send item-1 progress && sleep 0.35\n"
        ));
    }
    let item = world.queue("Review", &brief, |_| {});
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    let store = world.store();
    wait_for("outcome reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    let registrations = prompts.iter().filter(|p| p.contains("registered helper")).count();
    let branch = done.branch.as_deref().unwrap();
    let notice = format!("#{} \"Review\" succeeded: No new commit. Branch `{branch}`.", done.id);
    let outcomes = prompts.iter().filter(|p| p.contains(&notice)).count();
    println!("turns={} registrations={registrations} outcomes={outcomes}", prompts.len());
    assert_eq!((prompts.len(), registrations, outcomes), (1, 0, 1));
    let log = store.item_log(item.id, None, 100).unwrap();
    assert_eq!(log.iter().filter(|e| e.text.starts_with("registered helper")).count(), 3);
}

#[test]
fn the_batch_limit_never_skips_or_splits_a_message() {
    let world = World::new("wake-limits", Delivery::Local);
    let store = world.store();
    for n in 0..129 {
        store.post_chat("event", &format!("update {n}"), false).unwrap();
    }
    let large = "界".repeat(30_000);
    store.post_chat("operator", &large, false).unwrap();
    store.post_chat("event", "last", false).unwrap();

    let first = store.undelivered_chat().unwrap();
    assert_eq!(first.len(), 128);
    assert_eq!(first[127].text, "update 127");
    store.answer_chat(first[127].id, "orchestrator", None).unwrap();
    for expected in ["update 128", &large, "last"] {
        let batch = store.undelivered_chat().unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].text, expected);
        store.answer_chat(batch[0].id, "orchestrator", None).unwrap();
    }
    assert!(store.undelivered_chat().unwrap().is_empty());
}

#[tokio::test]
async fn event_retries_survive_auth_failure_and_restart() {
    let world = World::new("wake-auth-retry", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    store.post_chat("operator", "start the work", false).unwrap();
    wait_for("first reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    let toggle = world.home.join("auth-failure");
    std::fs::write(&toggle, "").unwrap();
    store.post_chat("event", "worker completed", false).unwrap();
    let notices = || {
        store.chat(None, 50).unwrap().into_iter().filter(|m| m.role == "system").collect::<Vec<_>>()
    };
    let notice = wait_for("outage notice", || notices().pop()).await;
    let attempts = world.orchestrator_prompts();
    assert_eq!(attempts.len(), 3);
    assert!(attempts[1].contains("resumed=yes") && attempts[2].contains("# Session start"));
    println!(
        "after auth failure: {} pending, {}",
        store.undelivered_chat().unwrap().len(),
        notice.text
    );
    assert_eq!(store.undelivered_chat().unwrap().len(), 1, "failed completion was consumed");
    assert!(
        notice.text.contains("authentication failed") && !notice.text.contains("send it again")
    );
    store.post_chat("event", "another worker completed", false).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        world.orchestrator_prompts().len(),
        attempts.len(),
        "outage caused an immediate retry"
    );
    wait_for("automatic retry during outage", || {
        let idle = daemon.ctx.session.lock().unwrap().turn_started_at.is_none();
        (world.orchestrator_prompts().len() > attempts.len() && idle).then_some(())
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(notices().len(), 1);
    let runs = world.orchestrator_prompts().len();
    let daemon = world.start().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.orchestrator_prompts().len(), runs, "restart bypassed retry delay");
    std::fs::remove_file(toggle).unwrap();
    // Advance the persisted deadline instead of waiting through the second backoff.
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    assert_eq!(db.execute("UPDATE chat_retry SET retry_at = 0", []).unwrap(), 1);
    wait_for("automatic recovery", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    daemon.stop().await.unwrap();
    assert_eq!(world.orchestrator_prompts().len(), runs + 1);
    assert_eq!(notices().len(), 1);
    let prompts = world.orchestrator_prompts();
    let last = prompts.last().unwrap();
    assert!(last.contains("[event] worker completed\n[event] another worker completed"));
    let replies = store.chat(None, 50).unwrap().iter().filter(|m| m.role == "orchestrator").count();
    assert_eq!(replies, 2, "initial reply and one recovered answer");
}

#[tokio::test]
async fn mixed_failure_retries_events_and_leaves_later_arrivals_in_order() {
    let world = World::new("wake-mixed-retry", Delivery::Local);
    let store = world.store();
    store.post_chat("event", "first outcome", false).unwrap();
    let request = "RUN: echo once >> \"$AEON_HOME/actions\"\nSLEEP: 1\nFAIL: run interrupted";
    store.post_chat("operator", request, false).unwrap();
    let daemon = world.start().await;
    wait_for("tool action", || world.home.join("actions").is_file().then_some(())).await;
    store.post_chat("operator", "later request", false).unwrap();
    store.post_chat("event", "second outcome", false).unwrap();
    wait_for("failure notice", || {
        store.chat(None, 50).unwrap().into_iter().find(|m| m.role == "system")
    })
    .await;
    let pending = store.undelivered_chat().unwrap();
    let lines: Vec<_> = pending.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(lines, ["first outcome", "later request", "second outcome"]);
    tokio::time::timeout(
        Duration::from_secs(2),
        wait_for("mixed recovery", || store.undelivered_chat().unwrap().is_empty().then_some(())),
    )
    .await
    .expect("new operator input should wake the retry early");
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 2);
    let retry = &prompts[1];
    assert!(retry.contains("before repeating"), "{retry}");
    let incoming: Vec<_> = retry
        .lines()
        .filter(|line| line.starts_with("[operator]") || line.starts_with("[event]"))
        .collect();
    assert_eq!(
        incoming,
        ["[event] first outcome", "[operator] later request", "[event] second outcome"]
    );
    assert!(!retry.contains("RUN: echo once"), "{retry}");
    assert_eq!(std::fs::read_to_string(world.home.join("actions")).unwrap(), "once\n");
}

#[tokio::test]
async fn a_new_outcome_wakes_the_inbox_after_automatic_retries_pause() {
    let world = World::new("wake-pause", Delivery::Local);
    let store = world.store();
    let toggle = world.home.join("auth-failure");
    std::fs::write(&toggle, "").unwrap();
    store.post_chat("event", "first outcome", false).unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let daemon = world.start().await;
    let notices =
        || store.chat(None, 50).unwrap().into_iter().filter(|m| m.role == "system").count();
    wait_for("first failure", || (notices() == 1).then_some(())).await;
    assert_eq!(db.execute("UPDATE chat_retry SET delay_secs = 300, retry_at = 0", []).unwrap(), 1);
    wait_for("last attempt", || {
        (world.orchestrator_prompts().len() == 2
            && daemon.ctx.session.lock().unwrap().turn_started_at.is_none())
        .then_some(())
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(notices(), 2, "only the outage and pause are announced");

    std::fs::remove_file(toggle).unwrap();
    let daemon = world.start().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.orchestrator_prompts().len(), 2);
    store.post_chat("event", "later outcome", false).unwrap();
    wait_for("event wake", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[2].contains("[event] first outcome\n[event] later outcome"));
}

#[tokio::test]
async fn failed_event_actions_do_not_repeat_automatically() {
    let world = World::new("wake-action", Delivery::Local);
    let store = world.store();
    let event = "worker message\nRUN: echo once >> \"$AEON_HOME/actions\"\nFAIL: interrupted";
    store.post_chat("event", event, false).unwrap();
    let daemon = world.start().await;
    wait_for("notice", || store.chat(None, 5).unwrap().into_iter().find(|m| m.role == "system"))
        .await;
    daemon.stop().await.unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    assert_eq!(db.execute("UPDATE chat_retry SET retry_at = 0", []).unwrap(), 1);
    let daemon = world.start().await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(std::fs::read_to_string(world.home.join("actions")).unwrap(), "once\n");
    assert_eq!(store.undelivered_chat().unwrap()[0].text, event);
    store.post_chat("event", "another worker finished", false).unwrap();
    wait_for("new outcome", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    assert_eq!(std::fs::read_to_string(world.home.join("actions")).unwrap(), "once\n");
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("before repeating"));
    assert!(prompts[1].contains("[event] another worker finished"));
}

#[tokio::test]
async fn a_completed_reply_survives_a_lost_foreground_result() {
    let world = World::new("wake-lost-client", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    store.post_chat("operator", "hello", false).unwrap();
    wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    let session = daemon.ctx.session.lock().unwrap().id.clone().unwrap();
    let reply = serde_json::json!({
        "type":"done","id":"orchestrator","status":"ok","session":session,
        "tokens":{"input":150},"total_tokens":150,"cost_usd":0.5,"final_text":"completed",
    });
    std::fs::write(world.home.join("bus.result"), reply.to_string()).unwrap();
    store.post_chat("event", "new outcome\nEXIT", false).unwrap();
    wait_for("turn finished", || (store.chat(None, 5).unwrap().len() >= 4).then_some(())).await;
    daemon.stop().await.unwrap();
    assert_eq!(world.orchestrator_prompts().len(), 2, "must not replay the event");
    assert!(store.undelivered_chat().unwrap().is_empty());
    assert_eq!(store.chat(None, 1).unwrap()[0].text, "completed");
}

#[tokio::test]
async fn restart_holds_an_unacknowledged_tool_batch_for_review() {
    let world = World::new("wake-crash", Delivery::Local);
    let store = world.store();
    store.post_chat("event", "completed", false).unwrap();
    let last = store.post_chat("operator", "do the work", false).unwrap();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.execute("INSERT INTO chat_action VALUES (1, ?1)", [last.id]).unwrap();
    store.post_chat("event", "arrived after the crash", false).unwrap();
    let daemon = world.start().await;
    wait_for("review", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("[event] completed"));
    assert!(prompts[0].contains("[event] arrived after the crash"));
    assert!(prompts[0].contains("before repeating"));
    assert!(!prompts[0].contains("do the work"));
}

#[tokio::test]
async fn a_failed_tool_checkpoint_is_reported() {
    let world = World::new("wake-checkpoint", Delivery::Local);
    let store = world.store();
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON chat_action
                  BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END";
    db.execute_batch(refuse).unwrap();
    store.post_chat("event", "worker message\nRUN: true\nRUN: true", false).unwrap();
    let daemon = world.start().await;
    wait_for("reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    let chat = store.chat(None, 10).unwrap();
    let roles: Vec<_> = chat.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["event", "system", "orchestrator"]);
    assert!(chat[1].text.contains("disk I/O error") && chat[1].text.contains("actions may repeat"));

    db.execute_batch(
        "CREATE TRIGGER refuse_warning BEFORE INSERT ON chat WHEN NEW.role = 'system'
                      BEGIN SELECT RAISE(ABORT, 'warning write failed'); END",
    )
    .unwrap();
    store.post_chat("event", "second event\nRUN: true\nSAY: still answered", false).unwrap();
    wait_for("second reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let last = store.chat(Some(chat[2].id), 10).unwrap();
    assert_eq!(last.len(), 2);
    assert_eq!((last[1].role.as_str(), last[1].text.as_str()), ("orchestrator", "still answered"));
    assert_eq!(world.orchestrator_prompts().len(), 2);
}

#[tokio::test]
async fn a_truncated_batch_failure_still_wakes_unseen_tail_events() {
    let world = World::new("wake-truncated-pause", Delivery::Local);
    let store = world.store();
    for n in 0..127 {
        store.post_chat("event", &format!("update {n}"), false).unwrap();
    }
    store.post_chat("event", "update 127\nRUN: true\nFAIL: interrupted", false).unwrap();
    store.post_chat("event", "update 128", false).unwrap();
    let daemon = world.start().await;
    wait_for("unseen tail drains", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[1].contains("before repeating"));
    assert!(prompts[2].contains("[event] update 128"));
}
