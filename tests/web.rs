//! End to end: what the web app is served and shown: its files, item logs, diffs, the
//! agents' phases and the orchestrator's stream.

mod common;

use std::ffi::OsStr;
use std::net::SocketAddr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agora::model::{Delivery, ItemState};
use agora::new_file::new_file;
use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: SocketAddr) -> Socket {
    let url = format!("ws://{addr}/api/ws");
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// The messages up to and including the first that `last` accepts.
async fn read_until(socket: &mut Socket, last: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen: Vec<Value> = Vec::new();
    let reading = async {
        while !seen.last().is_some_and(&last) {
            let message = socket.next().await.expect("the stream goes on").unwrap();
            if let Message::Text(text) = message {
                seen.push(serde_json::from_str(&text).unwrap());
            }
        }
    };
    let done = tokio::time::timeout(Duration::from_secs(10), reading).await;
    assert!(done.is_ok(), "the awaited message never came: {seen:#?}");
    seen
}

async fn get(addr: SocketAddr, path: &str) -> (u16, String, String) {
    exchange(addr, "GET", path, &format!("Host: {addr}\r\n"), None).await
}

/// Waits until the agent `id` of `GET /api/agents` is in `phase`, and returns it.
async fn agent_in(addr: SocketAddr, id: &str, phase: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (_, body) = http(addr, "GET", "/api/agents", None).await;
        let agents = body["agents"].as_array().unwrap();
        if let Some(agent) = agents.iter().find(|a| a["id"] == id && a["phase"] == phase) {
            return agent.clone();
        }
        assert!(tokio::time::Instant::now() < deadline, "{id} never was {phase}: {body}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_built_in_web_app_is_served_with_its_headers() {
    let world = World::new("web-built-in", Delivery::Local);
    let daemon = world.start().await;

    let (status, head, body) = get(daemon.addr, "/").await;
    assert_eq!(status, 200);
    assert_eq!(body, include_str!("../web/index.html"));
    assert!(head.contains("content-type: text/html; charset=utf-8"), "{head}");
    assert!(head.contains("cache-control: no-cache"), "{head}");
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
    let policy = "content-security-policy: default-src 'self'; connect-src 'self' \
                  ws://127.0.0.1:* ws://localhost:*; img-src 'self' data:; \
                  object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
    assert!(head.contains(policy), "{head}");

    let (status, head, body) = get(daemon.addr, "/assets/app.js").await;
    assert_eq!((status, body.as_str()), (200, include_str!("../web/app.js")));
    assert!(head.contains("content-type: text/javascript"), "{head}");
    assert!(head.contains("cache-control: no-cache") && head.contains("nosniff"), "{head}");
    assert!(!head.contains("content-security-policy"), "{head}");

    for path in ["/assets/nothing.js", "/assets/..%2FCargo.toml", "/assets/a/b", "/assets/"] {
        let (status, body) = http(daemon.addr, "GET", path, None).await;
        assert_eq!(status, 404, "{path}: {body}");
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_directory_is_read_on_each_request_and_cannot_be_left() {
    let world = World::new("web-dir", Delivery::Local);
    let dir = world.root.join("app");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(world.root.join("secret.txt"), "outside").unwrap();
    std::fs::write(dir.join(".hidden"), "hidden").unwrap();
    std::fs::write(dir.join("index.html"), "first").unwrap();
    let daemon = world.start_with_web(Some(dir.clone())).await;

    assert_eq!(get(daemon.addr, "/").await.2, "first");
    std::fs::write(dir.join("index.html"), "second").unwrap();
    assert_eq!(get(daemon.addr, "/").await.2, "second", "no restart is needed");
    std::fs::write(dir.join("data.bin"), "bytes").unwrap();
    let (status, head, _) = get(daemon.addr, "/assets/data.bin").await;
    assert!(status == 200 && head.contains("application/octet-stream"), "{status} {head}");

    // A link is not followed out of the directory, and a directory is no file.
    std::os::unix::fs::symlink(world.root.join("secret.txt"), dir.join("link.txt")).unwrap();
    std::fs::create_dir(dir.join("folder")).unwrap();
    let outside = ["..%2Fsecret.txt", "%2E%2E%2Fsecret.txt", ".hidden", "..", "link.txt"];
    for name in outside.into_iter().chain(["folder", "app.js"]) {
        let (status, _, body) = get(daemon.addr, &format!("/assets/{name}")).await;
        assert_eq!(status, 404, "{name}: {body}");
        assert!(!body.contains("outside") && !body.contains("hidden\""), "{name}: {body}");
    }
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_is_logged_streamed_and_its_commit_shown_as_a_diff() {
    let world = World::new("web-log", Delivery::Local);
    let daemon = world.start().await;
    let mut socket = connect(daemon.addr).await;
    read_until(&mut socket, |m| m["type"] == "hello").await;
    // Sent to every new client, so that one reconnecting drops a finished turn's draft.
    read_until(&mut socket, |m| m["type"] == "stream" && m["parts"] == json!([])).await;
    let item = world.queue("Add a file", &commit_brief("new.txt"), |_| {});

    let seen = read_until(&mut socket, |m| m["entry"]["text"] == "the agent finished").await;
    let live: Vec<&Value> =
        seen.iter().filter(|m| m["type"] == "log").map(|m| &m["entry"]).collect();
    let (status, body) = http(daemon.addr, "GET", "/api/items/1/log", None).await;
    assert_eq!(status, 200, "{body}");
    let rows = body["log"].as_array().unwrap();
    assert_eq!(live, rows.iter().collect::<Vec<_>>(), "the stream sends the stored rows");
    let shown: Vec<(&str, &str)> =
        rows.iter().map(|r| (r["kind"].as_str().unwrap(), r["text"].as_str().unwrap())).collect();
    let expected = [
        ("note", "run 1 started"),
        ("tool", "Bash: command 1"),
        ("text", "added new.txt"),
        ("note", "the agent finished"),
    ];
    assert_eq!(shown, expected);
    let path = format!("/api/items/1/log?after={}&limit=2", rows[0]["id"]);
    let (_, page) = http(daemon.addr, "GET", &path, None).await;
    assert_eq!(page["log"].as_array().unwrap()[..], rows[1..3]);
    let (_, latest) = http(daemon.addr, "GET", "/api/items/1/log?limit=1", None).await;
    assert_eq!(latest["log"].as_array().unwrap()[..], rows[3..]);
    // `after=0` is the start of the log, not its end: a reader that had nothing catches up.
    let (_, first) = http(daemon.addr, "GET", "/api/items/1/log?after=0&limit=1", None).await;
    assert_eq!(first["log"].as_array().unwrap()[..], rows[..1]);
    assert_eq!(http(daemon.addr, "GET", "/api/items/9/log", None).await.0, 404);
    assert_eq!(http(daemon.addr, "GET", "/api/items/9/diff", None).await.0, 404);

    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    let worktree = done.worktree.clone().unwrap();
    wait_for("the worktree's removal", || (!Path::new(&worktree).exists()).then_some(())).await;
    let (_, diff) = http(daemon.addr, "GET", "/api/items/1/diff", None).await;
    assert_eq!(diff["from"].as_str(), done.start_sha.as_deref());
    assert_eq!(diff["to"].as_str(), done.commit_sha.as_deref());
    assert_eq!(diff["truncated"], false);
    let text = diff["diff"].as_str().unwrap();
    assert!(text.contains("+++ b/new.txt") && text.ends_with("+content\n"), "{text}");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_item_shows_its_phase_and_uncommitted_change() {
    let world = World::new("web-running", Delivery::Local);
    let daemon = world.start().await;
    let (_, waiting) = http(daemon.addr, "GET", "/api/agents", None).await;
    let orchestrator = &waiting["agents"][0];
    assert_eq!(
        (&orchestrator["phase"], &orchestrator["quiet_secs"], &orchestrator["repo"]),
        (&json!("idle"), &json!(0), &Value::Null)
    );

    world.queue("Quiet", "SLEEP: 30", |_| {});
    let quiet = agent_in(daemon.addr, "item-1", "starting").await;
    assert_eq!(quiet["repo"], "demo");
    assert!(quiet["quiet_secs"].as_i64().unwrap() >= 0);
    // The opening note follows the worktree: only then is there a start to diff from.
    let store = world.store();
    wait_for("the run's opening note", || store.item_log(1, None, 1).unwrap().pop()).await;
    let (_, unchanged) = http(daemon.addr, "GET", "/api/items/1/diff", None).await;
    assert_eq!((&unchanged["diff"], &unchanged["to"]), (&json!(""), &json!("worktree")));

    let work = "RUN: printf 'more\\n\\n' >> README.md && printf 'fresh\\n' > new.txt\nSLEEP: 30";
    world.queue("Busy", work, |_| {});
    agent_in(daemon.addr, "item-2", "tool").await;
    let change = async {
        loop {
            let (_, diff) = http(daemon.addr, "GET", "/api/items/2/diff", None).await;
            if diff["diff"].as_str().unwrap().contains("new.txt") {
                return diff;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let diff = tokio::time::timeout(Duration::from_secs(10), change).await.expect("a change");
    assert_eq!((&diff["to"], &diff["truncated"]), (&json!("worktree"), &json!(false)));
    // The edit of a tracked file, then the file the agent created and never added.
    let text = diff["diff"].as_str().unwrap();
    assert!(text.contains("+more\n+\ndiff --git a/new.txt b/new.txt\nnew file"), "{diff}");
    assert!(text.ends_with("+++ b/new.txt\n@@ -0,0 +1 @@\n+fresh\n"), "{diff}");

    // New files that cannot be shown are left out, and the diff says it is not whole.
    let worktree = PathBuf::from(store.item(2).unwrap().worktree.unwrap());
    let outside = world.root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("null"), "TOPSECRET").unwrap();
    std::os::unix::fs::symlink(&outside, worktree.join("leak")).unwrap();
    std::fs::write(worktree.join(OsStr::from_bytes(b"caf\xe9.txt")), "latin").unwrap();
    std::fs::write(worktree.join("-"), "dash\n").unwrap();
    let (_, odd) = http(daemon.addr, "GET", "/api/items/2/diff", None).await;
    let text = odd["diff"].as_str().unwrap();
    assert_eq!(odd["truncated"], true, "{odd}");
    assert!(text.contains("+++ b/-\n@@ -0,0 +1 @@\n+dash\n"), "{odd}");
    assert!(text.contains("+fresh\n") && !text.contains("TOPSECRET"), "{odd}");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orchestrator_turn_is_streamed_while_it_runs() {
    let world = World::new("web-stream", Delivery::Local);
    let daemon = world.start().await;
    let mut socket = connect(daemon.addr).await;
    let body = json!({ "text": "RUN: sleep 2" });
    assert_eq!(http(daemon.addr, "POST", "/api/chat", Some(body)).await.0, 200);

    let part = json!([{ "kind": "tool", "text": "Bash: command 1" }]);
    read_until(&mut socket, |m| m["type"] == "stream" && m["parts"] == part).await;
    let busy = agent_in(daemon.addr, "orchestrator", "tool").await;
    assert_eq!(busy["state"], "working");

    let mut late = connect(daemon.addr).await;
    let greeting = read_until(&mut late, |m| m["type"] == "stream").await;
    let kinds: Vec<&str> = greeting.iter().filter_map(|m| m["type"].as_str()).collect();
    assert_eq!(kinds, ["hello", "agents", "stream"]);
    assert_eq!(greeting[2]["parts"], part);

    read_until(&mut socket, |m| m["type"] == "stream" && m["parts"] == json!([])).await;
    agent_in(daemon.addr, "orchestrator", "idle").await;
    daemon.stop().await.unwrap();
}

#[test]
fn no_link_leads_the_read_of_a_new_file_out_of_its_root() {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("new_file_links");
    if scratch.exists() {
        std::fs::remove_dir_all(&scratch).unwrap();
    }
    let (root, outside) = (scratch.join("root"), scratch.join("outside"));
    std::fs::create_dir_all(root.join("dir")).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret"), "TOPSECRET\n").unwrap();
    std::fs::write(root.join("dir/inside"), "inside\n").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("way-out")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), root.join("dir/link")).unwrap();

    let inside = new_file(&root, "dir/inside", 4096).unwrap();
    assert!(!inside.cut && inside.patch.ends_with(b"@@ -0,0 +1 @@\n+inside\n"));
    let refused =
        ["way-out/secret", "dir/link", "../outside/secret", "dir", "gone", "/etc/hostname", ""];
    for name in refused {
        assert!(new_file(&root, name, 4096).is_err(), "{name} must not be read");
    }
    assert!(new_file(&root, "dir/in\nside", 4096).is_err());
    let small = new_file(&root, "dir/inside", 16).unwrap();
    assert!(small.cut && small.patch == b"diff --git a/dir");
}
