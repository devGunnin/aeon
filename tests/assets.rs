//! End to end: what agents publish, and what a published file may do in the operator's browser.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use aeon::daemon::Daemon;
use aeon::model::{Delivery, ItemState};
use common::*;
use futures_util::StreamExt;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

/// Puts a finished file on the orchestrator's shelf, which exists without a run.
fn publish(world: &World, path: &str, content: &[u8]) {
    let file = world.home.join("assets/orchestrator").join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, content).unwrap();
    settle(&file);
}

/// Makes a file old enough not to count as still being written.
fn settle(file: &Path) {
    let time = SystemTime::now() - Duration::from_secs(60);
    fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
}

async fn get(addr: SocketAddr, path: &str, headers: &str) -> (u16, String, String) {
    exchange(addr, "GET", path, &format!("Host: {addr}\r\n{headers}"), None).await
}

async fn shelves(daemon: &Daemon, query: &str) -> Value {
    let (status, body) = http(daemon.addr, "GET", &format!("/api/assets{query}"), None).await;
    assert_eq!(status, 200, "{body}");
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workers_file_arrives_live_and_outlives_its_worktree() {
    let world = World::new("assets-live", Delivery::Local);
    let daemon = world.start().await;
    let url = format!("ws://{}/api/ws", daemon.addr);
    let mut socket = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let brief = "RUN: printf first > .aeon/assets/before.txt\n\
                 RUN: printf notes > .aeon/notes.txt\n\
                 RUN: git status --porcelain --untracked-files=all > \"$AEON_HOME/status\"\n\
                 RUN: rm .aeon/notes.txt && git clean -qfdx\n\
                 RUN: sleep 0.3; printf second > .aeon/assets/after.txt\n\
                 RUN: realpath .aeon/assets/after.txt > \"$AEON_HOME/real\"\n\
                 SAY: shown";
    let item = world.queue("Show the evidence", brief, |_| {});

    let arrived = async {
        loop {
            let message = socket.next().await.expect("the stream goes on").unwrap();
            let Message::Text(text) = message else { continue };
            let frame: Value = serde_json::from_str(&text).unwrap();
            let assets = frame["shelf"]["assets"].as_array();
            if assets.is_some_and(|all| all.len() == 2 && all.iter().all(|a| a["src"].is_string()))
            {
                return frame;
            }
        }
    };
    let frame = tokio::time::timeout(Duration::from_secs(15), arrived).await.unwrap();
    assert_eq!(frame["type"], "assets");
    assert_eq!(frame["shelf"]["item_id"], item.id);
    assert_eq!(frame["shelf"]["title"], "Show the evidence");

    let done = world.wait_item(item.id, ItemState::Succeeded).await;
    assert_eq!(
        fs::read_to_string(world.home.join("status")).unwrap(),
        "?? .aeon/notes.txt\n",
        "only the shelf's own files are ignored"
    );
    let worktree = PathBuf::from(done.worktree.unwrap());
    wait_for("the worktree to be removed", || (!worktree.exists()).then_some(())).await;
    let prompt = fs::read_to_string(format!("{}.prompts.log", worktree.display())).unwrap();
    assert!(prompt.contains("Files you write to `.aeon/assets/`"), "{prompt}");
    assert!(!prompt.contains("The operator judges"), "{prompt}");
    let (_, ui) = prompt.split_once("For UI changes,").expect("scope screenshots to UI work");
    assert!(ui.contains("before-NAME") && ui.contains("after-NAME"), "{ui}");

    let body = shelves(&daemon, &format!("?item={}", item.id)).await;
    assert_eq!(body["shelves"][0]["assets"], frame["shelf"]["assets"]);
    let after = &body["shelves"][0]["assets"][0];
    assert_eq!((&after["path"], &after["excerpt"]), (&"after.txt".into(), &"second".into()));
    assert_eq!(body["origin"], format!("http://127.0.0.1:{}", daemon.asset_addr.port()));
    let real = fs::read_to_string(world.home.join("real")).unwrap();
    let dir = body["dir"].as_str().expect("the shelves' directory is listed");
    assert_eq!(
        real.trim_end(),
        format!("{dir}/{}/after.txt", item.id),
        "chat links the path an agent sees"
    );
    let path = format!("/{}", after["src"].as_str().unwrap());
    let (status, head, text) = get(daemon.asset_addr, &path, "").await;
    assert_eq!((status, text.as_str()), (200, "second"));
    assert!(head.contains("immutable"), "{head}");
    assert_eq!(http(daemon.addr, "GET", "/api/assets?item=99", None).await.0, 404);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shelf_of_a_finished_item_stays_live() {
    let world = World::new("assets-finished", Delivery::Local);
    let daemon = world.start().await;
    let brief = "RUN: printf first > .aeon/assets/before.txt\nSAY: shown";
    let item = world.queue("Show the evidence", brief, |_| {});
    world.wait_item(item.id, ItemState::Succeeded).await;
    daemon.stop().await.unwrap();

    // After a restart nothing about this item runs in the daemon.
    let dir = world.home.join(format!("assets/{}", item.id));
    settle(&dir.join("before.txt"));
    let daemon = world.start().await;
    let url = format!("ws://{}/api/ws", daemon.addr);
    let mut socket = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let mut sent_with = async |count: usize| {
        let arrived = async {
            loop {
                let message = socket.next().await.expect("the stream goes on").unwrap();
                let Message::Text(text) = message else { continue };
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame["type"] != "assets" {
                    continue;
                }
                assert_eq!(frame["shelf"]["item_id"], item.id, "only what changed is sent");
                if frame["shelf"]["assets"].as_array().unwrap().len() == count {
                    return;
                }
            }
        };
        let arrived = tokio::time::timeout(Duration::from_secs(10), arrived).await;
        arrived.unwrap_or_else(|_| panic!("a shelf of {count} files is never sent"));
    };
    fs::write(world.home.join("after.txt"), "second").unwrap();
    settle(&world.home.join("after.txt"));
    fs::rename(world.home.join("after.txt"), dir.join("after.txt")).unwrap();
    sent_with(2).await;
    fs::remove_file(dir.join("before.txt")).unwrap();
    sent_with(1).await;
    fs::remove_dir_all(&dir).unwrap();
    sent_with(0).await;
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_download_avoids_the_pre_upgrade_inline_cache() {
    let world = World::new("pdf-download", Delivery::Local);
    publish(&world, "paper.pdf", b"%PDF-1.4");
    let daemon = world.start().await;
    let listing = shelves(&daemon, "").await;
    let src = listing["shelves"][0]["assets"][0]["src"].as_str().unwrap();
    assert!(src.ends_with("&download=1"), "must differ from the old immutable URL: {src}");
    let (status, headers, body) = get(daemon.asset_addr, &format!("/{src}"), "").await;
    assert_eq!((status, body.as_str()), (200, "%PDF-1.4"));
    assert!(headers.contains("content-disposition: attachment"), "{headers}");
    assert!(headers.contains("cache-control: no-store"), "{headers}");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rendered_asset_has_no_authority() {
    let world = World::new("assets-boundary", Delivery::Local);
    let names = ["page.html", "drawing.svg", "notes.md", "data.json", "paper.pdf", "odd.bin"];
    for name in names {
        publish(&world, name, if name == "odd.bin" { &[0, 1, 2] } else { b"<script>1</script>" });
    }
    let daemon = world.start().await;
    let site = daemon.asset_addr;
    let own = format!("http://{site}");
    let app = format!("http://{}", daemon.addr);
    assert_ne!(site.port(), daemon.addr.port());
    assert!(site.ip().is_loopback());

    for name in names {
        let (status, head, _) = get(site, &format!("/orchestrator/{name}"), "").await;
        assert_eq!(status, 200, "{name}");
        let policy = head.lines().find(|line| line.starts_with("content-security-policy:"));
        let policy = policy.unwrap_or_else(|| panic!("{name}: {head}"));
        assert!(policy.contains(&format!("frame-ancestors {app} ")), "{name}: {policy}");
        assert!(!policy.contains("allow-same-origin"), "{name}: {policy}");
        assert!(head.contains("x-content-type-options: nosniff"), "{name}: {head}");
        assert!(head.contains("connection-allowlist: (response-origin)"), "{name}: {head}");
        assert!(!head.contains("access-control-allow-origin"), "{name}: {head}");
        assert_eq!(
            head.contains("content-disposition: attachment"),
            matches!(name, "odd.bin" | "paper.pdf"),
            "{name}"
        );
        if name == "page.html" {
            assert!(policy.contains(" sandbox allow-scripts; "), "{policy}");
            let loads = format!("default-src {own} data: blob: 'unsafe-inline' 'unsafe-eval';");
            assert!(policy.contains(&loads), "only files beside it load: {policy}");
            for closed in ["connect-src 'none'", "form-action 'none'", "webrtc 'block'"] {
                assert!(policy.contains(closed), "{closed}: {policy}");
            }
        } else {
            assert!(policy.contains(" sandbox; default-src 'none'"), "{name}: {policy}");
        }
    }

    // A page in a tab of its own could leave with what is typed into it, so there it runs nothing.
    let (_, head, _) = get(site, "/orchestrator/page.html", "Sec-Fetch-Dest: document\r\n").await;
    assert!(head.contains("content-security-policy: sandbox; "), "{head}");
    assert!(head.contains("vary: origin, sec-fetch-dest"), "a cache keeps both apart: {head}");

    // Only the app may read the bytes, and never a page that has no origin of its own.
    for (origin, allowed) in
        [(app.as_str(), true), (own.as_str(), false), ("null", false), ("https://x.example", false)]
    {
        let (_, head, _) =
            get(site, "/orchestrator/data.json", &format!("Origin: {origin}\r\n")).await;
        let granted = head.contains(&format!("access-control-allow-origin: {origin}\r\n"));
        assert_eq!(granted, allowed, "{origin}: {head}");
        let exposed = head.contains("access-control-expose-headers: connection-allowlist");
        assert_eq!(exposed, allowed, "{origin}: {head}");
    }

    // The API takes nothing from the asset origin, and the asset origin has no API.
    let item = world.queue("Stay queued", "SLEEP: 5", |_| {});
    let cancel = format!("/api/items/{}/cancel", item.id);
    for origin in [own.clone(), format!("http://localhost:{}", site.port()), "null".into()] {
        let headers = format!("Host: {}\r\nOrigin: {origin}\r\n", daemon.addr);
        let (status, body) = http_with(daemon.addr, "POST", &cancel, &headers, None).await;
        assert_eq!(status, 403, "{origin}: {body}");
    }
    // A browser that sends no Origin, as a plugin may, is still told apart from `aeon` and curl.
    for (from, refused) in [("same-site", true), ("cross-site", true), ("same-origin", false)] {
        let headers = format!("Host: {}\r\nSec-Fetch-Site: {from}\r\n", daemon.addr);
        let unknown = "/api/items/99/cancel";
        let (status, body) = http_with(daemon.addr, "POST", unknown, &headers, None).await;
        assert_eq!(status == 403, refused, "{from}: {status} {body}");
        let (status, _) = http_with(daemon.addr, "GET", "/api/items", &headers, None).await;
        assert_eq!(status, 200, "reading changes nothing: {from}");
    }
    assert_eq!(http(site, "POST", &cancel, None).await.0, 405, "files are only read");
    assert_eq!(http(site, "GET", "/api/items", None).await.0, 404);
    let rebound = "Host: rebound.example\r\n";
    let (status, _, _) = exchange(site, "GET", "/orchestrator/data.json", rebound, None).await;
    assert_eq!(status, 403);

    let (_, head, _) = get(daemon.addr, "/", "").await;
    assert!(head.contains(&format!("frame-src {own};")), "{head}");
    assert!(!head.contains(&format!("script-src {own}")), "{head}");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_files_of_a_shelf_are_served_and_ranges_are_exact() {
    let world = World::new("assets-files", Delivery::Local);
    publish(&world, "clip one/run.webm", b"0123456789");
    let daemon = world.start().await;
    let site = daemon.asset_addr;
    let path = "/orchestrator/clip%20one/run.webm";
    let (status, head, body) = get(site, path, "").await;
    assert_eq!((status, body.as_str()), (200, "0123456789"));
    assert!(head.contains("accept-ranges: bytes") && head.contains("video/webm"), "{head}");
    assert!(head.contains("cache-control: no-cache"), "{head}");
    let (status, head, body) = get(site, path, "Range: bytes=2-5\r\n").await;
    assert_eq!((status, body.as_str()), (206, "2345"));
    assert!(head.contains("content-range: bytes 2-5/10"), "{head}");
    let (status, head, _) = get(site, path, "Range: bytes=10-\r\n").await;
    assert_eq!(status, 416);
    assert!(head.contains("content-range: bytes */10"), "{head}");
    let (_, head, _) = get(site, &format!("{path}?download=1"), "").await;
    assert!(head.contains("content-disposition: attachment"), "{head}");

    for outside in [
        "/orchestrator/../../aeon.db",
        "/orchestrator/..%2F..%2Faeon.db",
        "/orchestrator/%2e%2e/%2e%2e/aeon.db",
        "/orchestrator/%2Fetc%2Fpasswd",
        "/..%2F/aeon.db",
        "/%2e%2e/aeon.db",
        "/orchestrator/clip%20one",
        "/orchestrator/clip%20one/",
        "/orchestrator/x%00",
        "/orchestrator/",
        "/1/run.webm",
        "/",
    ] {
        let (status, _, body) = get(site, outside, "").await;
        assert_eq!(status, 404, "{outside}: {body}");
        assert!(!body.contains("SQLite") && !body.contains("root:"), "{outside}");
    }
    daemon.stop().await.unwrap();
}

/// Aeon's rule stands first in a page shown on a card, and the page is otherwise whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_shown_still_is_whole_and_as_powerless() {
    let world = World::new("assets-still", Delivery::Local);
    let rest = format!("<p>{}</p>", "x".repeat(200_000));
    publish(&world, "page.html", format!("<!doctype html>{rest}").as_bytes());
    publish(&world, "clip.webm", b"0123456789");
    let daemon = world.start().await;
    let site = daemon.asset_addr;

    let (_, plain, _) = get(site, "/orchestrator/page.html", "").await;
    let (status, head, body) =
        get(site, "/orchestrator/page.html?still=1", "Range: bytes=0-3\r\n").await;
    assert_eq!(status, 200, "a part of a page that was changed is of no use");
    let rule =
        body.strip_prefix("<!doctype html><style>").and_then(|page| page.strip_suffix(&rest));
    assert!(rule.is_some_and(|rule| rule.ends_with("</style>")), "{}", &body[..400]);
    assert!(head.contains(&format!("content-length: {}\r\n", body.len())), "{head}");
    let policy = |head: &str| {
        head.lines().find(|line| line.starts_with("content-security-policy:")).map(str::to_owned)
    };
    assert!(policy(&head).is_some() && policy(&head) == policy(&plain), "{head}");

    let (_, _, body) = get(site, "/orchestrator/clip.webm?still=1", "").await;
    assert_eq!(body, "0123456789", "only pages are changed");
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proxied_app_needs_a_second_origin_for_agent_files() {
    let world = World::new("assets-proxy", Delivery::Local);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"/>"#;
    publish(&world, "upgrade.svg", svg.as_bytes());
    let store = world.store();
    let app = "https://aeon.example.ts.net:8443";
    store.set_setting("allow_origin", app).unwrap();
    assert!(store.set_setting("asset_origin", "aeon.example.ts.net:8443").is_err());
    let proxied = "Host: aeon.example.ts.net:8443\r\n";

    let daemon = world.start().await;
    let (status, body) = http_with(daemon.addr, "GET", "/api/assets", proxied, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["origin"], Value::Null, "never the app's own origin: {body}");
    assert_eq!(body["shelves"][0]["assets"][0]["path"], "upgrade.svg");
    daemon.stop().await.unwrap();

    let files = "https://aeon.example.ts.net:10000";
    store.set_setting("asset_origin", files).unwrap();
    let daemon = world.start().await;
    let (status, body) = http_with(daemon.addr, "GET", "/api/assets", proxied, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["origin"], files);
    let asset = &body["shelves"][0]["assets"][0];
    let path = format!("/{}", asset["src"].as_str().unwrap());
    let headers = format!("Host: aeon.example.ts.net:10000\r\nOrigin: {app}\r\n");
    let (status, head, bytes) = exchange(daemon.asset_addr, "GET", &path, &headers, None).await;
    assert_eq!((status, bytes.as_str()), (200, svg));
    assert!(head.contains("content-type: image/svg+xml\r\n"), "{head}");
    assert!(head.contains("content-security-policy: sandbox;"), "{head}");
    assert!(head.contains(&format!("access-control-allow-origin: {app}\r\n")), "{head}");
    assert_eq!(exchange(daemon.asset_addr, "GET", "/api/status", &headers, None).await.0, 404);
    let (status, head, _) = exchange(daemon.addr, "GET", "/", proxied, None).await;
    assert_eq!(status, 200);
    assert!(head.contains(&format!("img-src 'self' data: {files};")), "{head}");
    let posing = format!("{proxied}Origin: {files}\r\n");
    assert_eq!(http_with(daemon.addr, "GET", "/api/status", &posing, None).await.0, 403);
    daemon.stop().await.unwrap();

    store.set_setting("asset_origin", "https://AEON.example.ts.net:8443").unwrap();
    let daemon = world.start().await;
    let (status, body) = http_with(daemon.addr, "GET", "/api/assets", proxied, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["origin"], Value::Null, "{body}");
    assert_eq!(body["shelves"][0]["assets"][0]["path"], "upgrade.svg");
    daemon.stop().await.unwrap();
}
