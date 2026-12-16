mod common;

use std::process::Command;

use aeon::model::Delivery;
use serde_json::json;

use common::{World, aeon_bin, http};

#[test]
fn queue_prints_repo_rules_and_the_worker_only_gets_the_authored_brief() {
    let world = World::new("profile-queue", Delivery::Local);
    let global = "Keep the operator's reply short.";
    let rules = "- Run make test before pushing.\n- Leave the release notes to the operator.";
    let store = world.store();
    store.set_profile(None, global, None).unwrap();
    store.set_profile(Some("demo"), rules, None).unwrap();
    let cli = |role: &str, args: &[&str]| {
        let command = Command::new(aeon_bin())
            .arg("--home")
            .arg(&world.home)
            .args(args)
            .env("AEON_AGENT", role)
            .output()
            .unwrap();
        let stdout = String::from_utf8(command.stdout).unwrap();
        let stderr = String::from_utf8(command.stderr).unwrap();
        (command.status.success(), stdout, stderr)
    };

    let (ok, stdout, stderr) = cli("worker", &["profile", "show", "--repo", "demo"]);
    assert!(!ok && stderr.contains("only the operator and orchestrator"));
    assert!(stdout.is_empty());
    let brief = "Make the requested edit. Run make test before delivery.";
    let args = [
        "queue",
        "--repo",
        "demo",
        "--title",
        "Small edit",
        "--brief",
        brief,
        "--engine",
        "claude-code",
        "--model",
        "haiku",
        "--effort",
        "low",
    ];
    let (ok, stdout, stderr) = cli("orchestrator", &args);
    assert!(ok && stdout.contains(rules) && !stdout.contains(global), "{stdout}\n{stderr}");
    let [item] = store.items(true).unwrap().try_into().expect("exactly one item was queued");
    assert_eq!(item.brief, brief);
    assert!(!item.brief.contains("release notes") && !item.brief.contains(global));
}

#[test]
fn setting_a_directive_points_a_lasting_rule_to_the_profile() {
    let world = World::new("directive-receipt", Delivery::Local);
    let cli = |args: &[&str]| {
        let output =
            Command::new(aeon_bin()).arg("--home").arg(&world.home).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let receipt = cli(&["directive", "set", "Use only claude-code on this machine."]);
    assert!(receipt.starts_with("directive d1 set until you clear it."), "{receipt}");
    assert!(receipt.contains("`aeon profile suggest` it, then clear d1 once"), "{receipt}");
    assert_eq!(world.store().directives().unwrap().len(), 1, "the hint never refuses");

    let help = cli(&["directive", "--help"]);
    assert!(help.contains("temporary instructions") && !help.contains("lasting instructions"));
}

#[tokio::test]
async fn profile_http_edits_mode_and_approvals_survive_a_daemon_restart() {
    let world = World::new("profile-web-api", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;
    let scope = "/api/profile/document?repo=demo";
    let text = "Ask before changing the release script.\n";
    let (status, index) = http(addr, "GET", "/api/profile", None).await;
    assert_eq!((status, index), (200, json!({"mode":"ask","repos":["demo"],"suggestions":[]})));
    let (status, _) = http(addr, "PUT", scope, Some(json!({ "text": text, "base": "" }))).await;
    assert_eq!(status, 200);
    let read = http(addr, "GET", scope, None).await;
    assert_eq!(read, (200, json!({ "text":text })));
    let proof = "- Run make test before pushing.\n";
    let (ok, output) = world.aeon(&["profile", "suggest", "--repo", "demo", proof]);
    assert!(ok && output.contains("for approval"), "{output}");
    daemon.stop().await.unwrap();

    let daemon = world.start().await;
    let addr = daemon.addr;
    let (status, index) = http(addr, "GET", "/api/profile", None).await;
    assert_eq!(status, 200);
    let [suggestion] = index["suggestions"].as_array().unwrap().as_slice() else {
        panic!("expected one pending suggestion: {index}");
    };
    assert!(suggestion["diff"].as_str().unwrap().contains("+- Run make test before pushing."));
    let id = suggestion["id"].as_i64().unwrap();
    let path = format!("/api/profile/suggestions/{id}");
    assert_eq!(http(addr, "POST", &path, Some(json!({"approve":true}))).await.0, 200);
    assert_eq!(http(addr, "GET", scope, None).await, (200, json!({ "text":proof })));
    assert_eq!(http(addr, "POST", &path, Some(json!({"approve":false}))).await.0, 404);
    let mode = http(addr, "PUT", "/api/profile/mode", Some(json!({"mode":"auto"}))).await;
    assert_eq!(mode.0, 200);
    daemon.stop().await.unwrap();
    assert_eq!(world.store().setting("profile_updates").unwrap(), "auto");
}
