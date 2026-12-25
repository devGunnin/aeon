//! The decision inbox through a running daemon, with the fake Tau as every agent.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::process::{Command, Output, Stdio};

use aeon::cards::State;
use aeon::items::Outcome;
use aeon::model::{Delivery, ItemState};
use futures_util::StreamExt;
use serde_json::{Value, json};

use common::{PR_URL, World, aeon_bin, commit_brief, git, http, pr_brief, wait_for};

/// Runs `aeon` as the agent whose Tau run is `run`, as the real Tau names its runs.
fn as_agent(world: &World, run: &str, args: &[&str], input: &str) -> (bool, String) {
    let mut path = world.bin.clone().into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let mut child = Command::new(aeon_bin())
        .arg("--home")
        .arg(&world.home)
        .args(args)
        .env("PATH", path)
        .env("AEON_AGENT", "bus")
        .env("TAU_RUN", run)
        .env_remove("TAU_NAME")
        .env_remove("TAU_PARENT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A refused command ends without reading its input.
    let _ = std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes());
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    (status.success(), String::from_utf8([stdout, stderr].concat()).unwrap().trim().to_string())
}

/// The runs of every agent so far, by name and in order.
fn runs(world: &World) -> Vec<String> {
    let log = fs::read_to_string(world.home.join("runs.log")).unwrap_or_default();
    log.lines().map(|line| line.split(' ').next().unwrap().to_string()).collect()
}

async fn card(addr: SocketAddr, id: i64) -> Value {
    let (status, body) = http(addr, "GET", &format!("/api/cards/{id}"), None).await;
    assert_eq!(status, 200, "{body}");
    body
}

/// Waits until the card agent has nothing left to do for a card.
async fn settled_card(addr: SocketAddr, id: i64) -> Value {
    for _ in 0..400 {
        let body = card(addr, id).await;
        if body["card"]["work"].is_null() {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the card agent never finished: {}", card(addr, id).await);
}

/// Waits until the orchestrator has no event to hear, and returns how often it has run.
async fn quiet_orchestrator(world: &World) -> usize {
    let store = world.store();
    wait_for("a quiet orchestrator", || store.undelivered_chat().unwrap().is_empty().then_some(()))
        .await;
    world.orchestrator_prompts().len()
}

const LEFT_OR_RIGHT: &str = "{\"title\": \"Left or right?\",
    \"options\": [{\"label\": \"Left\", \"detail\": \"shorter\"}, {\"label\": \"Right\"}]}";

/// A note that has the fake card agent save `text` as the card.
fn writes(world: &World, text: &str) -> String {
    let file = world.root.join("card.txt");
    fs::write(&file, text).unwrap();
    format!("CARD RUN: aeon card write < {}", file.display())
}

#[tokio::test]
async fn a_merge_card_is_written_talked_over_and_merged_with_one_orchestrator_turn() {
    let world = World::new("inbox-merge", Delivery::Pr);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("schema.sql"), |_| {});
    let item = world.wait_item(1, ItemState::Succeeded).await;
    let turns = quiet_orchestrator(&world).await;

    let note = writes(
        &world,
        r#"{"title": "Merge the new schema?", "suggest": "Merge"}

Adds the table that sign-ins will be kept in.

```facets
[{"facet": "data", "level": 2, "value": "1 file of schema",
  "evidence": [{"file": "schema.sql", "quote": "content"}]},
 {"facet": "network", "level": 0}, {"facet": "Upkeep", "level": 1, "value": "one table more"}]
```
"#,
    );
    let (ok, said) =
        as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1", "--note", &note], "");
    assert!(ok, "{said}");
    assert_eq!(said, "in the inbox: c1 open merge #1 \"Merge #1?\"");

    let written = settled_card(addr, 1).await["card"].clone();
    assert_eq!(written["title"], "Merge the new schema?", "{written:#}");
    assert_eq!((&written["kind"], &written["pr_url"]), (&json!("merge"), &json!(PR_URL)));
    let canvas = json!([
        { "kind": "text", "text": "Adds the table that sign-ins will be kept in." },
        { "kind": "facets" },
    ]);
    assert_eq!((&written["canvas"], &written["suggest"]), (&canvas, &json!("Merge")));
    assert_eq!((&written["change"], &written["backed"]), (&json!("1 file, 1 line"), &json!(true)));
    let labels: Vec<_> =
        written["options"].as_array().unwrap().iter().map(|o| &o["label"]).collect();
    assert_eq!(labels, ["Merge", "Not yet"]);

    // Read, inferred, measured and unread facets are told apart.
    let facets = written["facets"].as_array().unwrap();
    let facet = |key: &str| facets.iter().find(|facet| facet["key"] == key).unwrap();
    assert_eq!(
        (&facet("reach")["value"], &facet("reach")["basis"]),
        (&json!("1 file, 1 line"), &json!("measured"))
    );
    assert_eq!((&facet("data")["level"], &facet("data")["basis"]), (&json!(2), &json!("cited")));
    assert_eq!(
        (&facet("network")["value"], &facet("network")["basis"]),
        (&json!("none seen"), &json!("inferred"))
    );
    for unread in ["api", "access", "prompts", "deps"] {
        assert_eq!(facet(unread)["value"], "not checked");
        assert!(facet(unread)["level"].is_null() && facet(unread)["basis"].is_null());
    }
    // One that only this card has stands after them.
    let own = facets.last().unwrap();
    assert_eq!((&own["label"], &own["basis"]), (&json!("Upkeep"), &json!("inferred")));
    // The cited line is where the evidence says it is.
    let (status, evidence) = http(addr, "GET", "/api/cards/1/evidence", None).await;
    assert_eq!((status, &evidence["to"]), (200, &json!(item.commit_sha)));
    let at = facet("data")["evidence"][0]["at"].as_u64().unwrap() as usize;
    assert_eq!(evidence["diff"].as_str().unwrap().lines().nth(at - 1), Some("+content"));

    let question = json!({ "text": "Can it be undone?\nCARD SAY: Yes, nothing reads it yet." });
    let (status, said) = http(addr, "POST", "/api/cards/1/messages", Some(question)).await;
    assert_eq!((status, &said["message"]["role"]), (200, &json!("operator")));
    let talk = settled_card(addr, 1).await;
    let replies: Vec<_> = talk["messages"].as_array().unwrap().iter().map(|m| &m["role"]).collect();
    assert_eq!(replies, ["operator", "agent"]);
    assert_eq!(talk["messages"][1]["text"], "Yes, nothing reads it yet.");
    assert_eq!(
        (&talk["card"]["agent"]["runs"], &talk["card"]["agent"]["model"]),
        (&json!(2), &json!("haiku"))
    );

    // Two runs of the card agent, the second in the session of the first; the orchestrator none.
    assert_eq!(runs(&world).iter().filter(|run| *run == "card-1").count(), 2);
    let prompts = fs::read_to_string(world.home.join("cards/1.prompts.log")).unwrap();
    let sessions: Vec<_> = prompts.lines().filter(|line| line.starts_with("=== ")).collect();
    assert!(sessions[0].contains("resumed= ") && sessions[1].contains("resumed=yes"));
    assert!(sessions[0].contains(sessions[1].split(' ').nth(1).unwrap()));
    assert!(prompts.contains("## Brief\n") && prompts.contains("# The diff\n"), "{prompts}");
    assert_eq!(world.orchestrator_prompts().len(), turns, "no turn for writing or talking");

    let refused = as_agent(&world, "orchestrator", &["merge", "1"], "");
    assert!(
        !refused.0 && refused.1.contains("no merge card for the recorded commit"),
        "{refused:?}"
    );
    let answer = json!({ "choice": { "label": "Merge", "revision": written["revision"] } });
    let (status, done) = http(addr, "POST", "/api/cards/1/resolve", Some(answer)).await;
    assert_eq!((status, &done["card"]["state"]), (200, &json!("resolved")), "{done}");
    assert_eq!(quiet_orchestrator(&world).await, turns + 1, "one turn for the answer");
    let told = world.orchestrator_prompts().pop().unwrap();
    assert!(told.contains("#1 card c1 answered: Merge. The operator authorized"), "{told}");

    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1"], "");
    assert!(ok && said.contains("merged"), "{said}");
    assert!(world.store().item(1).unwrap().merged_at.is_some());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_canvas_shows_what_the_worker_left_and_what_the_card_agent_built() {
    let world = World::new("inbox-canvas", Delivery::Pr);
    let daemon = world.start().await;
    let addr = daemon.addr;
    // The smallest PNG there is.
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let brief = format!(
        "RUN: cd .aeon/assets && echo {pixel} | base64 -d | tee before-login.png > after-login.png\n\
         {}\nSAY: Sign-in went from 12 ms to 4 ms.",
        pr_brief("login.css").replace("SAY:", "NOTE:")
    );
    world.queue("Ship it", &brief, |_| {});
    world.wait_item(1, ItemState::Succeeded).await;

    let text = "{\"title\": \"Merge the login page?\"}

```compare Login
before-login.png -> after-login.png
```
```measure
Sign-in: 12 -> 4 ms
> from 12 ms to 4 ms
```
```quote All tests
128 passed
```
```html 200 Where the time went
<p onclick=alert(1)>4 ms</p>
```
![Gone](gone.png)
";
    let note = writes(&world, text);
    let args = ["ask", "--merge", "--item", "1", "--note", &note];
    assert!(as_agent(&world, "orchestrator", &args, "").0);

    let written = settled_card(addr, 1).await["card"].clone();
    let page = written["canvas"][3]["file"]["path"].as_str().unwrap().to_string();
    assert!(page.starts_with("card-1/canvas-") && page.ends_with(".html"), "{page}");
    let file = |path: &str, size: Value| json!({ "path": path, "width": size, "height": size, "moves": false });
    assert_eq!(
        written["canvas"],
        json!([
            { "kind": "pair", "before": file("before-login.png", json!(1)),
              "after": file("after-login.png", json!(1)), "caption": "Login" },
            { "kind": "measure", "label": "Sign-in", "before": 12.0, "after": 4.0, "unit": "ms",
              "quote": "from 12 ms to 4 ms", "source": "report" },
            // Nobody but the card agent says so: shown, and shown as that.
            { "kind": "quote", "text": "128 passed", "caption": "All tests", "source": null },
            { "kind": "file", "file": file(&page, Value::Null), "caption": "Where the time went",
              "height": 200, "scripted": false },
            { "kind": "broken", "what": "picture", "why": "`gone.png` is not on the asset shelf",
              "text": "![Gone](gone.png)" },
        ]),
        "{written:#}"
    );
    // The page is a file of the item's shelf, which has the one sandbox for it.
    let shelved = async || {
        let (status, body) = http(addr, "GET", "/api/assets?item=1", None).await;
        assert_eq!(status, 200, "{body}");
        let assets = body["shelves"][0]["assets"].as_array().unwrap().clone();
        assets.into_iter().find(|asset| asset["path"] == page).expect("the page is listed")
    };
    while shelved().await["writing"] == true {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(shelved().await["title"], "Where the time went");
    let held = world.home.join("cards/1/.aeon/assets").join(&page);
    let html = fs::read_to_string(held).unwrap();
    assert!(html.contains("<p onclick=alert(1)>4 ms</p>"), "{html}");
    let prompts = fs::read_to_string(world.home.join("cards/1.prompts.log")).unwrap();
    assert!(prompts.contains("before-login.png"), "the agent is told of the pair: {prompts}");

    // A thin card is saved like any other, and its agent told what it may have missed.
    let (ok, said) = as_agent(&world, "card-1", &["card", "write"], "Only this.");
    assert!(ok && said.starts_with("saved. Worth a look:"), "{said}");
    for part in ["title: none", "before-login.png", "nothing on it can be checked"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let wrong = "{\"title\": \"Merge?\", \"suggest\": \"Perhaps\"}";
    let (ok, said) = as_agent(&world, "card-1", &["card", "write"], wrong);
    assert!(!ok && said.contains("not the label of an option"), "{said}");
    let now = card(addr, 1).await["card"].clone();
    assert_eq!(now["canvas"], json!([{ "kind": "text", "text": "Only this." }]));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_busy_inbox_holds_up_neither_the_queue_nor_the_orchestrators_session() {
    let world = World::new("inbox-busy", Delivery::Push);
    world.store().set_setting("max_agents", "1").unwrap();
    world.store().set_setting("max_session_turns", "2").unwrap();
    let daemon = world.start().await;
    for number in 1..=12 {
        let question = format!("Question {number}?");
        let args = ["ask", &question, "--note", "CARD SLEEP: 30"];
        assert!(as_agent(&world, "orchestrator", &args, "").0);
    }
    wait_for("card agents", || (runs(&world).len() >= 3).then_some(())).await;
    world.queue("one", &commit_brief("one.txt"), |_| {});
    world.queue("two", &commit_brief("two.txt"), |_| {});
    world.wait_item(2, ItemState::Succeeded).await;
    let turns = quiet_orchestrator(&world).await;

    let busy = runs(&world).into_iter().filter(|run| run.starts_with("card-")).count();
    assert_eq!(busy, 3, "twelve cards, three agents: {:?}", runs(&world));
    let open = world.store().cards(false).unwrap();
    assert!(open.iter().all(|card| card.work == Some("composing")), "still at it meanwhile");
    assert_eq!(open.len(), 12);
    // Every turn was an item's outcome; the cards took none of the session's two.
    assert!((1..=2).contains(&turns), "{turns} turns");
    let told = world.orchestrator_prompts().concat();
    assert!(told.contains("Asked, unanswered (`aeon cards`): c1, c2, c3"), "{told}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_card_agent_that_fails_is_seen_and_leaves_the_card_answerable() {
    let world = World::new("inbox-failures", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let note = "CARD FAIL: no credit left";
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", note], "").0);
    let failed = settled_card(addr, 1).await["card"].clone();
    assert_eq!(failed["problem"], "no credit left");
    assert_eq!((&failed["title"], &failed["question"]), (&Value::Null, &json!("Which way?")));
    assert_eq!(failed["agent"]["runs"], 2, "one retry, then it says so");

    let silent = json!({ "text": "Why?" });
    assert_eq!(http(addr, "POST", "/api/cards/1/messages", Some(silent)).await.0, 200);
    let talk = settled_card(addr, 1).await["messages"].clone();
    assert_eq!(talk[1]["role"], "note");
    assert_eq!(talk[1]["text"], "No reply: no credit left. Ask again, or decide without it.");

    let (status, body) = http(addr, "POST", "/api/cards/1/recheck", None).await;
    assert_eq!((status, &body["card"]["work"]), (200, &json!("composing")));
    let words = json!({ "words": "left" });
    let (status, body) = http(addr, "POST", "/api/cards/1/resolve", Some(words)).await;
    assert_eq!((status, &body["card"]["resolution"]["words"]), (200, &json!("left")));

    for (path, sent, status, part) in [
        ("/api/cards/1/resolve", json!({ "words": "right" }), 400, "already resolved"),
        ("/api/cards/1/messages", json!({ "text": "Hm?" }), 400, "already resolved"),
        ("/api/cards/9/messages", json!({ "text": "Hm?" }), 404, "no card c9"),
    ] {
        let (got, body) = http(addr, "POST", path, Some(sent)).await;
        assert_eq!(got, status, "{path}: {body}");
        assert!(body["error"].as_str().unwrap().contains(part), "{body}");
    }
    let (status, all) = http(addr, "GET", "/api/cards", None).await;
    assert_eq!((status, all), (200, json!({ "cards": [] })));
    let (_, all) = http(addr, "GET", "/api/cards?all=true", None).await;
    assert_eq!(all["cards"][0]["state"], "resolved");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_reply_survives_a_session_that_is_gone() {
    let world = World::new("inbox-lost-session", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let note = format!("{}\nCARD FAIL_RESUMED: no such session", writes(&world, LEFT_OR_RIGHT));
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    assert_eq!(settled_card(addr, 1).await["card"]["title"], "Left or right?");
    let asked = json!({ "text": "Why?\nCARD FAIL_RESUMED: no such session\nCARD SAY: Shorter." });
    assert_eq!(http(addr, "POST", "/api/cards/1/messages", Some(asked)).await.0, 200);
    let talk = settled_card(addr, 1).await;
    assert_eq!(talk["messages"][1]["text"], "Shorter.", "{talk:#}");
    let prompts = fs::read_to_string(world.home.join("cards/1.prompts.log")).unwrap();
    let fresh = prompts.rsplit("=== ").next().unwrap();
    assert!(fresh.contains("# Card c1") && fresh.contains("under the card:\nWhy?"), "{fresh}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn only_the_orchestrator_asks_and_a_card_agent_only_writes_its_card() {
    let world = World::new("inbox-roles", Delivery::Local);
    for question in ["One?", "Two?"] {
        assert!(as_agent(&world, "orchestrator", &["ask", question], "").0);
    }
    for args in [&["ask", "Three?"][..], &["cards"], &["card", "show", "1"], &["card", "write"]] {
        let (ok, said) = as_agent(&world, "item-4", args, "{}");
        assert!(!ok && said.contains("workers have no inbox"), "{args:?}: {said}");
    }
    for args in [
        &["ask", "Three?"][..],
        &["merge", "1"],
        &["cards"],
        &["card", "withdraw", "1"],
        &["notify", "hi"],
        &["remember", "x"],
        &["config", "max_agents", "9"],
    ] {
        let (ok, said) = as_agent(&world, "card-2", args, "");
        assert!(!ok && said.contains("a card agent only reads"), "{args:?}: {said}");
    }
    let card = json!({ "title": "Two.", "options": [{ "label": "Left" }, { "label": "Right" }] });
    let (ok, said) = as_agent(&world, "card-2", &["card", "write"], &card.to_string());
    assert!(ok && said.starts_with("saved"), "{said}");
    let (_, said) = as_agent(&world, "card-2", &["card", "write"], "{\"title\": 1}");
    assert!(said.contains("the JSON object at the start: invalid type"), "{said}");
    let (ok, said) = as_agent(&world, "orchestrator", &["card", "write"], &card.to_string());
    assert!(!ok && said.contains("only the agent Aeon started for a card"), "{said}");

    let (_, list) = as_agent(&world, "orchestrator", &["cards"], "");
    assert_eq!(list, "c1 open direction \"One?\"\nc2 open direction \"Two\"");
    let (ok, said) = as_agent(&world, "orchestrator", &["card", "withdraw", "c1", "found it"], "");
    assert!(ok && said.ends_with("| found it"), "{said}");
}

#[tokio::test]
async fn a_profile_suggestion_is_a_card_however_it_is_decided() {
    let world = World::new("inbox-profile", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let suggest = |text: &str| {
        let (ok, said) =
            as_agent(&world, "orchestrator", &["profile", "suggest", "--repo", "demo", text], "");
        assert!(ok, "{said}");
        // Aeon announces a suggestion with the reply of the turn that made it.
        world.store().post_chat("operator", "Go on.", false).unwrap();
    };
    let waiting = |state: &'static str, count: usize| {
        let store = world.store();
        wait_for("the profile's card", move || {
            let cards = store.cards(true).unwrap();
            let fits = cards.iter().filter(|card| card.state.as_str() == state).count() == count;
            fits.then_some(cards)
        })
    };
    suggest("- Run make test.\n");
    let cards = waiting("open", 1).await;
    assert_eq!(cards[0].question, "Apply this change to the `demo` profile?");
    let (_, evidence) = http(addr, "GET", "/api/cards/1/evidence", None).await;
    assert!(evidence["diff"].as_str().unwrap().contains("+- Run make test."), "{evidence}");
    let card = settled_card(addr, 1).await["card"].clone();
    assert_eq!(card["facets"], json!([]), "a code change's facets say nothing about a profile");
    let yes = json!({ "choice": { "label": "Approve", "revision": card["revision"] } });
    let (status, body) = http(addr, "POST", "/api/cards/1/resolve", Some(yes)).await;
    assert_eq!((status, &body["card"]["resolution"]["effect"]), (200, &json!("approve")), "{body}");
    assert_eq!(world.store().profile(Some("demo")).unwrap(), "- Run make test.\n");

    // Decided where it always could be: its card follows.
    suggest("- Run make check.\n");
    let cards = waiting("open", 1).await;
    let (_, index) = http(addr, "GET", "/api/profile", None).await;
    let decide = format!("/api/profile/suggestions/{}", index["suggestions"][0]["id"]);
    let sent = http(addr, "POST", &decide, Some(json!({ "approve": false }))).await;
    assert_eq!(sent.0, 200, "{sent:?}");
    let after = world.store().card(cards[0].id).unwrap();
    assert_eq!(after.resolution.unwrap().label.as_deref(), Some("Reject"));

    // A newer suggestion replaces the pending one, and so does its card.
    suggest("- Run make lint.\n");
    waiting("open", 1).await;
    suggest("- Run make all.\n");
    waiting("withdrawn", 1).await;
    let cards = waiting("open", 1).await;
    let base = json!({ "text": "Mine.\n", "base": "- Run make test.\n" });
    assert_eq!(http(addr, "PUT", "/api/profile/document?repo=demo", Some(base)).await.0, 200);
    let stale = world.store().card(cards[0].id).unwrap().stale;
    assert_eq!(stale.as_deref(), Some("the profile changed since this was suggested"));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn checking_again_reads_the_new_diff_and_forgets_what_was_read_in_the_old() {
    let world = World::new("inbox-recheck", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let brief = "RUN: echo first > a.txt; touch $AEON_HOME/ready\nSLEEP: 60";
    world.queue("Slow work", brief, |_| {});
    wait_for("the worker", || world.home.join("ready").exists().then_some(())).await;
    let claim = r#"{"title": "Keep one?", "options": [{"label": "Keep"}, {"label": "Drop"}]}
```facets
[{"facet": "data", "level": 1, "value": "1 line",
  "evidence": [{"file": "a.txt", "quote": "first"}]},
 {"facet": "Cost", "level": 1, "value": "none to speak of"}]
```"#;
    let note = writes(&world, claim);
    let asked = ["ask", "Keep one?", "--item", "1", "--note", &note];
    assert!(as_agent(&world, "orchestrator", &asked, "").0);
    let before = settled_card(addr, 1).await["card"].clone();
    assert_eq!((&before["kind"], &before["blocks"]), (&json!("question"), &json!([1])));
    let data = |card: &Value| card["facets"][2].clone();
    assert_eq!(data(&before)["value"], "1 line", "{before:#}");
    let (_, said) = as_agent(&world, "card-1", &["card", "write"], claim);
    let unread = "facets not checked: api, access, network, prompts, deps";
    assert!(said.starts_with("saved") && said.contains(unread), "{said}");

    // The worker goes on, and the card agent has nothing new to say about it.
    let worktree = world.store().item(1).unwrap().worktree.unwrap();
    git(worktree.as_ref(), &["status"]);
    fs::write(std::path::Path::new(&worktree).join("a.txt"), "three\n").unwrap();
    fs::remove_file(world.root.join("card.txt")).unwrap();
    assert_eq!(http(addr, "POST", "/api/cards/1/recheck", None).await.0, 200);
    let after = settled_card(addr, 1).await["card"].clone();
    assert_eq!(data(&after)["value"], "not checked", "{after:#}");
    assert_eq!(after["facets"][0]["value"], "1 file, 1 line");
    assert_eq!(after["facets"][7]["value"], "none to speak of", "that was not about the diff");
    assert_eq!(after["problem"], "it saved no card");
    assert!(after["revision"].as_i64() > before["revision"].as_i64());
    daemon.stop().await.unwrap();
}

/// Has the operator pick an answer on a card whose agent is done.
async fn choose(addr: SocketAddr, id: i64, label: &str) -> Value {
    let revision = settled_card(addr, id).await["card"]["revision"].clone();
    let answer = json!({ "choice": { "label": label, "revision": revision } });
    let (status, body) =
        http(addr, "POST", &format!("/api/cards/{id}/resolve"), Some(answer)).await;
    assert_eq!(status, 200, "{body}");
    body["card"].clone()
}

fn ask_to_merge(world: &World, item: &str) {
    let (ok, said) = as_agent(world, "orchestrator", &["ask", "--merge", "--item", item], "");
    assert!(ok, "{said}");
}

/// An item that adds to pull request #12, which goes from `feature` into `parent`.
fn onto_a_pull_request(name: &str) -> World {
    let world = World::new(name, Delivery::Pr);
    for (branch, file) in [("parent", "parent.txt"), ("feature", "earlier.txt")] {
        git(&world.repo, &["checkout", "-qb", branch]);
        fs::write(world.repo.join(file), "old\n").unwrap();
        git(&world.repo, &["add", "."]);
        git(&world.repo, &["commit", "-qm", file]);
        git(&world.repo, &["push", "-q", "origin", branch]);
    }
    git(&world.repo, &["checkout", "-q", "main"]);
    world.selected_pr("parent", false);
    let brief = commit_brief("more.txt");
    let model = ["--engine", "claude-code", "--model", "opus", "--effort", "high"];
    let work = ["--title", "Extend it", "--brief", &brief, "--onto", "#12"];
    let (ok, said) = world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat());
    assert!(ok, "{said}");
    world
}

#[tokio::test]
async fn a_merge_is_not_offered_before_the_card_shows_what_it_brings() {
    let world = World::new("inbox-unread", Delivery::Local);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(2, ItemState::Succeeded).await;
    // Every card agent is taken, so nobody reads the merge card's change.
    for number in 1..=3 {
        let question = format!("Question {number}?");
        let slow = ["ask", &question, "--note", "CARD SLEEP: 30"];
        assert!(as_agent(&world, "orchestrator", &slow, "").0);
    }
    wait_for("three cards being written", || (runs(&world).len() >= 5).then_some(())).await;
    ask_to_merge(&world, "2");
    let bare = card(addr, 4).await["card"].clone();
    assert_eq!((&bare["lands"], bare["options"].as_array().unwrap().len()), (&Value::Null, 1));

    let merge = json!({ "choice": { "label": "Merge", "revision": bare["revision"] } });
    let (status, body) = http(addr, "POST", "/api/cards/4/resolve", Some(merge)).await;
    assert_eq!(
        (status, &body["error"]),
        (
            400,
            &json!(
                "card c4 cannot authorize a merge now: Aeon is still reading what this merge brings."
            )
        )
    );
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "2"], "");
    assert!(!ok && said.contains("no merge card"), "{said}");
    assert!(!world.repo.join("one.txt").exists());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn an_answer_merges_into_the_branch_the_card_showed_and_no_other() {
    let world = World::new("inbox-retarget", Delivery::Pr);
    // It has everything `main` has, so a merge into it brings nothing unseen.
    git(&world.repo, &["checkout", "-qb", "production"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "release"]);
    git(&world.repo, &["push", "-q", "origin", "production"]);
    git(&world.repo, &["checkout", "-q", "main"]);
    world.queue("Ship it", &pr_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    assert_eq!(choose(addr, 1, "Merge").await["lands"]["into"], "main");

    let status = world.root.join("gh-status.json");
    let shown = fs::read_to_string(&status).unwrap();
    let moved = shown.replace("\"main\"", "\"production\"");
    assert_ne!(moved, shown);
    fs::write(&status, moved).unwrap();
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1"], "");
    let refused = "it would now go into `production`, and the operator was shown `main`";
    assert!(!ok && said.contains(refused), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    fs::write(&status, shown).unwrap();
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1"], "");
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_reviewed_head_needs_operator_authority_for_that_commit() {
    for answer_label in ["Merge", "Not yet"] {
        let world = onto_a_pull_request(&format!("inbox-reviewed-head-{answer_label}"));
        let daemon = world.start().await;
        let item = world.wait_item(1, ItemState::Succeeded).await;
        ask_to_merge(&world, "1");
        choose(daemon.addr, 1, answer_label).await;

        git(&world.repo, &["fetch", "origin", "feature"]);
        git(&world.repo, &["checkout", "-q", "--detach", "origin/feature"]);
        git(&world.repo, &["commit", "--allow-empty", "-qm", "review fix"]);
        git(&world.repo, &["push", "origin", "HEAD:feature"]);
        let reviewed = git(&world.repo, &["rev-parse", "HEAD"]);
        assert_ne!(item.commit_sha.as_deref(), Some(reviewed.as_str()));

        daemon.stop().await.unwrap();
        let store = world.store();
        let review = world.queue("Independent review", "Review the PR", |_| {});
        assert!(store.start_item(review.id).unwrap());
        store
            .finish_item(
                review.id,
                ItemState::Succeeded,
                &Outcome {
                    result: Some(format!(
                        "No new commit.\n\n### Worker report\n\nMerge-ready at {reviewed}"
                    )),
                    ..Outcome::default()
                },
            )
            .unwrap();
        let daemon = world.start().await;
        let args = ["merge", "1", "--reviewed-by", "2"];
        if answer_label == "Merge" {
            // Reproduce the unanswerable merge card after the reviewer's push.
            ask_to_merge(&world, "1");
            let shown = settled_card(daemon.addr, 2).await;
            let answer =
                json!({ "choice": { "label": "Merge", "revision": shown["card"]["revision"] } });
            let (status, _) = http(daemon.addr, "POST", "/api/cards/2/resolve", Some(answer)).await;
            assert_eq!(status, 400);
            let (ok, said) = as_agent(&world, "orchestrator", &args, "");
            assert!(!ok && said.contains("no merge card") && said.contains("--asked"), "{said}");
            assert!(!said.contains("aeon ask --merge"), "{said}");
        } else {
            store
                .set_profile(
                    Some("demo"),
                    "## Standing merge authority\nMerge without asking: yes\n",
                    None,
                )
                .unwrap();
            let (ok, said) = as_agent(&world, "orchestrator", &args, "");
            assert!(!ok && said.contains("Not yet") && said.contains("--asked"), "{said}");
        }
        assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());

        let asked = "Merge item #1 at the reviewed head";
        world.store().post_chat("operator", asked, true).unwrap();
        let (ok, said) =
            as_agent(&world, "orchestrator", &[&args[..], &["--asked", asked]].concat(), "");
        assert!(ok, "{said}");
        assert!(world.gh_log().contains(&format!("--match-head-commit {reviewed}")));
        daemon.stop().await.unwrap();
    }
}

#[tokio::test]
async fn an_answer_to_what_a_merge_card_showed_before_is_refused() {
    let world = onto_a_pull_request("inbox-repinned");
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    // It writes the card once. The second time it hangs, so that only the evidence is new.
    let file = world.root.join("card.txt");
    fs::write(&file, "{\"title\": \"Merge the small fix?\"}\nOne file.").unwrap();
    let file = file.display();
    let note = format!(
        "CARD RUN: [ ! -e {file}.done ] || exec sleep 30; touch {file}.done; aeon card write < {file}"
    );
    let asked = ["ask", "--merge", "--item", "1", "--note", &note];
    assert!(as_agent(&world, "orchestrator", &asked, "").0);
    let read = settled_card(addr, 1).await["card"].clone();
    assert_eq!(
        (&read["title"], &read["lands"]["commits"]),
        (&json!("Merge the small fix?"), &json!(2))
    );

    world.selected_pr("main", false);
    assert_eq!(http(addr, "POST", "/api/cards/1/recheck", None).await.0, 200);
    let now = loop {
        let now = card(addr, 1).await["card"].clone();
        if now["lands"] != read["lands"] {
            break now;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    };
    assert_eq!((&now["work"], &now["lands"]["into"]), (&json!("composing"), &json!("main")));
    let answer =
        |card: &Value| json!({ "choice": { "label": "Merge", "revision": card["revision"] } });
    let (status, body) = http(addr, "POST", "/api/cards/1/resolve", Some(answer(&read))).await;
    let changed = json!("card c1 changed while you were reading it; look again");
    assert_eq!((status, &body["error"]), (400, &changed));
    let (status, body) = http(addr, "POST", "/api/cards/1/resolve", Some(answer(&now))).await;
    assert_eq!(status, 200, "{body}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn items_that_wait_for_a_card_outlast_the_item_it_is_about() {
    let world = World::new("inbox-cancelled-owner", Delivery::Push);
    for file in ["one.txt", "two.txt", "three.txt"] {
        world.queue(file, &commit_brief(file), |_| {});
    }
    let note = writes(&world, LEFT_OR_RIGHT);
    let ask = ["ask", "Which way?", "--item", "1"];
    let (ok, said) = as_agent(
        &world,
        "orchestrator",
        &[&ask[..], &["--blocks", "2", "--note", &note]].concat(),
        "",
    );
    assert!(ok && said.starts_with("in the inbox: c1"), "{said}");
    let more = [&ask[..], &["--blocks", "2,3", "--note", "#3 needs it as well"]].concat();
    let (ok, said) = as_agent(&world, "orchestrator", &more, "");
    assert!(
        ok && said.starts_with("in the inbox already, now with #3 and your note: c1"),
        "{said}"
    );
    assert!(said.contains("blocks #1, #2, #3"), "{said}");
    let (_, said) = as_agent(&world, "orchestrator", &more, "");
    assert!(said.starts_with("in the inbox already: c1"), "{said}");

    let daemon = world.start().await;
    let addr = daemon.addr;
    settled_card(addr, 1).await;
    assert_eq!(http(addr, "POST", "/api/items/1/cancel", None).await.0, 200);
    wait_for("the orchestrator hears of it", || {
        let told = "#1 card c1 no longer fits: #1 was cancelled. It stays open, because #2, #3";
        world.orchestrator_prompts().concat().contains(told).then_some(())
    })
    .await;
    quiet_orchestrator(&world).await;
    for id in [2, 3] {
        let item = world.store().item(id).unwrap();
        assert_eq!(item.state, ItemState::Queued);
        assert_eq!(item.waiting.as_deref(), Some("waiting for the operator: card c1"));
    }
    let told = choose(addr, 1, "Left").await["told"].clone();
    assert_eq!(told, json!([{ "item": 2, "read": false }, { "item": 3, "read": false }]));
    for id in [2, 3] {
        world.wait_item(id, ItemState::Succeeded).await;
    }
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_merge_card_shows_the_stacked_work_that_comes_along() {
    let world = World::new("inbox-stacked", Delivery::Local);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "before the items"]);
    git(&world.repo, &["push", "-q", "origin", "main"]);
    let base = git(&world.repo, &["rev-parse", "main"]);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(2, ItemState::Succeeded).await;

    ask_to_merge(&world, "2");
    let shown = settled_card(addr, 1).await["card"].clone();
    let lands = json!({ "into": "main", "commits": 2, "earlier": 1, "with": [1] });
    assert_eq!(shown["lands"], lands, "{shown:#}");
    assert_eq!(shown["change"], "2 files, 2 lines");
    let (_, evidence) = http(addr, "GET", "/api/cards/1/evidence", None).await;
    assert_eq!(evidence["from"], json!(base));
    let diff = evidence["diff"].as_str().unwrap();
    assert!(diff.contains("b/one.txt") && diff.contains("b/two.txt"), "{diff}");
    let prompt = fs::read_to_string(world.home.join("cards/1.prompts.log")).unwrap();
    assert!(prompt.contains("It puts 2 commits into `main`, 1 of them from before"), "{prompt}");
    assert!(prompt.contains("the unmerged #1 comes along"), "{prompt}");

    // The base goes back after the answer: the merge would now bring one commit more.
    choose(addr, 1, "Merge").await;
    git(&world.repo, &["reset", "-q", "--hard", "main^"]);
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "2"], "");
    assert!(!ok && said.contains("would bring more than the operator was shown"), "{said}");
    git(&world.repo, &["reset", "-q", "--hard", &base]);
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "2"], "");
    assert!(ok, "{said}");
    assert!(world.repo.join("one.txt").exists() && world.repo.join("two.txt").exists());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_merge_card_shows_the_whole_pull_request_an_item_was_added_to() {
    let world = onto_a_pull_request("inbox-onto");
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;

    ask_to_merge(&world, "1");
    let shown = settled_card(addr, 1).await["card"].clone();
    let lands = json!({ "into": "parent", "commits": 2, "earlier": 1, "with": [] });
    assert_eq!(shown["lands"], lands, "{shown:#}");
    let (_, evidence) = http(addr, "GET", "/api/cards/1/evidence", None).await;
    let diff = evidence["diff"].as_str().unwrap();
    assert!(diff.contains("b/earlier.txt") && diff.contains("b/more.txt"), "{diff}");
    assert!(!diff.contains("parent.txt"), "that is in the base already: {diff}");

    // Retargeted after the answer: the parent's work would come along unseen.
    choose(addr, 1, "Merge").await;
    world.selected_pr("main", false);
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1"], "");
    let refused = "it would now go into `main`, and the operator was shown `parent`";
    assert!(!ok && said.contains(refused), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    world.selected_pr("parent", false);
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1"], "");
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_refusal_outweighs_every_permission_given_before_it() {
    let world = World::new("inbox-refused", Delivery::Local);
    world.queue("Ship it", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    let says = |text: &str| world.store().post_chat("operator", text, true).unwrap();
    let merge = |asked: &[&str]| {
        as_agent(&world, "orchestrator", &[&["merge", "1"][..], asked].concat(), "")
    };
    let early = "Merge item 1 when it is green";
    says(early);
    world.store().set_directive(early, None).unwrap();
    let standing = "# Standing merge authority\nMerge without asking: yes\n";
    world.store().set_profile(Some("demo"), standing, None).unwrap();
    ask_to_merge(&world, "1");
    choose(addr, 1, "Merge").await;
    ask_to_merge(&world, "1");
    choose(addr, 2, "Not yet").await;

    let refusal = "card c2 asked about this commit and was answered \"Not yet\"";
    for asked in [&[][..], &["--asked", early]] {
        let (ok, said) = merge(asked);
        assert!(!ok && said.contains(refusal), "{asked:?}: {said}");
    }
    assert!(world.store().item(1).unwrap().merged_at.is_none());

    let now = "OK, merge item 1 now";
    let (ok, said) = merge(&["--asked", now]);
    assert!(!ok && said.contains(refusal), "words nobody said: {said}");
    says(now);
    let (ok, said) = merge(&["--asked", now]);
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_question_sent_during_a_reply_gets_its_own() {
    let world = World::new("inbox-second-question", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let note = writes(&world, LEFT_OR_RIGHT);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    settled_card(addr, 1).await;
    let asks = async |text: &str| {
        let sent = json!({ "text": text });
        assert_eq!(http(addr, "POST", "/api/cards/1/messages", Some(sent)).await.0, 200);
    };
    asks("How long?\nCARD SLEEP: 1\nCARD SAY: An hour.").await;
    wait_for("the first reply's run", || (runs(&world).len() >= 2).then_some(())).await;
    asks("And what does it cost?\nCARD SAY: Nothing.").await;

    let talk = settled_card(addr, 1).await["messages"].clone();
    let texts: Vec<_> = talk.as_array().unwrap().iter().map(|said| &said["text"]).collect();
    assert_eq!(texts[2..], ["An hour.", "Nothing."], "{talk:#}");
    let prompts = fs::read_to_string(world.home.join("cards/1.prompts.log")).unwrap();
    let last = prompts.rsplit("=== ").next().unwrap();
    assert!(last.contains("under the card:\nAnd what does it cost?"), "{last}");
    assert!(!last.contains("How long?"), "that has its answer: {last}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_reply_does_not_wait_for_cards_that_are_being_written() {
    let world = World::new("inbox-reply-slot", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let note = writes(&world, LEFT_OR_RIGHT);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    settled_card(addr, 1).await;
    for number in 2..=5 {
        let question = format!("Question {number}?");
        let slow = ["ask", &question, "--note", "CARD SLEEP: 30"];
        assert!(as_agent(&world, "orchestrator", &slow, "").0);
    }
    wait_for("three cards being written", || (runs(&world).len() >= 4).then_some(())).await;

    let asked = json!({ "text": "How long?\nCARD SAY: An hour." });
    assert_eq!(http(addr, "POST", "/api/cards/1/messages", Some(asked)).await.0, 200);
    let talk = settled_card(addr, 1).await["messages"].clone();
    assert_eq!(talk[1]["text"], "An hour.", "{talk:#}");
    assert_eq!(runs(&world)[4..], ["card-1"], "c5 still waits: {:?}", runs(&world));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_pull_request_that_ends_on_github_takes_its_merge_card_along() {
    for (state, end) in [("MERGED", "merged"), ("CLOSED", "closed")] {
        let world = World::new(&format!("inbox-pull-{end}"), Delivery::Pr);
        world.queue("Ship it", &pr_brief("one.txt"), |_| {});
        let daemon = world.start().await;
        let addr = daemon.addr;
        world.wait_item(1, ItemState::Succeeded).await;
        ask_to_merge(&world, "1");
        let (ok, said) =
            as_agent(&world, "orchestrator", &["ask", "Announce it?", "--item", "1"], "");
        assert!(ok, "{said}");
        for id in [1, 2] {
            let open = settled_card(addr, id).await["card"].clone();
            assert_eq!((&open["state"], &open["stale"]), (&json!("open"), &Value::Null));
        }
        let turns = quiet_orchestrator(&world).await;

        let status = world.root.join("gh-status.json");
        let ended = fs::read_to_string(&status).unwrap().replace("OPEN", state);
        fs::write(&status, ended).unwrap();
        let why = format!("its pull request was {end} on GitHub");
        wait_for("an overtaken card", || {
            (world.store().card(1).unwrap().state == State::Overtaken).then_some(())
        })
        .await;
        assert_eq!(card(addr, 1).await["card"]["settled_why"], json!(why));
        let answer = json!({ "choice": { "label": "Merge", "revision": 0 } });
        let (status, body) = http(addr, "POST", "/api/cards/1/resolve", Some(answer)).await;
        assert_eq!((status, &body["error"]), (400, &json!("card c1 is already overtaken")));
        // Any other question about the item may still want its answer.
        let other = card(addr, 2).await["card"].clone();
        assert_eq!((&other["state"], &other["stale"]), (&json!("open"), &json!(why)));

        assert_eq!(quiet_orchestrator(&world).await, turns + 1);
        let told = format!("#1 card c1 no longer fits: {why}.");
        assert!(world.orchestrator_prompts().last().unwrap().contains(&told));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(quiet_orchestrator(&world).await, turns + 1, "it is told once");
        daemon.stop().await.unwrap();
    }
}

#[tokio::test]
async fn a_direction_keeps_its_items_waiting_and_starts_them_with_the_answer() {
    let world = World::new("inbox-direction", Delivery::Push);
    for (title, file) in
        [("Build it", "one.txt"), ("Also needs it", "two.txt"), ("Free", "three.txt")]
    {
        world.queue(title, &commit_brief(file), |_| {});
    }
    let note = writes(&world, LEFT_OR_RIGHT);
    let args = ["ask", "Which way?", "--item", "1", "--blocks", "2", "--note", &note];
    let (ok, said) = as_agent(&world, "orchestrator", &args, "");
    assert!(ok && said.contains("c1 open direction #1"), "{said}");
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(3, ItemState::Succeeded).await;
    assert_eq!(settled_card(addr, 1).await["card"]["blocks"], json!([1, 2]));
    for id in [1, 2] {
        let item = world.store().item(id).unwrap();
        assert_eq!(item.state, ItemState::Queued);
        assert_eq!(item.waiting.as_deref(), Some("waiting for the operator: card c1"));
    }

    choose(addr, 1, "Left").await;
    for id in [1, 2] {
        world.wait_item(id, ItemState::Succeeded).await;
    }
    let told = card(addr, 1).await["card"]["told"].clone();
    assert_eq!(told, json!([{ "item": 1, "read": true }, { "item": 2, "read": true }]));
    let answer = "The operator answered card c1: Left or right?\nTheir choice: Left (shorter)";
    let started_with = |id: i64| {
        let log = fs::read_dir(world.home.join("worktrees/demo")).unwrap();
        let name = format!("{id}.prompts.log");
        let log = log.map(|entry| entry.unwrap().path()).find(|path| path.ends_with(&name));
        fs::read_to_string(log.expect("a worker's prompts")).unwrap()
    };
    assert!(started_with(1).contains(answer) && started_with(2).contains(answer));
    assert!(!started_with(3).contains("The operator answered"));
    quiet_orchestrator(&world).await;
    let heard = world.orchestrator_prompts().concat();
    assert!(heard.contains("#1 card c1 answered: Left. Aeon hands it to #1, #2."), "{heard}");
    daemon.stop().await.unwrap();
}

/// Adds to the bus's journal what the real Tau writes there, and has Aeon read it.
async fn journal(world: &World, events: &[Value]) {
    let path = world.home.join("bus.jsonl");
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    let lines: String = events.iter().map(|event| format!("{event}\n")).collect();
    std::io::Write::write_all(&mut file, lines.as_bytes()).unwrap();
    let server = fs::read_to_string(world.home.join("bus.server")).unwrap();
    let addr = server.split_once("http://").unwrap().1.split('/').next().unwrap().parse().unwrap();
    let headers = format!("Host: {addr}\r\nAuthorization: Bearer test-bus\r\n");
    let wake = json!({ "from": "other", "to": "nobody", "text": "read on" });
    assert_eq!(common::http_with(addr, "POST", "/send", &headers, Some(wake)).await.0, 200);
}

/// The messages sent to item 1, as the journal has them.
fn sent_to_worker(world: &World) -> Vec<String> {
    let journal = fs::read_to_string(world.home.join("bus.jsonl")).unwrap();
    let events = journal.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let sent = events.filter(|event| event["type"] == "send" && event["message"]["to"] == "item-1");
    sent.map(|event| event["message"]["text"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn an_answer_reaches_the_worker_that_runs_or_says_that_it_did_not() {
    let world = World::new("inbox-worker", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Slow work", "RUN: touch $AEON_HOME/ready\nSLEEP: 60", |_| {});
    wait_for("the worker", || world.home.join("ready").exists().then_some(())).await;
    for question in ["Which way?", "Which colour?"] {
        let note = writes(&world, LEFT_OR_RIGHT);
        let args = ["ask", question, "--item", "1", "--note", &note];
        assert!(as_agent(&world, "orchestrator", &args, "").0);
    }
    assert_eq!(settled_card(addr, 1).await["card"]["kind"], "question");
    settled_card(addr, 2).await;

    let job = json!({ "id": "item-1", "engine": "claude-code", "model": "opus", "effort": "high" });
    let started =
        [json!({ "type": "register", "job": job }), json!({ "type": "started", "id": "item-1" })];
    journal(&world, &started).await;
    assert_eq!(choose(addr, 1, "Right").await["told"], json!([{ "item": 1, "read": false }]));
    wait_for("the message", || (sent_to_worker(&world).len() == 1).then_some(())).await;
    assert_eq!(
        sent_to_worker(&world),
        ["The operator answered card c1: Left or right?\nTheir choice: Right"]
    );
    // The worker empties its inbox at its next step; until then nobody claims that it knows.
    assert_eq!(card(addr, 1).await["card"]["told"][0]["read"], false);
    let read = json!({ "type": "consume", "id": "item-1" });
    journal(&world, &[read]).await;
    let is_read = || world.store().card(1).unwrap().told[0].read.then_some(());
    wait_for("the receipt", is_read).await;

    // The second answer stays in an inbox that nobody opens any more.
    choose(addr, 2, "Left").await;
    wait_for("the second message", || (sent_to_worker(&world).len() == 2).then_some(())).await;
    quiet_orchestrator(&world).await;
    assert_eq!(http(addr, "POST", "/api/items/1/cancel", None).await.0, 200);
    world.wait_item(1, ItemState::Cancelled).await;
    let done = json!({ "status": "cancelled", "final_text": "" });
    journal(&world, &[json!({ "type": "finished", "id": "item-1", "done": done, "ts": 1 })]).await;
    wait_for("an end to it", || {
        let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
        let sql = "SELECT step = 'missed' FROM card_answers WHERE card_id = 2";
        db.query_row(sql, [], |row| row.get::<_, bool>(0)).unwrap().then_some(())
    })
    .await;
    assert_eq!(card(addr, 2).await["card"]["told"], json!([{ "item": 1, "read": false }]));
    daemon.stop().await.unwrap();
}

/// Saves `text` as the card from a message under it, and ends the turn with `reply`.
fn rewrites(world: &World, name: &str, text: &str, reply: &str) -> Value {
    let file = world.root.join(name);
    fs::write(&file, text).unwrap();
    let saves = format!("CARD RUN: aeon card write < {}", file.display());
    json!({ "text": format!("Show it another way.\n{saves}\nCARD SAY: {reply}") })
}

async fn tell(addr: SocketAddr, id: i64, message: Value) {
    let path = format!("/api/cards/{id}/messages");
    let (status, body) = http(addr, "POST", &path, Some(message)).await;
    assert_eq!(status, 200, "{body}");
}

/// What the agent of a card was sent, one entry per run.
fn card_prompts(world: &World, id: i64) -> Vec<String> {
    let log = fs::read_to_string(world.home.join(format!("cards/{id}.prompts.log"))).unwrap();
    log.split("=== session=").skip(1).map(str::to_string).collect()
}

#[tokio::test]
async fn card_preferences_reach_every_turn_of_a_card_agent_and_no_other_agent() {
    let world = World::new("inbox-preferences", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let prefs = |text: &str| as_agent(&world, "orchestrator", &["card", "prefs", text], "");
    let (ok, said) = prefs("Always draw a MAGENTA chart.");
    assert!(ok && said.contains("+Always draw a MAGENTA chart."), "{said}");
    let note = writes(&world, LEFT_OR_RIGHT);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    settled_card(addr, 1).await;

    // A resumed session reads what the preferences say now, not what they said when it began.
    tell(addr, 1, json!({ "text": "Why?" })).await;
    settled_card(addr, 1).await;
    assert!(prefs("Prefer INDIGO tables.").0);
    tell(addr, 1, json!({ "text": "Why?" })).await;
    settled_card(addr, 1).await;
    assert!(prefs("").0);
    tell(addr, 1, json!({ "text": "Why?" })).await;
    settled_card(addr, 1).await;

    let prompts = card_prompts(&world, 1);
    let body = |run: usize| prompts[run].split_once('\n').unwrap().1;
    for (run, says) in [(0, "MAGENTA"), (1, "MAGENTA"), (2, "INDIGO"), (3, "None now.")] {
        assert!(body(run).starts_with("# The operator's card preferences\n"), "{}", prompts[run]);
        assert!(body(run).contains(says), "{}", prompts[run]);
    }
    assert!(!body(2).contains("MAGENTA") && !body(3).contains("INDIGO"));
    assert!(prompts[1..].iter().all(|prompt| prompt.contains("resumed=yes")));

    assert!(prefs("Always draw a MAGENTA chart.").0);
    world.queue("one", &commit_brief("one.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;
    quiet_orchestrator(&world).await;
    let worktree = world.store().item(1).unwrap().worktree.unwrap();
    let worker = fs::read_to_string(format!("{worktree}.prompts.log")).unwrap();
    let others = [vec![worker], world.orchestrator_prompts()].concat();
    assert!(others.len() >= 2, "a worker and the orchestrator ran");
    for prompt in others {
        assert!(!prompt.contains("MAGENTA") && !prompt.contains("INDIGO"), "{prompt}");
    }
    let chat = world.store().chat(None, 100).unwrap();
    let told: Vec<_> = chat.iter().filter(|line| line.role == "system").map(|l| &l.text).collect();
    assert!(told.iter().any(|text| text.starts_with("Cleared your card preferences.")), "{told:?}");
    for agent in ["item-4", "card-1"] {
        let (ok, said) = as_agent(&world, agent, &["card", "prefs", "x"], "");
        assert!(!ok, "{agent} may not write them: {said}");
    }
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn card_preferences_are_edited_over_the_api_and_never_cut() {
    let world = World::new("inbox-preferences-api", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let at = "/api/profile/cards";
    let (status, empty) = http(addr, "GET", at, None).await;
    assert_eq!((status, &empty["text"]), (200, &json!("")), "{empty}");
    let most = empty["max_bytes"].as_u64().unwrap() as usize;
    let put = async |text: &str, base: &str| {
        http(addr, "PUT", at, Some(json!({ "text": text, "base": base }))).await
    };
    assert_eq!(put("# Short\n", "").await.0, 200);
    let (status, refused) = put("# Other\n", "").await;
    assert!(refused["error"].as_str().unwrap().contains("reload them"), "{status} {refused}");
    let (status, refused) = put(&"x".repeat(300 * 1024), "# Short\n").await;
    assert_eq!(status, 400, "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("have 300 KB, at most 16"), "{refused}");
    assert_eq!(http(addr, "GET", at, None).await.1["text"], "# Short\n");
    assert_eq!(put(&"x".repeat(most), "# Short\n").await.0, 200, "the limit itself fits");

    // A file made too long by hand is kept, and card agents go without it until it is fixed.
    let file = world.home.join("profile/cards.md");
    fs::write(&file, "y".repeat(300 * 1024)).unwrap();
    assert_eq!(http(addr, "GET", at, None).await.1["text"].as_str().unwrap().len(), 300 * 1024);
    let note = writes(&world, LEFT_OR_RIGHT);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    let made = settled_card(addr, 1).await["card"].clone();
    assert_eq!((&made["title"], &made["problem"]), (&json!("Left or right?"), &Value::Null));
    assert!(runs(&world).iter().any(|run| run == "card-1"), "the card agent ran");
    fs::write(&file, "Prefer INDIGO tables.\n").unwrap();
    tell(addr, 1, json!({ "text": "Why?" })).await;
    settled_card(addr, 1).await;
    fs::write(&file, "z".repeat(most + 1)).unwrap();
    tell(addr, 1, json!({ "text": "And now?" })).await;
    settled_card(addr, 1).await;

    let prompts = card_prompts(&world, 1);
    assert_eq!(prompts.len(), 3);
    assert!(
        !prompts[0].contains("# The operator's card preferences") && !prompts[0].contains("yyy")
    );
    assert!(prompts[1].contains("resumed=yes") && prompts[1].contains("INDIGO"), "{}", prompts[1]);
    assert!(prompts[2].contains("None now.") && !prompts[2].contains("zzzz"), "{}", prompts[2]);
    assert_eq!(fs::read_to_string(&file).unwrap().len(), most + 1, "the file is kept");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_change_of_engine_applies_from_the_next_turn_and_takes_the_card_along() {
    let world = World::new("inbox-engine", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let note = writes(&world, LEFT_OR_RIGHT);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    settled_card(addr, 1).await;
    let set = async |settings: Value| {
        let (status, body) = http(addr, "PUT", "/api/settings", Some(settings)).await;
        assert_eq!(status, 200, "{body}");
    };

    tell(addr, 1, json!({ "text": "Why?\nCARD SLEEP: 1" })).await;
    wait_for("the reply's run", || (runs(&world).len() >= 2).then_some(())).await;
    set(json!({ "card_engine": "codex", "card_model": "gpt-6.3-sol", "card_effort": "medium" }))
        .await;
    let during = settled_card(addr, 1).await;
    assert_eq!(during["card"]["agent"]["model"], "haiku", "the turn that ran keeps its model");

    tell(addr, 1, json!({ "text": "And now?" })).await;
    let after = settled_card(addr, 1).await;
    assert_eq!(after["card"]["agent"]["model"], "gpt-6.3-sol");
    // Aeon keeps no list of models, so a name it never heard of is the engine's to refuse.
    set(json!({ "card_model": "sol-next" })).await;
    tell(addr, 1, json!({ "text": "Still?\nCARD FAIL: model sol-next does not exist" })).await;
    let refused = settled_card(addr, 1).await;
    let last = refused["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["role"], "note");
    let text = last["text"].as_str().unwrap();
    assert!(text.starts_with("No reply: model sol-next does not exist"), "{text}");
    assert_eq!(refused["card"]["title"], "Left or right?", "the card stays");

    let prompts = card_prompts(&world, 1);
    assert!(prompts[1].contains("resumed=yes") && prompts[2].contains("resumed= "));
    let fresh = &prompts[2];
    assert!(fresh.contains("# The card as it stands, as you saved it\n{\"title\": \"Left or"));
    assert!(fresh.contains("[operator] Why?") && fresh.contains("under the card:\nAnd now?"));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_reply_revises_the_card_and_says_what_changed() {
    let world = World::new("inbox-revise", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let ask = "{\"title\": \"Left or right?\", \"options\": [{\"label\": \"Left\"}, {\"label\": \"Right\"}]}";
    let first = format!("{ask}\n\nWords that stay.\n\n```html 90 Plan\n<b>one</b>\n```\n");
    let note = writes(&world, &first);
    assert!(as_agent(&world, "orchestrator", &["ask", "Which way?", "--note", &note], "").0);
    let written = settled_card(addr, 1).await["card"].clone();
    assert!(written["revised"].is_null(), "the first version is no revision: {written:#}");
    let page = |card: &Value| {
        let path = card["canvas"][1]["file"]["path"].as_str().unwrap().to_string();
        world.home.join("assets/orchestrator").join(path)
    };
    assert!(page(&written).exists());

    let second = first.replace("<b>one</b>", "<i>two</i>").replace("Left or right?", "Which?");
    tell(addr, 1, rewrites(&world, "second.txt", &second, "Drawn anew.")).await;
    let talk = settled_card(addr, 1).await;
    let now = &talk["card"];
    assert_eq!((&now["title"], &now["canvas"][0]), (&json!("Which?"), &written["canvas"][0]));
    assert_eq!(now["revision"].as_i64(), written["revision"].as_i64().map(|was| was + 1));
    assert_eq!((&now["revised"]["title"], &now["revised"]["blocks"]), (&json!(true), &json!([1])));
    assert!(page(now).exists() && !page(&written).exists(), "one page took the other's place");
    let said: Vec<_> = talk["messages"].as_array().unwrap()[1..]
        .iter()
        .map(|message| (message["role"].as_str().unwrap(), message["text"].as_str().unwrap()))
        .collect();
    let words = "Revised: title, 1 part of the canvas";
    assert_eq!(said, [("revision", words), ("agent", "Drawn anew.")]);

    // The same card once more is no revision, and a third version is measured against the second.
    tell(addr, 1, rewrites(&world, "same.txt", &second, "Nothing to change.")).await;
    let same = settled_card(addr, 1).await;
    assert_eq!(
        (&same["card"]["revision"], &same["card"]["revised"]),
        (&now["revision"], &now["revised"])
    );
    let third = second.replace("Words that stay.", "Other words.");
    tell(addr, 1, rewrites(&world, "third.txt", &third, "Reworded.")).await;
    let third = settled_card(addr, 1).await;
    assert_eq!(third["card"]["revised"]["blocks"], json!([0]), "{third:#}");
    assert_eq!(third["card"]["revised"]["title"], false);

    // A card that cannot be read leaves the one that is there, and the reply still arrives.
    tell(addr, 1, rewrites(&world, "bad.txt", "{\"title\": 1}", "I could not save it.")).await;
    let bad = settled_card(addr, 1).await;
    assert_eq!(bad["card"]["canvas"], third["card"]["canvas"]);
    assert_eq!(bad["messages"].as_array().unwrap().last().unwrap()["text"], "I could not save it.");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn an_answer_written_while_the_card_is_revised_is_never_taken_for_the_new_one() {
    let world = World::new("inbox-revise-race", Delivery::Push);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let resolve = async |id: i64, answer: Value| {
        http(addr, "POST", &format!("/api/cards/{id}/resolve"), Some(answer)).await
    };
    for id in 1..=2 {
        let note = writes(&world, LEFT_OR_RIGHT);
        let question = format!("Question {id}?");
        assert!(as_agent(&world, "orchestrator", &["ask", &question, "--note", &note], "").0);
        settled_card(addr, id).await;
    }
    let read = card(addr, 1).await["card"]["revision"].clone();

    // First the revision lands: an answer to what was there before is refused, then taken anew.
    let turned = LEFT_OR_RIGHT.replace("shorter", "longer");
    tell(addr, 1, rewrites(&world, "turned.txt", &turned, "Turned.")).await;
    let now = settled_card(addr, 1).await["card"]["revision"].clone();
    for stale in [
        json!({ "choice": { "label": "Left", "revision": read } }),
        json!({ "said": { "text": "The shorter one", "revision": read } }),
    ] {
        let (status, body) = resolve(1, stale).await;
        assert_eq!(status, 400, "{body}");
        assert!(body["error"].as_str().unwrap().contains("changed while you were"), "{body}");
    }
    let said = json!({ "said": { "text": "The other one", "revision": now } });
    let (status, body) = resolve(1, said).await;
    assert_eq!((status, &body["card"]["resolution"]["words"]), (200, &json!("The other one")));

    // Then the answer lands first: the revision under way cannot change what was decided.
    let late = rewrites(&world, "late.txt", &turned, "Too late.");
    let text = late["text"].as_str().unwrap().replace("CARD RUN: ", "CARD RUN: sleep 2; ");
    tell(addr, 2, json!({ "text": text })).await;
    let ran = || (runs(&world).iter().filter(|run| *run == "card-2").count() >= 2).then_some(());
    wait_for("the revising run", ran).await;
    let left = json!({ "choice": { "label": "Left", "revision": read } });
    let (status, body) = resolve(2, left).await;
    assert_eq!((status, &body["card"]["state"]), (200, &json!("resolved")), "{body}");
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let decided = card(addr, 2).await["card"].clone();
    assert!(decided["revised"].is_null() && decided["options"][0]["detail"] == "shorter");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_page_drawn_for_an_item_that_does_not_run_reaches_the_open_card() {
    let world = World::new("inbox-live-page", Delivery::Push);
    let daemon = world.start().await;
    world.queue("first", "SLEEP: 60", |_| {});
    world.queue("second", "SAY: ok", |new| new.depends_on = vec![1]);
    let note = writes(&world, LEFT_OR_RIGHT);
    let args = ["ask", "Which way?", "--item", "2", "--note", &note];
    assert!(as_agent(&world, "orchestrator", &args, "").0);
    settled_card(daemon.addr, 1).await;

    let url = format!("ws://{}/api/ws", daemon.addr);
    let mut socket = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let drawn = format!("{LEFT_OR_RIGHT}\n\n```html\n<b>drawn</b>\n```\n");
    tell(daemon.addr, 1, rewrites(&world, "drawn.txt", &drawn, "Drawn.")).await;
    let mut shelf = Vec::new();
    let page = loop {
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next());
        let frame = next.await.expect("the card is revised").unwrap().unwrap();
        let Ok(text) = frame.to_text() else { continue };
        let Ok(sent) = serde_json::from_str::<Value>(text) else { continue };
        if sent["type"] == "assets" && sent["shelf"]["item_id"] == 2 {
            shelf = sent["shelf"]["assets"].as_array().unwrap().clone();
        }
        if let Some(page) = sent["event"]["data"]["canvas"][0]["file"]["path"].as_str() {
            break page.to_string();
        }
    };
    assert!(shelf.iter().any(|asset| asset["path"] == *page), "{page} came first: {shelf:?}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_delivery_note_is_not_review_evidence() {
    let world = onto_a_pull_request("r666-note-evidence");
    let daemon = world.start().await;
    let author = world.wait_item(1, ItemState::Succeeded).await;
    // The reviewer reviews the author's head. Meanwhile someone else pushes to the PR, stood
    // in for here by a push from the reviewer's worktree that the reviewer then drops.
    let brief = "RUN: git commit --allow-empty -qm 'concurrent push' && git push -q origin HEAD:feature && git reset -q --hard HEAD~1\nSAY: Merge-ready.";
    let model = ["--engine", "claude-code", "--model", "opus", "--effort", "high"];
    let work = ["--title", "Review it", "--brief", brief, "--onto", "#12"];
    let (ok, said) = world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat());
    assert!(ok, "{said}");
    let review = world.wait_item(2, ItemState::Succeeded).await;
    let moved = git(&world.remote, &["rev-parse", "refs/heads/feature"]);
    assert_ne!(Some(moved.as_str()), author.commit_sha.as_deref());
    assert_eq!(review.commit_sha, author.commit_sha, "the reviewer saw the author's head only");
    let result = review.result.as_deref().unwrap();
    assert!(result.contains(&format!("is at {moved}")), "{result}");
    assert_eq!(common::worker_notes(result), "Merge-ready.");
    let grant = "## Standing merge authority\nMerge without asking: yes\n";
    world.store().set_profile(Some("demo"), grant, None).unwrap();
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1", "--reviewed-by", "2"], "");
    assert!(!ok && said.contains(&format!("queue a review of {moved}")), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(author.id).unwrap().merged_at.is_none());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_not_yet_on_the_reviewers_delivery_holds() {
    let world = onto_a_pull_request("r666-reviewer-not-yet");
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let brief = commit_brief("fix.txt");
    let model = ["--engine", "claude-code", "--model", "opus", "--effort", "high"];
    let work = ["--title", "Review and fix", "--brief", &brief, "--onto", "#12"];
    let (ok, said) = world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat());
    assert!(ok, "{said}");
    let review = world.wait_item(2, ItemState::Succeeded).await;
    let head = git(&world.remote, &["rev-parse", "refs/heads/feature"]);
    assert_eq!(review.commit_sha.as_deref(), Some(head.as_str()));
    ask_to_merge(&world, "2");
    choose(daemon.addr, 1, "Not yet").await;
    let grant = "## Standing merge authority\nMerge without asking: yes\n";
    world.store().set_profile(Some("demo"), grant, None).unwrap();
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1", "--reviewed-by", "2"], "");
    assert!(!ok && said.contains("Not yet"), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_quote_older_than_not_yet_is_refused_on_a_reviewed_head() {
    let world = onto_a_pull_request("r666-old-quote");
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let early = "Please merge item #1 once it is reviewed";
    world.store().post_chat("operator", early, true).unwrap();
    ask_to_merge(&world, "1");
    choose(daemon.addr, 1, "Not yet").await;
    let brief = commit_brief("fix.txt");
    let model = ["--engine", "claude-code", "--model", "opus", "--effort", "high"];
    let work = ["--title", "Review and fix", "--brief", &brief, "--onto", "#12"];
    let (ok, said) = world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat());
    assert!(ok, "{said}");
    world.wait_item(2, ItemState::Succeeded).await;
    let args = ["merge", "1", "--reviewed-by", "2", "--asked", early];
    let (ok, said) = as_agent(&world, "orchestrator", &args, "");
    assert!(!ok && said.contains("Not yet"), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn force_pushing_back_to_an_approved_head_does_not_revive_the_card() {
    let world = onto_a_pull_request("reviewed-force-push-back");
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let approved = first.commit_sha.as_deref().unwrap();
    ask_to_merge(&world, "1");
    choose(daemon.addr, 1, "Merge").await;

    let (ok, said) = world.aeon(&["retry", "1", "--message", &commit_brief("follow-up.txt")]);
    assert!(ok, "{said}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    assert_eq!(second.attempt, first.attempt + 1);
    assert_ne!(second.commit_sha.as_deref(), Some(approved));
    git(&world.repo, &["fetch", "origin", "feature"]);
    git(&world.repo, &["push", "--force", "origin", &format!("{approved}:feature")]);
    // A separate review acknowledges the returned head without recording a new PR delivery.
    world.queue("Independent review", &format!("SAY: Merge-ready at {approved}"), |_| {});
    let review = world.wait_item(2, ItemState::Succeeded).await;
    assert!(review.commit_sha.is_none());
    assert!(common::worker_notes(review.result.as_deref().unwrap()).contains(approved));

    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1", "--reviewed-by", "2"], "");
    assert!(!ok && said.contains("superseding recorded delivery"), "{said}");
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    let kept = world.store().item(first.id).unwrap();
    assert_eq!(kept.commit_sha, second.commit_sha);
    assert!(kept.merged_at.is_none());
    daemon.stop().await.unwrap();
}

/// Points origin at an SSH host, which Git reaches with a command that serves the test's remote.
fn ssh_origin(world: &World) {
    common::script(&world.bin.join("ssh"), "#!/bin/sh\necho 'hostname example.test'\n");
    let transport = world.root.join("transport");
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *git-receive-pack*) serve=receive-pack ;; *) serve=upload-pack ;; esac\n\
         exec git $serve '{}'\n",
        world.remote.display()
    );
    common::script(&transport, &body);
    git(&world.repo, &["config", "core.sshCommand", transport.to_str().unwrap()]);
    git(&world.repo, &["config", "ssh.variant", "simple"]);
    git(&world.repo, &["remote", "set-url", "origin", "git@example.test:owner/demo.git"]);
}

const UNPUSHED: &str = "RUN: echo new > new.txt && git add new.txt && git commit -qm new";

async fn follow_up(world: &World, id: i64, message: &str) -> aeon::model::Item {
    let (ok, said) = world.aeon(&["retry", &id.to_string(), "--message", message]);
    assert!(ok, "{said}");
    world.wait_item(id, ItemState::Succeeded).await
}

async fn queue_onto(world: &World, target: &str, brief: &str, state: ItemState) -> i64 {
    queue_onto_in(world, "demo", target, brief, state).await
}

async fn queue_onto_in(
    world: &World,
    repo: &str,
    target: &str,
    brief: &str,
    state: ItemState,
) -> i64 {
    let model = ["--engine", "claude-code", "--model", "opus", "--effort", "high"];
    let work = ["--title", "Go on", "--brief", brief, "--onto", target];
    let (ok, said) = world.aeon(&[&["queue", "--repo", repo][..], &model, &work].concat());
    assert!(ok, "{said}");
    let id = world.store().items(true).unwrap().iter().map(|item| item.id).max().unwrap();
    world.wait_item(id, state).await;
    id
}

/// The operator approves item 1 at A. `supersede` then commits B on the pull request's branch
/// without pushing it, and returns the item that holds B. Nothing may merge A on that approval,
/// and the refusal has to name what unblocks it: that item pushes B, or gives it up.
async fn an_approval_ends_with(name: &str, push: bool, supersede: impl AsyncFnOnce(&World) -> i64) {
    let world = onto_a_pull_request(name);
    ssh_origin(&world);
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let approved = first.commit_sha.clone().unwrap();
    assert!(first.pr_url.is_some(), "{:?}", first.result);
    ask_to_merge(&world, "1");
    choose(daemon.addr, 1, "Merge").await;

    let holder = supersede(&world).await;
    let newer = world.store().item(holder).unwrap().commit_sha.unwrap();
    assert_ne!(newer, approved);
    assert_eq!(git(&world.remote, &["rev-parse", "refs/heads/feature"]), approved);
    let review = world.queue("Review", &format!("SAY: Merge-ready at {approved}"), |_| {}).id;
    world.wait_item(review, ItemState::Succeeded).await;

    let asked = "Please merge item #1 now";
    let by_review = ["merge", "1", "--reviewed-by", &review.to_string()];
    let (ok, reviewed) = as_agent(&world, "orchestrator", &by_review, "");
    assert!(!ok, "the card was about {approved}: {reviewed}");
    world.store().post_chat("operator", asked, true).unwrap();
    let by_words = ["merge", "1", "--asked", asked];
    let (ok, ordinary) = as_agent(&world, "orchestrator", &by_words, "");
    assert!(!ok, "{ordinary}");
    for said in [reviewed, ordinary] {
        assert!(said.contains(&format!("worker push {newer}")), "{said}");
        assert!(said.contains(&format!("`aeon retry {holder} --message TEXT`")), "{said}");
    }
    assert!(!world.gh_log().contains("pr merge "), "{}", world.gh_log());
    assert!(world.store().item(1).unwrap().merged_at.is_none());

    let (merged, head) = if push {
        follow_up(&world, holder, common::PUSH).await;
        ask_to_merge(&world, &holder.to_string());
        choose(daemon.addr, 2, "Merge").await;
        (holder, newer)
    } else {
        follow_up(&world, holder, &format!("RUN: git reset -q --hard {approved}")).await;
        (1, approved)
    };
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", &merged.to_string()], "");
    assert!(ok, "{said}");
    assert!(world.gh_log().contains(&format!("--match-head-commit {head}")));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn an_approval_ends_with_the_items_own_unpushed_commit() {
    an_approval_ends_with("superseded-own", true, async |world| {
        follow_up(world, 1, UNPUSHED).await.id
    })
    .await;
}

#[tokio::test]
async fn an_approval_ends_with_another_items_unpushed_commit() {
    an_approval_ends_with("superseded-onto-number", true, async |world| {
        queue_onto(world, "#12", UNPUSHED, ItemState::Succeeded).await
    })
    .await;
}

#[tokio::test]
async fn an_approval_ends_with_an_unpushed_commit_in_another_checkout() {
    an_approval_ends_with("superseded-other-checkout", true, async |world| {
        let path = world.root.join("second");
        assert!(
            std::process::Command::new("cp")
                .arg("-r")
                .args([&world.repo, &path])
                .status()
                .unwrap()
                .success()
        );
        git(&path, &["worktree", "prune"]);
        let mut other = world.store().repo("demo").unwrap();
        other.name = "second".into();
        other.path = path.to_str().unwrap().into();
        world.store().add_repo(&other).unwrap();
        queue_onto_in(world, "second", "#12", UNPUSHED, ItemState::Succeeded).await
    })
    .await;
}

#[tokio::test]
async fn an_approval_ends_with_an_unpushed_commit_onto_the_branch_by_name() {
    an_approval_ends_with("superseded-onto-branch", false, async |world| {
        queue_onto(world, "feature", UNPUSHED, ItemState::Succeeded).await
    })
    .await;
}

#[tokio::test]
async fn an_approval_ends_with_a_commit_that_a_failed_run_left_to_the_next() {
    an_approval_ends_with("superseded-after-failure", false, async |world| {
        let failing = format!("{UNPUSHED}\nFAIL: stopped before the push");
        queue_onto(world, "#12", &failing, ItemState::Failed).await;
        queue_onto(world, "#12", "SAY: nothing to add", ItemState::Succeeded).await
    })
    .await;
}

#[tokio::test]
async fn an_answer_without_a_commit_keeps_another_items_approval() {
    let world = onto_a_pull_request("answer-keeps-approval");
    ssh_origin(&world);
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let second = queue_onto(&world, "#12", &commit_brief("fix.txt"), ItemState::Succeeded).await;
    ask_to_merge(&world, "2");
    choose(daemon.addr, 1, "Merge").await;
    follow_up(&world, 1, "SAY: it was needed for the fix").await;

    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "2"], "");
    assert!(ok, "{said}");
    assert!(world.store().item(second).unwrap().merged_at.is_some());
    daemon.stop().await.unwrap();
}

/// Re-review #682: the author superseded head A with its own later delivery B (say, to fix what a
/// second review found). Someone force-pushes the PR back to A. A review that finished before B
/// still names A. Without a card, nothing should let that old review merge A.
async fn r682_force_push_back_with(name: &str, standing: bool) {
    let world = onto_a_pull_request(name);
    let daemon = world.start().await;
    let first = world.wait_item(1, ItemState::Succeeded).await;
    let approved = first.commit_sha.clone().unwrap();
    // An early review says A is merge-ready.
    world.queue("Early review", &format!("SAY: Merge-ready at {approved}"), |_| {});
    let review = world.wait_item(2, ItemState::Succeeded).await;
    assert!(common::worker_notes(review.result.as_deref().unwrap()).contains(&approved));
    // The author supersedes A with B on the same PR.
    let (ok, said) =
        world.aeon(&["retry", "1", "--message", &commit_brief("fix-after-review.txt")]);
    assert!(ok, "{said}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    assert_ne!(second.commit_sha.as_deref(), Some(approved.as_str()));
    // A branch move takes the PR back to A.
    git(&world.repo, &["fetch", "origin", "feature"]);
    git(&world.repo, &["push", "--force", "origin", &format!("{approved}:feature")]);
    let mut args = vec!["merge", "1", "--reviewed-by", "2"];
    let asked = "Merge item #1 at the reviewed head";
    if standing {
        let grant = "## Standing merge authority\nMerge without asking: yes\n";
        world.store().set_profile(Some("demo"), grant, None).unwrap();
    } else {
        world.store().post_chat("operator", asked, true).unwrap();
        args.extend(["--asked", asked]);
    }
    let (ok, said) = as_agent(&world, "orchestrator", &args, "");
    let log = world.gh_log();
    assert!(!ok, "merged a head the author superseded: {said}\n{log}");
    assert!(said.contains("item #2 finished before item #1 last recorded its delivery"), "{said}");
    assert!(said.contains(&format!("queue a review of {approved}")), "{said}");
    assert!(!log.contains("pr merge "), "{log}");
    // What the refusal names unblocks it: a review of A after B.
    world.queue("Fresh review", &format!("SAY: Merge-ready at {approved}"), |_| {});
    world.wait_item(3, ItemState::Succeeded).await;
    args[3] = "3";
    let (ok, said) = as_agent(&world, "orchestrator", &args, "");
    assert!(ok, "{said}");
    assert!(world.gh_log().contains(&format!("--match-head-commit {approved}")));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn r682_superseded_head_is_not_revived_by_an_old_review_under_standing_authority() {
    r682_force_push_back_with("r682-back-standing", true).await;
}

#[tokio::test]
async fn r682_superseded_head_is_not_revived_by_an_old_review_with_a_quote() {
    r682_force_push_back_with("r682-back-quote", false).await;
}

/// Re-review #687, the #559 pattern: a review on its own branch pushes fix A to the PR and records
/// A as its own commit, with no pull request of its own. The author supersedes A with B. Asked to
/// look again, the review holds at B and pushes nothing, yet its worktree is still at A, so the
/// follow-up records A again, now after the author's delivery.
#[tokio::test]
async fn r687_a_separate_branch_review_holding_at_b_does_not_vouch_for_a() {
    let world = onto_a_pull_request("r687-separate-branch");
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let brief = "RUN: git fetch -q origin feature && git reset -q --hard FETCH_HEAD && echo fix > review-fix.txt && git add review-fix.txt && git commit -qm fix && git push -q origin HEAD:feature\nSAY: Fixed it on the PR. Merge-ready.";
    world.queue("Review and fix", brief, |_| {});
    let review = world.wait_item(2, ItemState::Succeeded).await;
    let a = review.commit_sha.clone().unwrap();
    assert_eq!(review.pr_url, None);
    let brief = format!(
        "RUN: git pull -q --rebase origin feature\n{}",
        commit_brief("fix-after-review.txt")
    );
    let (ok, said) = world.aeon(&["retry", "1", "--message", &brief]);
    assert!(ok, "{said}");
    let second = world.wait_item(1, ItemState::Succeeded).await;
    let b = second.commit_sha.clone().unwrap();
    assert_ne!(a, b, "{second:#?}");
    let (ok, said) = world.aeon(&["retry", "2", "--message", &format!("SAY: Hold at {b}.")]);
    assert!(ok, "{said}");
    let again = world.wait_item(2, ItemState::Succeeded).await;
    assert_eq!(again.commit_sha.as_deref(), Some(a.as_str()));
    assert_eq!(again.pr_url, None);
    assert!(
        common::worker_notes(again.result.as_deref().unwrap()).contains(&format!("Hold at {b}"))
    );
    git(&world.repo, &["fetch", "origin", "feature"]);
    git(&world.repo, &["push", "--force", "origin", &format!("{a}:feature")]);
    let grant = "## Standing merge authority\nMerge without asking: yes\n";
    world.store().set_profile(Some("demo"), grant, None).unwrap();
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1", "--reviewed-by", "2"], "");
    let log = world.gh_log();
    assert!(!ok, "merged a head the author superseded: {said}\n{log}");
    assert!(said.contains(&format!("queue a review of {a}")), "{said}");
    assert!(!log.contains("pr merge "), "{log}");
    // What the refusal names unblocks it: a review of A after B.
    world.queue("Fresh review", &format!("SAY: Merge-ready at {a}"), |_| {});
    world.wait_item(3, ItemState::Succeeded).await;
    let (ok, said) = as_agent(&world, "orchestrator", &["merge", "1", "--reviewed-by", "3"], "");
    assert!(ok, "{said}");
    assert!(said.contains(&format!("matched worker report: Merge-ready at {a}")), "{said}");
    assert!(world.gh_log().contains(&format!("--match-head-commit {a}")));
    daemon.stop().await.unwrap();
}
