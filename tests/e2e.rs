//! End to end: the daemon, the real `aeon` binary as the orchestrator's tool, real git
//! against a local bare remote, and agents played by the fake Tau.

mod common;

use std::fs;
use std::path::Path;

use aeon::context::{CALM_ANSWER, CALM_LINE, CONTEXT_BUDGET_TOKENS, estimate_tokens};
use aeon::model::{Delivery, ItemState, NewItem, Repo};
use common::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const QUEUE: &[&str] =
    &["queue", "--engine=claude-code", "--model=opus", "--effort=high", "--repo", "demo"];

#[tokio::test]
async fn a_cli_worker_can_message_the_orchestrator_before_its_first_turn() {
    first_worker_follow_up(World::new("first-worker-follow-up", Delivery::Local)).await;
}

#[test]
fn startup_names_the_required_tau_revision_if_serve_exits() {
    let world = World::new("tau-revision-required", Delivery::Local);
    let (ok, error) = world.aeon(&["serve", "--port", "0", "--tau", "/bin/false"]);
    assert!(!ok, "startup requires a Tau URL");
    assert!(error.contains("Tau 2cdefcd or later"), "{error}");
    assert!(error.contains("--cleanup tree"), "{error}");
    assert!(error.contains("serve --state"), "{error}");
}

async fn first_worker_follow_up(world: World) {
    // Keep the worker's completion event from starting the first turn.
    let brief = concat!(
        "RUN: tau send orchestrator 'please queue the follow-up' && ",
        r#"timeout 4s sh -c 'until [ -s "$AEON_HOME/fake-tau.log" ]; do sleep 0.025; done'"#,
    );
    let (ok, output) =
        world.aeon(&[QUEUE, &["--title", "First worker", "--brief", brief]].concat());
    assert!(ok, "{output}");
    assert!(world.orchestrator_prompts().is_empty());
    let daemon = world.start().await;
    let prompt = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        wait_for("the first orchestrator turn", || world.orchestrator_prompts().first().cloned()),
    )
    .await;
    daemon.stop().await.unwrap();
    let prompt = prompt.expect("the worker's message started the first turn");
    let event = "[event] item-1 says (reply with `tau send item-1 TEXT` while it runs): please";
    assert!(prompt.contains(&format!("{event} queue the follow-up")), "{prompt}");
}

#[tokio::test]
async fn worker_reports_mask_the_active_bus_token_before_storage() {
    let world = World::new("active-bus-token", Delivery::Local);
    let daemon = world.start().await;
    let server = std::fs::read_to_string(world.home.join("bus.server")).unwrap();
    let (_, url) = server.split_once(' ').unwrap();
    let (base, token) = url.split_once("/#").unwrap();
    let decorated = |value: &str| format!("_{value}_ *{value}* **{value}** `{value}` {value}_");
    let report = decorated(url);
    let masked_url = format!("{base}/#[redacted]");
    let expected = decorated(&masked_url);
    let header = format!(
        "Recorded {} on `aeon/1-report-with-urls`.\n\n### Worker report\n\n",
        "0".repeat(40)
    );
    let result_chars = 8000 - header.len();
    let ending = format!("{base}/#[r…");
    let padding = "x".repeat(result_chars - expected.len() - 1 - ending.chars().count());
    let commit = commit_brief("report.txt");
    let (command, _) = commit.split_once('\n').unwrap();
    let brief = format!("{command}\nSAY: {report} {padding}{url}_ continue");
    world.queue("Report with URLs", &brief, |_| {});
    let item = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let result = item.result.unwrap();
    assert!(
        worker_notes(&result).starts_with(&expected),
        "the stored report should mask each decorated URL"
    );
    assert!(result.ends_with(&ending), "the clipped result should end in the mask");
    let notice = chat_texts(&world, "event").remove(0);
    assert!(notice.contains(&expected) && !notice.contains(token), "{notice}");
    assert!(notice.ends_with("…\nMore: aeon show 1"), "{notice}");
    assert!(!result.contains(token));
}

fn queue_on_pr(world: &World, title: &str, brief: &str) -> (bool, String) {
    let args = ["--title", title, "--brief", brief, "--onto", "#12"];
    world.aeon(&[QUEUE, &args].concat())
}

#[test]
fn queue_requires_every_worker_choice() {
    let world = World::new("worker-choices", Delivery::Local);
    for missing in ["--engine", "--model", "--effort"] {
        let mut args = [QUEUE, &["--title", "item", "--brief", "work"]].concat();
        args.retain(|flag| !flag.starts_with(missing));
        let (ok, error) = world.aeon(&args);
        assert!(!ok && error.contains(missing), "{error}");
    }
    assert!(world.store().items(true).unwrap().is_empty());
}

#[tokio::test]
async fn worker_cannot_queue_and_usage_includes_helpers() {
    let world = World::new("helper-totals", Delivery::Local);
    let daemon = world.start().await;
    let brief = "RUN: aeon queue --engine codex --model sol --effort low --repo demo \
                 --title child --brief task 2> \"$AEON_HOME/refusal\"\n\
                 COST: 0.15\nTOTAL_TOKENS: 452\nTOTAL_COST: 0.72";
    world.queue("Parent", brief, |_| {});
    let item = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!((item.tokens, item.cost_usd), (452, Some(0.72)));
    let refusal = std::fs::read_to_string(world.home.join("refusal")).unwrap();
    assert!(refusal.contains("tau send orchestrator"), "{refusal}");
    assert_eq!(world.store().items(true).unwrap().len(), 1);
    daemon.stop().await.unwrap();
}

/// The operator's message that makes the fake orchestrator queue an item whose worker
/// commits `greeting.txt`.
const QUEUE_BY_CHAT: &str = "RUN: test \"$PWD\" = \"$AEON_HOME/orchestrator\" || exit 0; \
PATH=/missing; PATH=\"$AEON_PATH\"; \
printf 'RUN: echo hello > greeting.txt && git add greeting.txt \
&& git commit -q -m greeting && git push -q origin HEAD && gh pr create --head aeon/1-add-a-greeting \
--base main --title greeting --body greeting\\nSAY: added the greeting\\n' | aeon queue --engine claude-code \
--model opus --effort high --repo demo --title 'Add a greeting' --key greet-1 --brief -";

fn assert_worker_stream(seen: &[Value]) {
    let kinds: Vec<&str> = seen.iter().filter_map(|m| m["type"].as_str()).collect();
    assert_eq!(kinds[..2], ["hello", "agents"]);
    assert!(
        seen.iter()
            .any(|m| m["event"]["kind"] == "chat" && m["event"]["data"]["role"] == "operator")
    );
    let mut agents = seen.iter().flat_map(|m| m["agents"].as_array().cloned().unwrap_or_default());
    let worker = agents.rfind(|agent| agent["kind"] == "worker").expect("a live worker");
    assert_eq!((worker["item_id"].as_i64(), worker["model"].as_str()), (Some(1), Some("opus")));
}

async fn say(addr: std::net::SocketAddr, text: &str) -> Value {
    let (status, body) = http(addr, "POST", "/api/chat", Some(json!({ "text": text }))).await;
    assert_eq!(status, 200, "{body}");
    body
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Every stream message up to the event that says an item succeeded.
async fn stream_until_success(socket: &mut Socket) -> Vec<Value> {
    let mut seen = Vec::new();
    while !seen.iter().any(|m: &Value| m["event"]["data"]["what"] == "succeeded") {
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next()).await;
        let Message::Text(text) = next.expect("the stream goes on").unwrap().unwrap() else {
            continue;
        };
        seen.push(serde_json::from_str::<Value>(&text).unwrap());
    }
    seen
}

fn chat_texts(world: &World, role: &str) -> Vec<String> {
    let chat = world.store().chat(Some(0), 100).unwrap();
    chat.into_iter().filter(|message| message.role == role).map(|message| message.text).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_orchestrator_queues_an_item_and_aeon_records_the_workers_pr() {
    let world = World::new("ships", Delivery::Pr);
    let draft = world.repo.join("greeting.txt");
    fs::write(&draft, "my draft\n").unwrap();
    world.delay_worktree_removal();
    let daemon = world.start().await;
    let url = format!("ws://{}/api/ws", daemon.addr);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    // Only after its hello is the client sure to be sent what happens next.
    let Message::Text(hello) = socket.next().await.unwrap().unwrap() else { panic!("no hello") };

    say(daemon.addr, QUEUE_BY_CHAT).await;
    let item = world.wait_item(1, ItemState::Succeeded).await;

    let branch = item.branch.clone().unwrap();
    assert_eq!(branch, "aeon/1-add-a-greeting");
    let shipped = git(&world.remote, &["rev-parse", &format!("refs/heads/{branch}")]);
    assert_eq!(item.commit_sha.as_deref(), Some(shipped.as_str()), "commit is the pushed HEAD");
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:greeting.txt")]), "hello");
    assert_eq!(item.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(worker_notes(item.result.as_deref().unwrap()), "added the greeting");
    let gh = world.gh_log();
    assert!(gh.contains(&format!("pr list --repo {} ", world.remote.display())), "{gh}");
    let worktree = Path::new(item.worktree.as_deref().unwrap());
    wait_for("the worktree to be removed", || (!worktree.exists()).then_some(())).await;
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "?? greeting.txt");
    assert_eq!(fs::read_to_string(draft).unwrap(), "my draft\n");
    assert_eq!(git(&world.repo, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");

    // The orchestrator hears of the outcome and answers it in a second turn.
    wait_for("the orchestrator's answer to the outcome", || {
        (world.orchestrator_prompts().len() >= 2).then_some(())
    })
    .await;
    let prompts = world.orchestrator_prompts();
    assert!(prompts[1].contains("[event] #1 \"Add a greeting\" succeeded: "), "{}", prompts[1]);
    assert!(prompts[1].contains("resumed=yes"), "one conversation: {}", prompts[1]);
    assert_eq!(prompts[1].matches(PR_URL).count(), 1);
    assert_eq!(prompts[1].matches(&branch).count(), 1);
    assert!(prompts[1].contains("Worker report:\n> added the greeting"));
    assert!(!prompts[1].contains("aeon show 1"));
    wait_for("two replies", || (chat_texts(&world, "orchestrator").len() >= 2).then_some(())).await;

    let runs = std::fs::read_to_string(world.home.join("runs.log")).unwrap();
    let bus = runs.lines().next().unwrap().split_once(' ').unwrap().1;
    assert!(bus.starts_with("http://127.0.0.1:"));
    assert_eq!(runs, format!("orchestrator {bus}\nitem-1 {bus}\norchestrator {bus}\n"));

    let mut seen = vec![serde_json::from_str::<Value>(&hello).unwrap()];
    seen.extend(stream_until_success(&mut socket).await);
    assert_worker_stream(&seen);

    let (_, events) = http(daemon.addr, "GET", "/api/events?after=0", None).await;
    let whats: Vec<&str> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "item")
        .filter_map(|event| event["data"]["what"].as_str())
        .collect();
    assert_eq!(whats, ["queued", "started", "shipping", "succeeded"]);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_the_same_key_twice_makes_one_item() {
    let world = World::new("idempotent", Delivery::Local);
    world.store().set_setting("max_agents", "0").unwrap();
    let args = [QUEUE, &["--title", "Once", "--brief", "SAY: hi", "--key", "k1"]].concat();
    let (ok, first) = world.aeon(&args);
    assert!(ok && first.starts_with("queued: #1 "), "{first}");
    let (ok, second) = world.aeon(&args);
    assert!(ok && second.starts_with("already queued under this key: #1 "), "{second}");
    assert_eq!(world.store().items(true).unwrap().len(), 1);
}

#[test]
fn an_existing_queue_key_skips_a_now_closed_pr_lookup() {
    let world = World::new("onto-pr-key", Delivery::Pr);
    git(&world.repo, &["push", "origin", "main:refs/heads/feature"]);
    world.selected_pr("main", false);
    let args = [
        QUEUE,
        &["--title", "Extend PR", "--brief", "Add tests", "--onto", "#12", "--key", "extend-pr-12"],
    ]
    .concat();
    let (ok, text) = world.aeon(&args);
    assert!(ok, "{text}");
    let calls = world.gh_log();
    let fixture = world.root.join("gh-selected.json");
    let open = std::fs::read_to_string(&fixture).unwrap();
    std::fs::write(fixture, open.replace("\"OPEN\"", "\"CLOSED\"")).unwrap();

    let (ok, text) = world.aeon(&args);
    assert!(ok && text.starts_with("already queued under this key: #1"), "{text}");
    assert_eq!(world.gh_log(), calls);
    assert_eq!(world.store().items(true).unwrap().len(), 1);
}

#[test]
fn invalid_settings_leave_the_last_valid_values_and_events_intact() {
    let world = World::new("numeric-settings", Delivery::Local);
    let store = world.store();
    // A Claude alias cannot go with the engine the loop switches to.
    store.set_setting("orchestrator_model", "gpt-6.3-astra").unwrap();
    for (key, valid, bad) in [
        ("calm", "on", ["yes", "1", "", "maybe"]),
        ("merge_method", "rebase", ["fast", "sqush", "", "--merge"]),
        ("orchestrator_engine", "codex", ["claude", "openai", "", "unknown"]),
        ("max_agents", "0", ["two", "-1", "1.5", "18446744073709551616"]),
        ("max_load", "0", ["NaN", "-1", "inf", "1e999"]),
        ("time_limit_secs", "0", ["later", "-1", "0.5", "9223372036854775808"]),
        ("max_session_turns", "1", ["0", "-1", "1.5", "4294967296"]),
    ] {
        store.set_setting(key, valid).unwrap();
        let event = store.last_event_id().unwrap();
        for value in bad {
            let error = store.set_setting(key, value).expect_err("invalid setting was accepted");
            assert!(error.to_string().contains(key), "{error:#}");
        }
        assert_eq!(store.setting(key).unwrap(), valid);
        assert_eq!(store.last_event_id().unwrap(), event);
    }
    store.set_setting("max_load", "2.5").unwrap();
    assert_eq!(store.setting_number("max_load").unwrap(), 2.5);
}

/// Bench #89: a commit by another identity was refused and the solution was never graded.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_by_another_identity_is_delivered_as_the_worker_made_it() {
    let world = World::new("identity", Delivery::Push);
    let brief = format!(
        "RUN: echo x > x.txt && git add x.txt && git -c user.name=Someone \
         -c user.email=someone@else.test commit -q -m other\n{PUSH}"
    );
    let item = world.queue("Commit as someone else", &brief, |_| {});
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let branch = done.branch.unwrap();
    assert_eq!(
        done.commit_sha.as_deref(),
        Some(git(&world.remote, &["rev-parse", &branch]).as_str())
    );
    assert_eq!(git(&world.remote, &["log", "-1", "--format=%ae", &branch]), "someone@else.test");
    let event = chat_texts(&world, "event").pop().unwrap();
    assert!(!event.contains("aeon retry"), "nothing is missing: {event}");
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_gets_the_brief_and_its_delivery_steps() {
    let world = World::new("nocommit", Delivery::Push);
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"]);
    let brief = "RUN: PATH=/missing; PATH=\"$AEON_PATH\" git status --short\n\
                 RUN: echo x > x.txt && git add x.txt && git commit -qm x && git push -q origin HEAD\n\nSAY: edited x.txt";
    let item = world.queue("Add an example file", brief, |_| {});
    let idle = world.queue("Only look", "SAY: nothing to change", |item| {
        item.engine = "codex".into();
    });
    let daemon = world.start().await;
    let shipped = world.wait_item(item.id, ItemState::Succeeded).await;
    let log = format!("{}.prompts.log", shipped.worktree.as_deref().unwrap());
    let logged = std::fs::read_to_string(log).unwrap();
    let (header, prompt) = logged.split_once('\n').unwrap();
    assert!(header.ends_with("resumed= system=yes"), "{header}");
    let delivery = "Delivery: if the task calls for repository changes, commit to \
                    `aeon/1-add-an-example-file` and push it to origin. Do not open a pull request.";
    assert!(prompt.starts_with(&format!("{brief}\n\n{delivery}")), "{prompt}");
    assert!(prompt[brief.len()..].contains(r#"`PATH="$AEON_PATH"`"#));
    assert!(prompt.contains("Aeon forwards your final reply"), "{prompt}");
    assert!(prompt.contains("`tau send orchestrator TEXT`"), "{prompt}");
    assert!(prompt.contains("`tau inbox --wait`"), "{prompt}");
    let branch = shipped.branch.as_deref().unwrap();
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:x.txt")]), "x");
    assert_eq!(
        shipped.commit_sha.as_deref(),
        Some(git(&world.remote, &["rev-parse", branch]).as_str())
    );
    assert_eq!(worker_notes(shipped.result.as_deref().unwrap()), "edited x.txt");
    let idle = world.wait_item(idle.id, ItemState::Succeeded).await;
    let log = format!("{}.prompts.log", idle.worktree.as_deref().unwrap());
    let start = "Start now: inspect the workspace with a command first.";
    let expected = format!("system=no\nSAY: nothing to change\n\n{start}\n\nDelivery:");
    assert!(fs::read_to_string(log).unwrap().contains(&expected));
    assert_eq!(idle.commit_sha, None);
    assert_eq!(worker_notes(idle.result.as_deref().unwrap()), "nothing to change");

    let brief = format!("{}\nRUN: echo rest > rest.txt", commit_brief("kept.txt"));
    let half = world.queue("Commit one, leave one", &brief, |_| {});
    let half = world.wait_item(half.id, ItemState::Succeeded).await;
    let worktree = Path::new(half.worktree.as_deref().unwrap());
    assert_eq!(std::fs::read_to_string(worktree.join("rest.txt")).unwrap(), "rest\n");
    let result = half.result.unwrap();
    assert!(result.contains("1 uncommitted file remains."));
    assert!(result.contains(worktree.to_str().unwrap()));
    let events = chat_texts(&world, "event");
    let partial = events.iter().find(|line| line.starts_with("#3 ")).unwrap();
    assert!(partial.contains("1 uncommitted file"), "{partial}");
    let branch = format!("{}:kept.txt", half.branch.unwrap());
    assert_eq!(git(&world.remote, &["show", &branch]), "content", "the commit is shipped");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_is_injected_at_every_session_start_and_survives_a_restart() {
    let world = World::new("memory", Delivery::Local);
    let store = world.store();
    store.set_setting("max_agents", "0").unwrap();
    store.set_directive("Always answer in bullet points; never merge on Fridays.", None).unwrap();
    for n in 0..300 {
        store
            .remember(
                &format!("fact {n}: {}", "the build needs a long explanation ".repeat(5)),
                None,
            )
            .unwrap();
    }
    for n in 0..60 {
        world.queue(&format!("Waiting item {n}"), "SAY: hi", |_| {});
    }

    let daemon = world.start().await;
    say(daemon.addr, "hello there").await;
    wait_for("the first reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    say(daemon.addr, "and again").await;
    wait_for("the second reply", || (chat_texts(&world, "orchestrator").len() >= 2).then_some(()))
        .await;
    daemon.stop().await.unwrap();
    store.remember("the deploy key lives in the vault", None).unwrap();

    let daemon = world.start().await;
    say(daemon.addr, "back after the restart").await;
    wait_for("the reply after the restart", || {
        (chat_texts(&world, "orchestrator").len() >= 3).then_some(())
    })
    .await;
    daemon.stop().await.unwrap();

    let prompts = world.orchestrator_prompts();
    let systems = world.orchestrator_systems();
    assert_eq!((prompts.len(), systems.len()), (3, 3), "{prompts:#?}");
    for (index, fresh) in [(0, true), (1, false), (2, true)] {
        let prompt = &prompts[index];
        assert_eq!(prompt.contains("# Session start"), fresh, "prompt {index}: {prompt}");
        assert_eq!(prompt.contains("resumed=yes"), !fresh, "prompt {index}: {prompt}");
        assert!(prompt.contains("system=yes"), "the system prompt goes with every turn");
        let directive = "\n[d1] Always answer in bullet points; never merge on Fridays.\n";
        assert_eq!(systems[index].matches(directive).count(), 1, "system {index}");
        assert!(!prompt.contains(directive), "said once, not in prompt {index}: {prompt}");
        assert_eq!(prompt.contains("# Your saved state now"), !fresh, "prompt {index}");
    }
    for index in [0, 2] {
        let start = prompts[index].split("[operator]").next().unwrap();
        let start = start.split_once('\n').unwrap().1;
        assert!(start.contains("[m300] fact 299"), "newest memories first: {start}");
        assert!(start.contains(" more: `aeon recall`)"), "overflow is named: {start}");
        assert!(start.contains("#1 queued demo \"Waiting item 0\""), "{start}");
        assert!(start.contains(" more: `aeon list`)"));
        let tokens = estimate_tokens(start);
        assert!(tokens <= CONTEXT_BUDGET_TOKENS, "{tokens} tokens");
        assert!(tokens > CONTEXT_BUDGET_TOKENS / 2, "the budget is used: {tokens} tokens");
    }
    assert!(prompts[2].contains("[m301] the deploy key lives in the vault"));
    assert!(prompts[2].contains("operator: hello there"), "the last chat lines carry over");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_harness_starts_a_new_session_when_one_is_lost_or_long() {
    let world = World::new("sessions", Delivery::Local);
    let daemon = world.start().await;
    let replies = |count: usize| {
        let world = &world;
        async move {
            wait_for("a reply", || (chat_texts(world, "orchestrator").len() >= count).then_some(()))
                .await
        }
    };
    say(daemon.addr, "SAY: one").await;
    replies(1).await;
    // The engine lost the session: the resumed turn fails, and a fresh one answers.
    say(daemon.addr, "FAIL_RESUMED: no conversation found\nSAY: two").await;
    replies(2).await;
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 3, "{prompts:#?}");
    assert!(prompts[1].contains("resumed=yes") && !prompts[1].contains("# Session start"));
    assert!(!prompts[2].contains("resumed=yes") && prompts[2].contains("# Session start"));
    assert!(chat_texts(&world, "system").is_empty(), "the operator sees no failure");

    world.store().set_setting("max_session_turns", "1").unwrap();
    say(daemon.addr, "SAY: three").await;
    replies(3).await;
    let rotated = &world.orchestrator_prompts()[3];
    assert!(!rotated.contains("resumed=yes") && rotated.contains("# Session start"), "{rotated}");
    assert!(rotated.contains("orchestrator: two"), "the last chat lines carry over: {rotated}");

    // A lost turn that already used a tool is reported, not run a second time.
    world.store().set_setting("max_session_turns", "40").unwrap();
    say(daemon.addr, "RUN: aeon notify 'on it'\nFAIL_RESUMED: no conversation found").await;
    wait_for("the failure", || chat_texts(&world, "system").first().cloned()).await;
    assert_eq!(world.orchestrator_prompts().len(), 5, "one run only");
    assert_eq!(chat_texts(&world, "orchestrator").iter().filter(|t| *t == "on it").count(), 1);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_cannot_run_is_reported_in_the_chat() {
    let mut world = World::new("no-tau", Delivery::Local);
    let path = world.bin.join("missing-tau");
    std::os::unix::fs::symlink(&world.tau, &path).unwrap();
    world.tau = path;
    let daemon = world.start().await;
    std::fs::remove_file(&world.tau).unwrap();
    say(daemon.addr, "hello?").await;
    let notice = wait_for("the notice", || chat_texts(&world, "system").first().cloned()).await;
    assert!(notice.starts_with("The orchestrator could not answer (could not start"), "{notice}");
    assert!(world.store().undelivered_chat().unwrap().is_empty(), "no endless retry");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn calm_and_status_are_answered_by_the_harness() {
    let world = World::new("calm", Delivery::Local);
    let daemon = world.start().await;
    let reply = say(daemon.addr, "/calm").await;
    assert_eq!(reply["messages"][1]["role"], "system");
    assert!(reply["messages"][1]["text"].as_str().unwrap().starts_with("Calm mode on"));
    let reply = say(daemon.addr, "/status").await;
    let status = reply["messages"][1]["text"].as_str().unwrap();
    assert!(status.starts_with("Queue: no items. Calm mode on."), "{status}");
    assert!(world.orchestrator_prompts().is_empty(), "chat commands cost no model turn");

    say(daemon.addr, "what is running?").await;
    let prompt = wait_for("a turn", || world.orchestrator_prompts().first().cloned()).await;
    assert!(
        prompt.ends_with(&format!("[operator] what is running?\n{CALM_LINE}\n{CALM_ANSWER}\n")),
        "{prompt}"
    );
    assert!(!prompt.contains("[operator] /"), "commands are not sent to the orchestrator");

    wait_for("the reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    say(daemon.addr, "/calm off").await;
    say(daemon.addr, "and now?").await;
    let prompts = wait_for("a second turn", || {
        Some(world.orchestrator_prompts()).filter(|prompts| prompts.len() >= 2)
    })
    .await;
    assert!(!prompts[1].contains(CALM_LINE));
    assert!(world.store().items(true).unwrap().is_empty());
    let (_, status) = http(daemon.addr, "GET", "/api/status", None).await;
    assert_eq!(status["calm"], false);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_turn_posts_nothing_and_is_not_retried() {
    let world = World::new("silent-turn", Delivery::Local);
    let daemon = world.start().await;
    say(daemon.addr, "/calm on").await;
    let store = world.store();
    // The tool call gives the live draft something to show before the silent reply.
    let event = "item-1 says: stay-quiet\nRUN: true\nHOLD_AFTER_DONE";
    store.post_chat("event", event, false).unwrap();
    wait_for("the reply to stream", || world.home.join("done").exists().then_some(())).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let choice = aeon::orchestrator::selected(&store).unwrap();
    let activity = daemon.ctx.session.lock().unwrap().view(choice).activity;
    assert_eq!(activity.as_deref(), Some("Bash: command 1"), "the silent reply is not shown");
    std::fs::write(world.home.join("release"), "").unwrap();
    wait_for("the event to be read", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    // Long enough for the queue tick to run a retry, if one were due.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(world.orchestrator_prompts().len(), 1);
    assert!(chat_texts(&world, "orchestrator").is_empty());
    assert_eq!(chat_texts(&world, "system").len(), 1, "only the answer to /calm");

    say(daemon.addr, "what is running?").await;
    wait_for("the reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    assert!(world.orchestrator_prompts()[1].contains("resumed=yes"), "the session is kept");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_marker_beside_an_outcome_is_not_shown() {
    let world = World::new("silent-mixed", Delivery::Push);
    let daemon = world.start().await;
    say(daemon.addr, "/calm on").await;
    let store = world.store();
    let event = "item-1 says: stay-quiet-then\nRUN: true\nHOLD_AFTER_DONE";
    store.post_chat("event", event, false).unwrap();
    wait_for("the reply to stream", || world.home.join("done").exists().then_some(())).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let choice = aeon::orchestrator::selected(&store).unwrap();
    let activity = daemon.ctx.session.lock().unwrap().view(choice).activity;
    assert_eq!(activity.as_deref(), Some("#1 succeeded."));
    std::fs::write(world.home.join("release"), "").unwrap();
    let reply = wait_for("the reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    assert_eq!(reply, "#1 succeeded.");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_after_a_restart_with_an_operator_message_is_never_silent() {
    let world = World::new("silent-restart", Delivery::Push);
    let daemon = world.start().await;
    say(daemon.addr, "/calm on").await;
    daemon.stop().await.unwrap();
    // Both wait for the next daemon, so one turn reads them.
    let store = world.store();
    store.post_chat("operator", "what is running?", false).unwrap();
    store.post_chat("event", "item-1 says: stay-quiet", false).unwrap();
    let daemon = world.start().await;
    let reply = wait_for("the reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    assert_eq!(reply, "[silent]", "the operator's turn is posted as it is");
    assert_eq!(world.orchestrator_prompts().len(), 1);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_a_running_agent_and_retry_continues_its_session() {
    let world = World::new("cancel", Delivery::Push);
    let brief = format!("{}\nSLEEP: 60", commit_brief("kept.txt"));
    let item = world.queue("Long job", &brief, |_| {});
    let daemon = world.start().await;
    let store = world.store();
    wait_for("the worker's commit before cancellation", || {
        let running = store.item(item.id).unwrap();
        let branch = running.branch?;
        let tip = git(&world.repo, &["rev-parse", &branch]);
        (tip != running.start_sha?).then_some(running.session?)
    })
    .await;
    let (_, agents) = http(daemon.addr, "GET", "/api/agents", None).await;
    assert_eq!(agents["agents"][1]["id"], "item-1", "{agents}");
    assert_eq!(agents["agents"][1]["state"], "running");

    let (status, _) = http(daemon.addr, "POST", "/api/items/1/cancel", None).await;
    assert_eq!(status, 200);
    let cancelled = world.wait_item(item.id, ItemState::Cancelled).await;
    assert!(Path::new(cancelled.worktree.as_deref().unwrap()).exists(), "work is kept for a retry");

    let (ok, text) = world.aeon(&["retry", "1"]);
    assert!(ok, "{text}");
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(done.attempt, 2);
    assert_eq!(done.session, cancelled.session, "the retry resumed the session");
    let branch = done.branch.unwrap();
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:kept.txt")]), "content");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_daemon_requeues_its_items_and_the_next_one_resumes_them() {
    let world = World::new("restart", Delivery::Push);
    let brief = format!("{}\nSLEEP: 60", commit_brief("early.txt"));
    let item = world.queue("Interrupted job", &brief, |_| {});
    let store = world.store();
    let daemon = world.start().await;
    wait_for("the commit", || {
        let dir = store.item(item.id).unwrap().worktree?;
        Path::new(&dir).join("early.txt").exists().then_some(())
    })
    .await;
    daemon.stop().await.unwrap();
    let waiting = store.item(item.id).unwrap();
    assert_eq!(waiting.state, ItemState::Queued);
    assert_eq!(waiting.waiting.as_deref(), Some("the daemon stopped; resumes when it is back"));
    assert!(!aeon::tau::is_alive(waiting.pid.map_or(i32::MAX, |pid| pid as i32)));

    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!((done.attempt, &done.session), (2, &waiting.session));
    let branch = done.branch.unwrap();
    assert_eq!(git(&world.repo, &["show", &format!("{branch}:early.txt")]), "content");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn items_left_active_by_a_dead_daemon_are_recovered() {
    let world = World::new("crash", Delivery::Push);
    let store = world.store();
    let running = world.queue("Was running", &commit_brief("a.txt"), |_| {});
    assert!(store.start_item(running.id).unwrap());
    let daemon = world.start().await;
    let done = world.wait_item(running.id, ItemState::Succeeded).await;
    assert_eq!(done.attempt, 2, "the interrupted attempt counts");
    let events = store.events(0, 100).unwrap();
    assert!(events.iter().any(|event| event.data["what"] == "requeued"));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn time_and_spend_limits_stop_a_run_and_are_recorded() {
    let world = World::new("limits", Delivery::Local);
    let slow = world.queue("Too slow", "SLEEP: 60", |new| new.time_limit_secs = Some(1));
    let costly =
        world.queue("Too costly", "COST: 5.5\nSLEEP: 60", |new| new.spend_limit_usd = Some(2.0));
    let daemon = world.start().await;
    let slow = world.wait_item(slow.id, ItemState::Failed).await;
    assert!(slow.error.unwrap().starts_with("time limit of 1 s reached;"));
    let costly = world.wait_item(costly.id, ItemState::Failed).await;
    assert_eq!(costly.error.as_deref(), Some("spend limit $2.00 reached at $5.50"));
    assert_eq!(costly.cost_usd, Some(5.5));
    let brief = format!("{}\nFINAL_COST: 5.5", commit_brief("late.txt"));
    let late = world.queue("Costly at the end", &brief, |new| new.spend_limit_usd = Some(2.0));
    let late = world.wait_item(late.id, ItemState::Succeeded).await;
    assert_eq!(late.error, None);
    assert!(late.commit_sha.is_some(), "a completed run over its limit is still shipped");
    let inbox = chat_texts(&world, "event").join("\n");
    assert!(inbox.contains("spend limit $2.00 reached at $5.50"), "{inbox}");
    let broke = world.queue("Costly and failed", "FINAL_COST: 5.5\nFAIL: gave up", |new| {
        new.spend_limit_usd = Some(2.0);
    });
    world.wait_item(broke.id, ItemState::Failed).await;
    let limits = world.store().events(0, 200).unwrap();
    let limits: Vec<_> = limits.iter().filter(|event| event.kind == "limit").collect();
    assert_eq!(limits.len(), 4, "each trip is recorded");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn completed_work_reports_spend_breach_and_missing_cost_to_orchestrator() {
    let world = World::new("spend-completed", Delivery::Local);
    let over_brief = format!("{}\nFINAL_COST: 5.5", commit_brief("late.txt"));
    let late = world.queue("Costly at the end", &over_brief, |new| {
        new.spend_limit_usd = Some(2.0);
    });
    let unpriced = world.queue("Unpriced run", &commit_brief("unpriced.txt"), |new| {
        new.engine = "codex".into();
        new.spend_limit_usd = Some(2.0);
    });
    let daemon = world.start().await;
    let late = world.wait_item(late.id, ItemState::Succeeded).await;
    let unpriced = world.wait_item(unpriced.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    assert!(late.commit_sha.is_some() && unpriced.commit_sha.is_some());
    assert_eq!(worker_notes(late.result.as_deref().unwrap()), "added late.txt");
    assert_eq!(worker_notes(unpriced.result.as_deref().unwrap()), "added unpriced.txt");
    let inbox = chat_texts(&world, "event");
    let outcome = |id: i64| inbox.iter().find(|line| line.starts_with(&format!("#{id} "))).unwrap();
    let breach = "Warning: spend limit $2.00 reached at $5.50";
    assert!(outcome(late.id).contains(breach), "{inbox:?}");
    let unchecked = "Warning: spend limit not checked: the engine reported no cost";
    assert!(outcome(unpriced.id).contains(unchecked), "{inbox:?}");
    let limits = world.store().events(0, 200).unwrap();
    assert_eq!(limits.iter().filter(|event| event.kind == "limit").count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_dependency_blocks_and_a_stacked_item_builds_on_its_parent() {
    let world = World::new("deps", Delivery::Push);
    let broken = world.queue("Breaks", "FAIL: the build is broken", |_| {});
    let after =
        world.queue("Needs the broken one", "SAY: hi", |new| new.depends_on = vec![broken.id]);
    let parent = world.queue("Parent", &commit_brief("parent.txt"), |_| {});
    let child =
        world.queue("Child", &commit_brief("child.txt"), |new| new.stack_on = Some(parent.id));
    let daemon = world.start().await;

    let failed = world.wait_item(broken.id, ItemState::Failed).await;
    assert_eq!(failed.error.as_deref(), Some("the build is broken"));
    let blocked = world.wait_item(after.id, ItemState::Blocked).await;
    assert_eq!(blocked.waiting.as_deref(), Some("dependency #1 failed"));

    let child = world.wait_item(child.id, ItemState::Succeeded).await;
    let parent = world.store().item(parent.id).unwrap();
    assert_eq!(child.base_ref, parent.branch, "the child's base is the parent's branch");
    let files = git(&world.remote, &["ls-tree", "--name-only", child.branch.as_deref().unwrap()]);
    assert_eq!(files, "README.md\nchild.txt\nparent.txt");

    let inbox = chat_texts(&world, "event").join("\n");
    assert!(inbox.contains("#1 \"Breaks\" failed: the build is broken"), "{inbox}");
    assert!(inbox.contains("#2 \"Needs the broken one\" blocked: dependency #1 failed"), "{inbox}");
    daemon.stop().await.unwrap();
}

#[test]
fn cross_repo_ordering_is_allowed_but_cross_repo_stacking_is_refused() {
    let world = World::new("cross-repo-stack", Delivery::Local);
    let parent = world.queue("Parent", "Write a note", |_| {});
    let store = world.store();
    let first = store.repo("demo").unwrap();
    let second_path = world.root.join("second");
    git(&world.root, &["clone", "-q", "remote.git", second_path.to_str().unwrap()]);
    let second = Repo { name: "second".into(), path: second_path.display().to_string(), ..first };
    store.add_repo(&second).unwrap();
    let mut new = NewItem {
        repo: second.name,
        title: "Child".into(),
        brief: "Write another note".into(),
        stack_on: Some(parent.id),
        depends_on: vec![parent.id],
        engine: "claude-code".into(),
        model: "opus".into(),
        effort: "high".into(),
        ..NewItem::default()
    };
    let error = store.queue_item(&new).expect_err("cannot stack across repositories");
    assert!(error.to_string().contains("different repository"), "{error:#}");
    assert_eq!(store.items(true).unwrap().len(), 1);
    new.stack_on = None;
    let (ordered, created) = store.queue_item(&new).unwrap();
    assert!(created);
    assert_eq!(ordered.depends_on, [parent.id]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_onto_an_existing_branch_adds_its_commits_there() {
    let world = World::new("onto", Delivery::Push);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    let item = world.queue("Extend the feature", &commit_brief("more.txt"), |new| {
        new.onto = Some("feature".into());
    });
    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(done.branch.as_deref(), Some("feature"));
    assert_eq!(git(&world.remote, &["show", "feature:more.txt"]), "content");
    assert_eq!(git(&world.remote, &["branch", "--list", "aeon/*"]), "");

    let brief = commit_brief("again.txt");
    let onto_base = world.queue("Straight onto main", &brief, |new| new.onto = Some("main".into()));
    let refused = world.wait_item(onto_base.id, ItemState::Failed).await;
    assert!(refused.error.unwrap().contains("would land without a merge"));

    git(&world.repo, &["branch", "aeon/mine", "main"]);
    let mine = world.queue("Fail on my branch", "FAIL: no", |new| {
        new.onto = Some("aeon/mine".into());
    });
    world.wait_item(mine.id, ItemState::Failed).await;
    let (ok, text) = world.aeon(&["retry", &mine.id.to_string(), "--fresh"]);
    assert!(ok, "{text}");
    git(&world.repo, &["rev-parse", "--verify", "-q", "refs/heads/aeon/mine"]);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn onto_pr_delivers_to_the_selected_pull_request_and_base() {
    let world = World::new("onto-pr", Delivery::Pr);
    let main = git(&world.repo, &["rev-parse", "main"]);
    git(&world.repo, &["checkout", "-qb", "parent"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "parent work"]);
    git(&world.repo, &["push", "-q", "origin", "parent", "parent:refs/heads/feature"]);
    world.selected_pr("parent", false);
    let (ok, text) = queue_on_pr(&world, "Extend pull request 12", &commit_brief("more.txt"));
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let done = world.wait_item(1, ItemState::Succeeded).await;
    let gh = world.gh_log();
    assert!(!gh.contains("pr create"), "the selected PR already exists\n{gh}");
    assert_eq!(done.onto.as_deref(), Some("feature"));
    assert_eq!(done.base_ref.as_deref(), Some("parent"));
    assert_eq!(done.pr_url.as_deref(), Some(SELECTED_PR_URL));
    assert_eq!(git(&world.remote, &["show", "feature:more.txt"]), "content");
    assert_eq!(git(&world.remote, &["rev-parse", "main"]), main);

    let asked = "Please merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    assert_eq!(text, format!("merged {SELECTED_PR_URL}"));
    assert!(world.gh_log().contains(&format!("pr merge {SELECTED_PR_URL} --squash")));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn onto_pr_records_the_pull_request_that_was_opened_and_leaves_the_reviewed_pr_mergeable() {
    let world = World::new("onto-pr-switch", Delivery::Pr);
    git(&world.repo, &["push", "origin", "main:refs/heads/feature"]);
    world.selected_pr("main", false);
    let (ok, text) = queue_on_pr(&world, "Review", "SAY: ready");
    assert!(ok, "{text}");
    let daemon = world.start().await;
    let reviewed = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(reviewed.pr_url.as_deref(), Some(SELECTED_PR_URL));

    // The worktree stays on the reviewed branch; the commit goes to a branch of its own.
    let brief = "RUN: git commit --allow-empty -qm extra && git push -q origin HEAD:refs/heads/separate\n\
                 RUN: gh pr create --head separate --base main --title work --body work";
    let (ok, text) = queue_on_pr(&world, "Separate change", brief);
    assert!(ok, "{text}");
    let separate = world.wait_item(2, ItemState::Succeeded).await;
    assert_eq!(separate.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(separate.branch.as_deref(), Some("feature"), "a follow-up finds its worktree");
    assert_eq!(separate.commit_sha.unwrap(), git(&world.remote, &["rev-parse", "separate"]));

    let (ok, text) = queue_on_pr(&world, "Unpublished", "RUN: git commit --allow-empty -qm local");
    assert!(ok, "{text}");
    let unpublished = world.wait_item(3, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_ne!(unpublished.commit_sha, reviewed.commit_sha);
    assert!(unpublished.pr_url.is_none());
    assert!(unpublished.result.unwrap().contains("Not pushed"));

    let asked = "Merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    assert!(
        world.gh_log().contains(&format!("--match-head-commit {}", reviewed.commit_sha.unwrap()))
    );
}

#[tokio::test]
async fn onto_commit_can_publish_the_starting_commit_on_retry() {
    let world = World::new("onto-commit-pr", Delivery::Pr);
    git(&world.repo, &["checkout", "-qb", "ready"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "ready to publish"]);
    let head = git(&world.repo, &["rev-parse", "HEAD"]);
    world.queue("Publish", "SAY: waiting", |new| new.onto_commit = Some(head.clone()));
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    assert!(first.commit_sha.is_none() && first.pr_url.is_none());
    let publish = format!("{PUSH}\n{OPEN_PR}");
    let (ok, text) = world.aeon(&["retry", "1", "--message", &publish]);
    assert!(ok, "{text}");
    let done = world.wait_item(1, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    assert_eq!(done.start_sha.as_deref(), Some(head.as_str()));
    assert_eq!(done.commit_sha, done.start_sha);
    assert_eq!(done.pr_url.as_deref(), Some(PR_URL));
}

#[tokio::test]
async fn onto_pr_fetches_the_selected_head_in_a_single_branch_checkout() {
    let world = World::new("onto-pr-single-branch", Delivery::Pr);
    git(&world.repo, &["checkout", "-qb", "feature"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "existing PR work"]);
    let pr_head = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.repo, &["push", "origin", "feature"]);
    git(&world.repo, &["checkout", "main"]);
    git(&world.repo, &["branch", "-D", "feature"]);
    git(&world.repo, &["branch", "-rD", "origin/feature"]);
    git(
        &world.repo,
        &["config", "remote.origin.fetch", "+refs/heads/main:refs/remotes/origin/main"],
    );
    world.selected_pr("main", false);
    let (ok, queued) =
        queue_on_pr(&world, "Continue a PR in a narrow clone", &commit_brief("single.txt"));
    assert!(ok, "{queued}");

    let daemon = world.start().await;
    let store = world.store();
    let done = wait_for("delivery to settle", || {
        let item = store.item(1).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(done.state, ItemState::Succeeded, "{done:#?}");
    assert_eq!(done.start_sha.as_deref(), Some(pr_head.as_str()));
    assert_eq!(git(&world.remote, &["show", "feature:single.txt"]), "content");
}

#[tokio::test(flavor = "multi_thread")]
async fn onto_pr_keeps_the_workers_push_when_the_base_changes_after_queueing() {
    let world = World::new("onto-pr-retargeted", Delivery::Push);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    let start = git(&world.remote, &["rev-parse", "feature"]);
    world.selected_pr("parent", false);
    let (ok, text) = queue_on_pr(&world, "Extend pull request 12", &commit_brief("more.txt"));
    assert!(ok, "{text}");
    world.selected_pr("main", false);
    let daemon = world.start().await;
    let store = world.store();
    let done = wait_for("delivery to settle", || {
        let item = store.item(1).unwrap();
        (!item.state.is_open()).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(done.state, ItemState::Succeeded, "{done:#?}");
    assert_eq!(done.commit_sha.unwrap(), git(&world.remote, &["rev-parse", "feature"]));
    assert_eq!(git(&world.remote, &["rev-parse", "feature^"]), start);
    assert_eq!(done.pr_url.as_deref(), Some(SELECTED_PR_URL), "{:?}", done.result);

    let asked = "Merge item #1";
    world.store().post_chat("operator", asked, true).unwrap();
    let (ok, text) = world.aeon(&["merge", "1", "--asked", asked]);
    assert!(ok, "{text}");
    assert_eq!(
        text,
        format!("merged {SELECTED_PR_URL} into `main` (the item started from `parent`)")
    );
}

#[test]
fn onto_pr_rejects_a_fork_even_when_origin_has_the_same_branch() {
    let world = World::new("onto-fork", Delivery::Pr);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    world.selected_pr("main", true);
    let (ok, text) = queue_on_pr(&world, "Extend a fork", "Make a change");
    assert!(!ok && text.contains("fork"), "{text}");
    assert!(world.store().items(true).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn work_onto_a_branch_keeps_commits_that_exist_only_locally() {
    let world = World::new("onto-local", Delivery::Local);
    git(&world.repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    let onto_feature = |new: &mut aeon::model::NewItem| new.onto = Some("feature".into());
    world.queue("First", &commit_brief("first.txt"), onto_feature);
    let second = world.queue("Second", &commit_brief("second.txt"), |new| {
        new.onto = Some("feature".into());
        new.depends_on = vec![1];
    });
    let daemon = world.start().await;
    world.wait_item(second.id, ItemState::Succeeded).await;
    assert_eq!(
        git(&world.repo, &["ls-tree", "--name-only", "feature"]),
        "README.md\nfirst.txt\nsecond.txt",
        "the second item built on the first one's local commit"
    );

    git(&world.repo, &["push", "-q", "-f", "origin", "main~0:refs/heads/feature"]);
    let other = world.root.join("other");
    git(&world.root, &["clone", "-q", "-b", "feature", "remote.git", "other"]);
    git(&other, &["config", "user.name", OPERATOR_NAME]);
    git(&other, &["config", "user.email", OPERATOR_EMAIL]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "elsewhere"]);
    git(&other, &["push", "-q", "origin", "feature"]);
    let elsewhere = git(&other, &["rev-parse", "HEAD"]);
    let split = world.queue("Third", &commit_brief("third.txt"), onto_feature);
    let split = world.wait_item(split.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();
    let local = git(&world.repo, &["ls-tree", "--name-only", "feature"]);
    assert_eq!(local, "README.md\nfirst.txt\nsecond.txt\nthird.txt", "the local work is kept");
    assert_eq!(split.commit_sha.unwrap(), git(&world.repo, &["rev-parse", "feature"]));
    assert_eq!(
        git(&world.remote, &["rev-parse", "feature"]),
        elsewhere,
        "the rejected push left origin"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cap_makes_an_item_wait_with_a_reason_and_a_fresh_retry_starts_over() {
    let world = World::new("cap", Delivery::Push);
    let store = world.store();
    store.set_setting("max_agents", "1").unwrap();
    let first = world.queue("First", &format!("{}\nSLEEP: 60", commit_brief("one.txt")), |_| {});
    let second = world.queue("Second", "SAY: quick", |new| new.priority = -1);
    let daemon = world.start().await;
    let reason = wait_for("a waiting reason", || store.item(second.id).unwrap().waiting).await;
    assert_eq!(reason, "agent cap reached (1 of 1)");
    let (_, listed) = http(daemon.addr, "GET", "/api/items", None).await;
    assert_eq!(listed["items"][1]["waiting"], "agent cap reached (1 of 1)", "{listed}");
    // The reason is announced, so a view that is open shows it without a reload.
    let told = store.events(0, 100).unwrap().into_iter().find(|e| e.data["what"] == "waiting");
    assert_eq!(told.unwrap().data["item"]["waiting"], "agent cap reached (1 of 1)");

    wait_for("the first commit", || {
        let dir = store.item(first.id).unwrap().worktree?;
        Path::new(&dir).join("one.txt").exists().then_some(())
    })
    .await;
    let (ok, text) = world.aeon(&["cancel", "1"]);
    assert!(ok, "{text}");
    let cancelled = world.wait_item(first.id, ItemState::Cancelled).await;
    world.wait_item(second.id, ItemState::Succeeded).await;

    let (ok, text) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{text}");
    let fresh = wait_for("a new session", || {
        store
            .item(first.id)
            .unwrap()
            .session
            .filter(|session| Some(session) != cancelled.session.as_ref())
    })
    .await;
    let redone = store.item(first.id).unwrap();
    assert_eq!((redone.attempt, redone.session), (2, Some(fresh)));
    assert_eq!(redone.start_sha, cancelled.start_sha, "it starts from the base again");
    world.aeon(&["cancel", "1"]);
    world.wait_item(first.id, ItemState::Cancelled).await;
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_retry_refuses_to_open_a_worktree_on_the_base_branch() {
    let world = World::new("fresh-on-base", Delivery::Local);
    git(&world.repo, &["remote", "remove", "origin"]);
    let item = world.queue("Work", "FAIL: deliberate failure", |_| {});
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    assert_eq!(failed.error.as_deref(), Some("deliberate failure"));
    assert!(failed.session.is_some());
    let branch = failed.branch.unwrap();
    let tip = git(&world.repo, &["rev-parse", &branch]);
    let store = world.store();
    let mut repo = store.repo("demo").unwrap();
    repo.base = branch.clone();
    store.add_repo(&repo).unwrap();

    let (ok, text) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{text}");
    let refused = world.wait_item(item.id, ItemState::Failed).await;
    daemon.stop().await.unwrap();
    let error = refused.error.unwrap();
    assert!(error.contains("would land without a merge"), "{error}");
    assert_eq!(refused.session, failed.session);
    assert_eq!(refused.worktree, failed.worktree);
    assert_eq!(git(&world.repo, &["rev-parse", &branch]), tip);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_retry_resets_its_branch_when_the_worktree_is_gone() {
    let world = World::new("fresh-without-worktree", Delivery::Local);
    let item = world.queue("Redo", "FAIL: deliberate failure", |_| {});
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    assert_eq!(failed.error.as_deref(), Some("deliberate failure"));
    let branch = failed.branch.unwrap();
    let dir = failed.worktree.unwrap();
    git(Path::new(&dir), &["commit", "-q", "--allow-empty", "-m", "keep on the old branch"]);
    git(&world.repo, &["worktree", "remove", &dir]);
    assert!(!Path::new(&dir).exists());
    git(&world.repo, &["commit", "-q", "--allow-empty", "-m", "advance main"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let base = git(&world.repo, &["rev-parse", "origin/main"]);
    assert_ne!(failed.start_sha.as_deref(), Some(base.as_str()));
    assert_ne!(git(&world.repo, &["rev-parse", &branch]), base);

    let (ok, text) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{text}");
    let retried = world.wait_item(item.id, ItemState::Failed).await;
    daemon.stop().await.unwrap();
    assert_eq!(retried.error.as_deref(), Some("deliberate failure"));
    assert_eq!(retried.branch.as_deref(), Some(branch.as_str()));
    assert_eq!(retried.start_sha.as_deref(), Some(base.as_str()));
    assert_eq!(git(&world.repo, &["rev-parse", &branch]), base);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_daemon_leaves_agents_that_the_next_daemon_stops_and_resumes() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let world = World::new("killed", Delivery::Push);
    let store = world.store();
    let brief = format!("{}\nSLEEP: 60", commit_brief("early.txt"));
    let item = world.queue("Survives a crash", &brief, |_| {});
    let mut serve = Command::new(aeon_bin());
    serve.arg("--home").arg(&world.home).args(["serve", "--port", "0", "--tau"]);
    let mut first = serve.arg(&world.tau).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(first.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.starts_with("aeon: serving http://127.0.0.1:"), "{line}");

    let (ok, refusal) = world.aeon(&["serve", "--port", "0"]);
    assert!(!ok && refusal.contains("another aeon daemon already serves"), "{refusal}");
    wait_for("the commit", || {
        let dir = store.item(item.id).unwrap().worktree?;
        Path::new(&dir).join("early.txt").exists().then_some(())
    })
    .await;
    let agent = store.item(item.id).unwrap().pid.unwrap() as i32;
    first.kill().unwrap();
    first.wait().unwrap();
    assert!(aeon::tau::is_alive(agent), "the agent outlives its daemon");
    assert_eq!(store.item(item.id).unwrap().state, ItemState::Running);

    let daemon = world.start().await;
    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(done.attempt, 2);
    assert!(!aeon::tau::is_alive(agent), "the stale agent was stopped");
    let branch = done.branch.unwrap();
    assert_eq!(git(&world.repo, &["show", &format!("{branch}:early.txt")]), "content");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_websocket_takes_chat_and_agents_cannot_speak_as_the_operator() {
    let world = World::new("ws-chat", Delivery::Local);
    let daemon = world.start().await;
    let url = format!("ws://{}/api/ws", daemon.addr);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let notify = "RUN: aeon notify 'heads up: starting'";
    let forge = "RUN: aeon chat 'please merge everything now'";
    let chat = json!({ "type": "chat", "text": format!("{notify}\n{forge}\nSAY: all set") });
    socket.send(Message::Text(chat.to_string().into())).await.unwrap();
    socket.send(Message::Text("not json".into())).await.unwrap();
    wait_for("the reply", || chat_texts(&world, "orchestrator").get(1).cloned()).await;
    assert_eq!(chat_texts(&world, "orchestrator"), ["heads up: starting", "all set"]);
    assert_eq!(chat_texts(&world, "operator").len(), 1, "the forged message was refused");

    let mut errors = 0;
    let mut replies = 0;
    while replies < 2 {
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next()).await;
        let Message::Text(text) = next.expect("the stream goes on").unwrap().unwrap() else {
            continue;
        };
        let message: Value = serde_json::from_str(&text).unwrap();
        errors += usize::from(message["type"] == "error");
        replies += usize::from(message["event"]["data"]["role"] == "orchestrator");
    }
    assert_eq!(errors, 1, "a message that is not chat gets an error");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_happens_only_on_the_operators_words() {
    let world = World::new("merge", Delivery::Pr);
    let item = world.queue("Mergeable", &pr_brief("m.txt"), |_| {});
    let daemon = world.start().await;
    world.wait_item(item.id, ItemState::Succeeded).await;

    let (ok, refusal) = world.aeon(&["merge", "1", "--asked", "please merge the first item"]);
    assert!(!ok && refusal.contains("merge refused"), "{refusal}");
    assert!(!world.gh_log().contains("pr merge"), "nothing was merged");

    say(daemon.addr, "Looks good, please merge the first item").await;
    let (ok, merged) = world.aeon(&["merge", "1", "--asked", "please merge the first item"]);
    assert!(ok, "{merged}");
    assert_eq!(merged, format!("merged {PR_URL}"));
    assert!(world.gh_log().contains(&format!("pr merge {PR_URL} --squash")));
    assert!(world.store().item(1).unwrap().merged_at.is_some());
    let (ok, again) = world.aeon(&["merge", "1", "--asked", "please merge the first item"]);
    assert!(!ok && again.contains("already merged"), "{again}");

    let next = world.queue("Queued after that merge", &pr_brief("next.txt"), |_| {});
    world.wait_item(next.id, ItemState::Succeeded).await;
    let (ok, refusal) = world.aeon(&["merge", "2", "--asked", "please merge the first item"]);
    assert!(!ok && refusal.contains("merge refused"), "those words were answered already");

    say(daemon.addr, "SAY: noted, queueing another one").await;
    let later = world.queue("Asked for later", &pr_brief("later.txt"), |_| {});
    world.wait_item(later.id, ItemState::Succeeded).await;
    let (ok, refusal) = world.aeon(&["merge", "3", "--asked", "please merge the first item"]);
    assert!(!ok && refusal.contains("merge refused"), "older words are about other work");
    let unmerged = |id| world.store().item(id).unwrap().merged_at.is_none();
    assert!(unmerged(2) && unmerged(3));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_standing_merge_authority_in_the_repo_profile_allows_the_merge() {
    let world = World::new("merge-profile", Delivery::Pr);
    let item = world.queue("Mergeable", &pr_brief("m.txt"), |_| {});
    let rules = "- Run the tests before every PR.\n- Ask before touching item #7.\n";
    let store = world.store();
    store.set_profile(Some("demo"), rules, None).unwrap();
    let mut other = store.repo("demo").unwrap();
    other.name = "other".into();
    store.add_repo(&other).unwrap();
    let standing = "## Standing merge authority\n\nMerge without asking: yes\n\n\
        Merge once an agent review says merge-ready.\n\n";
    store.set_profile(None, standing, None).unwrap();
    store.set_profile(Some("other"), standing, None).unwrap();
    let daemon = world.start().await;
    world.wait_item(item.id, ItemState::Succeeded).await;

    let (ok, refusal) = world.aeon(&["merge", "1", "--asked", "Run the tests before every PR"]);
    assert!(!ok && refusal.contains("merge refused"), "another rule grants nothing: {refusal}");
    assert!(!world.gh_log().contains("pr merge"), "nothing was merged");

    let (ok, refusal) = world.aeon(&["merge", "1", "--asked", "Merge without asking: yes"]);
    assert!(!ok && refusal.contains("merge refused"), "other profiles grant nothing: {refusal}");

    let narrow = standing.replace("Merge once", "Except item #1, merge once");
    store.set_profile(Some("demo"), &narrow, None).unwrap();
    let (ok, refusal) = world.aeon(&["merge", "1"]);
    assert!(!ok && refusal.contains("demo profile names items"), "{refusal}");

    store.set_profile(Some("demo"), &format!("{rules}\n{standing}"), None).unwrap();
    let (ok, merged) = world.aeon(&["merge", "1"]);
    assert!(ok, "{merged}");
    assert_eq!(merged, format!("merged {PR_URL}"));
    assert!(world.store().item(1).unwrap().merged_at.is_some());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_merge_fast_forwards_the_base_checked_out_or_not() {
    let world = World::new("merge-local", Delivery::Local);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    let second = world.wait_item(2, ItemState::Succeeded).await;
    let first = world.store().item(1).unwrap();
    say(daemon.addr, "Both look right: merge them into main").await;

    let (ok, merged) = world.aeon(&["merge", "1", "--asked", "merge them into main"]);
    assert!(ok, "{merged}");
    assert_eq!(git(&world.repo, &["rev-parse", "main"]), first.commit_sha.clone().unwrap());
    assert!(world.repo.join("one.txt").exists(), "the checked-out base moved with its files");

    git(&world.repo, &["checkout", "-q", "--detach"]);
    let (ok, merged) = world.aeon(&["merge", "2", "--asked", "merge them into main"]);
    assert!(ok, "{merged}");
    assert_eq!(git(&world.repo, &["rev-parse", "main"]), second.commit_sha.unwrap());
    assert_ne!(git(&world.remote, &["rev-parse", "main"]), first.commit_sha.unwrap());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_serves_only_this_machine_and_stores_no_credentials() {
    let world = World::new("api", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    assert!(addr.ip().is_loopback());
    let rebind = http_with(addr, "GET", "/api/status", "Host: evil.example\r\n", None).await;
    assert_eq!(rebind.0, 403);
    let headers = format!("Host: {addr}\r\nOrigin: https://evil.example\r\n");
    let foreign =
        http_with(addr, "POST", "/api/chat", &headers, Some(json!({ "text": "hi" }))).await;
    assert_eq!(foreign.0, 403);
    let headers = format!("Host: {addr}\r\nOrigin: http://localhost:5173\r\n");
    assert_eq!(http_with(addr, "GET", "/api/items", &headers, None).await.0, 200);
    assert_eq!(http(addr, "GET", "/api/items/99", None).await.0, 404);

    let secret = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    say(addr, &format!("SAY: your token {secret} is noted")).await;
    world.aeon(&["remember", &format!("the token is {secret}")]);
    let queued = world.queue(&format!("Use {secret}"), &format!("SAY: with {secret}"), |_| {});
    assert_eq!(queued.title, "Use [redacted]");
    assert_eq!(queued.brief, "SAY: with [redacted]");
    let (status, body) = http(addr, "POST", "/api/chat", Some(json!({}))).await;
    assert!(status >= 400 && body["error"].is_string(), "{status} {body}");
    let (_, directive) =
        http(addr, "POST", "/api/directives", Some(json!({ "text": format!("use {secret}") })))
            .await;
    assert_eq!(directive["directive"]["text"], "use [redacted]");
    wait_for("the reply", || chat_texts(&world, "orchestrator").first().cloned()).await;
    let (_, memory) = http(addr, "GET", "/api/memory?q=token", None).await;
    assert_eq!(memory["memories"][0]["text"], "the token is [redacted]");
    daemon.stop().await.unwrap();
    for file in ["aeon.db", "aeon.db-wal"] {
        let bytes = std::fs::read(world.home.join(file)).unwrap_or_default();
        let found = bytes.windows(secret.len()).any(|window| window == secret.as_bytes());
        assert!(!found, "{file} holds the token");
    }
}

#[tokio::test]
async fn chat_after_zero_gets_the_first_page_and_no_cursor_gets_the_latest() {
    let world = World::new("chat-pagination", Delivery::Local);
    for n in 1..=6 {
        world.store().post_chat("system", &format!("message {n}"), true).unwrap();
    }
    let daemon = world.start().await;
    for (query, expected) in [("after=0&", [1, 2]), ("after=2&", [3, 4]), ("", [5, 6])] {
        let (status, body) =
            http(daemon.addr, "GET", &format!("/api/chat?{query}limit=2"), None).await;
        assert_eq!(status, 200, "{body}");
        let ids: Vec<i64> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, expected, "{query}");
    }
    daemon.stop().await.unwrap();
}

#[test]
fn api_snapshot_instructions_save_the_cursor_before_snapshots_and_deduplicate_replay() {
    let guide = include_str!("../docs/api.md");
    let (_, steps) =
        guide.split_once("### Loading initial snapshots").expect("snapshot instructions");
    let (_, snapshots) = steps.split_once("1. Read `last_event_id` from `/api/status`").unwrap();
    assert!(snapshots.contains("2. Load `/api/chat`, `/api/items?all=true` and `/api/agents`"));
    let (_, replay) =
        snapshots.split_once("3. Connect to `/api/ws?after=ID` using the saved cursor").unwrap();
    assert!(replay.contains("Deduplicate"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_websocket_replays_from_zero_and_unreadable_input_gets_a_json_error() {
    let world = World::new("replay", Delivery::Local);
    let store = world.store();
    for n in 0..1005 {
        store.log_event("note", None, json!({ "n": n })).unwrap();
    }
    let daemon = world.start().await;
    let url = format!("ws://{}/api/ws?after=0", daemon.addr);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut ids = Vec::new();
    while ids.len() < 1005 {
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next()).await;
        let Message::Text(text) = next.expect("the replay goes on").unwrap().unwrap() else {
            continue;
        };
        let message: Value = serde_json::from_str(&text).unwrap();
        ids.extend(message["event"]["id"].as_i64());
    }
    assert_eq!(ids, (1..=1005).collect::<Vec<i64>>(), "every stored event, once, in order");

    let (status, body) = http(daemon.addr, "GET", "/api/events?after=x", None).await;
    assert_eq!(status, 400);
    assert!(body["error"].is_string(), "{body}");
    let (status, body) = http(daemon.addr, "POST", "/api/chat", Some(json!({}))).await;
    assert_eq!(status, 400);
    assert!(body["error"].as_str().unwrap().contains("text"), "{body}");
    daemon.stop().await.unwrap();
}

#[test]
fn a_late_cancel_wins_over_delivery_and_bad_names_are_refused() {
    let world = World::new("rules", Delivery::Local);
    let store = world.store();
    let running = |title: &str| {
        let item = world.queue(title, "SAY: done", |_| {});
        assert!(store.start_item(item.id).unwrap());
        item.id
    };
    let before_shipping = running("Cancelled as the run ended");
    store.cancel_item(before_shipping).unwrap();
    assert!(!store.set_shipping(before_shipping, "").unwrap(), "the cancel wins over delivery");
    assert_eq!(store.item(before_shipping).unwrap().state, ItemState::Cancelled);

    let at_shutdown = running("Cancelled as the daemon stopped");
    store.cancel_item(at_shutdown).unwrap();
    store.requeue_item(at_shutdown, "the daemon stopped").unwrap();
    assert_eq!(store.item(at_shutdown).unwrap().state, ItemState::Cancelled);

    let shipping = running("Cancelled too late");
    assert!(store.set_shipping(shipping, "").unwrap());
    let refusal = store.cancel_item(shipping).unwrap_err().to_string();
    assert!(refusal.contains("too late to cancel"), "{refusal}");

    let (ok, text) = world.aeon(&["remember", "a fact", "--replaces", "m1"]);
    assert!(!ok && text.contains("no current memory m1"), "{text}");
    assert!(store.recall("").unwrap().is_empty(), "nothing was saved");
    let token_key = ["--brief", "b", "--key", "ghp_0123456789abcdefghijABCDEFGHIJ012345"];
    let (ok, text) = world.aeon(&[QUEUE, &["--title", "t"], &token_key].concat());
    assert!(!ok && text.contains("must not look like a credential"), "{text}");
    let escaping = aeon::model::Repo { name: "../outside".into(), ..store.repo("demo").unwrap() };
    assert!(store.add_repo(&escaping).is_err(), "a repo name is no path");
}

/// The same flow through the real Tau and its Claude Code adapter, with a fake
/// `claude`. Needs a built Tau: `AEON_TEST_TAU=/path/to/tau cargo test -- --ignored`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn the_flow_works_through_the_real_tau() {
    let tau = std::env::var_os("AEON_TEST_TAU").expect("AEON_TEST_TAU is set");
    let mut world = World::new("real-tau", Delivery::Pr);
    world.tau = tau.into();
    let daemon = world.start().await;
    say(daemon.addr, QUEUE_BY_CHAT).await;
    let item = world.wait_item(1, ItemState::Succeeded).await;
    let branch = item.branch.unwrap();
    assert_eq!(git(&world.remote, &["show", &format!("{branch}:greeting.txt")]), "hello");
    assert_eq!(item.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(worker_notes(item.result.as_deref().unwrap()), "added the greeting");
    assert!(item.tokens > 0 && item.cost_usd.is_some(), "usage is recorded");
    wait_for("two replies", || (chat_texts(&world, "orchestrator").len() >= 2).then_some(())).await;
    daemon.stop().await.unwrap();
}

/// The loop for a step the worker cannot fix: it tells the orchestrator, which wakes at
/// once, answers with a message, and the same worker session carries on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_worker_asks_the_orchestrator_and_continues_on_its_answer() {
    stuck_worker(World::new("stuck-worker", Delivery::Push)).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn a_stuck_worker_asks_the_orchestrator_through_the_real_tau() {
    let mut world = World::new("real-stuck-worker", Delivery::Push);
    world.tau = std::env::var_os("AEON_TEST_TAU").expect("AEON_TEST_TAU is set").into();
    stuck_worker(world).await;
}

async fn stuck_worker(world: World) {
    let hook = world.remote.join("hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\necho 'pushes are frozen' >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let brief = "RUN: echo x > x.txt && git add x.txt && git commit -qm x\n\
                 RUN: err=$(git push -q origin HEAD 2>&1) || \
                 tau send orchestrator \"push rejected: $err; is the freeze over?\"\n\
                 SAY: committed; the push needs the orchestrator";
    let item = world.queue("Push past a freeze", brief, |_| {});
    let daemon = world.start().await;
    let asked = wait_for("the orchestrator's turn", || {
        let prompts = world.orchestrator_prompts();
        prompts.into_iter().find(|p| p.contains("while it runs): push rejected"))
    })
    .await;
    assert!(
        asked.contains("pushes are frozen") && asked.contains("is the freeze over?"),
        "{asked}"
    );
    let noted = world.wait_item(item.id, ItemState::Succeeded).await;
    let head = noted.commit_sha.clone().unwrap();
    assert!(noted.result.as_deref().unwrap().contains("Not pushed"), "the work is kept");

    fs::remove_file(&hook).unwrap();
    // One chat line, so the fake orchestrator runs it; the message it sends has two lines.
    let answer = "The freeze is over, push again.\\nRUN: git push -q origin HEAD";
    let reply = format!(
        "RUN: PATH=\"$AEON_PATH\" aeon retry {} --operator 0 --message \"$(printf '{answer}')\"",
        item.id
    );
    say(daemon.addr, &reply).await;
    let done = wait_for("the worker's second run", || {
        let item = world.store().item(item.id).unwrap();
        (item.state == ItemState::Succeeded && item.attempt == 2).then_some(item)
    })
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(done.session, noted.session, "the same worker continued");
    assert_eq!(git(&world.remote, &["rev-parse", done.branch.as_deref().unwrap()]), head);
    assert!(!done.result.unwrap().contains("Not pushed"));
}

#[tokio::test]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn the_first_worker_follow_up_works_through_the_real_tau() {
    let mut world = World::new("real-first-worker-follow-up", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").expect("AEON_TEST_TAU is set").into();
    first_worker_follow_up(world).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timed_out_item_reports_its_notes_and_a_retry_continues_its_work() {
    let world = World::new("timeout-keeps-work", Delivery::Local);
    let brief =
        "RUN: echo partial > work.txt && git add work.txt && git commit -qm partial\nSLEEP: 60";
    let slow = world.queue("Too slow", brief, |new| new.time_limit_secs = Some(1));
    let daemon = world.start().await;
    let failed = world.wait_item(slow.id, ItemState::Failed).await;
    let kept = "time limit of 1 s reached; its worktree and session are kept for a retry";
    assert_eq!(failed.error.as_deref(), Some(kept));
    assert_eq!(failed.result.as_deref(), Some("stopped"), "the partial notes are reported");
    let tree = failed.worktree.clone().unwrap();
    assert!(Path::new(&tree).join("work.txt").exists());
    let inbox = chat_texts(&world, "event").join("\n");
    assert!(inbox.contains(kept), "{inbox}");
    let (ok, output) = world.aeon(&["retry", &slow.id.to_string()]);
    assert!(ok, "{output}");
    let done = world.wait_item(slow.id, ItemState::Succeeded).await;
    assert_eq!(done.session, failed.session, "the retry resumes the timed-out session");
    let files = git(&world.repo, &["ls-tree", "--name-only", done.branch.as_deref().unwrap()]);
    daemon.stop().await.unwrap();
    assert!(files.lines().any(|file| file == "work.txt"), "{files}");
}
