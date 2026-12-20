//! The orchestrator keeps answering when its engine is signed out: another signed-in
//! engine takes its turns from the same saved state, the operator hears of it once, and
//! the selected engine takes over again when it is ready.

mod common;

use std::net::SocketAddr;

use aeon::model::{ChatMessage, Delivery};
use common::*;
use serde_json::json;

/// Puts a Tau and the three CLIs before the fakes. The engines named in `$AEON_HOME/signed-out`,
/// one per line, are signed out: their CLI says so, and like the real Tau this one then
/// refuses to run them (logged in `refused.log`). It lists models as the real `tau models`.
fn engines_that_sign_out(world: &mut World) {
    let dir = world.root.join("engines");
    std::fs::create_dir_all(&dir).unwrap();
    let list = world.home.join("signed-out");
    let (list, fake) = (list.display(), world.tau.display());
    let tau = format!(
        r#"#!/bin/sh
if [ "$1" = models ]; then
  echo 'claude-code   claude-big, claude-small    low medium high max'
  echo 'codex         gpt-big, gpt-small          low medium high xhigh'
  echo 'agy           gemini-big, gemini-small    low medium high xhigh'
  exit 0
fi
if [ "$1" = run ]; then
  engine= previous=
  for arg in "$@"; do
    [ "$previous" = --engine ] && engine=$arg
    previous=$arg
  done
  if grep -qx "$engine" '{list}' 2>/dev/null; then
    cat > /dev/null
    echo "$engine" >> "$AEON_HOME/refused.log"
    echo '{{"type":"done","status":"failed","error":"refused to run: the status check failed (exit status: 1)"}}'
    exit 1
  fi
fi
exec '{fake}' "$@"
"#
    );
    script(&dir.join("tau"), &tau);
    let claude = format!(
        r#"#!/bin/sh
if grep -qx claude-code '{list}' 2>/dev/null; then echo '{{"loggedIn":false}}'; exit 1; fi
echo '{{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}}'
"#
    );
    script(&dir.join("claude"), &claude);
    let codex = format!(
        r#"#!/bin/sh
if grep -qx codex '{list}' 2>/dev/null; then echo 'Not logged in'; exit 1; fi
echo 'Logged in using ChatGPT'
"#
    );
    script(&dir.join("codex"), &codex);
    let agy = format!(
        r#"#!/bin/sh
if grep -qx agy '{list}' 2>/dev/null; then echo 'Not signed in.'; exit 1; fi
echo 'Signed in as fixture (Google OAuth).'
"#
    );
    script(&dir.join("agy"), &agy);
    world.tau = dir.join("tau");
}

fn sign_out(world: &World, engines: &[&str]) {
    std::fs::write(world.home.join("signed-out"), engines.join("\n") + "\n").unwrap();
}

fn refused(world: &World) -> Vec<String> {
    let log = std::fs::read_to_string(world.home.join("refused.log")).unwrap_or_default();
    log.lines().map(str::to_string).collect()
}

fn chat(world: &World) -> Vec<ChatMessage> {
    world.store().chat(Some(0), 500).unwrap()
}

fn notices(world: &World) -> Vec<String> {
    chat(world).into_iter().filter(|m| m.role == "system").map(|m| m.text).collect()
}

/// Sends an operator message and waits until it was answered, by whom ever.
async fn say(world: &World, addr: SocketAddr, text: &str) -> ChatMessage {
    let before = chat(world).len();
    let (status, body) = http(addr, "POST", "/api/chat", Some(json!({ "text": text }))).await;
    assert_eq!(status, 200, "{body}");
    wait_for("an answer", || {
        let answered = world.store().undelivered_chat().unwrap().is_empty();
        let last = chat(world).into_iter().skip(before).rfind(|m| m.role != "operator");
        last.filter(|_| answered)
    })
    .await
}

async fn shown_engine(addr: SocketAddr) -> String {
    let (_, agents) = http(addr, "GET", "/api/agents", None).await;
    agents["agents"][0]["engine"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_out_engine_hands_its_turns_to_another_and_takes_them_back() {
    let mut world = World::new("standby-switch", Delivery::Local);
    engines_that_sign_out(&mut world);
    world.store().remember("the release is on Friday", None).unwrap();
    let daemon = world.start().await;
    let addr = daemon.addr;

    assert_eq!(say(&world, addr, "SAY: one").await.text, "one");
    assert_eq!(world.orchestrator_choices(), ["claude-code opus high resumed="]);

    // The login expires: the same message is answered, by the other engine.
    sign_out(&world, &["claude-code"]);
    let answer = say(&world, addr, "SAY: two").await;
    assert_eq!((answer.role.as_str(), answer.text.as_str()), ("orchestrator", "two"));
    assert_eq!(world.orchestrator_choices()[1], "codex gpt-6.3-astra high resumed=");
    // Tau refused the open session and a fresh one before the check was asked.
    assert_eq!(refused(&world), ["claude-code", "claude-code"]);
    let told = notices(&world);
    assert_eq!(told.len(), 1, "{told:?}");
    for part in
        ["claude-code is not available", "Run claude once to sign in.", "codex (gpt-6.3-astra"]
    {
        assert!(told[0].contains(part), "{}", told[0]);
    }
    // The other engine starts from the saved state: memory and the conversation so far.
    let prompts = world.orchestrator_prompts();
    let standby = prompts.last().unwrap();
    assert!(standby.contains("# Session start"), "{standby}");
    assert!(standby.contains("the release is on Friday"), "{standby}");
    assert!(standby.contains("SAY: one"), "{standby}");
    assert_eq!(shown_engine(addr).await, "codex");
    let (_, settings) = http(addr, "GET", "/api/settings", None).await;
    let effect = &settings["orchestrator"];
    let standby = json!({
        "for": "claude-code", "engine": "codex", "model": "gpt-6.3-astra", "effort": "high",
    });
    assert_eq!(effect["standby"], standby, "{effect}");
    assert_eq!(effect["fresh_because"], serde_json::Value::Null, "the stand-in continues");

    // While it lasts, no turn is tried on the signed-out engine and nothing is said again.
    assert_eq!(say(&world, addr, "SAY: three").await.text, "three");
    assert_eq!(world.orchestrator_choices()[2], "codex gpt-6.3-astra high resumed=yes");
    assert_eq!(refused(&world).len(), 2);
    assert_eq!(notices(&world).len(), 1);

    // The login is back: the selected engine takes the next turn, said once.
    sign_out(&world, &[]);
    assert_eq!(say(&world, addr, "SAY: four").await.text, "four");
    assert_eq!(world.orchestrator_choices()[3], "claude-code opus high resumed=");
    let told = notices(&world);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("claude-code is ready again"), "{}", told[1]);
    let prompts = world.orchestrator_prompts();
    let back = prompts.last().unwrap();
    assert!(back.contains("# Session start") && back.contains("the release is on Friday"));
    assert!(back.contains("three"), "what the other engine said is in the saved state: {back}");
    assert_eq!(shown_engine(addr).await, "claude-code");
    let (_, settings) = http(addr, "GET", "/api/settings", None).await;
    assert_eq!(settings["orchestrator"]["standby"], serde_json::Value::Null);

    assert_eq!(say(&world, addr, "SAY: five").await.text, "five");
    assert_eq!(world.orchestrator_choices()[4], "claude-code opus high resumed=yes");
    assert_eq!(notices(&world).len(), 2);
    // Each turn's spend is recorded under the engine that ran it.
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    let mut rows = db.prepare("SELECT engine FROM orchestrator_spend ORDER BY id").unwrap();
    let engines: Vec<String> = rows.query_map([], |row| row.get(0)).unwrap().flatten().collect();
    assert_eq!(engines, ["claude-code", "codex", "codex", "claude-code", "claude-code"]);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_engine_to_take_over_the_failure_says_so_and_nothing_switches() {
    let mut world = World::new("standby-none", Delivery::Local);
    engines_that_sign_out(&mut world);
    let daemon = world.start().await;
    let addr = daemon.addr;

    sign_out(&world, &["claude-code", "codex", "agy"]);
    let failure = say(&world, addr, "SAY: one").await;
    assert_eq!(failure.role, "system");
    for part in ["refused to run", "found no other engine signed in", "send it again"] {
        assert!(failure.text.contains(part), "{}", failure.text);
    }
    assert!(world.orchestrator_choices().is_empty());
    assert_eq!(shown_engine(addr).await, "claude-code");

    // A failure of a turn whose engine is signed in is no reason to switch.
    sign_out(&world, &[]);
    let failure = say(&world, addr, "FAIL: the model is unknown").await;
    assert_eq!(failure.role, "system");
    assert!(failure.text.contains("the model is unknown"), "{}", failure.text);
    assert!(!failure.text.contains("no other engine"), "{}", failure.text);
    assert_eq!(world.orchestrator_choices(), ["claude-code opus high resumed="]);
    assert_eq!(notices(&world).len(), 2, "only the two failures");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn selecting_another_engine_ends_the_stand_in_without_a_word() {
    let mut world = World::new("standby-selected", Delivery::Local);
    engines_that_sign_out(&mut world);
    let daemon = world.start().await;
    let addr = daemon.addr;

    sign_out(&world, &["claude-code"]);
    assert_eq!(say(&world, addr, "SAY: one").await.text, "one");
    assert_eq!(world.orchestrator_choices(), ["codex gpt-6.3-astra high resumed="]);
    let change = json!({ "orchestrator_engine": "codex", "orchestrator_model": "gpt-small" });
    let (status, body) = http(addr, "PUT", "/api/settings", Some(change)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(say(&world, addr, "SAY: two").await.text, "two");
    assert_eq!(world.orchestrator_choices()[1], "codex gpt-small high resumed=yes");
    assert_eq!(notices(&world).len(), 1, "only the switch was announced");
    daemon.stop().await.unwrap();
}

/// Review #668: a stand-in that signs out too must not stop the orchestrator while a third
/// engine is confirmed ready.
#[tokio::test(flavor = "multi_thread")]
async fn a_stand_in_that_signs_out_hands_over_to_a_third_ready_engine() {
    let mut world = World::new("standby-third", Delivery::Local);
    engines_that_sign_out(&mut world);
    let daemon = world.start().await;
    let addr = daemon.addr;

    sign_out(&world, &["claude-code"]);
    assert_eq!(say(&world, addr, "SAY: one").await.text, "one");
    assert_eq!(shown_engine(addr).await, "codex");

    sign_out(&world, &["claude-code", "codex"]);
    let answer = say(&world, addr, "SAY: two").await;
    assert_eq!((answer.role.as_str(), answer.text.as_str()), ("orchestrator", "two"));
    assert_eq!(world.orchestrator_choices()[1], "agy gemini-4-neon high resumed=");
    // The check before the turn saw it: no run was wasted on the signed-out stand-in.
    assert_eq!(refused(&world), ["claude-code"]);
    let told = notices(&world);
    assert_eq!(told.len(), 2, "{told:?}");
    for part in ["stand-in engine codex is not available", "Until claude-code is ready", "agy ("] {
        assert!(told[1].contains(part), "{}", told[1]);
    }

    // The earlier stand-in returning changes nothing: only the selected engine takes over.
    sign_out(&world, &["claude-code"]);
    assert_eq!(say(&world, addr, "SAY: three").await.text, "three");
    assert_eq!(world.orchestrator_choices()[2], "agy gemini-4-neon high resumed=yes");

    // Everything returns: the selected engine comes first, past any stand-in.
    sign_out(&world, &[]);
    assert_eq!(say(&world, addr, "SAY: four").await.text, "four");
    assert_eq!(world.orchestrator_choices()[3], "claude-code opus high resumed=");
    assert_eq!(notices(&world).len(), 3);
    daemon.stop().await.unwrap();
}

/// Review #668: a Claude setup token is a login Tau runs with, so a turn that fails for
/// another reason is no outage and moves nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_claude_setup_token_is_a_login_and_an_ordinary_failure_switches_nothing() {
    let mut world = World::new("standby-token", Delivery::Local);
    engines_that_sign_out(&mut world);
    script(
        &world.root.join("engines").join("claude"),
        "#!/bin/sh\necho '{\"loggedIn\":true,\"authMethod\":\"oauth_token\",\"apiProvider\":\"firstParty\"}'\n",
    );
    let daemon = world.start().await;

    let failure = say(&world, daemon.addr, "FAIL: ordinary model error").await;
    assert_eq!(failure.role, "system");
    assert!(failure.text.contains("ordinary model error"), "{}", failure.text);
    assert_eq!(world.orchestrator_choices(), ["claude-code opus high resumed="]);
    assert_eq!(notices(&world).len(), 1, "only the failure: {:?}", notices(&world));
    assert_eq!(shown_engine(daemon.addr).await, "claude-code");
    daemon.stop().await.unwrap();
}

/// The same switch through the real Tau, which itself refuses the signed-out `codex` of
/// tests/fake, with the fake `claude` taking over. No model is called.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs AEON_TEST_TAU with --cleanup tree"]
async fn the_real_tau_refuses_a_signed_out_engine_and_another_takes_the_turn() {
    let mut world = World::new("standby-real-tau", Delivery::Local);
    world.tau = std::env::var_os("AEON_TEST_TAU").expect("AEON_TEST_TAU is set").into();
    let store = world.store();
    store
        .set_settings(&[("orchestrator_engine", "codex"), ("orchestrator_model", "gpt-6.2-sol")])
        .unwrap();
    let daemon = world.start().await;

    let answer = say(&world, daemon.addr, "SAY: one").await;
    assert_eq!((answer.role.as_str(), answer.text.as_str()), ("orchestrator", "one"));
    let told = notices(&world);
    assert_eq!(told.len(), 1, "{told:?}");
    for part in ["codex is not available", "Run codex once to sign in.", "claude-code (opus"] {
        assert!(told[0].contains(part), "{}", told[0]);
    }
    assert_eq!(say(&world, daemon.addr, "SAY: two").await.text, "two");
    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 2, "only the fake claude ran: {prompts:?}");
    assert!(prompts[1].contains("resumed=yes"), "{}", prompts[1]);
    assert_eq!(notices(&world).len(), 1);
    daemon.stop().await.unwrap();
}

/// Review #683: within one turn Claude is signed out, Codex signs out as it starts while
/// Claude looks ready again, and Claude would fail again. The turn must go to agy, which
/// stayed ready, instead of spending its retries going back and forth.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_that_comes_and_goes_does_not_skip_an_untried_ready_engine() {
    let mut world = World::new("standby-flapping", Delivery::Local);
    engines_that_sign_out(&mut world);
    let tau = std::fs::read_to_string(&world.tau).unwrap();
    let needle = "  if grep -qx \"$engine\"";
    let injected = tau.replace(
        needle,
        r#"  if [ "$engine" = codex ]; then
    # Codex goes out and Claude looks ready again.
    printf 'codex\n' > "$AEON_HOME/signed-out"
    touch "$AEON_HOME/flapped"
  elif [ "$engine" = claude-code ] && [ -f "$AEON_HOME/flapped" ]; then
    # Claude's login is gone again by the time it runs.
    printf 'claude-code\ncodex\n' > "$AEON_HOME/signed-out"
  fi
  if grep -qx "$engine""#,
    );
    assert_ne!(tau, injected);
    script(&world.tau, &injected);
    let daemon = world.start().await;
    let addr = daemon.addr;

    sign_out(&world, &["claude-code"]);
    let answer = say(&world, addr, "SAY: one").await;
    assert_eq!((answer.role.as_str(), answer.text.as_str()), ("orchestrator", "one"));
    assert_eq!(world.orchestrator_choices(), ["agy gemini-4-neon high resumed="]);
    // Each engine was tried at most once: Claude was not run again after it failed.
    assert_eq!(refused(&world), ["claude-code", "codex"]);
    let told = notices(&world);
    assert_eq!(told.len(), 2, "{told:?}");
    for part in ["stand-in engine codex is not available", "Until claude-code is ready", "agy ("] {
        assert!(told[1].contains(part), "{}", told[1]);
    }
    assert_eq!(shown_engine(addr).await, "agy");
    daemon.stop().await.unwrap();
}
