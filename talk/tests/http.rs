//! Exercise the independent executable and its public surface without a provider,
//! microphone, model files or an Aeon installation.
use std::path::PathBuf;
use std::process::Stdio;

use axum::{Json, Router, routing::get};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;

struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn private_link_saved_preferences_and_no_voice_side_effects() {
    let aeon=Router::new()
        .route("/api/engines",get(async ||Json(json!({"engines":[{
            "id":"claude-code", "state":"ready", "models":["claude-sonnet-test"], "efforts":["low"]
        }]}))))
        .route("/api/cards/3",get(async ||Json(json!({"card":{
            "kind":"merge", "id":3,"repo":"garden","commit_sha":"abc","item_id":2,"lands":{"into":"main"}
        }}))))
        .route("/api/profile/document",get(async ||Json(json!({"text":"Blue"}))));
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(socket, aeon).await.unwrap() });

    let dir = std::env::temp_dir().join(format!("talk-api-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let home = Home(dir);
    std::fs::write(
        home.0.join(".claude.json"),
        r#"{"oauthAccount":{"hasExtraUsageEnabled":true}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink("/bin/false", home.0.join("claude")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aeon-talk"))
        .env_clear()
        .env("HOME", &home.0)
        .env("PATH", &home.0)
        .args(["--port", "0", "--aeon-port", &port.to_string(), "--home"])
        .arg(&home.0)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let line =
        BufReader::new(child.stderr.take().unwrap()).lines().next_line().await.unwrap().unwrap();
    let (origin, secret) = line.split_whitespace().last().unwrap().split_once("/#").unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    let post = |path: &str| client.post(format!("{origin}/api/{path}")).header("Origin", origin);
    let private = |path: &str| post(path).header("x-talk", secret);
    for request in [
        post("settings"),
        private("settings").header("Host", "example.org"),
        private("settings").header("Tailscale-Funnel-Request", "?1"),
        client.get(origin).header("Tailscale-Funnel-Request", "?1"),
        client
            .post(format!("{origin}/api/settings"))
            .header("x-talk", secret)
            .header("Origin", "https://example.org"),
    ] {
        assert_eq!(request.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    }
    let send = async |path: &str, body: Value| -> Value {
        private(path)
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    };
    let mut config = send("settings", json!({})).await["config"].clone();
    assert_eq!(config["model"], "claude-sonnet-test");
    config["prompt"] = "Speak softly.".into();
    send("configure", config.clone()).await;
    assert_eq!(send("settings", json!({})).await["config"], config);
    let dialogue = send("dialogues", json!("new")).await["id"].clone();
    let tool =
        async |action: Value| send("tool", json!({"action":action,"dialogue":dialogue})).await;
    let merge = tool(json!({"tool":"answer","id":3,"label":"Merge"})).await;
    assert_eq!(merge["link"], "inbox/3");
    assert!(merge.get("review").is_none());
    let draft = tool(json!({"tool":"edit_profile","old":"Blue","new":"Red"})).await;
    assert!(draft["say"].as_str().unwrap().contains("Replace. Blue\nWith. Red"));
    assert!(draft["review"].is_string() && draft.get("ticket").is_none());
    let blocked = private("prepare").json(&json!({})).send().await.unwrap();
    assert_eq!(blocked.status(), StatusCode::BAD_REQUEST);
    assert!(blocked.text().await.unwrap().contains("paid extra usage"));
    assert!(!home.0.join("talk").exists());
    child.kill().await.unwrap();
}
