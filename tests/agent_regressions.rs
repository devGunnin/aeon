mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use aeon::items::Outcome;
use aeon::model::{Delivery, Item, ItemState};
use aeon::shell::Shell;
use aeon::tau::{self, Cancel, RunSpec};
use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};

#[tokio::test]
async fn a_run_without_done_counts_its_last_usage_once() {
    let world = World::new("lost-usage", Delivery::Local);
    let spec = RunSpec {
        cwd: world.repo.clone(),
        env: vec![("AEON_HOME".into(), world.home.clone().into())],
        prompt: "COST: 1.25\nEXIT".into(),
        ..RunSpec::default()
    };
    let done = tau::run(&world.tau, &spec, &Cancel::<()>::default(), |_| {}).await;
    assert_eq!(done.status, "failed");
    assert!(done.error.as_deref().unwrap().contains("ended without a result"));
    assert_eq!((done.usage(), done.cost()), (100, Some(1.25)));
}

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
    std::os::unix::fs::symlink(&world.tau, world.bin.join("tau-fake-serve")).unwrap();
    world.tau = world.bin.join("tau");
    let text = "t".repeat(188);
    let tool = "s".repeat(182);
    let secret = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    let text_event = json!({ "type": "text", "text": format!("{text} {secret}") });
    let tool_event =
        json!({ "type": "tool", "name": "Bash", "summary": format!("{tool} {secret}") });
    script(&world.tau, &activity_script(&text_event, &tool_event));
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
        "#!/bin/sh\n[ \"$1\" = serve ] && exec tau-fake-serve \"$@\"\ncat >/dev/null\ntrap 'exit 0' TERM\n\
         for phase in text tool; do\n\
           case $phase in\n\
             text) printf '%s\\n' '{text_event}' ;;\n\
             tool) printf '%s\\n' '{tool_event}' ;;\n\
           esac\n\
           for n in $(seq 1 100); do\n\
             [ -f \"$AEON_HOME/$phase\" ] && break\n\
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
    let (ok, message) = world.aeon(&["retry", "1", "--fresh"]);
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
async fn an_ordinary_retry_resumes_after_a_fresh_onto_retry_is_refused() {
    let world = World::new("resume-after-fresh-onto-refusal", Delivery::Local);
    git(&world.repo, &["branch", "feature"]);
    fs::write(world.repo.join(".git/info/exclude"), "target/\n").unwrap();
    let brief = "RUN: mkdir -p target && echo cache > target/build\nFAIL: deliberate failure";
    let item = world.queue("Work on feature", brief, |new| new.onto = Some("feature".into()));
    let daemon = world.start().await;
    let failed = settled(&world, item.id, 1).await;
    let dir = Path::new(failed.worktree.as_deref().unwrap());
    assert!(failed.session.is_some());
    assert_eq!(failed.error.as_deref(), Some("deliberate failure"));
    assert_eq!(git(dir, &["status", "--porcelain", "--ignored"]), "!! target/");

    let (ok, message) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{message}");
    let refused = settled(&world, item.id, 2).await;
    assert!(refused.error.as_deref().unwrap().contains("contains local files or changes"));
    assert_eq!(fs::read_to_string(dir.join("target/build")).unwrap(), "cache\n");

    let (ok, message) = world.aeon(&["retry", "1"]);
    assert!(ok, "{message}");
    let resumed = settled(&world, item.id, 3).await;
    daemon.stop().await.unwrap();
    assert_eq!(resumed.state, ItemState::Succeeded, "{:?}", resumed.error);
    assert_eq!(refused.worktree, failed.worktree);
    assert_eq!(refused.base_ref, failed.base_ref);
    assert_eq!(refused.session, failed.session);
    assert_eq!(resumed.session, failed.session);
    let prompts = fs::read_to_string(format!("{}.prompts.log", dir.display())).unwrap();
    assert!(
        prompts.contains("resumed=yes") && prompts.contains("fresh retry refused"),
        "{prompts}"
    );
}

#[tokio::test]
async fn an_accepted_fresh_onto_retry_starts_a_new_session() {
    let world = World::new("accepted-fresh-onto-retry", Delivery::Local);
    git(&world.repo, &["branch", "feature"]);
    let item = world.queue("Work on feature", "FAIL: deliberate failure", |new| {
        new.onto = Some("feature".into());
    });
    let daemon = world.start().await;
    let failed = settled(&world, item.id, 1).await;
    assert!(failed.session.is_some());

    let (ok, message) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{message}");
    let retried = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(retried.error.as_deref(), Some("deliberate failure"));
    assert_eq!(retried.worktree, failed.worktree);
    assert_eq!(retried.start_sha, failed.start_sha);
    assert!(retried.session.is_some() && retried.session != failed.session);
}

fn create_file_during_removal(world: &World) {
    script(
        &world.bin.join("git"),
        r#"#!/bin/sh
set -eu
case "$*" in
    *'worktree remove '*)
        for dir do :; done
        echo 'late work' > "$dir/late.txt" ;;
esac
PATH=${PATH#*:} exec git "$@"
"#,
    );
}

#[tokio::test]
async fn an_untracked_file_created_during_cleanup_keeps_the_worktree() {
    let world = World::new("late-untracked-file", Delivery::Local);
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    create_file_during_removal(&world);
    let item = world.queue("Ship a change", &commit_brief("committed.txt"), |_| {});
    let daemon = world.start().await;
    let shipped = settled(&world, item.id, 1).await;
    daemon.stop().await.unwrap();

    assert_eq!(shipped.state, ItemState::Succeeded, "{:?}", shipped.error);
    let dir = shipped.worktree.as_deref().unwrap();
    assert_eq!(fs::read_to_string(Path::new(dir).join("late.txt")).unwrap(), "late work\n");
    let events = world.store().events(0, 100).unwrap();
    assert!(
        events.iter().any(|event| {
            event.kind == "worktree"
                && event.item_id == Some(item.id)
                && event.data["kept"] == dir
                && event.data["why"].is_string()
        }),
        "{events:#?}"
    );
    let chat = world.store().chat(None, 10).unwrap();
    assert!(chat.iter().any(|m| m.role == "event" && m.text.contains("kept worktree")), "{chat:?}");
    fs::remove_file(world.bin.join("git")).unwrap();
    fs::remove_file(Path::new(dir).join("late.txt")).unwrap();
    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    assert!(Path::new(dir).join(".git").is_file(), "restart should respect a kept worktree");
}

#[tokio::test]
async fn restart_removes_a_worktree_after_a_crash_between_success_and_cleanup() {
    let world = World::new("cleanup-after-crash", Delivery::Local);
    let item = world.queue("Ship before a crash", &commit_brief("committed.txt"), |_| {});
    crash_during_git(&world, "*'worktree remove '*").await;
    let done = world.store().item(item.id).unwrap();
    assert_eq!(done.state, ItemState::Succeeded, "{done:#?}");
    let dir = Path::new(done.worktree.as_deref().unwrap());
    assert!(dir.join(".git").is_file(), "cleanup was interrupted");

    let daemon = world.start().await;
    let cleanup = tokio::time::timeout(
        Duration::from_secs(3),
        wait_for("cleanup on startup", || (!dir.exists()).then_some(())),
    )
    .await;
    daemon.stop().await.unwrap();
    cleanup.expect("restart should remove the clean worktree");
    let branch = done.branch.unwrap();
    assert_eq!(git(&world.repo, &["show", &format!("{branch}:committed.txt")]), "content");
}

#[tokio::test]
async fn restart_ships_the_current_redacted_report_after_a_crash_during_push() {
    let world = World::new("shipping-report-after-crash", Delivery::Pr);
    let fixture_token = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    let brief = commit_brief("report.txt")
        .replace("SAY: added report.txt", &format!("SAY: current report {fixture_token}"));
    let item = world.queue("Keep the report", &brief, |_| {});
    let store = world.store();
    assert!(store.start_item(item.id).unwrap());
    let old = Outcome { result: Some("stale report".into()), ..Outcome::default() };
    store.finish_item(item.id, ItemState::Failed, &old).unwrap();
    store.retry_item(item.id, false).unwrap();
    crash_during_git(&world, "'push '*").await;
    let shipping = store.item(item.id).unwrap();
    assert_eq!(shipping.state, ItemState::Shipping);

    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(done.attempt, 2, "recovery should only ship");
    assert_eq!(shipping.result.as_deref(), Some("current report [redacted]"));
    let result = done.result.as_deref().unwrap();
    assert_eq!(common::worker_notes(result), shipping.result.as_deref().unwrap());
    let calls = world.gh_log();
    assert!(calls.contains(&format!("--body {result}")), "{calls}");
    assert!(!calls.contains(fixture_token));
}

async fn crash_during_git(world: &World, pattern: &str) {
    let marker = world.root.join("git-at-crash-point");
    let wrapper = world.bin.join("git");
    script(
        &wrapper,
        &format!(
            r#"#!/bin/sh
set -eu
case "$*" in
    {pattern})
        parent=$PPID
        touch '{}'
        tries=0
        while kill -0 "$parent" 2>/dev/null && [ "$tries" -lt 200 ]; do
            sleep 0.025
            tries=$((tries + 1))
        done
        exit 1 ;;
esac
PATH=${{PATH#*:}} exec git "$@"
"#,
            marker.display()
        ),
    );
    let path = Shell::with_path_prefix(std::slice::from_ref(&world.bin)).unwrap().path.unwrap();
    let mut daemon = tokio::process::Command::new(aeon_bin());
    let mut child = daemon
        .arg("--home")
        .arg(&world.home)
        .args(["serve", "--port", "0", "--tau"])
        .arg(&world.tau)
        .env("PATH", path)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let reached = tokio::time::timeout(
        Duration::from_secs(4),
        wait_for("Git crash point", || marker.is_file().then_some(())),
    )
    .await;
    child.kill().await.unwrap();
    fs::remove_file(wrapper).unwrap();
    reached.expect("daemon reached the intercepted Git command");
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
async fn shutdown_requeues_a_worker_when_tau_exits_without_a_result() {
    let mut world = World::new("shutdown-without-result", Delivery::Local);
    std::os::unix::fs::symlink(&world.tau, world.bin.join("tau-fake-serve")).unwrap();
    world.tau = world.bin.join("tau");
    script(
        &world.tau,
        "#!/bin/sh\n[ \"$1\" = serve ] && exec tau-fake-serve \"$@\"\ncat >/dev/null\nprintf '%s\\n' '{\"type\":\"session\",\"id\":\"no-result\"}'\nexec sleep 4\n",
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
    // The log closes as the item settled: a stop, not the failure Tau had to make up.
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
    let (ok, message) = world.aeon(&["retry", "1"]);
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

#[tokio::test]
async fn shutdown_without_a_result_replays_the_inbox_in_order() {
    let mut world = World::new("shutdown-inbox", Delivery::Local);
    let real = world.tau.clone();
    world.tau = world.bin.join("silent");
    script(
        &world.tau,
        r#"#!/bin/sh
[ "$1" = serve ] && exec tau "$@"
cat > "$AEON_HOME/first-prompt"
touch "$AEON_HOME/started"
exec sleep 10
"#,
    );
    let message = json!({"type":"send", "message":{
        "from":"item-1","to":"orchestrator","text":"need help","ts":42}});
    fs::write(world.home.join("bus.jsonl"), format!("{message}\n")).unwrap();
    let store = world.store();
    store.post_chat("operator", "first", false).unwrap();
    let daemon = world.start().await;
    wait_for("first turn", || world.home.join("started").exists().then_some(())).await;
    let first = fs::read_to_string(world.home.join("first-prompt")).unwrap();
    assert!(first.contains("[operator] first\n[event] item-1: need help"));
    store.post_chat("operator", "during", false).unwrap();
    daemon.stop().await.unwrap();
    let pending: Vec<_> = store.undelivered_chat().unwrap().into_iter().map(|m| m.text).collect();
    assert_eq!(pending, ["first", "item-1: need help", "during"]);

    world.tau = real;
    let daemon = world.start().await;
    wait_for("replay", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    daemon.stop().await.unwrap();
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("[operator] first\n[event] item-1: need help\n[operator] during"));
    assert_eq!(prompts[0].matches("item-1: need help").count(), 1);
}

#[tokio::test]
async fn a_large_prompt_and_engine_output_can_cross_in_flight() {
    let world = World::new("tau-pipe-pressure", Delivery::Local);
    let bin = world.bin.join("tau");
    script(
        &bin,
        "#!/bin/sh\nset -eu\nhead -c 2097152 /dev/zero >&2\nwc -c > \"$0.count\"\necho '{\"type\":\"done\",\"status\":\"ok\"}'\n",
    );
    let spec =
        RunSpec { cwd: world.repo.clone(), prompt: "x".repeat(2097152), ..Default::default() };
    let done = tokio::time::timeout(
        Duration::from_secs(3),
        tau::run(&bin, &spec, &Cancel::<()>::default(), |_| {}),
    )
    .await
    .expect("both pipes should make progress");
    assert_eq!(done.status, "ok", "{done:?}");
    assert_eq!(
        fs::read_to_string(bin.with_extension("count")).unwrap().trim(),
        spec.prompt.len().to_string()
    );
}

#[tokio::test]
async fn a_stop_after_done_still_reaps_the_engine() {
    let world = World::new("stop-after-done", Delivery::Local);
    let bin = world.bin.join("tau");
    script(
        &bin,
        "#!/bin/sh\ncat >/dev/null\necho '{\"type\":\"done\",\"status\":\"ok\"}'\nexec sleep 5\n",
    );
    let spec = RunSpec { cwd: world.repo.clone(), prompt: "go".into(), ..Default::default() };
    let cancel = Cancel::default();
    let mut pid = None;
    let done = tokio::time::timeout(
        Duration::from_secs(3),
        tau::run(&bin, &spec, &cancel, |event| match event {
            tau::Event::Spawned { pid: child } => pid = Some(*child),
            tau::Event::Done(_) => cancel.cancel(()),
            _ => {}
        }),
    )
    .await
    .expect("shutdown should reach the process after its last event");
    assert_eq!(done.status, "ok");
    assert!(!tau::is_alive(pid.unwrap() as i32));
}

#[tokio::test]
async fn an_inherited_stdout_cannot_hide_engine_exit() {
    let world = World::new("lost-engine-open-stdout", Delivery::Local);
    let bin = world.bin.join("tau");
    script(
        &bin,
        "#!/bin/sh\ncat >/dev/null\nexec 4>\"$0.lock\"\nflock 4\nsleep 5 2>/dev/null &\necho '{\"type\":\"usage\",\"input\":13}'\nexit 3\n",
    );
    let spec = RunSpec { cwd: world.repo.clone(), prompt: "go".into(), ..Default::default() };
    let done = tokio::time::timeout(
        Duration::from_secs(3),
        tau::run(&bin, &spec, &Cancel::<()>::default(), |_| {}),
    )
    .await
    .expect("inherited stdout should have a drain deadline");
    assert_eq!(done.status, "failed");
    assert_eq!(done.usage(), 13);
    assert_writer_stopped(&bin).await;
}

#[tokio::test]
async fn an_ordinary_retry_checks_the_saved_branch_before_starting_the_worker() {
    let world = World::new("retry-wrong-branch", Delivery::Local);
    let item = world.queue("Resume here", "FAIL: interrupted", |_| {});
    let daemon = world.start().await;
    let first = settled(&world, item.id, 1).await;
    let dir = Path::new(first.worktree.as_deref().unwrap());
    git(dir, &["switch", "-qc", "unrelated"]);
    let log = format!("{}.prompts.log", dir.display());
    let first_prompt = fs::read_to_string(&log).unwrap();
    let (ok, text) = world.aeon(&["retry", "1"]);
    assert!(ok, "{text}");
    let retry = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(retry.state, ItemState::Failed);
    assert_eq!(fs::read_to_string(&log).unwrap(), first_prompt, "worker ran on the wrong branch");
    assert!(retry.error.unwrap().contains("unrelated"));
}

#[test]
fn a_new_worker_reserves_its_destination_branch_before_preparation() {
    use aeon::planner::{PlanInput, PlanItem, plan, starts};
    let world = World::new("initial-branch-lock", Delivery::Local);
    let first = world.queue("New Work", "go", |_| {});
    let second = world.queue("Use same branch", "go", |new| {
        new.onto = Some(format!("aeon/{}-new-work", first.id))
    });
    let items = vec![PlanItem::of(&first), PlanItem::of(&second)];
    assert_eq!(first.branch, None);
    assert_eq!(
        starts(&plan(&PlanInput { items, max_agents: 2, load: 0.0, max_load: 1.0 })),
        [first.id]
    );
}

#[tokio::test]
async fn failed_follow_up_cleanup_keeps_files_created_during_removal() {
    let world = World::new("late-file-after-follow-up", Delivery::Local);
    let daemon = world.start().await;
    let item = world.queue("Deliver", &commit_brief("delivered"), |_| {});
    let first = settled(&world, item.id, 1).await;
    let dir = Path::new(first.worktree.as_deref().unwrap());
    wait_for("initial cleanup", || (!dir.exists()).then_some(())).await;
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    create_file_during_removal(&world);
    let (ok, text) = world.aeon(&["retry", "1", "--message", "FAIL_RESUMED: session unavailable"]);
    assert!(ok, "{text}");
    let retried = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(retried.commit_sha, first.commit_sha);
    assert!(retried.error.unwrap().contains("session unavailable"));
    let chat = world.store().chat(None, 20).unwrap();
    let events: Vec<_> = chat.iter().filter(|m| m.role == "event").collect();
    assert_eq!(events.len(), 2);
    assert!(events[1].text.contains("kept the follow-up worktree"), "{events:?}");
    assert_eq!(fs::read_to_string(dir.join("late.txt")).unwrap(), "late work\n");
}

#[tokio::test]
async fn cancelled_leader_cannot_leave_a_writer_behind() {
    let world = World::new("cancel-lingering-writer", Delivery::Local);
    let bin = world.bin.join("tau");
    script(
        &bin,
        r#"#!/bin/sh
set -eu
cat >/dev/null
trap 'exit 0' TERM
exec 4>"$0.lock"
flock 4
sleep 5 2>/dev/null &
echo '{"type":"usage","input":13}'
wait
"#,
    );
    let spec = RunSpec { cwd: world.repo.clone(), prompt: "go".into(), ..Default::default() };
    let cancel = Cancel::default();
    let result = tau::run(&bin, &spec, &cancel, |event| {
        if matches!(event, tau::Event::Usage { .. }) {
            cancel.cancel(());
        }
    });
    let done = tokio::time::timeout(Duration::from_secs(3), result).await.unwrap();
    assert_eq!(done.status, "failed");
    assert_eq!(done.usage(), 13);
    assert_writer_stopped(&bin).await;
}

async fn assert_writer_stopped(bin: &Path) {
    let lock = fs::File::open(bin.with_extension("lock")).unwrap();
    tokio::time::timeout(
        Duration::from_secs(1),
        wait_for("release writer lock", || match lock.try_lock() {
            Ok(()) => Some(()),
            Err(std::fs::TryLockError::WouldBlock) => None,
            Err(err) => panic!("lock failed: {err}"),
        }),
    )
    .await
    .expect("descendant still owns the worktree");
}

#[tokio::test]
async fn fresh_retry_preserves_untracked_work_and_the_session_for_a_normal_retry() {
    let world = World::new("fresh-untracked", Delivery::Local);
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    let daemon = world.start().await;
    let item = world.queue("Retry", "FAIL: stopped", |_| {});
    let first = settled(&world, item.id, 1).await;
    let path = Path::new(first.worktree.as_ref().unwrap()).join("draft");
    fs::write(&path, "keep me").unwrap();
    world.store().retry_item(item.id, true).unwrap();
    let refused = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert!(path.exists(), "fresh retry deleted an untracked draft");
    assert_eq!(fs::read_to_string(path).unwrap(), "keep me");
    assert_eq!(refused.state, ItemState::Failed);
    assert_eq!(refused.session, first.session);
    assert_eq!(refused.worktree, first.worktree);
    assert_eq!(refused.start_sha, first.start_sha);
}

#[tokio::test]
async fn cleanup_keeps_ignored_local_files_out_of_the_commit_and_on_disk() {
    let world = World::new("ignored-after-shipping", Delivery::Local);
    fs::write(world.repo.join(".git/info/exclude"), "local.conf\n").unwrap();
    let item = world.queue("Config", "RUN: echo private > local.conf", |_| {});
    let daemon = world.start().await;
    let shipped = settled(&world, item.id, 1).await;
    daemon.stop().await.unwrap();
    assert_eq!(shipped.state, ItemState::Succeeded);
    assert_eq!(shipped.commit_sha, None);
    let path = Path::new(shipped.worktree.as_ref().unwrap()).join("local.conf");
    assert!(path.exists(), "cleanup deleted ignored local.conf");
    assert_eq!(fs::read_to_string(path).unwrap(), "private\n");
}

#[tokio::test]
async fn cleanup_keeps_tracked_edits_hidden_by_the_index() {
    let world = World::new("hidden-tracked-edits", Delivery::Local);
    let brief = "RUN: git update-index --assume-unchanged README.md && echo draft > README.md";
    let item = world.queue("Keep the draft", brief, |_| {});
    let daemon = world.start().await;
    let shipped = settled(&world, item.id, 1).await;
    daemon.stop().await.unwrap();
    let dir = Path::new(shipped.worktree.as_deref().unwrap());
    assert_eq!(shipped.state, ItemState::Succeeded, "{:?}", shipped.error);
    assert_eq!(git(dir, &["status", "--porcelain"]), "");
    assert_eq!(fs::read_to_string(dir.join("README.md")).unwrap(), "draft\n");
}

#[tokio::test]
async fn an_unrecorded_worktree_cannot_reset_an_existing_branch() {
    let world = World::new("unrecorded-tree", Delivery::Local);
    let item = world.queue("Review", "SAY: done", |_| {});
    let dir = aeon::worker::worktree_dir(&world.home, "demo", item.id);
    git(&world.repo, &["worktree", "add", "-b", "unrelated", dir.to_str().unwrap()]);
    git(&world.repo, &["branch", "aeon/1-review"]);
    git(&world.repo, &["commit", "-qm", "advance the base", "--allow-empty"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let before = git(&world.repo, &["rev-parse", "aeon/1-review"]);
    let daemon = world.start().await;
    let result = settled(&world, item.id, 1).await;
    daemon.stop().await.unwrap();
    assert_eq!(git(&world.repo, &["rev-parse", "aeon/1-review"]), before);
    assert_eq!(result.state, ItemState::Failed);
    assert_eq!(git(&dir, &["branch", "--show-current"]), "unrelated");
}

#[tokio::test]
async fn restart_does_not_remove_a_repurposed_worktree() {
    let world = World::new("repurposed-tree", Delivery::Local);
    let item = world.queue("Ship", &commit_brief("committed.txt"), |_| {});
    crash_during_git(&world, "*'worktree remove '*").await;
    let done = world.store().item(item.id).unwrap();
    let dir = Path::new(done.worktree.as_deref().unwrap());
    git(dir, &["switch", "--detach"]);
    git(dir, &["commit", "-qm", "independent change", "--allow-empty"]);
    let tip = git(dir, &["rev-parse", "HEAD"]);
    assert_ne!(Some(&tip), done.commit_sha.as_ref());

    let daemon = world.start().await;
    daemon.stop().await.unwrap();
    assert!(dir.exists(), "cleanup discarded a detached commit");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), tip);
}

#[tokio::test]
async fn a_legacy_fresh_retry_does_not_continue_discarded_work() {
    let world = World::new("legacy-fresh", Delivery::Local);
    let item = world.queue("Legacy", "SAY: done", |_| {});
    let branch = "aeon/1-legacy";
    let base = git(&world.repo, &["rev-parse", "main"]);
    git(&world.repo, &["switch", "-qc", branch]);
    git(&world.repo, &["commit", "-qm", "discard me", "--allow-empty"]);
    git(&world.repo, &["switch", "main"]);
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let sql = "UPDATE items SET attempt = 1, branch = ?1 WHERE id = ?2";
    assert_eq!(db.execute(sql, rusqlite::params![branch, item.id]).unwrap(), 1);

    let daemon = world.start().await;
    let retried = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(retried.start_sha.as_deref(), Some(base.as_str()));
    assert_eq!(git(&world.repo, &["rev-parse", branch]), base);
    assert!(retried.commit_sha.is_none());
}

#[tokio::test]
async fn a_checkout_failure_after_reset_cannot_resume_the_discarded_session() {
    let world = World::new("partial-fresh-reset", Delivery::Local);
    let daemon = world.start().await;
    let item = world.queue("Reset", "FAIL: original failure", |_| {});
    let failed = settled(&world, item.id, 1).await;
    let hook = world.repo.join(".git/hooks/post-checkout");
    script(&hook, "#!/bin/sh\necho interrupted >&2\nexit 1\n");
    git(&world.repo, &["commit", "-qm", "advance", "--allow-empty"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let base = git(&world.repo, &["rev-parse", "main"]);
    let store = world.store();
    store.retry_item(item.id, true).unwrap();
    let interrupted = settled(&world, item.id, 2).await;
    assert_eq!(interrupted.state, ItemState::Failed);
    assert!(interrupted.error.unwrap().contains("interrupted"));
    fs::remove_file(hook).unwrap();

    store.retry_item(item.id, false).unwrap();
    let retried = settled(&world, item.id, 3).await;
    daemon.stop().await.unwrap();
    assert_ne!(retried.session, failed.session);
    assert_eq!(retried.start_sha.as_deref(), Some(base.as_str()));
    assert!(retried.commit_sha.is_none());
    assert_eq!(retried.error.as_deref(), Some("original failure"));
}

#[tokio::test]
async fn restart_can_finish_an_unrecorded_checkout_after_the_base_advances() {
    let world = World::new("unrecorded-older-base", Delivery::Local);
    let item = world.queue("Work", "SAY: done", |_| {});
    assert!(world.store().start_item(item.id).unwrap());
    let dir = aeon::worker::worktree_dir(&world.home, "demo", item.id);
    git(&world.repo, &["worktree", "add", "-b", "aeon/1-work", dir.to_str().unwrap()]);
    git(&world.repo, &["commit", "-qm", "advance", "--allow-empty"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let base = git(&world.repo, &["rev-parse", "main"]);
    let daemon = world.start().await;
    let done = settled(&world, item.id, 2).await;
    daemon.stop().await.unwrap();
    assert_eq!(done.state, ItemState::Succeeded, "{:?}", done.error);
    assert_eq!(done.start_sha.as_deref(), Some(base.as_str()));
    assert!(done.commit_sha.is_none());
}
