mod common;

use agora::items::{Outcome, outcome_line};
use agora::model::{Delivery, ItemState};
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
            "#1 \"queued\" cancelled (agora show 1)",
            "#2 \"blocked\" blocked: dependency failed (agora show 2)",
            "#2 \"blocked\" cancelled (agora show 2)",
            "#3 \"running\" cancelled (agora show 3)",
            "#4 \"late\" cancelled (agora show 4)",
            "#5 \"restart\" cancelled (agora show 5)",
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
            "RUN: echo '{registration}' >> \"$AGORA_HOME/bus.jsonl\" && pneuma send item-1 progress && sleep 0.35\n"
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
    let outcomes = prompts.iter().filter(|p| p.contains(&outcome_line(&done))).count();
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
    let db = rusqlite::Connection::open(world.home.join("agora.db")).unwrap();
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
    let request = "RUN: echo once >> \"$AGORA_HOME/actions\"\nSLEEP: 1\nFAIL: run interrupted";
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
    assert!(!retry.contains("[operator] RUN:"));
    assert_eq!(std::fs::read_to_string(world.home.join("actions")).unwrap(), "once\n");
}
