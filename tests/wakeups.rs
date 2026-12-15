mod common;

use std::time::Duration;

use aeon::model::Delivery;
use common::{World, wait_for};

fn prompts_with(world: &World, text: &str) -> usize {
    world.orchestrator_prompts().iter().filter(|prompt| prompt.contains(text)).count()
}

fn chat_id(world: &World, role: &str, text: &str) -> i64 {
    let messages = world.store().chat(None, 300).unwrap();
    let found = messages.iter().find(|m| m.role == role && m.text.contains(text));
    found.unwrap_or_else(|| panic!("no {role} message with {text}: {messages:#?}")).id
}

#[tokio::test]
async fn a_wakeup_set_during_a_turn_fires_as_the_next_turn() {
    let world = World::new("wakeup-once", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    // The orchestrator schedules a wakeup due in 1s, then keeps its turn busy for 3s.
    let ask = "RUN: aeon wakeup in 1s 'post the hourly table'\nSLEEP: 3\nSAY: table scheduled";
    store.post_chat("operator", ask, false).unwrap();
    let event = "[event] Wakeup w1: post the hourly table";
    wait_for("the wakeup turn", || (prompts_with(&world, event) == 1).then_some(())).await;
    daemon.stop().await.unwrap();

    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 2, "{prompts:#?}");
    assert!(prompts[1].contains(event), "{}", prompts[1]);
    // It fired only after the busy turn had answered.
    let reply = chat_id(&world, "orchestrator", "table scheduled");
    assert!(chat_id(&world, "event", "Wakeup w1: post the hourly table") > reply);
    assert!(store.wakeups().unwrap().is_empty(), "a one-off wakeup fires once");
}

#[tokio::test]
async fn a_recurring_wakeup_fires_until_cancelled() {
    let world = World::new("wakeup-every", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    store.post_chat("operator", "RUN: aeon wakeup every 1s 'check CI'", false).unwrap();
    let event = "[event] Wakeup w1 (every 1s): check CI";
    wait_for("two wakeup turns", || (prompts_with(&world, event) >= 2).then_some(())).await;
    let (ok, out) = world.aeon(&["wakeup", "cancel", "w1"]);
    assert!(ok, "{out}");
    let fired = prompts_with(&world, event);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    daemon.stop().await.unwrap();

    assert_eq!(prompts_with(&world, event), fired, "no wakeup after the cancel");
    assert!(store.wakeups().unwrap().is_empty());
    let (ok, out) = world.aeon(&["wakeup", "list"]);
    assert!(ok && out == "no wakeups", "{out}");
}

#[tokio::test]
async fn a_wakeup_survives_a_restart() {
    let world = World::new("wakeup-restart", Delivery::Local);
    let daemon = world.start().await;
    let (ok, out) = world.aeon(&["wakeup", "in", "2s", "resume the report"]);
    assert!(ok && out.starts_with("scheduled w1 in "), "{out}");
    // A span past the end of time saturates instead of overflowing.
    for kind in ["in", "every"] {
        let (ok, out) = world.aeon(&["wakeup", kind, "9223372036854775807s", "never"]);
        assert!(ok && out.contains(": never"), "{out}");
    }
    daemon.stop().await.unwrap();
    let (ok, out) = world.aeon(&["wakeup", "list"]);
    assert!(ok && out.starts_with("w1 ") && out.contains(": resume the report\n"), "{out}");
    let (ok, out) = world.aeon(&["wakeup", "cancel", "w2"]);
    assert!(ok, "{out}");
    let (ok, out) = world.aeon(&["wakeup", "cancel", "w3"]);
    assert!(ok, "{out}");

    let daemon = world.start().await;
    let event = "[event] Wakeup w1: resume the report";
    wait_for("the wakeup after restart", || (prompts_with(&world, event) == 1).then_some(())).await;
    daemon.stop().await.unwrap();
    assert!(world.store().wakeups().unwrap().is_empty());
}
