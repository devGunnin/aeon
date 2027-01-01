//! Exercise the independent executable and its public surface without a provider,
//! microphone, model files or an Aeon installation.
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use axum::{
    Json, Router,
    routing::{get, post},
};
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn agents_cannot_reach_talk_even_with_the_pairing_key() {
    use std::os::unix::fs::PermissionsExt;

    let home = Home(std::env::temp_dir().join(format!("talk-callers-{}", std::process::id())));
    let aeon_home = home.0.join("aeon");
    std::fs::create_dir_all(&aeon_home).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let proxy_port = proxy_addr.port().to_string();
    let host = format!("aeon.example.ts.net:{proxy_port}");
    let remote = &format!("https://{host}");
    let routes = json!({
        "TCP":{(&proxy_port):{"HTTPS":true}},
        "Web":{(&host):{"Handlers":{"/":{"Proxy":format!("http://{addr}")}}}}
    });
    let tailscale = home.0.join("tailscale");
    std::fs::write(&tailscale, format!("#!/bin/sh\nprintf '%s' '{routes}'\n")).unwrap();
    std::fs::set_permissions(&tailscale, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aeon-talk"))
        .env_clear()
        .env("HOME", &home.0)
        .env("PATH", &home.0)
        .env("AEON_TALK_AEON_HOME", &aeon_home)
        .env("AEON_TALK_REMOTE_ASSETS", "https://aeon.example.ts.net:8445")
        .args(["--port", &addr.port().to_string(), "--aeon-port", "1", "--tailscale", "--home"])
        .arg(&home.0)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let line = lines.next_line().await.unwrap().unwrap();
    let (local, secret) = line.split_whitespace().last().unwrap().split_once("/#").unwrap();
    assert_eq!(
        lines.next_line().await.unwrap().unwrap().split_whitespace().last().unwrap(),
        format!("{remote}/#{secret}")
    );
    let client = Client::builder().no_proxy().build().unwrap();
    let api = |origin: &str| {
        client
            .post(format!("{local}/api/dialogues"))
            .header("Host", origin.split_once("://").unwrap().1)
            .header("Origin", origin)
            .header("x-talk", secret)
            .json(&json!({"list":""}))
    };
    let policy =
        |r: &reqwest::Response| r.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(policy(&api(local).send().await.unwrap()).contains("frame-src 'none';"));
    let phone = api(remote).header("x-forwarded-for", "100.64.0.2").send().await.unwrap();
    assert!(policy(&phone).contains("frame-src https://aeon.example.ts.net:8445;"));
    assert_eq!(api(local).send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        api(remote).header("x-forwarded-for", "100.64.0.2").send().await.unwrap().status(),
        StatusCode::OK
    );
    for denied in [
        api(remote),
        api(remote).header("x-forwarded-for", "::1"),
        api(remote).header("x-forwarded-for", "invalid"),
        api(remote).header("x-forwarded-for", "100.64.0.2, 100.64.0.3"),
        // Serve keeps the Host its client wrote, so a worker can name the loopback one.
        api(local).header("x-forwarded-for", "127.0.0.1"),
    ] {
        let response = denied.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(response.text().await.unwrap().contains("aeon` command"));
    }
    let _desktop = tokio::net::TcpStream::connect(proxy_addr).await.unwrap();
    let _desktop_peer = proxy.accept().await.unwrap();
    let desktop = || api(remote).header("x-forwarded-for", "127.0.0.1");
    assert_eq!(desktop().send().await.unwrap().status(), StatusCode::OK);
    let mut held = Command::new("bash")
        .args(["-c", "exec 3<>/dev/tcp/127.0.0.1/$1; echo ready; read", "bash", &proxy_port])
        .env("AEON_AGENT", "worker")
        .env("AEON_HOME", &aeon_home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut ready = BufReader::new(held.stdout.take().unwrap()).lines();
    assert_eq!(ready.next_line().await.unwrap().as_deref(), Some("ready"));
    let _agent_peer = proxy.accept().await.unwrap();
    let denied = desktop().send().await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(denied.text().await.unwrap().contains("http://127.0.0.1:1/"));
    assert_eq!(api(local).send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        api(remote).header("x-forwarded-for", "100.64.0.2").send().await.unwrap().status(),
        StatusCode::OK
    );
    drop(held.stdin.take());
    held.wait().await.unwrap();
    assert_eq!(desktop().send().await.unwrap().status(), StatusCode::OK);
    // Keep the marker on the parent only, as with a browser launched by an agent.
    for origin in [local, remote] {
        let host = origin.split_once("://").unwrap().1;
        for (method, path, body) in [("GET", "/", ""), ("POST", "/api/dialogues", "\"new\"")] {
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Talk: {secret}\r\nX-Forwarded-For: 100.64.0.2\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let script = format!(
                "exec 3<>/dev/tcp/{}/{}\nprintf '%s' '{request}' >&3\ncat <&3",
                addr.ip(),
                addr.port()
            );
            let output = Command::new("bash")
                .args([
                    "-c",
                    "env -u AEON_AGENT -u AEON_HOME bash -c \"$1\"; true",
                    "bash",
                    &script,
                ])
                .env("AEON_AGENT", "worker")
                .env("AEON_HOME", &aeon_home)
                .output()
                .await
                .unwrap();
            let response = String::from_utf8(output.stdout).unwrap();
            assert!(
                response.starts_with("HTTP/1.1 403") && response.contains("aeon` command"),
                "{response}"
            );
        }
    }
    let library: Value = api(local).send().await.unwrap().json().await.unwrap();
    assert_eq!(library, json!({"dialogues":[]}));
    child.kill().await.unwrap();
}

#[tokio::test]
async fn private_link_saved_preferences_and_no_voice_side_effects() {
    let (sent, mut messages) = tokio::sync::mpsc::unbounded_channel();
    let questions = sent.clone();
    let release = Arc::new(tokio::sync::Notify::new());
    let delayed = release.clone();
    let ordinary = json!({"id":44,"title":"Reminder","kind":"direction","state":"open",
        "revision":7,"question":"When?","options":[{"effect":"answer","label":"Morning","detail":"9 am"}],
        "item_id":2,"canvas":[{"kind":"file","height":230,"scripted":true,
            "caption":"A drawing","file":{"path":"page.html"}},{"kind":"measure","after":2}]});
    let listed = ordinary.clone();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let usages = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let checks = usages.clone();
    let aeon=Router::new()
        .route("/api/usage",get(async move || {
            checks.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
            Json(json!({"providers":[]}))
        }))
        .route("/api/assets",get(async move |axum::extract::OriginalUri(uri):axum::extract::OriginalUri| {
            assert_eq!(uri.query(),Some("item=2"));
            Json(json!({"origin":format!("http://127.0.0.1:{port}"), "shelves":[{"item_id":2,"assets":[
                {"path":"sample.png","kind":"image","src":"2/sample.png?v=1"},
                {"path":"page.html","kind":"html","src":"2/page.html?v=1"},
                {"path":"busy.html","kind":"html","src":"2/busy.html?v=2","writing":true}
            ]}]}))
        }))
        .route("/2/sample.png",get(async || ([("content-type","image/png")],"test image")))
        .route("/api/status",get(async ||Json(json!({"last_event_id":18,"items":{"running":0,"queued":0}}))))
        .route("/api/items",get(async |axum::extract::OriginalUri(uri):axum::extract::OriginalUri| {
            assert_eq!(uri.query(),Some("recent=50"));
            Json(json!({"items":[]}))
        }))
        .route("/api/agents",get(async ||Json(json!({"agents":[]}))))
        .route("/api/chat",get(async ||Json(json!({"messages":[]}))))
        .route("/api/directives",get(async ||Json(json!({"directives":[]}))))
        .route("/api/events",get(async ||Json(json!({"events":[{"id":19,"kind":"chat","data":{"role":"orchestrator","id":29,"text":"Checking."}}]}))))
        .route("/api/cards",get(async move || Json(json!({"cards":[listed]}))))
        .route("/api/cards/44",get(async move || Json(json!({"card":ordinary}))))
        .route("/api/talk/handoff", post(async move |Json(body): Json<Value>| {
            sent.send(body).unwrap();
            delayed.notified().await;
            Json(json!({"message":{"id":27}}))
        }))
        .route("/api/cards/8/messages", post(async move |Json(body): Json<Value>| {
            questions.send(body).unwrap();
            Json(json!({"message":{"id":28}}))
        }))
        .route("/api/cards/9/messages", post(async || {
            (StatusCode::BAD_REQUEST, Json(json!({"error":"Card has closed"})))
        }))
        .route("/api/cards/4",get(async ||Json(json!({"card":{
            "kind":"profile","grants":"Merge without asking: yes"
        }}))))
        .route("/api/engines",get(async ||Json(json!({"engines":[{
            "id":"claude-code", "state":"ready", "models":["claude-haiku-test","claude-sonnet-5-6","claude-sonnet-5-5"], "efforts":["low","medium"]
        }]}))))
        .route("/api/cards/42",get(async ||Json(json!({"card":{
            "kind":"merge","state":"open","id":42,"revision":3,"repo":"garden","item_id":76,
            "question":"Ship the irrigation fix?", "pr_url":"https://example.invalid/garden/pull/128",
            "lands":{"into":"main"},"withheld":"The branch moved.",
            "canvas":[{"kind":"text","text":"> **Water less on wet days.**"}],
            "options":[{"label":"Not yet","detail":"nothing is merged","effect":"answer"}]
        }}))))
        .route("/api/cards/3",get(async ||Json(json!({"card":{
            "kind":"merge", "id":3,"repo":"garden","item_id":2,"lands":{"into":"main"},
            "commit_sha":"a8e42c819fd33a7b6c1e02d4a9f7eb528e104c65",
            "question":"Merge the irrigation fix?"
        }}))))
        .route("/api/profile/document",get(async ||Json(json!({"text":"Blue"}))));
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
    let launch = |drawings: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aeon-talk"));
        command
            .env_clear()
            .env("HOME", &home.0)
            .env("PATH", &home.0)
            .args(["--port", "0", "--aeon-port", &port.to_string(), "--home"])
            .arg(&home.0)
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if drawings {
            command.env("AEON_TALK_ASSETS", "http://127.0.0.1:17420");
        }
        command.spawn().unwrap()
    };
    let mut child = launch(true);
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
    let glance = send("glance", json!({})).await;
    assert_eq!(glance["waiting"], 1);
    assert_eq!(glance["view"]["sections"][1]["rows"][0]["card"], 44);
    assert_eq!(usages.load(std::sync::atomic::Ordering::Relaxed), 0);
    let preview = async |path: &str, src: &str| {
        private("preview").json(&json!({"item":2,"path":path,"src":src})).send().await.unwrap()
    };
    let pages = send("pages", json!(2)).await;
    assert_eq!(
        pages,
        json!({"origin":"http://127.0.0.1:17420",
        "pages":[{"path":"page.html","src":"2/page.html?v=1"}]})
    );
    let page = client.get(origin).send().await.unwrap();
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("frame-src http://127.0.0.1:17420;"), "{policy}");
    let picture = preview("sample.png", "2/sample.png?v=1").await;
    assert_eq!(picture.headers()["content-type"], "image/png");
    assert_eq!(picture.text().await.unwrap(), "test image");
    assert_eq!(preview("sample.png", "2/sample.png?v=0").await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(preview("page.html", "2/page.html?v=1").await.status(), StatusCode::BAD_REQUEST);
    let cursor = send("updates", json!({})).await;
    let news = send("updates", cursor).await;
    assert_eq!(news["after"], 19);
    assert_eq!(news["updates"][0], json!(["Latest reply", "Checking.", 29]));
    let settings = send("settings", json!({})).await;
    assert_eq!(settings["quick"], json!(["claude-haiku-test", "low"]));
    assert_eq!(settings["drawings"], true);
    let mut config = settings["config"].clone();
    assert_eq!(config["model"], "claude-sonnet-5-6");
    assert_eq!(config["effort"], "low");
    config["effort"] = "medium".into();
    config["prompt"] = "Speak softly.".into();
    send("configure", config.clone()).await;
    assert_eq!(send("settings", json!({})).await["config"], config);
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(home.0.join("settings.json")).unwrap())
            .unwrap(),
        config
    );
    config["model"] = "claude-haiku-test".into();
    config["effort"] = "low".into();
    send("configure", config.clone()).await;
    assert_eq!(send("settings", json!({})).await["config"], config);
    let dialogue = send("dialogues", json!("new")).await["id"].clone();
    let first = send("session", json!({})).await["lease"].clone();
    let tool = async |action: Value| {
        send("tool", json!({"action":action,"dialogue":dialogue,"lease":first})).await
    };
    // A browser replay identifies the same ordinary PCM, never a new turn.
    let upload =
        |pcm: Vec<u8>| private(&format!("hear?dialogue={dialogue}&segment=1")).body(pcm).send();
    let (a, b) = tokio::join!(upload(vec![0; 3200]), upload(vec![0; 3200]));
    for response in [a, b] {
        assert_eq!(response.unwrap().json::<Value>().await.unwrap(), json!({"text":""}));
    }
    assert_eq!(upload(vec![1; 3200]).await.unwrap().status(), StatusCode::BAD_REQUEST);
    // Seed a recognizer transcript without starting either speech worker.
    let words = "Hey, could you ask the orchestrator when the seeds arrive?";
    let db = rusqlite::Connection::open(home.0.join("memory.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO turns(dialogue,role,text) VALUES(?1,'captain',?2)",
        (dialogue.as_i64().unwrap(), words),
    )
    .unwrap();
    let turn = db.last_insert_rowid();
    let missing =
        tool(json!({"tool":"send","turns":[turn+1],"agreed":"Seed delivery date?"})).await;
    assert_eq!(missing["ok"], false);
    assert!(missing["observation"]["error"].is_string());
    assert!(messages.try_recv().is_err());
    let request = json!({"dialogue":dialogue,"request_id":"send-1",
        "action":{"tool":"send","turns":[turn],"agreed":"Seed delivery date?"}});
    let pending = send("tool", request.clone());
    tokio::pin!(pending);
    tokio::select! {
        message = messages.recv() => assert_eq!(message.unwrap(),
            json!({"words":[words],"agreed":"Seed delivery date?"})),
        _ = &mut pending => panic!("receipt returned before Aeon answered"),
    }
    // An interrupted turn must see the attempt even before the HTTP receipt arrives.
    let history = send("dialogues", json!({"open":dialogue})).await;
    assert_eq!(history["turns"].as_array().unwrap().len(), 2);
    assert_eq!(history["turns"][1]["role"], "activity");
    assert_eq!(history["turns"][1]["text"], "send · Seed delivery date? · Attempt started");
    // Replay while the first request is still awaiting Aeon's receipt.
    let replay = send("tool", request.clone());
    tokio::pin!(replay);
    tokio::select! {
        _ = messages.recv() => panic!("replay dispatched a second message"),
        _ = &mut replay => panic!("replay returned before Aeon answered"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {},
    }
    release.notify_one();
    let sent = pending.await;
    assert_eq!(sent["say"], "Queued for the orchestrator as message 27.");
    assert_eq!(sent["message"], 27);
    assert_eq!(replay.await, sent);
    // A connection dropped after delivery can replay even after the first call finished.
    assert_eq!(send("tool", request).await, sent);
    let mut question = json!({"dialogue":dialogue,"request_id":"ask-1",
        "action":{"tool":"ask","id":8,"question":"Do the pots fit?"}});
    let ask = send("tool", question.clone()).await;
    assert_eq!(send("tool", question.clone()).await, ask);
    assert_eq!(messages.try_recv().unwrap(), json!({"text":"Question via Talk: Do the pots fit?"}));
    assert_eq!(ask["say"], "Asked the agent on card 8.");
    for reply in [sent, ask] {
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["say"], reply["receipt"]);
        assert!(reply.get("review").is_none());
    }
    assert!(messages.try_recv().is_err());
    let history = send("dialogues", json!({"open":dialogue})).await;
    assert_eq!(history["turns"][1]["role"], "activity");
    // Another request may come before the receipt, so each receipt names its message.
    assert_eq!(
        history["turns"][2]["text"],
        "send · Seed delivery date? · Queued for the orchestrator as message 27."
    );
    assert_eq!(history["turns"][3]["text"], "ask · Do the pots fit? · Attempt started");
    assert_eq!(history["turns"][4]["text"], "ask · Do the pots fit? · Asked the agent on card 8.");
    assert_eq!(history["turns"].as_array().unwrap().len(), 5);
    // A new request ID is a new deliberate question, even with identical wording.
    question["request_id"] = "ask-2".into();
    assert_eq!(
        send("tool", question).await,
        json!({"say":"Asked the agent on card 8.","receipt":"Asked the agent on card 8.","ok":true})
    );
    assert_eq!(messages.try_recv().unwrap(), json!({"text":"Question via Talk: Do the pots fit?"}));
    assert!(messages.try_recv().is_err());
    // A failed write ends the turn too. Never put it back into the model's tool loop.
    let failure = json!({"dialogue":dialogue,"request_id":"ask-3",
        "action":{"tool":"ask","id":9,"question":"When?"}});
    let failed = send("tool", failure.clone()).await;
    assert_eq!(send("tool", failure).await, failed);
    assert_eq!(failed["ok"], false);
    assert!(failed["say"].as_str().unwrap().contains("Card has closed"));
    assert!(failed.get("observation").is_none());
    let history = send("dialogues", json!({"open":dialogue})).await;
    assert_eq!(history["turns"].as_array().unwrap().len(), 9);

    let grant = tool(json!({"tool":"answer","id":4,"label":"Approve"})).await;
    assert_eq!(grant["link"], "inbox/4");
    assert!(grant.get("review").is_none());
    let merge = tool(json!({"tool":"answer","id":3,"label":"Merge"})).await;
    assert_eq!(merge["link"], "inbox/3");
    assert!(merge.get("review").is_none());
    assert_eq!(
        merge["say"],
        "Card 3 is a merge for garden, item 2, into main. Open Inbox and tap your choice."
    );
    let card = tool(json!({"tool":"card","id":3})).await;
    let data: Value = serde_json::from_str(card["observation"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["card"]["commit_sha"], "a8e42c819fd33a7b6c1e02d4a9f7eb528e104c65");
    assert!(messages.try_recv().is_err());
    let read = tool(json!({"tool":"card","id":42,"aloud":true})).await;
    let whole = tool(json!({"tool":"card","id":42,"aloud":true,"summary":true})).await;
    assert!(whole["say"].as_str().unwrap().contains("Water less on wet days. The branch moved."));
    assert_eq!(read["revision"], 3);
    assert_eq!(read["card"]["notice"], "The branch moved.");
    assert_eq!(read["card"]["id"], 42);
    let spoken = read["say"].as_str().unwrap();
    for detail in [
        "Card 42",
        "PR 128",
        "Item 76",
        "branch moved",
        "Option 1, Not yet",
        "revokes unused permission",
        "Skip",
    ] {
        assert!(spoken.contains(detail), "{spoken}");
    }
    assert!(read.get("review").is_none());
    let changed = tool(json!({"tool":"answer","id":42,"label":"Not yet","revision":2})).await;
    assert!(changed["say"].as_str().unwrap().contains(spoken));
    assert!(changed.get("review").is_none());
    let unavailable = tool(json!({"tool":"answer","id":42,"label":"Merge"})).await;
    assert!(unavailable["say"].as_str().unwrap().contains("read card 42"));
    assert!(unavailable.get("review").is_none());
    let decline = tool(json!({"tool":"answer","id":42,"label":"Not yet","revision":3})).await;
    assert!(decline["review"].is_string());
    assert!(decline["say"].as_str().unwrap().contains("Say approve to confirm."));
    assert_eq!(read["view"]["tool"], "card");
    assert_eq!(read["view"]["revision"], 3);
    assert_eq!(read["view"]["link"], "inbox/42");
    assert_eq!(read["view"]["id"], 42);
    assert_eq!(read["view"]["sections"][1]["text"], "Water less on wet days.");
    let draft = tool(json!({"tool":"edit_profile","old":"Blue","new":"Red"})).await;
    assert!(draft["say"].as_str().unwrap().contains("Replace. Blue\nWith. Red"));
    assert!(draft["review"].is_string() && draft.get("ticket").is_none());
    let draft = tool(json!({"tool":"directive","text":"No Friday releases."})).await;
    assert!(draft["say"].as_str().unwrap().contains("No Friday releases."));
    assert_eq!(draft["ordinary"], false);
    assert!(draft["review"].is_string() && draft.get("ticket").is_none());
    let typed = send("type", json!({"dialogue":dialogue,"text":"approve"})).await;
    assert_eq!(typed["text"], "approve");
    assert!(typed.get("ticket").is_none());
    // A stop names the turns it knows. A replayed save keeps the same, stopped turn.
    let body = json!({"dialogue":dialogue,"segment":"typed","text":"Cancelled question"});
    let (saved, retry) = tokio::join!(send("type", body.clone()), send("type", body.clone()));
    assert_eq!(saved, retry);
    // A lost stop leaves an unanswered save. A different request cannot quote it.
    let refused = tool(json!({"tool":"send","turns":[saved["id"]],"agreed":"No"})).await;
    assert_eq!(refused["ok"], false);
    send("dialogues", json!({"cancel":{"dialogue":dialogue,"turns":[saved["id"]]}})).await;
    assert_eq!(send("type", body).await, saved);
    let refused = tool(json!({"tool":"send","turns":[saved["id"]],"agreed":"No"})).await;
    assert_eq!(refused["ok"], false);
    assert!(refused["receipt"].as_str().unwrap().contains("Captain excerpt unavailable"));
    // Words stay out of later questions until the call that answers them names them.
    let other = send("dialogues", json!("new")).await["id"].clone();
    let zircon = send("type", json!({"dialogue":other,"text":"Read the zircon card"})).await;
    let read = json!({"tool":"card","id":42,"aloud":true});
    for (parts, matches) in [(json!([]), "0 matches"), (json!([zircon["id"]]), "1 matches")] {
        send("tool", json!({"dialogue":other,"action":read,"parts":parts})).await;
        let recalled = tool(json!({"tool":"recall","query":"zircon"})).await;
        assert!(recalled["receipt"].as_str().unwrap().starts_with(matches), "{recalled}");
    }
    assert!(messages.try_recv().is_err());
    let cards = send("inbox", json!({})).await;
    assert_eq!(cards["cards"][0]["options"][0]["detail"], "9 am");
    assert!(cards["cards"][0].get("canvas").is_none());
    let drawing = json!({"page":{"item":2,"height":230,"path":"page.html"},"title":"A drawing"});
    assert_eq!(cards["cards"][0]["evidence"][0], drawing);
    let read = tool(json!({"tool":"card","id":44,"aloud":true})).await;
    assert_eq!(read["card"]["evidence"][0], drawing);
    assert_eq!(read["view"]["sections"][1], drawing);
    assert_eq!(read["card"]["evidence"][1]["measure"]["after"], 2);
    let lease = send("session", json!({})).await["lease"].clone();
    let select = |id, revision, label: &str| {
        json!({
            "dialogue":dialogue,"lease":lease,"id":id,"revision":revision,"label":label
        })
    };
    for invalid in [select(42, 3, "Not yet"), select(44, 6, "Morning"), select(44, 7, "Evening")] {
        assert_eq!(
            private("select").json(&invalid).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    let tap = send("select", select(44, 7, "Morning")).await;
    let voice = send(
        "tool",
        json!({"dialogue":dialogue,"lease":lease,
        "action":{"tool":"answer","id":44,"revision":7,"label":"Morning"}}),
    )
    .await;
    assert_eq!(tap["say"], voice["say"]);
    assert_eq!(tap["answer"], voice["answer"]);
    assert_eq!(
        tap["answer"],
        json!({"id":44,"question":"When?","index":0,"label":"Morning","detail":"9 am"})
    );
    // Typed-only requests cannot create or replace the voice review. An old
    // page learns about takeover on the next poll or upload, whichever is first.
    let other = send("type", json!({"dialogue":dialogue,"text":"Add a directive."})).await;
    assert!(other["id"].is_number());
    let quiet = send(
        "tool",
        json!({"dialogue":dialogue,"action":{"tool":"directive","text":"No releases."}}),
    )
    .await;
    assert!(quiet.get("review").is_none());
    assert!(quiet["say"].as_str().unwrap().contains("Nothing changed"));
    for path in ["updates", "hear?dialogue=1", "think", "tool"] {
        let response = private(path)
            .header("x-talk-session", first.as_str().unwrap())
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(response.text().await.unwrap().contains("Tap the mic"));
    }
    assert_eq!(tap["ordinary"], true);
    assert!(tap["review"].is_string() && tap.get("ticket").is_none());
    assert_eq!(decline["ordinary"], false);
    let blocked = private("prepare").json(&json!({})).send().await.unwrap();
    assert_eq!(blocked.status(), StatusCode::BAD_REQUEST);
    assert!(blocked.text().await.unwrap().contains("paid extra usage"));
    assert!(!home.0.join("talk").exists());
    child.kill().await.unwrap();

    // A fresh process without the launcher must honor the saved preferences too.
    let mut child = launch(false);
    let line =
        BufReader::new(child.stderr.take().unwrap()).lines().next_line().await.unwrap().unwrap();
    let (origin, secret) = line.split_whitespace().last().unwrap().split_once("/#").unwrap();
    let reopened: Value = client
        .post(format!("{origin}/api/settings"))
        .header("Origin", origin)
        .header("x-talk", secret)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reopened["config"], config);
    assert_eq!(reopened["drawings"], false);
    assert_eq!(reopened["aeon"], format!("http://127.0.0.1:{port}"));
    child.kill().await.unwrap();
}
