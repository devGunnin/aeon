mod common;

use agora::items::{Outcome, outcome_line};
use agora::model::{Delivery, ItemState};
use common::{World, wait_for};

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
