//! End to end: what the web app is served and shown: its files, item logs, diffs, the
//! agents' phases and the orchestrator's stream.

mod common;

use std::ffi::OsStr;
use std::net::SocketAddr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use aeon::model::{Delivery, ItemState};
use aeon::new_file::{DiffKind, new_file, open_worktree};
use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message, client::IntoClientRequest};

const PROXY_HOST: &str = "aeon.example.ts.net";
const PROXY_ORIGIN: &str = "https://aeon.example.ts.net";
const EDGE_WAIT: Duration = Duration::from_secs(5);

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

async fn ws_status(addr: SocketAddr, host: &str, origin: &str) -> u16 {
    let url = format!("ws://{addr}/api/ws");
    let mut request = url.into_client_request().unwrap();
    request.headers_mut().insert("Host", host.parse().unwrap());
    request.headers_mut().insert("Origin", origin.parse().unwrap());
    let handshake = timeout(EDGE_WAIT, tokio_tungstenite::connect_async(request)).await.unwrap();
    match handshake {
        Ok((mut socket, response)) => {
            let greeting = read_until(&mut socket, |frame| frame["type"] == "stream").await;
            assert_eq!(greeting[0]["type"], "hello");
            assert_eq!(greeting[1]["type"], "agents");
            timeout(EDGE_WAIT, socket.close(None)).await.unwrap().unwrap();
            response.status().as_u16()
        }
        Err(Error::Http(response)) => response.status().as_u16(),
        Err(err) => panic!("WebSocket handshake with {host} and {origin}: {err}"),
    }
}

async fn assert_edge_status(addr: SocketAddr, host: &str, origin: &str, http_status: u16) {
    let headers = format!("Host: {host}\r\nOrigin: {origin}\r\n");
    for path in ["/", "/api/status"] {
        let response =
            timeout(EDGE_WAIT, exchange(addr, "GET", path, &headers, None)).await.unwrap();
        assert_eq!(response.0, http_status, "{path} with {host} and {origin}: {}", response.2);
    }
    let expected_ws = if http_status == 200 { 101 } else { http_status };
    assert_eq!(
        ws_status(addr, host, origin).await,
        expected_ws,
        "/api/ws with {host} and {origin}"
    );
}

#[tokio::test]
async fn proxy_access_is_opt_in_and_exact_across_routes() {
    let world = World::new("web-proxy", Delivery::Local);
    let daemon = world.start().await;
    assert_edge_status(daemon.addr, PROXY_HOST, PROXY_ORIGIN, 403).await;
    assert_edge_status(daemon.addr, "localhost", PROXY_ORIGIN, 403).await;
    assert_edge_status(daemon.addr, "localhost", "http://localhost:5173", 200).await;
    daemon.stop().await.unwrap();

    let store = world.store();
    for invalid in [
        "https://*.example.ts.net",
        "https://aeon.example.ts.net/",
        "https://user@aeon.example.ts.net",
        "https://aeon.example.ts.net:65536",
    ] {
        assert!(store.set_setting("allow_origin", invalid).is_err(), "{invalid}");
        assert!(store.setting("allow_origin").unwrap().is_empty());
    }
    store.set_setting("allow_origin", PROXY_ORIGIN).unwrap();
    let daemon = world.start().await;
    assert!(daemon.addr.ip().is_loopback());
    assert_edge_status(daemon.addr, "AEON.example.ts.net", "https://AEON.example.ts.net", 200)
        .await;
    assert_edge_status(daemon.addr, "localhost", "http://localhost:5173", 200).await;
    for origin in [
        "https://foreign.example",
        "https://aeon.example.ts.net.foreign.example",
        "http://aeon.example.ts.net",
        "https://aeon.example.ts.net:8443",
    ] {
        assert_edge_status(daemon.addr, PROXY_HOST, origin, 403).await;
    }
    for host in ["aeon.example.ts.net.foreign.example", "aeon.example.ts.net:8443"] {
        assert_edge_status(daemon.addr, host, PROXY_ORIGIN, 403).await;
    }

    let headers = "Host: aeon.example.ts.net\r\n";
    let (status, head, body) =
        timeout(EDGE_WAIT, exchange(daemon.addr, "GET", "/", headers, None)).await.unwrap();
    assert_eq!(status, 200, "navigation without an Origin: {body}");
    assert!(head.contains(" wss://aeon.example.ts.net;"), "{head}");
    let duplicate =
        format!("{headers}Origin: {PROXY_ORIGIN}\r\nOrigin: https://foreign.example\r\n");
    let request = http_with(daemon.addr, "GET", "/api/status", &duplicate, None);
    assert_eq!(timeout(EDGE_WAIT, request).await.unwrap().0, 403);
    daemon.stop().await.unwrap();
}

async fn serve_cli(world: &World, flags: &[&str], env: &str) -> (Child, SocketAddr) {
    serve_binary(&aeon_bin(), world, flags, env).await
}

async fn serve_binary(
    binary: &Path,
    world: &World,
    flags: &[&str],
    env: &str,
) -> (Child, SocketAddr) {
    let mut child = Command::new(binary)
        .arg("--home")
        .arg(&world.home)
        .args(["serve", "--port", "0", "--tau"])
        .arg(&world.tau)
        .args(flags)
        .env("PATH", world.path())
        .env("AEON_ALLOW_ORIGIN", env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut startup = String::new();
    timeout(EDGE_WAIT, stdout.read_line(&mut startup)).await.unwrap().unwrap();
    assert!(startup.starts_with("aeon: serving http://"), "{startup:?}");
    let addr: SocketAddr = startup.split_whitespace().nth(2).unwrap()[7..].parse().unwrap();
    assert!(addr.ip().is_loopback(), "{addr}");
    let mut stderr = BufReader::new(child.stderr.as_mut().unwrap()).lines();
    let asset_addr: SocketAddr = timeout(EDGE_WAIT, async {
        while let Some(line) = stderr.next_line().await.unwrap() {
            if let Some(address) = line.strip_prefix("aeon: serving assets at http://") {
                return address.parse().unwrap();
            }
            eprintln!("{line}");
        }
        panic!("aeon exited before printing its asset listener address");
    })
    .await
    .expect("aeon did not print its asset listener address");
    assert!(asset_addr.ip().is_loopback(), "{asset_addr}");
    assert_ne!(asset_addr.port(), addr.port());
    let result = timeout(EDGE_WAIT, get(asset_addr, "/")).await.unwrap();
    assert_eq!(result.0, 404, "the reported asset listener must serve HTTP");
    (child, addr)
}

/// A different process owns the backend connection in Serve. This stand-in
/// likewise opens a fresh connection and overwrites the client's source header.
#[cfg(target_os = "linux")]
async fn serve_proxy(
    listener: tokio::net::TcpListener,
    backend: SocketAddr,
    source: &'static str,
) -> SocketAddr {
    use axum::{Router, body::Body, extract::Request};
    use hyper_util::rt::TokioIo;

    let addr = listener.local_addr().unwrap();
    let proxy = Router::new().fallback(move |mut request: Request| async move {
        request.headers_mut().insert("x-forwarded-for", source.parse().unwrap());
        let stream = tokio::net::TcpStream::connect(backend).await.unwrap();
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });
        sender.send_request(request).await.unwrap().map(Body::new)
    });
    tokio::spawn(async move { axum::serve(listener, proxy).await.unwrap() });
    addr
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn talk_pairs_only_this_chat_and_reuses_only_its_live_child() {
    use futures_util::SinkExt;

    let world = World::new("web-talk", Delivery::Local);
    world.store().set_setting("asset_origin", "https://aeon.example.ts.net:8445").unwrap();
    let files = world.home.join("assets/orchestrator");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("drawing.html"), "<svg></svg>").unwrap();
    let binary = world.bin.join("aeon");
    std::fs::hard_link(aeon_bin(), &binary).unwrap();
    let routes = world.root.join("serve.json");
    script(&world.bin.join("tailscale"), &format!("#!/bin/sh\ncat '{}'\n", routes.display()));
    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = host_listener.local_addr().unwrap().port().to_string();
    let proxy_host = format!("{PROXY_HOST}:{proxy_port}");
    let proxy_origin = format!("https://{proxy_host}");
    let other_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_host = format!("{PROXY_HOST}:{}", other_listener.local_addr().unwrap().port());
    let other_origin = format!("https://{other_host}");
    let allowed = format!("{proxy_origin},{other_origin}");
    let (mut daemon, addr) = serve_binary(&binary, &world, &[], &allowed).await;
    let pc = format!("Host: {addr}\r\nOrigin: http://{addr}\r\n");
    let phone = format!("Host: {proxy_host}\r\nOrigin: {proxy_origin}\r\n");
    let other = format!("Host: {other_host}\r\nOrigin: {other_origin}\r\n");
    let (_, data) = http(addr, "GET", "/api/assets", None).await;
    let site: SocketAddr = data["origin"].as_str().unwrap()[7..].parse().unwrap();
    let still = "/orchestrator/drawing.html?still=talk";
    assert!(get(site, still).await.1.contains("frame-ancestors 'none'"));
    let path = "/api/talk/open";
    let open = async |headers: &str| exchange(addr, "POST", path, headers, None).await;
    let phone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let phone_proxy = serve_proxy(phone_listener, addr, "100.64.0.2").await;
    let host_proxy = serve_proxy(host_listener, addr, "::ffff:127.0.0.1").await;
    let other_proxy = serve_proxy(other_listener, addr, "127.0.0.1").await;
    let open_phone = async || exchange(phone_proxy, "POST", path, &phone, None).await;
    let open_host = async || exchange(host_proxy, "POST", path, &phone, None).await;
    assert!(open(&pc).await.2.contains("--talk"));
    let program = world.bin.join("aeon-talk");
    let marker = world.root.join("starts");
    let https = world.root.join("https");
    std::fs::write(&https, "8444").unwrap();
    script(
        &program,
        &format!(
            r#"#!/bin/sh
set -eu
echo "$$" >> '{}'
test "$AEON_TALK_REMOTE_ASSETS" = https://aeon.example.ts.net:8445
test "$1 $3 $4 $5" = "--port --aeon-port {} --tailscale"
key=$(printf '%048x' "$$")
for address in "http://127.0.0.1:$2" "https://aeon.example.ts.net:$(cat '{}')"; do
    echo "Private Talk link (keep it to yourself)  $address/#$key" >&2
done
exec sleep 60
"#,
            marker.display(),
            addr.port(),
            https.display()
        ),
    );

    let port = addr.port() + 2;
    let mut status = json!({
        "TCP":{(&proxy_port):{"HTTPS":true},"8444":{"HTTPS":true}},
        "Web":{
            (&proxy_host):{"Handlers":{"/":{"Proxy":format!("http://{addr}")}}},
            "aeon.example.ts.net:8444":{"Handlers":{"/":{"Proxy":format!("http://127.0.0.1:{port}")}}}
        }
    });
    let save = |s: &Value| std::fs::write(&routes, s.to_string()).unwrap();
    assert!(open_phone().await.2.contains("private Tailscale"));
    save(&status);
    for headers in [
        format!("Host: {addr}\r\n"),
        format!("Host: {addr}\r\nOrigin: http://localhost:9999\r\n"),
        "Host: localhost:9999\r\nOrigin: http://localhost:9999\r\n".into(),
        format!("{phone}Tailscale-Funnel-Request: ?1\r\n"),
        phone.clone(),
        format!("{phone}X-Forwarded-For: invalid\r\n"),
        format!("{phone}X-Forwarded-For: 100.64.0.2\r\nX-Forwarded-For: 100.64.0.3\r\n"),
    ] {
        assert_eq!(open(&headers).await.0, 403);
    }
    assert_ne!(get(addr, path).await.0, 200);
    let worker_request = |path: &str, headers: &str, body: &str| {
        format!(
            "exec 3<>/dev/tcp/127.0.0.1/$1\nprintf '%s' 'POST {path} HTTP/1.1\r\n{headers}Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}' >&3\ncat <&3",
            body.len()
        )
    };
    let worker = |headers: &str| worker_request(path, headers, "");
    let direct = as_agent(&world.home, addr.port(), &worker(&pc)).await;
    assert!(direct.starts_with("HTTP/1.1 403") && direct.contains("aeon` command"), "{direct}");
    let spoofed = format!("{phone}X-Forwarded-For: 100.64.0.2\r\n");
    let direct = as_agent(&world.home, addr.port(), &worker(&spoofed)).await;
    assert!(direct.starts_with("HTTP/1.1 403") && direct.contains("aeon` command"), "{direct}");
    let proxied = as_agent(&world.home, host_proxy.port(), &worker(&spoofed)).await;
    assert!(
        proxied.starts_with("HTTP/1.1 403") && proxied.contains(&format!("http://{addr}/")),
        "{proxied}"
    );
    // Serve passes on the client's Host. Neither the loopback Host nor another
    // allowed authority can redirect the search away from the worker's socket.
    // Keep an innocent client on the other port so a Host-based search would pass.
    let _innocent = tokio::net::TcpStream::connect(other_proxy).await.unwrap();
    for headers in [&pc, &other] {
        for (path, body) in
            [("/api/chat", r#"{"text":"/status"}"#), ("/api/cards/1/resolve", "{}"), (path, "")]
        {
            let denied =
                as_agent(&world.home, host_proxy.port(), &worker_request(path, headers, body))
                    .await;
            assert!(
                denied.starts_with("HTTP/1.1 403") && denied.contains(&format!("http://{addr}/")),
                "{denied}"
            );
        }
    }
    // A worker holding an idle connection to the advertised Serve port blocks
    // this PC's proxied actions until it closes. A phone on another device still works.
    let mut held = Command::new("bash")
        .args(["-c", "exec 3<>/dev/tcp/127.0.0.1/$1; echo ready; read", "bash", &proxy_port])
        .env("AEON_AGENT", "worker")
        .env("AEON_HOME", &world.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut ready = BufReader::new(held.stdout.take().unwrap()).lines();
    assert_eq!(
        timeout(EDGE_WAIT, ready.next_line()).await.unwrap().unwrap().as_deref(),
        Some("ready")
    );
    let denied =
        exchange(host_proxy, "POST", "/api/chat", &phone, Some(json!({"text":"merge 1"}))).await;
    assert_eq!(denied.0, 403, "{denied:?}");
    let denied = exchange(host_proxy, "POST", "/api/cards/1/resolve", &phone, None).await;
    assert_eq!(denied.0, 403, "{denied:?}");
    // The proxy can carry chat frames too. Reading stays open, sending is guarded.
    let mut request = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    request.headers_mut().insert("Host", proxy_host.parse().unwrap());
    request.headers_mut().insert("Origin", proxy_origin.parse().unwrap());
    request.headers_mut().insert("X-Forwarded-For", "127.0.0.1".parse().unwrap());
    let mut socket = tokio_tungstenite::connect_async(request).await.unwrap().0;
    socket.send(Message::Text(r#"{"type":"chat","text":"merge 1"}"#.into())).await.unwrap();
    let messages = read_until(&mut socket, |frame| frame["type"] == "error").await;
    assert!(
        messages.last().unwrap()["error"].as_str().unwrap().contains(&format!("http://{addr}/"))
    );
    socket.close(None).await.unwrap();
    assert_eq!(open_host().await.0, 403);
    assert_eq!(
        exchange(other_proxy, "POST", "/api/chat", &other, Some(json!({"text":"/status"}))).await.0,
        403
    );
    assert!(!marker.exists());
    assert_eq!(exchange(host_proxy, "GET", "/api/cards", &phone, None).await.0, 200);
    for (via, headers) in [(addr, &pc), (phone_proxy, &phone)] {
        let chat =
            exchange(via, "POST", "/api/chat", headers, Some(json!({"text":"/status"}))).await;
        assert_eq!(chat.0, 200, "{chat:?}");
    }
    drop(held.stdin.take());
    held.wait().await.unwrap();
    assert_eq!(
        exchange(other_proxy, "POST", "/api/chat", &other, Some(json!({"text":"/status"}))).await.0,
        200
    );
    // Once the agent disconnects, the Captain can send chat or answer a card
    // on the same tailnet address. Invalid card bodies reach the handler.
    let chat =
        exchange(host_proxy, "POST", "/api/chat", &phone, Some(json!({"text":"/status"}))).await;
    assert_eq!(chat.0, 200, "{chat:?}");
    let card = exchange(host_proxy, "POST", "/api/cards/1/resolve", &phone, None).await;
    assert_ne!(card.0, 403, "{card:?}");

    let (desktop, mobile, tailnet_desktop) = tokio::join!(open(&pc), open_phone(), open_host());
    let url = |(code, head, body): (u16, String, String)| {
        assert_eq!(code, 200, "{body}");
        assert!(head.contains("cache-control: no-store"));
        serde_json::from_str::<Value>(&body).unwrap()["url"].as_str().unwrap().to_owned()
    };
    let first = url(desktop);
    let key = first.strip_prefix(&format!("http://127.0.0.1:{port}/#")).unwrap();
    assert_eq!(url(mobile), format!("https://aeon.example.ts.net:8444/#{key}"));
    assert_eq!(url(tailnet_desktop), format!("https://aeon.example.ts.net:8444/#{key}"));
    // Only the live companion on the matching route can frame its still.
    let remote_still = async |port: u16| {
        let parent = format!("https://aeon.example.ts.net:{port}");
        let headers = format!("Host: aeon.example.ts.net:8445\r\nOrigin: {parent}\r\n");
        let (code, head, body) = exchange(site, "GET", still, &headers, None).await;
        assert_eq!(code, 200);
        assert!(body.contains("aeon-still"));
        assert!(head.contains(&format!("frame-ancestors {parent}\r\n")), "{head}");
        assert!(head.contains("cache-control: no-store"));
        assert!(!head.contains("allow-scripts") && !head.contains("access-control-allow-origin"));
        let (_, normal, _) =
            exchange(site, "GET", "/orchestrator/drawing.html?still=1", &headers, None).await;
        assert!(!normal.contains(&parent));
    };
    remote_still(8444).await;
    assert!(
        get(site, still).await.1.contains(&format!("frame-ancestors http://127.0.0.1:{port}\r\n"))
    );
    let proxied = as_agent(&world.home, host_proxy.port(), &worker(&phone)).await;
    assert!(proxied.starts_with("HTTP/1.1 403") && !proxied.contains(key), "{proxied}");
    let starts = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(starts.lines().count(), 1);
    status["Foreground"] = json!({"session":{"AllowFunnel":{"site":true}}});
    save(&status);
    let (code, _, body) = open_phone().await;
    assert_ne!(code, 200);
    assert!(!body.contains(key));
    assert_eq!(url(open(&pc).await), first);
    status["Foreground"] = json!({});
    save(&status);

    // A phone route set up or moved after Talk started needs no visit to the computer.
    let moved = status["Web"].as_object_mut().unwrap().remove("aeon.example.ts.net:8444").unwrap();
    status["Web"]["aeon.example.ts.net:9443"] = moved;
    status["TCP"]["9443"] = json!({"HTTPS":true});
    save(&status);
    std::fs::write(&https, "9443").unwrap();
    let moved = url(open_phone().await);
    remote_still(9443).await;
    let key = moved.strip_prefix("https://aeon.example.ts.net:9443/#").unwrap();
    assert!(!first.ends_with(key));
    assert!(url(open(&pc).await).ends_with(key));
    let starts = std::fs::read_to_string(&marker).unwrap();
    let [old, starts] = starts.lines().collect::<Vec<_>>()[..] else { panic!("{starts}") };
    assert!(!Command::new("kill").args(["-0", old]).status().await.unwrap().success());

    // Stop our fixture. The next tap must obtain a fresh pair, even on a phone.
    assert!(Command::new("kill").arg(starts).status().await.unwrap().success());
    timeout(EDGE_WAIT, async {
        while url(open_phone().await).ends_with(key) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    daemon.kill().await.unwrap();
}

#[tokio::test]
async fn failed_tailscale_discovery_serves_only_this_machine() {
    let world = World::new("web-tailscale", Delivery::Local);
    world.store().set_setting("allow_origin", PROXY_ORIGIN).unwrap();
    script(&world.bin.join("tailscale"), "#!/bin/sh\necho 'tailscaled stopped' >&2\nexit 1\n");
    let env = "https://other.example.ts.net";
    let (mut daemon, addr) = serve_cli(&world, &["--tailscale"], env).await;
    assert_edge_status(addr, "localhost", "http://localhost:5173", 200).await;
    assert_edge_status(addr, PROXY_HOST, PROXY_ORIGIN, 403).await;
    assert_edge_status(addr, "other.example.ts.net", env, 403).await;
    daemon.kill().await.unwrap();
}

#[tokio::test]
async fn serve_flags_and_environment_override_saved_origins() {
    let world = World::new("web-proxy-cli", Delivery::Local);
    let (ok, output) = world.aeon(&["config", "allow_origin", PROXY_ORIGIN]);
    assert!(ok, "{output}");
    let first = "https://first.example.ts.net";
    let second = "https://second.example.ts.net:8443";
    let (ok, output) = world.aeon(&["config", "asset_origin", second]);
    assert!(ok, "{output}");
    let env = format!("{first}, {second}");
    let (mut daemon, addr) = serve_cli(&world, &[], &env).await;
    assert_edge_status(addr, "first.example.ts.net", first, 200).await;
    assert_edge_status(addr, "second.example.ts.net:8443", second, 200).await;
    assert_edge_status(addr, PROXY_HOST, PROXY_ORIGIN, 403).await;
    daemon.kill().await.unwrap();

    let flags = ["--allow-origin", PROXY_ORIGIN, "--allow-origin", second];
    let (mut daemon, addr) = serve_cli(&world, &flags, &env).await;
    assert_edge_status(addr, PROXY_HOST, PROXY_ORIGIN, 200).await;
    assert_edge_status(addr, "second.example.ts.net:8443", second, 200).await;
    assert_edge_status(addr, "first.example.ts.net", first, 403).await;
    daemon.kill().await.unwrap();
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
    let files = format!("http://{}", daemon.asset_addr);
    let policy = format!(
        "content-security-policy: default-src 'self'; connect-src 'self' \
         ws://127.0.0.1:* ws://localhost:* {files}; img-src 'self' data: {files}; \
         media-src {files}; frame-src {files}; \
         object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
    );
    assert!(head.contains(&policy), "{head}");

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
    let long_name = format!("{}.js", "a".repeat(300));
    for name in outside.into_iter().chain(["folder", "app.js", &long_name]) {
        let (status, _, body) = get(daemon.addr, &format!("/assets/{name}")).await;
        assert_eq!(status, 404, "{name}: {body}");
        assert!(!body.contains("outside") && !body.contains("hidden\""), "{name}: {body}");
        assert!(!body.contains(dir.to_str().unwrap()), "{name}: {body}");
    }
    daemon.stop().await.unwrap();
}

fn item_worktree(world: &World) -> PathBuf {
    let item = world.queue("Show a diff", "Show the retained worktree", |_| {});
    let store = world.store();
    assert_eq!(store.cancel_item(item.id).unwrap().state, ItemState::Cancelled);
    let dir = world.home.join("worktrees/demo").join(item.id.to_string());
    let start = git(&world.repo, &["rev-parse", "HEAD"]);
    let path = dir.to_str().unwrap();
    git(&world.repo, &["worktree", "add", "-q", "-b", "item", path, &start]);
    store.set_workspace(item.id, "item", "main", &start, path).unwrap();
    assert!(dir.join(".git").is_file(), "the fixture is a linked Git worktree");
    dir
}

async fn item_diff(addr: SocketAddr) -> Value {
    let request = http(addr, "GET", "/api/items/1/diff", None);
    let (status, diff) = tokio::time::timeout(Duration::from_secs(5), request).await.unwrap();
    assert_eq!(status, 200, "{diff}");
    assert!(diff["diff"].is_string(), "{diff}");
    diff
}

#[tokio::test]
async fn a_refused_fresh_retry_still_shows_the_changes_left_in_its_worktree() {
    let world = World::new("web-refused-fresh", Delivery::Local);
    git(&world.repo, &["branch", "feature"]);
    let brief = "RUN: printf 'changed\\n' >> README.md\nFAIL: deliberate failure";
    let item = world.queue("Leave a change", brief, |new| new.onto = Some("feature".into()));
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    assert!(failed.worktree.is_some(), "{:?}", failed.error);
    let before = item_diff(daemon.addr).await;
    assert_eq!(before["to"], "worktree");
    assert!(before["diff"].as_str().unwrap().contains("+changed\n"), "{before}");

    let (ok, message) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{message}");
    let store = world.store();
    let refused = wait_for("the retry to be refused", || {
        Some(store.item(item.id).unwrap()).filter(|item| item.attempt == 2 && !item.state.is_open())
    })
    .await;
    assert!(refused.error.as_deref().unwrap().contains("fresh retry refused"), "{refused:?}");
    assert_eq!(refused.worktree, failed.worktree, "a refused retry keeps its worktree");
    let after = item_diff(daemon.addr).await;
    assert_eq!(after, before, "the changes to reconcile are still shown");

    forget_worktree(&world, item.id);
    let forgotten = item_diff(daemon.addr).await;
    daemon.stop().await.unwrap();
    assert_eq!(forgotten, before, "the worktree is found where it was made");
}

/// Leaves the item as an older fresh `--onto` retry did: its worktree on disk, unrecorded.
fn forget_worktree(world: &World, id: i64) {
    let db = rusqlite::Connection::open(world.home.join("aeon.db")).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let changed = db.execute("UPDATE items SET worktree = NULL WHERE id = ?1", [id]).unwrap();
    assert_eq!(changed, 1, "item #{id} is in the store");
    let item = world.store().item(id).unwrap();
    assert!(item.worktree.is_none() && item.start_sha.is_some(), "{item:?}");
}

#[tokio::test]
async fn a_worktree_being_made_again_is_not_shown_as_the_items_changes() {
    let world = World::new("web-fresh-remake", Delivery::Local);
    git(&world.repo, &["branch", "feature"]);
    let item = world.queue("Fail cleanly", "FAIL: deliberate failure", |new| {
        new.onto = Some("feature".into());
    });
    let daemon = world.start().await;
    let failed = world.wait_item(item.id, ItemState::Failed).await;
    let dir = failed.worktree.clone().unwrap();
    git(&world.repo, &["worktree", "remove", &dir]);
    let (paused, resume) = (world.root.join("paused"), world.root.join("resume"));
    pause_worktree_add(&world, &dir, &paused, &resume);

    let (ok, message) = world.aeon(&["retry", "1", "--fresh"]);
    assert!(ok, "{message}");
    wait_for("the checkout to pause", || paused.exists().then_some(())).await;
    let during = item_diff(daemon.addr).await;
    std::fs::write(&resume, "").unwrap();
    let store = world.store();
    let retried = wait_for("the retry to settle", || {
        Some(store.item(item.id).unwrap()).filter(|item| item.attempt == 2 && !item.state.is_open())
    })
    .await;
    let after = item_diff(daemon.addr).await;
    daemon.stop().await.unwrap();

    assert_eq!(during["to"], "feature", "a checkout still being made is not read: {during}");
    assert_eq!(during["diff"], "", "{during}");
    assert_eq!(retried.error.as_deref(), Some("deliberate failure"), "{retried:?}");
    assert_eq!(after["to"], "worktree", "{after}");
    assert_eq!(after["diff"], "", "{after}");
}

/// A `git worktree add` that halts with `dir` half made, a tracked file still missing,
/// until `resume` exists or five seconds passed.
fn pause_worktree_add(world: &World, dir: &str, paused: &Path, resume: &Path) {
    assert!(!Path::new(dir).exists(), "the worktree at {dir} is to be made again");
    assert!(!paused.exists() && !resume.exists(), "the pause was not used yet");
    let body = format!(
        r#"#!/bin/sh
set -eu
PATH=${{PATH#*:}}
case "$*" in
    *'worktree add '*)
        git "$@"
        rm '{dir}/README.md'
        touch '{paused}'
        tries=0
        until [ -e '{resume}' ] || [ "$tries" -ge 100 ]; do
            sleep 0.05
            tries=$((tries + 1))
        done
        exec git -C '{dir}' checkout -q -- README.md ;;
esac
exec git "$@"
"#,
        paused = paused.display(),
        resume = resume.display(),
    );
    let path = world.bin.join("git");
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn an_item_directory_must_not_be_opened_through_a_link() {
    let world = World::new("web-worktree-link", Delivery::Local);
    let dir = item_worktree(&world);
    let daemon = world.start().await;
    let diff = item_diff(daemon.addr).await;
    assert_eq!(diff["to"], "worktree");

    let moved = dir.with_file_name("moved");
    std::fs::rename(&dir, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &dir).unwrap();
    let diff = item_diff(daemon.addr).await;
    daemon.stop().await.unwrap();
    assert_eq!(diff["to"], "item", "use the branch when the worktree entry is a link");
    assert_eq!(diff["diff"], "");
}

#[tokio::test]
async fn a_new_file_marked_binary_uses_only_its_git_summary() {
    let world = World::new("web-binary-attribute", Delivery::Local);
    let dir = item_worktree(&world);
    std::fs::write(dir.join(".gitattributes"), "*.dat -diff\n*.opaque diff=opaque\n").unwrap();
    git(&dir, &["config", "diff.opaque.binary", "yes"]);
    let payload = "ordinary example data\n".repeat(30_000);
    std::fs::write(dir.join("large.dat"), payload).unwrap();
    std::fs::write(dir.join("later.txt"), "still shown\n").unwrap();
    std::fs::write(dir.join("named.opaque"), "opaque example data\n").unwrap();
    let mut binary = vec![b'x'; 600_000];
    binary[0] = 0;
    std::fs::write(dir.join("probe.bin"), binary).unwrap();
    git(&dir, &["add", "large.dat"]);
    let git_patch = git(&dir, &["diff", "--cached", "--no-textconv", "--", "large.dat"]);
    git(&dir, &["reset", "-q", "HEAD", "--", "large.dat"]);
    let expected = git_patch.lines().last().unwrap();
    assert_eq!(expected, "Binary files /dev/null and b/large.dat differ");

    let daemon = world.start().await;
    let diff = item_diff(daemon.addr).await;
    daemon.stop().await.unwrap();
    let text = diff["diff"].as_str().unwrap();
    assert!(text.contains(expected), "the same binary summary as git diff");
    assert!(!text.contains("ordinary example data"), "the file body is omitted");
    assert!(text.contains("+still shown\n"), "the next file still fits");
    assert!(text.contains("Binary files /dev/null and b/named.opaque differ"));
    assert!(!text.contains("opaque example data"));
    assert!(text.contains("Binary files /dev/null and b/probe.bin differ"));
    assert_eq!(diff["truncated"], false);
}

#[tokio::test]
async fn an_unreadable_new_file_does_not_hide_the_rest_of_the_diff() {
    let world = World::new("web-unreadable-new-file", Delivery::Local);
    let dir = item_worktree(&world);
    let restricted = dir.join("restricted.txt");
    std::fs::write(&restricted, "restricted contents\n").unwrap();
    std::fs::write(dir.join("visible.txt"), "visible contents\n").unwrap();
    std::fs::set_permissions(&restricted, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root can still read a mode-000 file.
    let unreadable = match std::fs::File::open(&restricted) {
        Ok(_) => false,
        Err(err) => {
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
            true
        }
    };
    let daemon = world.start().await;
    let diff = item_diff(daemon.addr).await;
    daemon.stop().await.unwrap();
    let text = diff["diff"].as_str().unwrap();
    assert!(text.contains("+visible contents\n"), "{diff}");
    assert_eq!(text.contains("restricted contents"), !unreadable, "{diff}");
    assert_eq!(diff["truncated"], unreadable, "{diff}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_is_logged_streamed_and_its_commit_shown_as_a_diff() {
    let world = World::new("web-log", Delivery::Local);
    let daemon = world.start().await;
    let mut socket = connect(daemon.addr).await;
    read_until(&mut socket, |m| m["type"] == "hello").await;
    // Sent to every new client, so that one reconnecting drops a finished turn's draft.
    read_until(&mut socket, |m| m["type"] == "stream" && m["parts"] == json!([])).await;
    let brief = "RUN: echo content > new.txt && git add new.txt && git commit -qm 'add new.txt'\nSAY: added new.txt";
    let item = world.queue("Add a file", brief, |_| {});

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

    let quiet_item = world.queue("Quiet", "SLEEP: 30", |_| {});
    let quiet = agent_in(daemon.addr, "item-1", "starting").await;
    assert_eq!(quiet["repo"], "demo");
    assert!(quiet["quiet_secs"].as_i64().unwrap() >= 0);
    // The opening note follows the worktree: only then is there a start to diff from.
    let store = world.store();
    wait_for("the run's opening note", || store.item_log(1, None, 1).unwrap().pop()).await;
    let (_, unchanged) = http(daemon.addr, "GET", "/api/items/1/diff", None).await;
    assert_eq!((&unchanged["diff"], &unchanged["to"]), (&json!(""), &json!("worktree")));
    store.cancel_item(quiet_item.id).unwrap();
    world.wait_item(quiet_item.id, ItemState::Cancelled).await;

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

    let pinned = open_worktree(&root).unwrap().unwrap();
    let inside = new_file(&pinned, "dir/inside", 4096, DiffKind::Auto).unwrap();
    assert!(!inside.cut && inside.patch.ends_with(b"@@ -0,0 +1 @@\n+inside\n"));
    let refused =
        ["way-out/secret", "dir/link", "../outside/secret", "dir", "gone", "/etc/hostname", ""];
    for name in refused {
        assert!(new_file(&pinned, name, 4096, DiffKind::Auto).is_err(), "{name} must not be read");
    }
    assert!(new_file(&pinned, "dir/in\nside", 4096, DiffKind::Auto).is_err());
    let small = new_file(&pinned, "dir/inside", 16, DiffKind::Auto).unwrap();
    assert!(small.cut && small.patch == b"diff --git a/dir");

    std::fs::rename(&root, scratch.join("moved")).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(!root.join("dir/inside").exists());
    assert_eq!(new_file(&pinned, "dir/inside", 4096, DiffKind::Auto).unwrap(), inside);
}

fn bus_server(world: &World) -> (i32, SocketAddr) {
    let server = std::fs::read_to_string(world.home.join("bus.server")).unwrap();
    let (pid, url) = server.split_once(' ').unwrap();
    let addr = url.strip_prefix("http://").unwrap().split_once("/#").unwrap().0;
    (pid.parse().unwrap(), addr.parse().unwrap())
}

#[tokio::test]
async fn a_worker_prepared_during_a_bus_restart_waits_and_runs() {
    let mut world = World::new("bus-drop-during-prep", Delivery::Local);
    std::os::unix::fs::symlink(&world.tau, world.bin.join("tau-fake")).unwrap();
    world.tau = world.bin.join("tau");
    std::fs::write(
        &world.tau,
        r#"#!/bin/sh
if [ "$1" = serve ] && [ -f "$AEON_HOME/bus.server" ]; then
    touch "$AEON_HOME/bus-restarting"
    for n in $(seq 1 100); do
        [ -f "$AEON_HOME/restart-bus" ] && break
        sleep 0.05
    done
fi
exec tau-fake "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&world.tau, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = world.start().await;
    let prepared = timeout(EDGE_WAIT, async {
        let prep = daemon.ctx.worktrees.lock().await;
        let item = world.queue("Try after reconnect", &commit_brief("after.txt"), |_| {});
        world.wait_item(item.id, ItemState::Running).await;
        aeon::tau::signal(bus_server(&world).0, libc::SIGKILL);
        wait_for("the bus to start reconnecting", || {
            world.home.join("bus-restarting").exists().then_some(())
        })
        .await;
        drop(prep);
        wait_for("the prepared worktree", || world.store().item(item.id).unwrap().worktree).await;
        world.store().item(item.id).unwrap()
    })
    .await
    .expect("worktree prepared during the bus outage");

    std::fs::write(world.home.join("restart-bus"), "").unwrap();
    let done = timeout(
        EDGE_WAIT,
        wait_for("the worker to finish", || {
            let item = world.store().item(prepared.id).unwrap();
            matches!(item.state, ItemState::Succeeded | ItemState::Failed).then_some(item)
        }),
    )
    .await;
    daemon.stop().await.unwrap();
    assert_eq!(prepared.state, ItemState::Running, "{prepared:?}");
    let done = done.expect("worker finished after the bus returned");
    assert_eq!(done.state, ItemState::Succeeded, "{done:?}");
    assert_eq!(done.attempt, 1);
}

#[tokio::test]
async fn bus_wakes_the_orchestrator_and_replays_threads_only_to_the_web() {
    timeout(EDGE_WAIT, exercise_bus()).await.expect("bus restart and delivery");
}

async fn exercise_bus() {
    let world = World::new("web-bus", Delivery::Local);
    let daemon = world.start().await;
    let (pid, addr) = bus_server(&world);
    let mut socket = connect(daemon.addr).await;
    read_until(&mut socket, |frame| frame["type"] == "bus").await;
    let message =
        json!({"from":"item-4","to":"orchestrator","text":"please queue tests","ts":42.0});
    let headers = format!("Host: {addr}\r\nAuthorization: Bearer test-bus\r\n");
    let sent = http_with(addr, "POST", "/send", &headers, Some(message.clone())).await;
    assert_eq!(sent.0, 200);
    let delivered = |frame: &Value| frame["type"] == "bus" && frame["messages"][0] == message;
    let frames = read_until(&mut socket, delivered).await;
    assert!(!frames.last().unwrap().to_string().contains("test-bus"));
    world.store().post_chat("operator", "Include mobile", false).unwrap();
    wait_for("the answer", || {
        let prompts = world.orchestrator_prompts();
        (world.home.join("bus.consumed").exists()
            && prompts.first()?.contains("[event] item-4 says (reply with `tau send item-4 TEXT` while it runs): please queue tests")
            && prompts.first()?.contains("[operator] Include mobile"))
        .then_some(())
    })
    .await;

    aeon::tau::signal(pid, libc::SIGKILL);
    let restored =
        read_until(&mut socket, |frame| frame["reset"] == true && delivered(frame)).await;
    assert_eq!(restored.last().unwrap()["messages"], json!([message]));
    let (new_pid, new_addr) = bus_server(&world);
    assert_ne!(pid, new_pid);
    assert_eq!(
        world.store().chat(None, 20).unwrap().iter().filter(|m| m.role == "event").count(),
        1
    );
    let (_, reply) =
        http(daemon.addr, "POST", "/api/chat", Some(json!({"text":"SAY: again"}))).await;
    assert_eq!(reply["messages"][0]["role"], "operator");
    wait_for("another turn", || (world.orchestrator_prompts().len() == 2).then_some(())).await;
    let runs = std::fs::read_to_string(world.home.join("runs.log")).unwrap();
    assert!(runs.ends_with(&format!("orchestrator http://{new_addr}/#test-bus\n")));
    daemon.stop().await.unwrap();
    assert!(!aeon::tau::is_alive(new_pid));
}

#[tokio::test]
async fn registry_supplies_helper_status_without_exposing_prompts() {
    let world = World::new("web-registry", Delivery::Local);
    let item = world.queue("Review", "SAY: checked", |_| {});
    assert_eq!(item.id, 1);
    let job = json!({"id":"review","parent":"item-1","engine":"codex","model":"sol",
        "effort":"medium","prompt":"private task"});
    let registered = json!({"type":"register","job":job});
    let peer = json!({"id":"review","parent":"item-1","engine":"codex","model":"sol",
        "effort":"medium","status":"running","task":"private task"});
    std::fs::write(world.home.join("bus.jsonl"), format!("{registered}\n")).unwrap();
    std::fs::write(world.home.join("bus.peers"), json!([peer]).to_string()).unwrap();
    let daemon = world.start().await;
    let mut socket = connect(daemon.addr).await;
    let frames = read_until(&mut socket, |frame| {
        frame["runs"].as_array().is_some_and(|runs| {
            runs.iter().any(|run| run["id"] == "review" && run["status"] == "running")
        })
    })
    .await;
    let frame = frames.last().unwrap();
    assert!(!frame.to_string().contains("private task"));
    world.wait_item(item.id, ItemState::Succeeded).await;
    let prompt = wait_for("outcome", || world.orchestrator_prompts().first().cloned()).await;
    assert!(prompt.contains("[event] #1 \"Review\" succeeded"), "{prompt}");
    assert!(!prompt.contains("registered helper"));
    let (ok, shown) = world.aeon(&["show", "1"]);
    assert!(ok && shown.contains("registered helper review (codex, sol, medium)"), "{shown}");
    assert!(!shown.contains("private task"));
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_running_turn_keeps_its_helpers_inbox_report() {
    timeout(EDGE_WAIT, helper_during_turn()).await.expect("helper delivery between turns");
}

async fn helper_during_turn() {
    let world = World::new("web-inbox", Delivery::Local);
    let gate = world.home.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let daemon = world.start().await;
    let mut socket = connect(daemon.addr).await;
    let prompt = r#"RUN: timeout 4 head -1 "$AEON_HOME/gate""#;
    daemon.ctx.store.post_chat("operator", prompt, false).unwrap();
    agent_in(daemon.addr, "orchestrator", "tool").await;

    // The helper's finished record delivers its report. Wake the stream with a second send.
    let job =
        json!({"id":"helper","parent":"orchestrator","engine":"codex","model":"m","effort":"high"});
    let registered = json!({"type":"register","job":job});
    let finished = json!({"type":"finished","id":"helper","ts":42,
        "done":{"status":"ok","final_text":"reviewed"}});
    let mut journal =
        std::fs::OpenOptions::new().append(true).open(world.home.join("bus.jsonl")).unwrap();
    std::io::Write::write_all(&mut journal, format!("{registered}\n{finished}\n").as_bytes())
        .unwrap();
    let (_, addr) = bus_server(&world);
    let headers = format!("Host: {addr}\r\nAuthorization: Bearer test-bus\r\n");
    let wake = json!({"from":"other","to":"item-1","text":"ping","ts":43});
    assert_eq!(http_with(addr, "POST", "/send", &headers, Some(wake)).await.0, 200);
    read_until(&mut socket, |frame| frame["event"]["data"]["role"] == "event").await;
    assert!(!world.home.join("bus.consumed").exists(), "the running engine owns its inbox");
    assert_eq!(world.orchestrator_prompts().len(), 1);
    let store = &daemon.ctx.store;
    store.post_chat("operator", "stop here", false).unwrap();
    let item = world.queue("Pending", "work", |_| {});
    assert_eq!(store.cancel_item(item.id).unwrap().state, ItemState::Cancelled);

    let mut release = std::fs::OpenOptions::new().read(true).write(true).open(gate).unwrap();
    std::io::Write::write_all(&mut release, b"continue\n").unwrap();
    let prompt = wait_for("next turn", || world.orchestrator_prompts().get(1).cloned()).await;
    let expected = "[event] helper: helper finished (ok): reviewed\n[operator] stop here\n[event] #1 \"Pending\" cancelled";
    assert!(prompt.contains(expected), "{prompt}");
    assert!(world.home.join("bus.consumed").exists());
    wait_for("second reply", || store.undelivered_chat().unwrap().is_empty().then_some(())).await;
    assert_eq!(world.orchestrator_prompts().len(), 2);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_answers_from_a_fresh_check_without_asking_the_providers() {
    use aeon::quota::{Report, Window};
    let world = World::new("web-usage", Delivery::Local);
    let daemon = world.start().await;
    let now = aeon::store::now();
    let window = Window {
        label: "weekly".into(),
        used: 80.0,
        resets_at: Some(now + 3 * 86_400),
        window_secs: 7 * 86_400,
    };
    let reports: Vec<Report> = ["claude", "codex", "agy"]
        .into_iter()
        .map(|provider| Report {
            provider: provider.into(),
            plan: (provider == "claude").then(|| "max".into()),
            windows: if provider == "agy" { vec![] } else { vec![window.clone()] },
            error: (provider == "agy").then(|| "agy is not installed".into()),
        })
        .collect();
    world.store().record_usage(now, &reports).unwrap();

    let (status, usage) = http(daemon.addr, "GET", "/api/usage", None).await;
    assert_eq!(status, 200, "{usage}");
    assert_eq!(usage["checked_at"], now, "a fresh check is reused, not repeated");
    let claude = &usage["providers"][0];
    assert_eq!(
        (claude["provider"].as_str(), claude["plan"].as_str()),
        (Some("claude"), Some("max"))
    );
    assert!(claude["windows"][0]["pace"]["runs_out_at"].as_i64().unwrap() < now + 3 * 86_400);
    assert_eq!(claude["windows"][0]["status"], "at_risk");
    assert!(claude["windows"][0]["note"].as_str().unwrap().starts_with("At risk · resets in"));
    assert_eq!(usage["providers"][2]["error"], "agy is not installed");
    assert_eq!(usage["history"].as_array().unwrap().len(), 2);

    let (status, chat) =
        http(daemon.addr, "POST", "/api/chat", Some(json!({ "text": "/usage" }))).await;
    assert_eq!(status, 200, "{chat}");
    let answer = chat["messages"][1]["text"].as_str().unwrap();
    assert_eq!(chat["messages"][1]["role"], "system");
    assert!(
        answer.contains("Claude · max\n  weekly  ████████████████░░░░   80%  At risk"),
        "{answer}"
    );
    assert!(answer.contains("agy: not available (agy is not installed)"), "{answer}");
    assert!(
        world.store().undelivered_chat().unwrap().is_empty(),
        "the orchestrator never sees /usage"
    );
    daemon.stop().await.unwrap();
}

/// Runs `script` in bash as a process an agent started, with the daemon's port as `$1`.
#[cfg(target_os = "linux")]
async fn as_agent(home: &Path, port: u16, script: &str) -> String {
    let output = Command::new("bash")
        // Its own child, which forgot whose it is, still is the agent's.
        .args(["-c", r#"env -u AEON_AGENT -u AEON_HOME bash -c "$2" bash "$1"; true"#, "bash"])
        .args([&port.to_string(), script])
        .env("AEON_AGENT", "orchestrator")
        .env("AEON_HOME", home)
        .output();
    let output = timeout(EDGE_WAIT, output).await.expect("the daemon answers").unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_agent_reads_the_api_but_never_speaks_as_the_operator() {
    let world = World::new("web-agent-caller", Delivery::Local);
    let daemon = world.start().await;
    let port = daemon.addr.port();
    let post = r#"
        exec 3<>"/dev/tcp/127.0.0.1/$1"
        printf 'POST /api/chat HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n' >&3
        printf 'Content-Type: application/json\r\nContent-Length: 18\r\n\r\n{"text":"merge 1"}' >&3
        cat <&3"#;
    // The same loopback address, and the same listener, as an IPv6 socket spells it.
    let mapped = |script: &str| script.replace("127.0.0.1", "::ffff:127.0.0.1");
    for post in [post, &mapped(post)] {
        let answer = as_agent(&world.home, port, post).await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{post}: {answer}");
        assert!(answer.contains("only the operator does this"), "{answer}");
    }

    let read = r#"
        exec 3<>"/dev/tcp/127.0.0.1/$1"
        printf 'GET /api/cards HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n' >&3
        cat <&3"#;
    let answer = as_agent(&world.home, port, read).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");

    // A text frame and a closing one, masked with zeros, which leaves the text as it is.
    let chat = r#"
        exec 3<>"/dev/tcp/127.0.0.1/$1"
        printf 'GET /api/ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n' >&3
        printf 'Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n' >&3
        printf 'Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\r\n' >&3
        printf '\x81\xa0\0\0\0\0{"type":"chat","text":"merge 1"}\x88\x80\0\0\0\0' >&3
        grep -a -o 'only the operator does this' <&3"#;
    for chat in [chat, &mapped(chat)] {
        let answer = as_agent(&world.home, port, chat).await;
        assert_eq!(answer.trim(), "only the operator does this", "{chat}");
    }

    let heard = |store: &aeon::store::Store| store.chat(None, 50).unwrap();
    assert!(heard(&world.store()).iter().all(|message| message.role != "operator"));
    // The agent of another home, such as one that tries a build of Aeon, is no agent here.
    for post in [post, &mapped(post)] {
        let answer = as_agent(&world.root, port, post).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{post}: {answer}");
    }
    assert!(heard(&world.store()).iter().any(|message| message.text == "merge 1"));
    daemon.stop().await.unwrap();
}
