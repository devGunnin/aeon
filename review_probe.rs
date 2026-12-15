mod common;
use aeon::model::Delivery;
use common::*;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn lines(p: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(p).unwrap_or_default().lines().map(str::to_owned).collect()
}
async fn settled(addr: SocketAddr) -> (Value, usize, Duration) {
    let t = Instant::now();
    let mut polls = 0;
    loop {
        polls += 1;
        let (s, b) = http(addr, "GET", "/api/engines", None).await;
        assert_eq!(s, 200, "{b}");
        if b["checking"] != true { return (b, polls, t.elapsed()); }
        assert!(t.elapsed() < Duration::from_secs(12));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
fn alive(pid: &str) -> bool { std::path::Path::new(&format!("/proc/{pid}")).exists() }

#[tokio::test(flavor = "multi_thread")]
async fn p1_concurrent_requests_share_one_probe() {
    let mut w = World::new("rv-share", Delivery::Local);
    std::os::unix::fs::symlink(fake_dir().join("tau"), w.bin.join("tau")).unwrap();
    w.tau = w.bin.join("tau");
    let log = w.root.join("calls");
    script(&w.bin.join("claude"), &format!("#!/bin/sh\necho $$ >> {}\nsleep 1\necho '{{\"loggedIn\":true,\"authMethod\":\"oauth_token\",\"apiProvider\":\"firstParty\"}}'\n", log.display()));
    let d = w.start().await;
    let mut js = tokio::task::JoinSet::new();
    let a = d.addr;
    for _ in 0..30 { js.spawn(async move { let t = Instant::now(); let r = http(a, "GET", "/api/engines", None).await; (r.1["checking"].clone(), t.elapsed()) }); }
    let mut slow = Duration::ZERO;
    while let Some(r) = js.join_next().await { let r = r.unwrap(); slow = slow.max(r.1); }
    let (b, polls, took) = settled(a).await;
    println!("P1 30 concurrent: slowest request {slow:?}; claude spawned {} time(s); settled {polls} polls {took:?}", lines(&log).len());
    println!("P1 oauth_token verdict: {}", b["engines"][0]);
    tokio::time::sleep(Duration::from_millis(10500)).await;
    let (_, b) = http(a, "GET", "/api/engines", None).await;
    println!("P1 after 10.5s: checking={} (spawns {})", b["checking"], lines(&log).len());
    d.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p2_timed_out_probe_and_its_child() {
    let mut w = World::new("rv-hang", Delivery::Local);
    std::os::unix::fs::symlink(fake_dir().join("tau"), w.bin.join("tau")).unwrap();
    w.tau = w.bin.join("tau");
    let log = w.root.join("pids");
    script(&w.bin.join("claude"), &format!("#!/bin/sh\necho $$ >> {0}\nsleep 47 &\necho $! >> {0}\nwait\n", log.display()));
    script(&w.bin.join("codex"), "#!/bin/sh\nprintf '\\377\\376 garbage'\nexit 0\n");
    let d = w.start().await;
    let (b, _, took) = settled(d.addr).await;
    for e in b["engines"].as_array().unwrap() { println!("P2 {} {} {}", e["id"], e["state"], e["reason"]); }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = lines(&log);
    println!("P2 settled in {took:?}; wrapper alive={} its child alive={}", alive(&p[0]), alive(&p[1]));
    d.stop().await.unwrap();
    println!("P2 after daemon.stop: child alive={}", alive(&p[1]));
    let _ = std::process::Command::new("kill").arg(&p[1]).status();
}

#[tokio::test(flavor = "multi_thread")]
async fn p3_serve_process_stopped_mid_probe() {
    let w = World::new("rv-stop", Delivery::Local);
    let log = w.root.join("pids");
    script(&w.bin.join("claude"), &format!("#!/bin/sh\necho $$ >> {0}\nsleep 48 &\necho $! >> {0}\nwait\n", log.display()));
    let path = std::env::join_paths([w.bin.clone(), fake_dir()].into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    for sig in ["-TERM", "-INT"] {
        let _ = std::fs::remove_file(&log);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port(); drop(l);
        let mut c = std::process::Command::new(aeon_bin()).args(["serve", "--port", &port.to_string()]).env("AEON_HOME", &w.home).env("PATH", &path).spawn().unwrap();
        let a: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let t = Instant::now();
        while std::net::TcpStream::connect(a).is_err() { assert!(t.elapsed().as_secs() < 8, "no listen"); std::thread::sleep(Duration::from_millis(50)); }
        http(a, "GET", "/api/engines", None).await;
        while lines(&log).len() < 2 { assert!(t.elapsed().as_secs() < 12); std::thread::sleep(Duration::from_millis(20)); }
        let p = lines(&log);
        let t = Instant::now();
        std::process::Command::new("kill").args([sig, &c.id().to_string()]).status().unwrap();
        let s = c.wait().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        println!("P3 {sig}: daemon exit {s} in {:?}; wrapper alive={} child alive={}", t.elapsed(), alive(&p[0]), alive(&p[1]));
        let _ = std::process::Command::new("kill").arg(&p[1]).status();
    }
}

async fn put(a: SocketAddr, b: Value) -> (u16, Value) { http(a, "PUT", "/api/settings", Some(b)).await }
fn got(b: &Value, k: &str) -> String { b["settings"].as_array().unwrap().iter().find(|s| s["key"] == k).unwrap()["value"].as_str().unwrap().into() }

#[tokio::test(flavor = "multi_thread")]
async fn p4_settings_batches() {
    for (name, ddl) in [
        ("ignore-model", "CREATE TRIGGER t BEFORE INSERT ON settings WHEN NEW.key='orchestrator_model' BEGIN SELECT RAISE(IGNORE); END;"),
        ("abort-model", "CREATE TRIGGER t BEFORE INSERT ON settings WHEN NEW.key='orchestrator_model' BEGIN SELECT RAISE(ABORT,'disk gone'); END;"),
        ("rewrite-model", "CREATE TRIGGER t AFTER INSERT ON settings WHEN NEW.key='orchestrator_model' BEGIN UPDATE settings SET value='other' WHERE key=NEW.key; END;"),
        ("event-log-fails", "CREATE TRIGGER t BEFORE INSERT ON events WHEN NEW.kind='setting' BEGIN SELECT RAISE(ABORT,'no log'); END;"),
    ] {
        let w = World::new(&format!("rv-{name}"), Delivery::Local);
        let d = w.start().await;
        let c = rusqlite::Connection::open(w.home.join("aeon.db")).unwrap();
        c.execute_batch(ddl).unwrap();
        let n = |c: &rusqlite::Connection| c.query_row("SELECT count(*) FROM events WHERE kind='setting'", [], |r| r.get::<_, i64>(0)).unwrap();
        let before = n(&c);
        let (s, b) = put(d.addr, json!({"orchestrator_engine":"codex","orchestrator_model":"custom","orchestrator_effort":"low"})).await;
        let (_, now) = http(d.addr, "GET", "/api/settings", None).await;
        println!("P4 {name}: {s} {} -> {}/{}/{} events+{}", b["error"], got(&now,"orchestrator_engine"), got(&now,"orchestrator_model"), got(&now,"orchestrator_effort"), n(&c)-before);
        d.stop().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn p5_restart_mid_turn() {
    let w = World::new("rv-restart", Delivery::Local);
    let d = w.start().await;
    http(d.addr, "POST", "/api/chat", Some(json!({"text":"SLEEP: 2\nSAY: hello"}))).await;
    wait_for("run", || (w.orchestrator_choices().len() == 1).then_some(())).await;
    put(d.addr, json!({"orchestrator_engine":"codex","orchestrator_model":"m"})).await;
    let (_, b) = http(d.addr, "GET", "/api/settings", None).await;
    println!("P5 mid-turn: {}", b["orchestrator"]);
    d.stop().await.unwrap();
    let d = w.start().await;
    wait_for("answer", || w.store().chat(Some(0), 50).unwrap().iter().any(|m| m.role == "orchestrator").then_some(())).await;
    println!("P5 choices across restart: {:?}", w.orchestrator_choices());
    d.stop().await.unwrap();
}
