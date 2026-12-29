//! The orchestrator's engine, model and effort as the web app changes them: what the
//! settings API accepts, and that a change reaches the next turn and no earlier.

mod common;

use std::fs;
use std::net::SocketAddr;

use aeon::model::Delivery;
use common::*;
use serde_json::{Value, json};

async fn put(addr: SocketAddr, body: Value) -> (u16, Value) {
    http(addr, "PUT", "/api/settings", Some(body)).await
}

async fn settings(addr: SocketAddr) -> Value {
    let (status, body) = http(addr, "GET", "/api/settings", None).await;
    assert_eq!(status, 200, "{body}");
    body
}

fn value(body: &Value, key: &str) -> String {
    let all = body["settings"].as_array().expect("a list of settings");
    all.iter().find(|s| s["key"] == key).expect("the setting is listed")["value"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn say_and_wait(world: &World, addr: SocketAddr, text: &str) {
    let before = world.store().chat(Some(0), 500).unwrap().len();
    let (status, body) = http(addr, "POST", "/api/chat", Some(json!({ "text": text }))).await;
    assert_eq!(status, 200, "{body}");
    wait_for("the orchestrator's reply", || {
        let chat = world.store().chat(Some(0), 500).unwrap();
        chat.iter().skip(before).any(|m| m.role == "orchestrator").then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_models_reach_a_fresh_session_then_only_additions_reach_resumes() {
    let mut world = World::new("worker-models", Delivery::Local);
    let models = world.root.join("models");
    let tau = world.bin.join("tau");
    script(
        &tau,
        &format!(
            r#"#!/bin/sh
if [ "$1" = models ]; then exec cat '{}'; fi
exec '{}' "$@"
"#,
            models.display(),
            world.tau.display()
        ),
    );
    world.tau = tau;
    let initial = "codex  alpha-2, beta  low high\n";
    fs::write(&models, initial).unwrap();
    let daemon = world.start().await;
    let say = |text| say_and_wait(&world, daemon.addr, text);
    say("SAY: start").await;
    fs::write(&models, "codex  beta, alpha-2  low high\n").unwrap();
    say("SAY: reordered").await;
    fs::remove_file(&models).unwrap();
    say("SAY: probe failed").await;
    fs::write(&models, initial).unwrap();
    say("SAY: recovered").await;
    fs::write(&models, "codex  alpha-3, alpha-2  low high\n").unwrap();
    say("SAY: changed").await;
    // A successful fallback to a subset and recovery should both be silent.
    fs::write(&models, "codex  alpha-2  low high\n").unwrap();
    say("SAY: offline").await;
    fs::write(&models, "codex  alpha-3, alpha-2  low high\n").unwrap();
    say("SAY: back online").await;
    world.store().set_setting("max_session_turns", "1").unwrap();
    say("SAY: rebuilt").await;

    let prompts = world.orchestrator_prompts();
    assert!(prompts[0].contains("codex: alpha-2, beta"));
    assert!(!prompts[0].contains("Also suggested"));
    for i in [1, 2, 3, 5, 6] {
        assert!(!prompts[i].contains("Worker suggestions"), "{}", prompts[i]);
    }
    assert!(prompts[4].contains("resumed=yes"));
    assert!(prompts[4].contains("Also suggested for codex: alpha-3"));
    assert!(!prompts[4].contains("alpha-2"));
    assert!(prompts[7].contains("codex: alpha-3, alpha-2"));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_catalog_neither_blocks_turns_nor_starts_duplicate_probes() {
    let mut world = World::new("slow-worker-models", Delivery::Local);
    let tau = world.bin.join("tau");
    let hold = world.root.join("hold");
    let probes = world.root.join("probes");
    script(
        &tau,
        &format!(
            r#"#!/bin/sh
if [ "$1" = models ]; then
  echo probe >> '{probes}'
  [ -f '{hold}' ] || exit 2
  while [ -f '{hold}' ]; do sleep 0.02; done
  echo 'codex  late-model  low high'
  exit 0
fi
exec '{fake}' "$@"
"#,
            probes = probes.display(),
            hold = hold.display(),
            fake = world.tau.display()
        ),
    );
    world.tau = tau;
    fs::write(&hold, "").unwrap();
    let daemon = world.start().await;
    let say = |text| say_and_wait(&world, daemon.addr, text);
    // Both replies must arrive while the first probe is held, before its four-second timeout.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        say("SAY: first").await;
        say("SAY: second").await;
    })
    .await
    .expect("turns must not wait for discovery");
    assert_eq!(fs::read_to_string(&probes).unwrap(), "probe\n");
    assert!(world.orchestrator_prompts().iter().all(|p| !p.contains("Worker suggestions")));

    fs::remove_file(hold).unwrap();
    say("SAY: third").await;
    let prompts = world.orchestrator_prompts();
    assert!(prompts[2].contains("resumed=yes"));
    assert!(prompts[2].contains("codex: late-model"));
    assert!(!prompts[2].contains("Also suggested"));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_known_settings_are_written_and_a_batch_lands_whole_or_not_at_all() {
    let world = World::new("settings-api", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let first = settings(addr).await;
    assert_eq!(value(&first, "orchestrator_engine"), "claude-code");
    assert_eq!(value(&first, "orchestrator_model"), "opus");

    for bad in [
        json!({}),
        json!({ "orchestrator_modle": "opus" }),
        json!({ "allow_origin": "https://aeon.example.ts.net" }),
        json!({ "asset_origin": "https://assets.example.ts.net" }),
        json!({ "orchestrator_engine": "gemini", "orchestrator_model": "x" }),
        json!({ "orchestrator_model": "fine", "orchestrator_effort": "  " }),
        json!({ "orchestrator_model": 7 }),
    ] {
        let (status, error) = put(addr, bad.clone()).await;
        assert_eq!(status, 400, "{bad} -> {error}");
        assert!(error["error"].is_string(), "{error}");
    }
    let unchanged = settings(addr).await;
    assert_eq!(unchanged["settings"], first["settings"], "a refused write changes nothing");

    // Values Tau itself refuses would break every later turn, so they stop here.
    let long = "m".repeat(129);
    for bad in [
        json!({ "orchestrator_effort": "very high" }),
        json!({ "orchestrator_effort": "a\"b" }),
        json!({ "orchestrator_effort": "-x" }),
        json!({ "orchestrator_effort": "hi\u{7}gh" }),
        json!({ "orchestrator_effort": "high".repeat(40) }),
        json!({ "orchestrator_model": "-opus" }),
        json!({ "orchestrator_model": "op\nus" }),
        json!({ "orchestrator_model": "op\u{0}us" }),
        json!({ "orchestrator_model": long }),
    ] {
        let (status, error) = put(addr, bad.clone()).await;
        assert_eq!(status, 400, "{bad:.60} -> {error}");
        let message = error["error"].as_str().unwrap();
        assert!(message.contains("must"), "the reason names the problem: {message}");
    }
    assert_eq!(settings(addr).await["settings"], first["settings"], "nothing was stored");

    // A model the engine CLI takes is never refused for being unlisted or unusual.
    let (status, now) = put(
        addr,
        json!({ "orchestrator_model": "  gpt-6.3-astra:preview/x.y_z  ", "orchestrator_effort": " max " }),
    )
    .await;
    assert_eq!(status, 200, "{now}");
    assert_eq!(value(&now, "orchestrator_model"), "gpt-6.3-astra:preview/x.y_z", "trimmed");
    assert_eq!(value(&now, "orchestrator_effort"), "max");
    let (_, _) =
        put(addr, json!({ "orchestrator_model": "opus", "orchestrator_effort": "high" })).await;

    // The UI's idea of what exists never limits a model or effort.
    let (status, now) = put(
        addr,
        json!({ "orchestrator_model": "claude-fable-5-2", "orchestrator_effort": "ultra" }),
    )
    .await;
    assert_eq!(status, 200, "{now}");
    assert_eq!(value(&now, "orchestrator_model"), "claude-fable-5-2");
    assert_eq!(value(&now, "orchestrator_effort"), "ultra");
    assert_eq!(world.store().setting("orchestrator_model").unwrap(), "claude-fable-5-2");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_reaches_the_next_turn_and_only_a_new_engine_starts_a_fresh_session() {
    let world = World::new("settings-next-turn", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;

    say_and_wait(&world, addr, "SAY: one").await;
    let (_, now) = put(addr, json!({ "orchestrator_model": "claude-fable-5-2" })).await;
    assert_eq!(now["orchestrator"]["fresh_because"], Value::Null, "a model change resumes");
    say_and_wait(&world, addr, "SAY: two").await;

    let (_, now) =
        put(addr, json!({ "orchestrator_engine": "codex", "orchestrator_model": "gpt-x" })).await;
    assert_eq!(now["orchestrator"]["fresh_because"], "the engine changed");
    say_and_wait(&world, addr, "SAY: three").await;

    let choices = world.orchestrator_choices();
    assert_eq!(
        choices,
        [
            "claude-code opus high resumed=",
            "claude-code claude-fable-5-2 high resumed=yes",
            "codex gpt-x high resumed=",
        ]
    );
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_hears_each_rule_once_and_again_when_it_changes() {
    for (engine, model) in
        [("claude-code", "opus"), ("codex", "gpt-6.3-astra"), ("agy", "gemini-4-neon")]
    {
        let world = World::new(&format!("settings-rules-{engine}"), Delivery::Local);
        let store = world.store();
        store
            .set_settings(&[("orchestrator_engine", engine), ("orchestrator_model", model)])
            .unwrap();
        store.set_directive("Finish tonight.", None).unwrap();
        store.set_profile(None, "Be brief.", None).unwrap();
        store.set_profile(Some("demo"), "Run make test.", None).unwrap();
        let own = "Text the operator keeps in the file.\n";
        let file = world.home.join("orchestrator/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, own).unwrap();
        let daemon = world.start().await;
        let addr = daemon.addr;
        say_and_wait(&world, addr, "Change demo").await;
        say_and_wait(&world, addr, "Go on with demo").await;
        store.set_profile(None, "Be thorough.", None).unwrap();
        store.set_directive("Finish tomorrow.", Some(1)).unwrap();
        say_and_wait(&world, addr, "Is demo done?").await;
        say_and_wait(&world, addr, "And demo now?").await;
        daemon.stop().await.unwrap();

        let prompts = world.orchestrator_prompts();
        let systems = world.orchestrator_systems();
        assert_eq!((prompts.len(), systems.len()), (4, 4));
        assert!(prompts[1..].iter().all(|prompt| prompt.contains("resumed=yes")), "{prompts:#?}");
        let said = |text: &str| -> Vec<bool> { prompts.iter().map(|p| p.contains(text)).collect() };
        assert_eq!(said("Run make test."), [false; 4]);
        // Claude Code ignores a changed system prompt, so the turn has to say it. Codex and agy
        // take up the changed file, so the turn only says that it changed.
        assert_eq!(said("[Changed."), [false, false, true, false], "{engine}");
        for text in ["Be thorough.", "Finish tomorrow."] {
            assert_eq!(said(text), [false, false, engine == "claude-code", false], "{engine}");
        }
        assert_eq!(systems[0], systems[1]);
        assert_eq!(systems[2], systems[3]);
        for system in &systems[..2] {
            assert!(system.contains("Be brief.") && system.contains("Finish tonight."), "{system}");
        }
        for system in &systems[2..] {
            assert!(system.contains("Be thorough.") && system.contains("Finish tomorrow."));
            assert!(!system.contains("Be brief.") && !system.contains("Finish tonight."));
        }
        assert!(systems.iter().all(|system| system.contains("Run make test.")));
        assert!(fs::read_to_string(&file).unwrap().ends_with(own), "{engine}");
        if engine == "claude-code" {
            assert_eq!(fs::read_to_string(&file).unwrap(), own);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_gets_the_rules_in_the_override_file_it_reads_instead() {
    let world = World::new("settings-rules-override", Delivery::Local);
    let store = world.store();
    store
        .set_settings(&[("orchestrator_engine", "codex"), ("orchestrator_model", "gpt-6.3-astra")])
        .unwrap();
    store.set_profile(None, "Be brief.", None).unwrap();
    let file = |name: &str| world.home.join("orchestrator").join(name);
    let read = |name: &str| fs::read_to_string(file(name)).unwrap();
    let daemon = world.start().await;
    say_and_wait(&world, daemon.addr, "SAY: one").await;
    assert!(read("AGENTS.md").contains("Be brief."));
    let own = "Text the operator keeps in the override.\n";
    fs::write(file("AGENTS.override.md"), own).unwrap();
    say_and_wait(&world, daemon.addr, "SAY: two").await;
    let text = read("AGENTS.override.md");
    assert!(text.contains("Be brief.") && text.ends_with(own), "{text}");
    assert!(!file("AGENTS.md").exists(), "Codex does not read this one now");

    put(
        daemon.addr,
        json!({ "orchestrator_engine": "agy", "orchestrator_model": "gemini-4-neon" }),
    )
    .await;
    say_and_wait(&world, daemon.addr, "SAY: three").await;
    assert!(read("AGENTS.md").contains("Be brief."));
    assert_eq!(read("AGENTS.override.md"), own);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rules_file_that_aeon_cannot_read_stops_no_turn() {
    for (engine, model) in
        [("claude-code", "opus"), ("codex", "gpt-6.3-astra"), ("agy", "gemini-4-neon")]
    {
        let world = World::new(&format!("settings-rules-unread-{engine}"), Delivery::Local);
        let store = world.store();
        store
            .set_settings(&[("orchestrator_engine", engine), ("orchestrator_model", model)])
            .unwrap();
        store.set_profile(None, "Be brief.", None).unwrap();
        let file = world.home.join("orchestrator/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let own = b"\xff\xfeA\0";
        fs::write(&file, own).unwrap();
        let daemon = world.start().await;
        say_and_wait(&world, daemon.addr, "SAY: one").await;
        say_and_wait(&world, daemon.addr, "SAY: two").await;
        daemon.stop().await.unwrap();
        let systems = world.orchestrator_systems();
        assert_eq!(systems.len(), 2);
        assert!(systems.iter().all(|system| system.contains("Be brief.")), "{engine}");
        assert_eq!(fs::read(&file).unwrap(), own);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_replaces_the_old_rules_in_a_file_that_aeon_cannot_write() {
    for (engine, model) in [("codex", "gpt-6.3-astra"), ("agy", "gemini-4-neon")] {
        let world = World::new(&format!("settings-rules-stale-{engine}"), Delivery::Local);
        let store = world.store();
        store
            .set_settings(&[("orchestrator_engine", engine), ("orchestrator_model", model)])
            .unwrap();
        store.set_profile(None, "Be brief.", None).unwrap();
        store.set_profile(Some("demo"), "Run make test.", None).unwrap();
        let file = world.home.join("orchestrator/AGENTS.md");
        let daemon = world.start().await;
        say_and_wait(&world, daemon.addr, "SAY: one").await;
        let own = "Text the operator keeps in the file.\n";
        let old = fs::read_to_string(&file).unwrap() + own;
        fs::write(&file, &old).unwrap();

        // The temporary file of the replacement cannot be opened.
        let block = world.home.join("orchestrator/.AGENTS.md.tmp");
        fs::create_dir(&block).unwrap();
        store.set_profile(None, "Be thorough.", None).unwrap();
        store.set_profile(Some("demo"), "", None).unwrap();
        say_and_wait(&world, daemon.addr, "SAY: two").await;
        assert_eq!(fs::read_to_string(&file).unwrap(), old);
        fs::remove_dir(&block).unwrap();
        say_and_wait(&world, daemon.addr, "SAY: three").await;
        daemon.stop().await.unwrap();

        let (systems, prompts) = (world.orchestrator_systems(), world.orchestrator_prompts());
        // The fake Tau adds what the engine reads of the file.
        let sent = systems[1].replace(old.trim_end(), "");
        assert!(sent.contains("Be thorough.") && !sent.contains("Run make test."), "{sent}");
        let turn = &prompts[1];
        assert!(turn.contains("[Changed. The text at the start of this message"), "{turn}");
        assert!(turn.contains("for demo\n[Changed. Replaces the earlier text.]\n(none)"), "{turn}");
        assert!(turn.contains("# This message replaces AGENTS.md") && turn.contains(own), "{turn}");
        assert!(!turn.contains("AGENTS.md instructions is current"), "{turn}");
        let now = fs::read_to_string(&file).unwrap();
        assert!(now.contains("Be thorough.") && !now.contains("Run make test."), "{now}");
        assert!(now.ends_with(own) && !prompts[2].contains("This message replaces"), "{now}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_hears_which_rules_in_a_stale_file_are_withdrawn() {
    let world = World::new("settings-rules-withdrawn", Delivery::Local);
    let store = world.store();
    store
        .set_settings(&[("orchestrator_engine", "codex"), ("orchestrator_model", "gpt-6.3-astra")])
        .unwrap();
    store.set_directive("Finish tonight.", None).unwrap();
    store.set_directive("Keep it short.", None).unwrap();
    store.set_profile(None, "Be brief.", None).unwrap();
    store.set_profile(Some("demo"), "Run make test.", None).unwrap();
    let daemon = world.start().await;
    say_and_wait(&world, daemon.addr, "SAY: one").await;
    daemon.stop().await.unwrap();

    fs::create_dir(world.home.join("orchestrator/.AGENTS.md.tmp")).unwrap();
    store.clear_directive(1).unwrap();
    store.set_profile(None, "", None).unwrap();
    store.set_profile(Some("demo"), "", None).unwrap();
    let daemon = world.start().await;
    say_and_wait(&world, daemon.addr, "SAY: two").await;
    daemon.stop().await.unwrap();
    let turn = &world.orchestrator_prompts()[1];
    // The heading is still present. Only the first directive was withdrawn.
    assert!(turn.contains("[d1]\n[Withdrawn. No longer applies.]\n(none)"), "{turn}");
    assert!(!turn.contains("[d2]\n[Withdrawn") && !turn.contains("Finish tonight."), "{turn}");
    // Fake Tau appends the stale file to the current inline rules.
    let system = &world.orchestrator_systems()[1];
    assert_eq!(system.matches("[d2] Keep it short.").count(), 2, "{system}");
    assert_eq!(system.matches("Finish tonight.").count(), 1, "{system}");

    store.clear_directive(2).unwrap();
    let daemon = world.start().await;
    say_and_wait(&world, daemon.addr, "SAY: three").await;
    daemon.stop().await.unwrap();
    let turn = &world.orchestrator_prompts()[2];
    assert_eq!(turn.matches("\n[Withdrawn. No longer applies.]\n(none)\n").count(), 3, "{turn}");
    for old in ["# Global operator profile\n[W", "until cleared)\n[W", "profile for demo\n[W"] {
        assert!(turn.contains(old), "{old}: {turn}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_claude_code_turn_says_a_changed_global_profile_once() {
    let world = World::new("settings-profile", Delivery::Local);
    let store = world.store();
    store.set_profile(None, "Be brief.", None).unwrap();
    let daemon = world.start().await;
    let addr = daemon.addr;

    say_and_wait(&world, addr, "SAY: one").await;
    store.set_profile(None, "Be thorough.", None).unwrap();
    say_and_wait(&world, addr, "SAY: two").await;
    say_and_wait(&world, addr, "SAY: three").await;
    store.set_profile(None, "", None).unwrap();
    say_and_wait(&world, addr, "SAY: four").await;
    daemon.stop().await.unwrap();

    let prompts = world.orchestrator_prompts();
    assert_eq!(prompts.len(), 4, "{prompts:#?}");
    let said = "# Global operator profile\n[Changed. Replaces the earlier text.]\n";
    for (prompt, text) in prompts.iter().zip([None, Some("Be thorough."), None, Some("(none)")]) {
        assert_eq!(
            prompt.matches("# Global operator profile").count(),
            usize::from(text.is_some())
        );
        match text {
            Some(text) => assert!(prompt.contains(&format!("{said}{text}\n")), "{prompt}"),
            None => assert!(!prompt.contains("# Global operator profile"), "{prompt}"),
        }
    }
    assert!(prompts[1..].iter().all(|prompt| prompt.contains("resumed=yes")), "{prompts:#?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_in_flight_finishes_on_its_own_choices_and_says_so() {
    let world = World::new("settings-in-flight", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let (status, _) =
        http(addr, "POST", "/api/chat", Some(json!({ "text": "SLEEP: 2\nSAY: slow" }))).await;
    assert_eq!(status, 200);
    let reading = async {
        loop {
            let body = settings(addr).await;
            if body["orchestrator"]["running"].is_object() {
                return body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    };
    let running = tokio::time::timeout(std::time::Duration::from_secs(10), reading)
        .await
        .expect("the turn reads its settings");
    assert_eq!(running["orchestrator"]["running"]["model"], "opus");

    let (_, changed) = put(addr, json!({ "orchestrator_model": "sonnet" })).await;
    assert_eq!(changed["orchestrator"]["busy"], true);
    assert_eq!(
        changed["orchestrator"]["running"]["model"], "opus",
        "the running turn is unchanged"
    );
    let (_, agents) = http(addr, "GET", "/api/agents", None).await;
    assert_eq!(agents["agents"][0]["model"], "opus", "the overview names what is running");

    wait_for("the slow turn to end", || {
        let chat = world.store().chat(Some(0), 50).unwrap();
        chat.iter().any(|m| m.role == "orchestrator").then_some(())
    })
    .await;
    say_and_wait(&world, addr, "SAY: after").await;
    let choices = world.orchestrator_choices();
    assert_eq!(choices, ["claude-code opus high resumed=", "claude-code sonnet high resumed=yes"]);
    let (_, agents) = http(addr, "GET", "/api/agents", None).await;
    assert_eq!(agents["agents"][0]["model"], "sonnet");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn engines_report_installed_and_signed_in_state_with_suggestions() {
    let world = World::new("engines-api", Delivery::Local);
    let daemon = world.start().await;
    let (status, body) = http(daemon.addr, "GET", "/api/engines", None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["checking"], true, "the first request only schedules detection");
    let body = tokio::time::timeout(std::time::Duration::from_secs(6), async {
        loop {
            let (status, body) = http(daemon.addr, "GET", "/api/engines", None).await;
            assert_eq!(status, 200, "{body}");
            if body["checking"] == false {
                break body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("engine checks completed");
    let engines = body["engines"].as_array().unwrap();
    let ids: Vec<_> = engines.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["claude-code", "codex", "agy"]);
    // The fake `claude` first on PATH answers `auth status` as signed in.
    assert_eq!(engines[0]["state"], "ready");
    assert_eq!(engines[0]["reason"], Value::Null);
    let models = engines[0]["models"].as_array().unwrap();
    assert!(models.iter().any(|m| m == "opus"), "{models:?}");
    // tests/fake has a signed-out `codex` and an `agy` with no sign-in check.
    assert_eq!(engines[1]["state"], "not_signed_in");
    assert_eq!(engines[1]["reason"], "Run codex once to sign in.");
    assert_eq!(engines[2]["state"], "unknown");
    assert!(engines[2]["reason"].as_str().unwrap().contains("exit status: 2"));
    assert!(!body.to_string().contains("private"));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_resume_retries_with_the_original_choices() {
    let world = World::new("settings-retry", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    say_and_wait(&world, addr, "SAY: one").await;
    let (status, _) = put(addr, json!({"orchestrator_effort": "Deep_2-X"})).await;
    assert_eq!(status, 200);
    let text = "SLEEP: 1\nFAIL_RESUMED: session lost\nSAY: two";
    let (status, _) = http(addr, "POST", "/api/chat", Some(json!({ "text": text }))).await;
    assert_eq!(status, 200);
    wait_for("the resumed run", || (world.orchestrator_choices().len() == 2).then_some(())).await;
    let (status, _) = put(addr, json!({
        "orchestrator_engine": "codex", "orchestrator_model": "X:preview/V2", "orchestrator_effort": "tiny"
    })).await;
    assert_eq!(status, 200);
    wait_for("the retry to finish", || {
        world
            .store()
            .chat(Some(0), 50)
            .unwrap()
            .iter()
            .any(|m| m.role == "orchestrator" && m.text == "two")
            .then_some(())
    })
    .await;
    say_and_wait(&world, addr, "SAY: three").await;
    assert_eq!(
        world.orchestrator_choices(),
        [
            "claude-code opus high resumed=",
            "claude-code opus Deep_2-X resumed=yes",
            "claude-code opus Deep_2-X resumed=",
            "codex X:preview/V2 tiny resumed=",
        ]
    );
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_readback_is_a_server_error_and_rolls_back_the_batch() {
    let world = World::new("settings-readback", Delivery::Local);
    let daemon = world.start().await;
    let conn = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER skip_model BEFORE INSERT ON settings
        WHEN NEW.key = 'orchestrator_model' BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    let (status, body) = put(
        daemon.addr,
        json!({
            "orchestrator_engine": "codex", "orchestrator_model": "custom"
        }),
    )
    .await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(value(&settings(daemon.addr).await, "orchestrator_engine"), "claude-code");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_and_a_model_that_cannot_go_together_are_refused_where_they_are_written() {
    let world = World::new("settings-pair", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let first = settings(addr).await;
    assert_eq!(value(&first, "orchestrator_model"), "opus");

    // The Claude alias stays behind when only the engine changes, or comes along with it.
    for bad in [
        json!({ "orchestrator_engine": "codex" }),
        json!({ "orchestrator_engine": "agy", "orchestrator_model": "sonnet" }),
        json!({ "orchestrator_engine": "codex", "orchestrator_model": "opus", "orchestrator_effort": "high" }),
        json!({ "card_engine": "codex" }),
        json!({ "card_engine": "agy", "card_model": "sonnet" }),
    ] {
        let (status, error) = put(addr, bad.clone()).await;
        assert_eq!(status, 400, "{bad} -> {error}");
        let message = error["error"].as_str().unwrap();
        assert!(message.contains("Claude Code alias"), "the reason names the problem: {message}");
    }
    assert_eq!(
        settings(addr).await["settings"],
        first["settings"],
        "a refused pair stores nothing"
    );
    assert!(world.store().events(0, 50).unwrap().iter().all(|e| e.kind != "setting"));

    let (status, now) =
        put(addr, json!({ "orchestrator_engine": "codex", "orchestrator_model": "gpt-6.3-astra" }))
            .await;
    assert_eq!(status, 200, "{now}");
    // The card agent has a pair of its own.
    let cards = json!({ "card_engine": "codex", "card_model": "gpt-6.3-astra" });
    assert_eq!(put(addr, cards).await.0, 200);
    // Staying on an engine that holds a legacy pair can still change its effort.
    let (status, _) = put(addr, json!({ "orchestrator_effort": "low" })).await;
    assert_eq!(status, 200);
    let (status, error) = put(addr, json!({ "orchestrator_model": "haiku" })).await;
    assert_eq!(status, 400, "{error}");
    assert_eq!(world.store().setting("orchestrator_model").unwrap(), "gpt-6.3-astra");
    let (status, now) =
        put(addr, json!({ "orchestrator_engine": "claude-code", "orchestrator_model": "haiku" }))
            .await;
    assert_eq!(status, 200, "{now}");
    daemon.stop().await.unwrap();
}

/// Puts a `claude` that starts a long sleep and waits for it, like a launcher script, ahead
/// of the fake one: the daemon puts Tau's own directory first on the agents' PATH.
fn hang_claude(world: &mut World) -> std::path::PathBuf {
    let dir = world.root.join("hanging");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&world.tau, dir.join("tau")).unwrap();
    let pidfile = world.root.join("probe-child.pid");
    let script = format!("#!/bin/sh\nsleep 120 &\necho $! > {}\nwait\n", pidfile.display());
    let claude = dir.join("claude");
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    world.tau = dir.join("tau");
    pidfile
}

async fn probe_child(pidfile: &std::path::Path) -> i32 {
    wait_for("the hung probe's child", || {
        std::fs::read_to_string(pidfile).ok().and_then(|text| text.trim().parse().ok())
    })
    .await
}

/// Gone, or a zombie its reaper has yet to collect.
async fn is_gone(pid: i32) -> bool {
    for _ in 0..300 {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if stat.is_empty() || stat.rsplit(") ").next().is_some_and(|rest| rest.starts_with('Z')) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_that_times_out_leaves_no_process_behind() {
    let mut world = World::new("engines-timeout", Delivery::Local);
    let pidfile = hang_claude(&mut world);
    let daemon = world.start().await;
    let (_, body) = http(daemon.addr, "GET", "/api/engines", None).await;
    assert_eq!(body["checking"], true);
    let child = probe_child(&pidfile).await;
    let body = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let (_, body) = http(daemon.addr, "GET", "/api/engines", None).await;
            if body["checking"] == false {
                break body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the hung probe gives up");
    assert_eq!(body["engines"][0]["state"], "unknown", "{body}");
    assert!(body["engines"][0]["reason"].as_str().unwrap().contains("did not answer"));
    assert!(is_gone(child).await, "probe child {child} outlived the timed-out check");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_daemon_ends_a_probe_in_flight() {
    let mut world = World::new("engines-stop", Delivery::Local);
    let pidfile = hang_claude(&mut world);
    let daemon = world.start().await;
    let (_, body) = http(daemon.addr, "GET", "/api/engines", None).await;
    assert_eq!(body["checking"], true);
    let child = probe_child(&pidfile).await;
    daemon.stop().await.unwrap();
    assert!(is_gone(child).await, "probe child {child} outlived the daemon");
}
