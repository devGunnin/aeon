mod common;

use std::net::SocketAddr;
use std::process::Command;

use aeon::cards::{Answer, Effect, Referent, State};
use aeon::model::{Delivery, ItemState, Repo};
use common::{World, aeon_bin, git, http};
use serde_json::{Value, json};

const FIRST: &str = "# Maps\nKeep routes offline.\n";
const SECOND: &str = "# Maps\nSync by default.";
const URL: &str = "/api/vision/demo";

async fn get(addr: SocketAddr, path: &str) -> Value {
    let (status, data) = http(addr, "GET", path, None).await;
    assert_eq!(status, 200, "{data}");
    assert!(data.is_object());
    data
}

async fn propose(addr: SocketAddr, base: i64, mut change: Value) -> i64 {
    let doc = get(addr, URL).await;
    change["path"] = doc["path"].clone();
    change["base"] = json!(base);
    change["rationale"] = json!("Support offline clients.");
    change["tradeoffs"] = json!("Costs disk space.");
    let (status, result) = http(addr, "POST", URL, Some(change)).await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["card"]["state"], "open");
    assert_eq!(get(addr, URL).await["version"], base);
    result["card"]["id"].as_i64().unwrap()
}

fn approve(base: i64) -> Value {
    json!({"vision":{"label":"Approve","revision":1,"repo":"demo","base":base}})
}

async fn decide(addr: SocketAddr, id: i64, body: Value, status: u16) {
    let path = format!("/api/cards/{id}/resolve");
    let (actual, data) = http(addr, "POST", &path, Some(body)).await;
    assert_eq!(actual, status, "{data}");
    if status == 200 {
        assert_eq!(data["card"]["state"], "resolved");
    } else {
        assert!(data["error"].is_string(), "{data}");
    }
}

#[tokio::test]
async fn only_explicit_scoped_approval_applies_even_in_auto_mode() {
    let world = World::new("vision-auto", Delivery::Local);
    world.store().set_setting("profile_updates", "auto").unwrap();
    let daemon = world.start().await;
    let addr = daemon.addr;
    let id = propose(addr, 0, json!({"text":FIRST})).await;
    let patch = get(addr, &format!("/api/cards/{id}/vision")).await;
    assert_eq!(
        patch["diff"],
        "--- vision/demo.md\n+++ vision/demo.md\n@@ -0,0 +1,2 @@\n+# Maps\n+Keep routes offline.\n"
    );
    assert_eq!(patch["tradeoffs"], "Costs disk space.");
    let evidence = get(addr, &format!("/api/cards/{id}/evidence")).await;
    assert_eq!(evidence["diff"], patch["diff"]);
    assert_eq!(evidence["truncated"], false);
    let path = format!("/api/cards/{id}/messages");
    assert_eq!(http(addr, "POST", &path, Some(json!({"text":"Why?"}))).await.0, 200);
    for wrong in [
        json!({"choice":{"label":"Approve","revision":1}}),
        json!({"vision":{"label":"Approve","revision":1,"repo":"other","base":0}}),
        json!({"vision":{"label":"Approve","revision":2,"repo":"demo","base":0}}),
        approve(1),
    ] {
        decide(addr, id, wrong, 400).await;
    }
    assert_eq!(get(addr, URL).await["text"], "");
    decide(addr, id, approve(0), 200).await;
    decide(addr, id, approve(0), 400).await;
    let rejected = propose(addr, 1, json!({"text":SECOND})).await;
    decide(addr, rejected, json!({"words":"Approve"}), 200).await;
    let store = world.store();
    assert_eq!(store.card(rejected).unwrap().resolution.unwrap().effect, Effect::Reject);
    let (exception, _) = store
        .raise_card(&Referent {
            question: "Use sync for this test only?".into(),
            repo: Some("demo".into()),
            ..Referent::default()
        })
        .unwrap();
    store.resolve_card(exception.id, &Answer::Words("Yes, once.".into())).unwrap();
    let doc = get(addr, URL).await;
    assert_eq!(doc["text"], FIRST);
    assert_eq!(doc["history"][1]["version"], 1);
    assert_eq!(doc["history"][1]["rationale"], "Support offline clients.");
    assert_eq!(store.profile(Some("demo")).unwrap(), "");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_stale_draft_survives_and_restore_needs_a_fresh_decision_after_restart() {
    let world = World::new("vision-restore", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let first = propose(addr, 0, json!({"text":FIRST})).await;
    let competing = propose(addr, 0, json!({"text":SECOND})).await;
    decide(addr, first, approve(0), 200).await;
    decide(addr, competing, approve(0), 400).await;
    assert_eq!(world.store().card(competing).unwrap().state, State::Overtaken);
    let saved = get(addr, &format!("/api/cards/{competing}/vision")).await;
    assert_eq!(saved["text"], SECOND);
    let second = propose(addr, 1, json!({"text":saved["text"]})).await;
    assert!(
        get(addr, &format!("/api/cards/{second}/vision")).await["diff"]
            .as_str()
            .unwrap()
            .contains("-Keep routes offline.\n+Sync by default.\n\\ No newline")
    );
    decide(addr, second, approve(1), 200).await;
    let restore = propose(addr, 2, json!({"restore":1})).await;
    daemon.stop().await.unwrap();

    let daemon = world.start().await;
    let addr = daemon.addr;
    assert_eq!(get(addr, URL).await["text"], SECOND);
    let patch = get(addr, &format!("/api/cards/{restore}/vision")).await;
    assert!(patch["diff"].as_str().unwrap().contains("-Sync by default."));
    assert_eq!(patch["text"], FIRST);
    decide(addr, restore, approve(1), 400).await;
    decide(addr, restore, approve(2), 200).await;
    let doc = get(addr, URL).await;
    assert_eq!(doc["version"], 3);
    assert_eq!(doc["text"], FIRST);
    assert_eq!(doc["history"][0]["restore"], 1);
    assert_eq!(doc["history"][1]["version"], 2);
    assert!(doc["history"][0]["settled_at"].is_number());
    assert_eq!(get(addr, &format!("/api/cards/{first}/vision")).await["text"], FIRST);
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_new_repository_has_no_vision_and_workers_get_only_their_brief() {
    let world = World::new("vision-scope", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let initial = get(addr, URL).await;
    assert_eq!(initial["version"], 0);
    assert_eq!(initial["text"], "");
    assert_eq!(initial["history"], json!([]));
    let id = propose(addr, 0, json!({"text":FIRST})).await;
    decide(addr, id, approve(0), 200).await;
    let store = world.store();
    let mut other = Repo { name: "other".into(), ..store.repo("demo").unwrap() };
    store.add_repo(&other).unwrap();
    let fresh = get(addr, "/api/vision/other").await;
    assert_eq!(fresh["text"], "");
    assert_eq!(fresh["history"], json!([]));
    assert_eq!(
        world.aeon(&["vision", "show", "--repo", "other"]),
        (true, "other Vision v0".into())
    );
    assert!(!world.repo.join("VISION.md").exists());
    assert_eq!(git(&world.repo, &["status", "--porcelain"]), "");
    daemon.stop().await.unwrap();

    let brief = "Correct the help text.";
    for repo in ["demo", "other"] {
        let (ok, output) = world.aeon(&[
            "queue",
            "--repo",
            repo,
            "--title",
            "Help",
            "--brief",
            brief,
            "--engine",
            "claude-code",
            "--model",
            "haiku",
            "--effort",
            "low",
        ]);
        assert!(ok && !output.contains("offline"), "{output}");
    }
    assert_eq!(store.items(true).unwrap().len(), 2);
    assert!(store.items(true).unwrap().iter().all(|item| item.brief == brief));
    other.name = "demo".into();
    other.path = world.remote.display().to_string();
    store.add_repo(&other).unwrap();
    assert_eq!(world.aeon(&["vision", "show", "--repo", "demo"]), (true, "demo Vision v0".into()));
}

#[test]
fn only_the_orchestrator_can_propose_from_the_cli() {
    let world = World::new("vision-cli", Delivery::Local);
    let args = [
        "vision",
        "propose",
        "--repo",
        "demo",
        "--base",
        "0",
        "--rationale",
        "Coverage",
        "--tradeoffs",
        "Disk usage",
        FIRST,
    ];
    assert!(!world.aeon(&args).0);
    for role in ["worker", "card", "orchestrator"] {
        let result = Command::new(aeon_bin())
            .arg("--home")
            .arg(&world.home)
            .args(args)
            .env("AEON_AGENT", role)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), role == "orchestrator", "{result:?}");
    }
    let store = world.store();
    assert_eq!(store.cards(false).unwrap().len(), 1);
    assert!(store.cards(false).unwrap()[0].work.is_none());
    assert!(store.remove_repo("demo").unwrap());
    assert_eq!(store.card(1).unwrap().state, State::Overtaken);
}

#[tokio::test]
async fn invalid_or_stale_input_creates_no_card_and_never_changes_history() {
    let world = World::new("vision-boundary", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let doc = get(addr, URL).await;
    let first = propose(addr, 0, json!({"text":FIRST})).await;
    decide(addr, first, approve(0), 200).await;
    for invalid in [
        json!({"path":"/another/checkout"}),
        json!({"base":0}),
        json!({"text":"  "}),
        json!({"text":FIRST}),
        json!({"rationale":""}),
        json!({"tradeoffs":" "}),
        json!({"restore":1}),
        json!({"restore":9, "text":null}),
    ] {
        let mut draft = json!({
            "path":doc["path"], "base":1, "text":SECOND,
            "rationale":"Devices stay in sync", "tradeoffs":"Needs a connection",
        });
        draft.as_object_mut().unwrap().extend(invalid.as_object().unwrap().clone());
        let (status, result) = http(addr, "POST", URL, Some(draft)).await;
        assert_eq!(status, 400, "{result}");
        assert!(result["error"].is_string());
    }
    let current = get(addr, URL).await;
    assert_eq!(current["text"], FIRST);
    assert_eq!(current["history"].as_array().unwrap().len(), 1);
    assert!(world.store().cards(false).unwrap().is_empty());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn resumed_turns_distinguish_checkouts_with_opposite_vision_at_version_one() {
    let world = World::new("vision-switch", Delivery::Local);
    git(&world.root, &["clone", "-q", "remote.git", "second"]);
    let store = world.store();
    let a = store.repo("demo").unwrap();
    let b = Repo { path: world.root.join("second").display().to_string(), ..a.clone() };
    let daemon = world.start().await;
    let mut indexes = Vec::new();
    for (turn, repo) in [&a, &b, &a, &b, &b].into_iter().enumerate() {
        store.add_repo(repo).unwrap();
        let text = if repo.path == a.path { "Never sync." } else { "Always sync." };
        if turn < 2 {
            let card = propose(daemon.addr, 0, json!({"text":text})).await;
            decide(daemon.addr, card, approve(0), 200).await;
        } else {
            store.post_chat("operator", "Review demo", false).unwrap();
        }
        drain(&world).await;
        let doc = get(daemon.addr, URL).await;
        assert_eq!(doc["version"], 1);
        assert_eq!(doc["text"], text);
        let prompt = &world.orchestrator_prompts()[turn];
        assert_eq!(prompt.contains("resumed=yes"), turn > 0);
        assert!(!prompt.contains(&repo.path));
        let expected = if matches!(turn, 2 | 3) { 1 } else { 0 };
        assert_eq!(prompt.matches(text).count(), expected, "{prompt}");
        assert_eq!(prompt.matches("sync.").count(), expected, "{prompt}");
        let index = prompt.lines().find(|line| line.starts_with("Vision: ")).unwrap();
        indexes.push(index.to_owned());
    }
    daemon.stop().await.unwrap();
    assert_ne!(indexes[2], indexes[3], "{indexes:?}");
    assert_eq!(indexes[0], indexes[2]);
    assert_eq!(indexes[1], indexes[3]);
    assert_eq!(indexes[3], indexes[4]);
}

#[tokio::test]
async fn cli_history_distinguishes_approval_from_a_rejection_note_saying_approve() {
    let world = World::new("vision-history", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let approved = propose(addr, 0, json!({"text":FIRST})).await;
    decide(addr, approved, approve(0), 200).await;
    let rejected = propose(addr, 1, json!({"text":SECOND})).await;
    decide(addr, rejected, json!({"words":"Approve"}), 200).await;
    assert_eq!(get(addr, URL).await["text"], FIRST);
    daemon.stop().await.unwrap();

    let (ok, history) = world.aeon(&["cards", "--all"]);
    assert!(ok, "{history}");
    for (card, outcome) in [(rejected, r#"Rejected | note "Approve""#), (approved, "Approved")] {
        let (ok, details) = world.aeon(&["card", "show", &card.to_string()]);
        assert!(ok, "{details}");
        let summary = details.lines().next().unwrap();
        assert!(history.lines().any(|line| line == summary), "{history}");
        assert!(summary.ends_with(outcome), "{summary}");
    }
}

async fn drain(world: &World) {
    let store = world.store();
    common::wait_for("Vision turn", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
}

#[tokio::test]
async fn vision_follows_the_session_through_changes_and_lost_resumes() {
    let world = World::new("vision-resume", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    let id = propose(daemon.addr, 0, json!({"text":FIRST})).await;
    decide(daemon.addr, id, approve(0), 200).await;
    drain(&world).await;
    let item = world.queue("Check", "SAY: checked", |_| {});
    world.wait_item(item.id, ItemState::Succeeded).await;
    drain(&world).await;
    let prompts = world.orchestrator_prompts();
    assert!(!prompts[0].contains(FIRST), "approval alone is not use");
    assert!(prompts[1].contains(FIRST) && prompts[1].contains("resumed=yes"), "{prompts:?}");

    let next = propose(daemon.addr, 1, json!({"text":SECOND})).await;
    decide(daemon.addr, next, approve(1), 200).await;
    drain(&world).await;
    let authorized = "In demo, I waive the sync default for the pilot only. Keep it offline.";
    let retry = format!("{authorized}\nFAIL_RESUMED: lost");
    for request in ["Review item 1", "Review demo", &retry] {
        store.post_chat("operator", request, false).unwrap();
        drain(&world).await;
    }
    let prompts = world.orchestrator_prompts();
    assert!(prompts[3].contains(SECOND) && !prompts[3].contains(FIRST), "{prompts:?}");
    for prompt in &prompts[4..6] {
        assert!(prompt.contains("resumed=yes") && !prompt.contains(SECOND), "{prompt}");
    }
    let fresh = &prompts[6];
    assert!(fresh.contains("# Session start") && fresh.contains(SECOND));
    assert!(fresh.contains("explicit operator exception in chat or Inbox"));
    assert!(fresh.contains(&format!("[operator] {authorized}\n")));
    assert!(store.cards(false).unwrap().is_empty());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_scoped_direction_allows_independent_progress_and_survives_session_rotation() {
    let world = World::new("vision-direction", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    let id = propose(daemon.addr, 0, json!({"text":FIRST})).await;
    decide(daemon.addr, id, approve(0), 200).await;
    drain(&world).await;

    let request = "In demo, require a connection for the pilot only. Also fix the map legend.";
    let question = "Allow the pilot alone to require connectivity despite the offline rule?";
    // The fake engine scripts the calls. Attach the card before dispatch starts.
    store.set_setting("max_agents", "0").unwrap();
    let queue = "aeon queue --repo demo --engine codex --model m --effort high";
    let commands = format!(
        "ready\nRUN: export PATH=\"$AEON_PATH\"; {queue} --title Pilot --brief 'Follow the decision' && \
         aeon ask '{question}' --repo demo --blocks 1 && {queue} --title Legend --brief 'Fix legend'"
    );
    store.post_chat("operator", request, false).unwrap();
    store.post_chat("event", &commands, false).unwrap();
    drain(&world).await;
    let prompt = world.orchestrator_prompts().pop().unwrap();
    assert!(prompt.contains(FIRST) && prompt.contains(&format!("[operator] {request}\n")));
    assert!(prompt.contains("temporary request alone doesn't waive a constraint"));
    assert!(prompt.contains("hold just that part") && prompt.contains("Continue independent work"));
    assert_eq!(store.items(true).unwrap().len(), 2, "{prompt}");

    store.set_setting("max_agents", "2").unwrap();
    let legend = world.wait_item(2, ItemState::Succeeded).await;
    drain(&world).await;
    assert!(legend.brief.contains(request) && !legend.brief.contains(FIRST));
    let open = store.cards(false).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].blocks, [1]);
    assert_eq!(open[0].repo.as_deref(), Some("demo"));
    assert_eq!(store.item(1).unwrap().state, ItemState::Queued);

    store.set_setting("max_agents", "0").unwrap();
    store.set_setting("max_session_turns", "1").unwrap();
    let exception = "Yes, waive the offline rule for the pilot only.";
    decide(daemon.addr, open[0].id, json!({"words":exception}), 200).await;
    drain(&world).await;
    let prompt = world.orchestrator_prompts().pop().unwrap();
    assert!(prompt.contains(exception));
    assert!(prompt.contains("# Session start") && prompt.contains(FIRST), "{prompt}");
    assert!(
        prompt.contains(question) && prompt.contains("only within its scope, without asking again")
    );
    store.set_setting("max_agents", "2").unwrap();
    let pilot = world.wait_item(1, ItemState::Succeeded).await;
    let log = format!("{}.prompts.log", pilot.worktree.unwrap());
    let worker = std::fs::read_to_string(log).unwrap();
    assert!(worker.contains(exception) && worker.contains(request) && !worker.contains(FIRST));
    assert!(store.cards(false).unwrap().is_empty());
    let doc = get(daemon.addr, URL).await;
    assert_eq!(doc["version"], 1);
    assert_eq!(doc["text"], FIRST);
    daemon.stop().await.unwrap();
}
