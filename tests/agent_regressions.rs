mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use agora::model::{Delivery, Item, ItemState};
use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};

#[tokio::test]
async fn both_live_agent_endpoints_mask_secrets_in_orchestrator_text_and_tools() {
    assert_redacted_activity("orchestrator").await;
}

#[tokio::test]
async fn both_live_agent_endpoints_mask_secrets_in_worker_text_and_tools() {
    assert_redacted_activity("worker").await;
}

async fn assert_redacted_activity(kind: &str) {
    let mut world = World::new(&format!("live-{kind}-redaction"), Delivery::Local);
    world.pneuma = world.bin.join("pneuma");
    let text = "t".repeat(188);
    let tool = "s".repeat(182);
    let secret = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    let text_event = json!({ "type": "text", "text": format!("{text} {secret}") });
    let tool_event =
        json!({ "type": "tool", "name": "Bash", "summary": format!("{tool} {secret}") });
    script(&world.pneuma, &activity_script(&text_event, &tool_event));
    let daemon = world.start().await;
    let addr = daemon.addr;
    let agent = if kind == "orchestrator" {
        assert_eq!(
            http(addr, "POST", "/api/chat", Some(json!({ "text": "Start a turn" }))).await.0,
            200
        );
        0
    } else {
        world.queue("Start a worker", "Report activity", |_| {});
        1
    };
    let mut snapshots = Vec::new();
    for (phase, prefix) in [("text", text), ("tool", format!("Bash: {tool}"))] {
        let pair = tokio::time::timeout(Duration::from_secs(4), async {
            let rest = loop {
                let (status, body) = http(addr, "GET", "/api/agents", None).await;
                assert_eq!(status, 200);
                let activity = &body["agents"][agent]["activity"];
                if let Some(current) = activity.as_str().filter(|line| line.starts_with(&prefix)) {
                    break current.to_string();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            (rest, websocket_activity(addr, agent).await)
        })
        .await
        .unwrap_or_else(|_| panic!("timed out observing the {phase} event"));
        fs::write(world.home.join(phase), "").unwrap();
        snapshots.push((phase, pair, format!("{prefix} [redacted]")));
    }
    daemon.stop().await.unwrap();
    for (phase, (http, websocket), expected) in snapshots {
        assert_eq!(
            (http.as_str(), websocket.as_str()),
            (expected.as_str(), expected.as_str()),
            "{phase} activity from HTTP and WebSocket"
        );
    }
}

fn activity_script(text_event: &Value, tool_event: &Value) -> String {
    format!(
        "#!/bin/sh\ncat >/dev/null\ntrap 'exit 0' TERM\n\
         for phase in text tool; do\n\
           case $phase in\n\
             text) printf '%s\\n' '{text_event}' ;;\n\
             tool) printf '%s\\n' '{tool_event}' ;;\n\
           esac\n\
           for n in $(seq 1 100); do\n\
             [ -f \"$AGORA_HOME/$phase\" ] && break\n\
             sleep 0.05\n\
           done\n\
         done\n\
         printf '%s\\n' '{{\"type\":\"done\",\"status\":\"ok\"}}'\n"
    )
}

async fn websocket_activity(addr: std::net::SocketAddr, agent: usize) -> String {
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws")).await.unwrap();
    let hello = socket.next().await.unwrap().unwrap();
    let hello: Value = serde_json::from_str(hello.to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let snapshot = socket.next().await.unwrap().unwrap();
    let snapshot: Value = serde_json::from_str(snapshot.to_text().unwrap()).unwrap();
    assert_eq!(snapshot["type"], "agents");
    snapshot["agents"][agent]["activity"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_fresh_onto_retry_preserves_work_from_a_rejected_push() {
    let world = World::new("fresh-onto-rejected-push", Delivery::Push);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    let original = git(&world.remote, &["rev-parse", "feature"]);
    let hook = world.remote.join("hooks/pre-receive");
    script(&hook, "#!/bin/sh\necho 'first push deliberately refused' >&2\nexit 1\n");
    let brief = "RUN: if [ -f first.txt ]; then file=second.txt; else file=first.txt; fi; \
                 touch \"$file\" && git add \"$file\" && git commit -qm \"add $file\"";
    let item = world.queue("Work on feature", brief, |new| new.onto = Some("feature".into()));
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    assert!(failed.error.as_deref().unwrap().contains("first push deliberately refused"));
    let dir = Path::new(failed.worktree.as_deref().unwrap());
    let first = git(dir, &["rev-parse", "HEAD"]);
    assert_ne!(first, original);

    fs::remove_file(hook).unwrap();
    let (ok, message) = world.agora(&["retry", "1", "--fresh"]);
    assert!(ok, "{message}");
    let retry = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    let remote = git(&world.remote, &["log", "-2", "--format=%s", "feature"]);
    assert_eq!(retry.state, ItemState::Failed, "remote history after retry: {remote}");
    assert!(retry.error.unwrap().contains("fresh retry refused"));
    assert_eq!(retry.start_sha.as_deref(), Some(original.as_str()));
    assert_eq!(git(&world.remote, &["rev-parse", "feature"]), original);
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), first);
    assert!(dir.join("first.txt").exists());
}

#[tokio::test]
async fn an_operator_cancel_during_preparation_prevents_agent_start() {
    let world = World::new("cancel-preparing", Delivery::Local);
    let daemon = world.start().await;
    let ctx = daemon.ctx.clone();
    let lock = ctx.worktrees.lock().await;
    let item = world.queue("Stop before preparing", "EXIT", |_| {});
    let running = world.wait_item(item.id, ItemState::Running).await;
    assert_eq!(running.activity.as_deref(), Some("preparing the worktree"));
    assert!(running.worktree.is_none());
    assert!(world.store().cancel_item(item.id).unwrap().cancel_requested);
    drop(lock);

    let stopped = settled(&world, item.id, 1).await;
    daemon.stop().await.unwrap();
    assert_eq!(stopped.state, ItemState::Cancelled, "{:?}", stopped.error);
    assert!(stopped.worktree.is_none() && stopped.session.is_none());
}

#[tokio::test]
async fn shutdown_requeues_a_worker_when_pneuma_exits_without_a_result() {
    let mut world = World::new("shutdown-without-result", Delivery::Local);
    world.pneuma = world.bin.join("pneuma");
    script(
        &world.pneuma,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{\"type\":\"session\",\"id\":\"no-result\"}'\nexec sleep 4\n",
    );
    let item = world.queue("Stop a silent agent", "Wait for shutdown", |_| {});
    let daemon = world.start().await;
    let store = world.store();
    let session = wait_for("the worker to start", || store.item(item.id).unwrap().session).await;
    assert_eq!(session, "no-result");
    tokio::time::timeout(Duration::from_secs(3), daemon.stop()).await.unwrap().unwrap();
    let stopped = store.item(item.id).unwrap();
    assert_eq!(stopped.state, ItemState::Queued, "{:?}", stopped.error);
    assert_eq!(stopped.waiting.as_deref(), Some("the daemon stopped; resumes when it is back"));
    assert_eq!(stopped.session.as_deref(), Some(session.as_str()));
    // The log closes as the item settled: a stop, not the failure Pneuma had to make up.
    let closing = store.item_log(item.id, None, 1).unwrap().pop().expect("a closing note");
    assert_eq!((closing.kind.as_str(), closing.text.as_str()), ("note", "cancelled"));
}

#[tokio::test]
async fn a_resumed_worker_gets_the_previous_failure_reason() {
    let world = World::new("resume-error", Delivery::Local);
    let item = world.queue("Retry the job", "FAIL: the local build failed", |_| {});
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    assert_eq!(failed.error.as_deref(), Some("the local build failed"));
    let worktree = failed.worktree.as_deref().unwrap();
    let (ok, message) = world.agora(&["retry", "1"]);
    assert!(ok, "{message}");
    let done = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(done.state, ItemState::Succeeded, "{:?}", done.error);
    assert_eq!(done.session, failed.session);
    let prompts = fs::read_to_string(format!("{worktree}.prompts.log")).unwrap();
    assert!(
        prompts.contains("Your earlier run on this item stopped: the local build failed."),
        "{prompts}"
    );
}

async fn settled(world: &World, id: i64, attempt: i64) -> Item {
    let store = world.store();
    tokio::time::timeout(
        Duration::from_secs(5),
        wait_for("the worker to settle", || {
            let item = store.item(id).unwrap();
            (item.attempt == attempt && !item.state.is_open()).then_some(item)
        }),
    )
    .await
    .expect("the worker should settle within five seconds")
}

fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
