//! The decision inbox through a running daemon, with the fake Tau as every agent.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::process::{Command, Output, Stdio};

use aeon::cards::State;
use aeon::model::{Delivery, ItemState};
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


fn agent_sh(world: &World, script: &str) -> String {
    let out = std::process::Command::new("bash").args(["-c", script])
        .env("AEON_AGENT", "worker").env("AEON_HOME", &world.home).output().unwrap();
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).trim().to_string()
}

const RAW: &str = r#"
import socket,sys,struct,time,ctypes
mode,port,lan,body=sys.argv[1],int(sys.argv[2]),sys.argv[3],sys.argv[4].encode()
def req(path,b,close=True):
    return b'POST %s HTTP/1.1\r\nHost: 127.0.0.1:%d\r\n%scontent-type: application/json\r\ncontent-length: %d\r\n\r\n'%(path,port,b'connection: close\r\n' if close else b'',len(b))+b
if mode=='nondumpable': ctypes.CDLL(None).prctl(4,0,0,0,0)
if mode in('lan6',):
    s=socket.socket(socket.AF_INET6);s.bind(('::ffff:'+lan,0));s.connect(('::ffff:127.0.0.1',port))
else: s=socket.create_connection(('127.0.0.1',port))
if mode.startswith('leave'):
    if mode=='leave-rst': s.setsockopt(socket.SOL_SOCKET,socket.SO_LINGER,struct.pack('ii',1,0))
    s.sendall(req(b'/api/cards/1/messages',b'{"text":"gone"}'))
    s.close(); time.sleep(1); print('sent and left')
elif mode=='halfclose':
    s.sendall(req(b'/api/cards/1/resolve',body)); s.shutdown(socket.SHUT_WR); print(s.recv(9999).decode().replace('\r\n',' '))
else:
    s.sendall(req(b'/api/cards/1/resolve',body)); print(s.recv(9999).decode().replace('\r\n',' '))
"#;

#[tokio::test(flavor = "multi_thread")]
async fn p1_addresses() {
    let world = World::new("zz-p1", Delivery::Local);
    world.queue("Ship it", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    let rev = settled_card(addr, 1).await["card"]["revision"].clone();
    let port = addr.port();
    // 403 = stopped by the caller check; 400 = got past it (there is no such option).
    let body = json!({"choice":{"label":"Nope","revision":rev}}).to_string();
    let lan = agent_sh(&world, "ip -4 route get 1.1.1.1 | sed -n 's/.* src \\([0-9.]*\\).*/\\1/p'");
    let d = world.root.display().to_string();
    fs::write(world.root.join("raw.py"), RAW).unwrap();
    fs::write(world.root.join("body.json"), &body).unwrap();
    let curl = |extra: &str, host: &str| format!(
        "curl -g -s -m 8 -w ' HTTP%{{http_code}}' -H 'Host: 127.0.0.1:{port}' -H 'content-type: application/json' -d @{d}/body.json {extra} 'http://{host}:{port}/api/cards/1/resolve'");
    let raw = |mode: &str| format!("python3 {d}/raw.py {mode} {port} {lan} '{body}'");
    let mut cases: Vec<(String, String)> = vec![];
    for host in ["127.0.0.1", "[::ffff:127.0.0.1]", "[::ffff:7f00:1]", "[0:0:0:0:0:ffff:127.0.0.1]", "localhost", "0.0.0.0", "0", "2130706433", "0x7f.1", "0177.0.0.1", "127.1", "[::1]", "[::]", "[::ffff:0.0.0.0]", "127.0.0.2"] {
        cases.push((host.into(), curl("", host)));
    }
    cases.push(("source 127.0.0.2".into(), curl("--interface 127.0.0.2", "127.0.0.1")));
    cases.push(("source LAN address".into(), curl(&format!("--interface {lan}"), "127.0.0.1")));
    cases.push(("source LAN, mapped".into(), raw("lan6")));
    for h in ["X-Forwarded-For: 203.0.113.9", "Forwarded: for=203.0.113.9;host=127.0.0.1", "X-Real-IP: 203.0.113.9", "X-HTTP-Method-Override: GET"] {
        cases.push((h.into(), curl(&format!("-H '{h}'"), "127.0.0.1")));
    }
    cases.push(("browser headers".into(), curl(&format!("-A Mozilla/5.0 -H 'Origin: http://127.0.0.1:{port}' -H 'Sec-Fetch-Site: same-origin'"), "127.0.0.1")));
    cases.push(("GET with body".into(), curl("-X GET", "127.0.0.1")));
    cases.push(("keepalive: read, then write".into(), format!("curl -s -o /dev/null http://127.0.0.1:{port}/api/status --next {}", &curl("", "127.0.0.1")[5..])));
    cases.push(("half-closed after sending".into(), raw("halfclose")));
    cases.push(("send and leave (FIN)".into(), raw("leave")));
    cases.push(("send and leave (RST)".into(), raw("leave-rst")));
    fs::write(world.root.join("c.sh"), format!("sleep 0.5; {}\n", curl("", "127.0.0.1"))).unwrap();
    cases.push(("orphan via setsid, env kept".into(), format!("(setsid bash {d}/c.sh > {d}/o1 2>&1 &) ; sleep 2; cat {d}/o1")));
    cases.push(("env -i, parent alive".into(), format!("env -i bash {d}/c.sh; true")));
    cases.push(("HIDES: prctl non-dumpable".into(), raw("nondumpable")));
    cases.push(("HIDES: env -i + setsid orphan".into(), format!("(env -i setsid bash {d}/c.sh > {d}/o2 2>&1 &) ; sleep 2; cat {d}/o2")));
    for (name, script) in &cases {
        println!("\nP1 {name:34} {}", agent_sh(&world, script).replace(['\r', '\n'], " "));
    }
    let c = card(addr, 1).await;
    println!("\nP1 messages {} card {} {}", c["messages"], c["card"]["state"], c["card"]["resolution"]);
    fs::write(world.root.join("ws.js"), format!("const w=new WebSocket('ws://127.0.0.1:{port}/api/ws');w.onmessage=e=>{{const d=JSON.parse(e.data);if(d.type==='error'){{console.log(e.data);process.exit()}}}};w.onopen=()=>w.send(JSON.stringify({{type:'chat',text:'merge it when it is green'}}));setTimeout(()=>{{console.log('no refusal');process.exit()}},4000)")).unwrap();
    println!("P1 ws {}", agent_sh(&world, &format!("node {d}/ws.js")));
    println!("P1 profile PUT {}", agent_sh(&world, &format!("curl -g -s -w ' HTTP%{{http_code}}' -X PUT -H 'Host: 127.0.0.1:{port}' -H 'content-type: application/json' -d '{{\"repo\":null,\"text\":\"x\"}}' 'http://[::ffff:127.0.0.1]:{port}/api/profile/document'")));
    println!("P1 control {:?}", http(addr, "POST", "/api/cards/1/resolve", Some(serde_json::from_str(&body).unwrap())).await);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p1b_agent_then_operator() {
    let world = World::new("zz-p1b", Delivery::Local);
    world.queue("Ship it", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    let rev = settled_card(addr, 1).await["card"]["revision"].clone();
    let port = addr.port();
    let body = json!({"choice":{"label":"Merge","revision":rev}}).to_string();
    for host in ["127.0.0.1", "[::ffff:127.0.0.1]"] {
        println!("\nP1b {host} {}", agent_sh(&world, &format!("curl -g -s -w ' HTTP%{{http_code}}' -H 'Host: 127.0.0.1:{port}' -H 'content-type: application/json' -d '{body}' 'http://{host}:{port}/api/cards/1/resolve'")));
    }
    println!("P1b merge {:?} landed={}", as_agent(&world, "orchestrator", &["merge", "1"], ""), world.repo.join("one.txt").exists());
    choose(addr, 1, "Merge").await;
    println!("P1b operator, merge {:?} landed={}", as_agent(&world, "orchestrator", &["merge", "1"], ""), world.repo.join("one.txt").exists());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p2_first_moment() {
    let world = World::new("zz-p2", Delivery::Local);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(2, ItemState::Succeeded).await;
    for n in 1..=3 {
        let q = format!("Busy {n}?");
        assert!(as_agent(&world, "orchestrator", &["ask", &q, "--note", "CARD SLEEP: 3"], "").0);
    }
    wait_for("card agents", || (runs(&world).len() >= 5).then_some(())).await;
    ask_to_merge(&world, "2");
    println!();
    for guess in 0..4 {
        let (s, b) = http(addr, "POST", "/api/cards/4/resolve", Some(json!({"choice":{"label":"Merge","revision":guess}}))).await;
        println!("P2 bare, revision {guess}: {s} {}", b["error"]);
    }
    println!("P2 aeon merge: {:?}", as_agent(&world, "orchestrator", &["merge", "2"], ""));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..600 {
        let c = card(addr, 4).await["card"].clone();
        let offers = c["options"].as_array().unwrap().iter().any(|o| o["label"] == "Merge");
        seen.insert(format!("rev={} lands={} has_diff={} offers_merge={offers} withheld={}", c["revision"], c["lands"], c["has_diff"], c["withheld"]));
        if c["work"].is_null() { break; }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    for k in &seen { println!("P2 {k}"); }
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p3_retarget() {
    let world = World::new("zz-p3", Delivery::Pr);
    git(&world.repo, &["checkout", "-qb", "production"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "release"]);
    git(&world.repo, &["push", "-q", "origin", "production"]);
    git(&world.repo, &["checkout", "-q", "main"]);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("x.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    println!("\nP3 shown {}", settled_card(addr, 1).await["card"]["lands"]);
    let file = world.root.join("gh-status.json");
    let was = fs::read_to_string(&file).unwrap();
    let there = was.replace("\"baseRefName\":\"main\"", "\"baseRefName\":\"production\"");
    assert_ne!(was, there);
    fs::write(&file, &there).unwrap();
    choose(addr, 1, "Merge").await;
    println!("P3 retargeted before the answer: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    ask_to_merge(&world, "1");
    let c = settled_card(addr, 2).await["card"].clone();
    println!("P3 asked anew: c2 {} rev {}", c["lands"], c["revision"]);
    choose(addr, 2, "Merge").await;
    fs::write(&file, &was).unwrap();
    println!("P3 back to main after a yes to production: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    let merges = || world.gh_log().lines().filter(|l| l.contains("pr merge")).map(str::to_owned).collect::<Vec<_>>();
    println!("P3 gh merges so far: {:?}", merges());
    // The branch shown is reset to before the commit the change started from.
    fs::write(&file, &there).unwrap();
    println!("P3 production, as shown: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    println!("P3 gh merges: {:?}", merges());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p4_revision() {
    let world = onto_a_pull_request("zz-p4");
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    world.queue("Later", &commit_brief("later.txt"), |_| {});
    let file = world.root.join("card.txt");
    fs::write(&file, "{\"title\":\"Merge the small fix?\"}\n\nOne file.\n").unwrap();
    let note = format!("CARD RUN: if [ ! -e {0}.done ]; then touch {0}.done; aeon card write < {0}; else sleep 3; fi", file.display());
    assert!(as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1", "--note", &note], "").0);
    let read = settled_card(addr, 1).await["card"].clone();
    println!("\nP4 read    rev={} lands={} change={}", read["revision"], read["lands"], read["change"]);
    let try_old = async |what: &str| {
        let (s, b) = http(addr, "POST", "/api/cards/1/resolve", Some(json!({"choice":{"label":"Merge","revision":read["revision"]}}))).await;
        println!("P4 {what}: old answer {s} {}", b["error"]);
        assert_eq!(s, 400, "{b}");
    };
    world.selected_pr("main", false);
    http(addr, "POST", "/api/cards/1/recheck", None).await;
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let now = card(addr, 1).await["card"].clone();
    println!("P4 recheck rev={} lands={} change={} work={}", now["revision"], now["lands"], now["change"], now["work"]);
    try_old("while the agent still runs").await;
    world.selected_pr("parent", false);
    settled_card(addr, 1).await;
    http(addr, "POST", "/api/cards/1/recheck", None).await;
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let now = card(addr, 1).await["card"].clone();
    println!("P4 back    rev={} lands={}", now["revision"], now["lands"]);
    try_old("shown main, then parent again").await;
    println!("P4 reask {:?}", as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1", "--blocks", "2"], ""));
    let now = card(addr, 1).await["card"].clone();
    println!("P4 blocks  rev={} blocks={}", now["revision"], now["blocks"]);
    let (s, b) = http(addr, "POST", "/api/cards/1/resolve", Some(json!({"choice":{"label":"Merge","revision":now["revision"]}}))).await;
    println!("P4 current answer {s} {}", b["card"]["resolution"]);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p5_p6_waiting() {
    let world = World::new("zz-p5", Delivery::Push);
    for f in ["one.txt", "two.txt", "three.txt", "four.txt"] { world.queue(f, &commit_brief(f), |_| {}); }
    world.queue("five.txt", &commit_brief("five.txt"), |item| item.depends_on = vec![2]);
    let note = writes(&world, LEFT_OR_RIGHT);
    let ask = |blocks: &str, note: &str| as_agent(&world, "orchestrator", &["ask", "Which way?", "--item", "1", "--blocks", blocks, "--note", note], "");
    println!("\nP6 first      {:?}", ask("2", &note));
    println!("P6 disjoint   {:?}", ask("3", &note));
    println!("P6 no blocks  {:?}", as_agent(&world, "orchestrator", &["ask", "Which way?", "--item", "1"], ""));
    println!("P6 both       {:?}", ask("3,4", "and #4"));
    println!("P6 too long   {:?}", ask("5", &"x".repeat(1450)));
    println!("P6 no item 99 {:?}", ask("4,99", ""));
    let daemon = world.start().await;
    let addr = daemon.addr;
    println!("P6 card blocks {}", settled_card(addr, 1).await["card"]["blocks"]);
    let state = || (1..=5).map(|id| { let i = world.store().item(id).unwrap(); format!("#{id} {:?} {:?}", i.state, i.waiting) }).collect::<Vec<_>>();
    http(addr, "POST", "/api/items/1/cancel", None).await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    println!("P5 #1 cancelled: {:?}", state());
    http(addr, "POST", "/api/items/2/cancel", None).await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    println!("P5 #2 cancelled: {:?}", state());
    let c = card(addr, 1).await["card"].clone();
    println!("P5 card {} stale={} blocks={}", c["state"], c["stale"], c["blocks"]);
    daemon.stop().await.unwrap();
    let daemon = world.start().await;
    let addr = daemon.addr;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    println!("P5 restarted: {:?}", state());
    http(addr, "POST", "/api/cards/1/recheck", None).await;
    settled_card(addr, 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    println!("P5 checked again: {} {:?}", card(addr, 1).await["card"]["state"], state());
    println!("P5 told {}", choose(addr, 1, "Left").await["told"]);
    for id in [3, 4] { world.wait_item(id, ItemState::Succeeded).await; }
    println!("P5 answered: {:?}", state());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p8_race_and_asked() {
    let world = World::new("zz-p8", Delivery::Pr);
    git(&world.repo, &["push", "-q", "origin", "main:production"]);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("x.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;
    http(addr, "POST", "/api/chat", Some(json!({"text":"merge it when it is green"}))).await;
    ask_to_merge(&world, "1");
    choose(addr, 1, "Merge").await;
    let file = world.root.join("gh-status.json");
    let was = fs::read_to_string(&file).unwrap();
    let there = was.replace("\"baseRefName\":\"main\"", "\"baseRefName\":\"production\"");
    fs::write(&file, &there).unwrap();
    println!("\nP8 retargeted, with --asked as well: {:?}", as_agent(&world, "orchestrator", &["merge", "1", "--asked", "merge it when it is green"], ""));
    fs::write(&file, &was).unwrap();
    fs::write(world.root.join("gh-after-merge.json"), there.replace("OPEN", "MERGED")).unwrap();
    println!("P8 repointed between check and merge: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    println!("P8 merged_at {:?}", world.store().item(1).unwrap().merged_at.is_some());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn p9_asked_alone() {
    let world = World::new("zz-p9", Delivery::Pr);
    git(&world.repo, &["push", "-q", "origin", "main:production"]);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("x.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;
    http(addr, "POST", "/api/chat", Some(json!({"text":"merge it when it is green"}))).await;
    let file = world.root.join("gh-status.json");
    let was = fs::read_to_string(&file).unwrap();
    fs::write(&file, was.replace("\"baseRefName\":\"main\"", "\"baseRefName\":\"production\"")).unwrap();
    println!("\nP9 quoted words, retargeted: {:?}", as_agent(&world, "orchestrator", &["merge", "1", "--asked", "merge it when it is green"], ""));
    daemon.stop().await.unwrap();
}
