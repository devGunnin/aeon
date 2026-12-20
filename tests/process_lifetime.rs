mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use aeon::model::{Delivery, ItemState};
use aeon::tau::is_alive;
use common::{World, wait_for};

// Both grandchildren outlive the shell. One also starts a new session with a clean environment.
fn install_probes(world: &World) {
    let script = r#"#!/bin/sh
set -eu
file=$AEON_HOME/$1
sleep 30 </dev/null >/dev/null 2>&1 &
echo "$!" > "$file.group"
setsid env -i sh -c 'trap "" TERM; echo "$$" > "$1"; exec sleep 30' sh "$file.session" </dev/null >/dev/null 2>&1 &
while ! test -s "$file.session"; do sleep 0.01; done
"#;
    let codex = r#"#!/bin/sh
set -eu
if [ "$1" = login ]; then echo 'Logged in using ChatGPT'; exit; fi
cat >/dev/null
probe helper
echo '{"type":"thread.started","thread_id":"helper"}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":"ok"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'
"#;
    for (name, body) in [("probe", script), ("codex", codex)] {
        let path = world.bin.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn live(world: &World, name: &str) -> Vec<i32> {
    let mut pids = Vec::new();
    for kind in ["group", "session"] {
        let file = world.home.join(format!("{name}.{kind}"));
        let pid = fs::read_to_string(file).unwrap().trim().parse().unwrap();
        if is_alive(pid) {
            pids.push(pid);
        }
    }
    eprintln!("{name} live descendants: {pids:?}");
    pids
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn a_finished_helper_and_item_leave_no_processes_in_a_live_bus() {
    let mut world = World::new("bus-processes", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    install_probes(&world);
    let store = world.store();
    // The sibling must start while the parent runs, even on a busy test host.
    store.set_setting("max_load", "10000").unwrap();
    let brief = concat!(
        "RUN: probe parent && id=$(tau run --detach --engine codex --model m --effort low go)",
        " && tau wait \"$id\" && touch \"$AEON_HOME/ready\" && sleep 30"
    );
    let parent = world.queue("Parent", brief, |_| {});
    let daemon = world.start().await;
    wait_for("helper returned", || world.home.join("ready").exists().then_some(())).await;
    let mut leaked = live(&world, "helper");
    assert_eq!(live(&world, "parent").len(), 2);

    store.post_chat("operator", "RUN: probe turn", false).unwrap();
    wait_for("turn returned", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    leaked.extend(live(&world, "turn"));

    let sibling = world.queue("Sibling", "RUN: probe sibling", |_| {});
    world.wait_item(sibling.id, ItemState::Succeeded).await;
    leaked.extend(live(&world, "sibling"));
    assert_eq!(live(&world, "parent").len(), 2);
    store.cancel_item(parent.id).unwrap();
    world.wait_item(parent.id, ItemState::Cancelled).await;
    leaked.extend(live(&world, "parent"));
    daemon.stop().await.unwrap();
    assert!(leaked.is_empty(), "surviving descendants: {leaked:?}");
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn failure_and_live_spend_stop_drain_descendants() {
    let mut world = World::new("bus-failed-processes", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    install_probes(&world);
    let crash = world.queue("Crash", "RUN: probe crash\nEXIT", |_| {});
    let spend = world.queue("Spend", "RUN: probe spend\nHOLD_AFTER_PRICE", |new| {
        new.spend_limit_usd = Some(0.01);
    });
    let daemon = world.start().await;
    let failed = world.wait_item(crash.id, ItemState::Failed).await;
    assert!(failed.error.unwrap().contains("without a result"));
    let mut leaked = live(&world, "crash");
    let stopped = world.wait_item(spend.id, ItemState::Failed).await;
    assert!(stopped.error.unwrap().contains("spend limit"));
    leaked.extend(live(&world, "spend"));
    daemon.stop().await.unwrap();
    assert!(leaked.is_empty(), "surviving descendants: {leaked:?}");
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with the stop hook"]
async fn a_job_the_worker_left_running_keeps_the_work_and_tells_the_orchestrator() {
    let mut world = World::new("bus-left-job", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").unwrap().into();
    let brief = "RUN: setsid sleep 30 </dev/null >/dev/null 2>&1 &\nSAY: started the bench";
    let item = world.queue("Bench", brief, |_| {});
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(common::worker_notes(done.result.as_deref().unwrap()), "started the bench");
    let chat = world.store().chat(Some(0), 100).unwrap();
    let line = chat.iter().find(|message| message.text.starts_with(&format!("#{} ", item.id)));
    let line = &line.expect("the item's outcome reaches the orchestrator").text;
    let retry =
        format!("Warning: the result may be incomplete: `aeon retry {} --message TEXT`", item.id);
    assert!(line.contains(&retry), "{line}");
    assert!(line.contains("sleep 30"), "{line}");
}
