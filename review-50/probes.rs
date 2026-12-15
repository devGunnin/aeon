
fn bus_curl(world: &World, url: &str, host: &str, body: &str) -> (bool, String) {
    let out = Command::new("curl")
        .args(["-s", "-w", " HTTP%{http_code}", "-H", &format!("Host: {host}"), "-H", "content-type: application/json", "-d", body, url])
        .env("AEON_AGENT", "worker").env("AEON_HOME", &world.home)
        .output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p1_mapped_address() {
    let world = World::new("rv-p1", Delivery::Local);
    world.queue("Ship it", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    let rev = settled_card(addr, 1).await["card"]["revision"].clone();
    let body = json!({"choice":{"label":"Merge","revision":rev}}).to_string();
    let port = addr.port();
    let host = format!("127.0.0.1:{port}");
    println!("P1 plain:  {:?}", bus_curl(&world, &format!("http://127.0.0.1:{port}/api/cards/1/resolve"), &host, &body));
    println!("P1 mapped: {:?}", bus_curl(&world, &format!("http://[::ffff:127.0.0.1]:{port}/api/cards/1/resolve"), &host, &body));
    println!("P1 state {}", card(addr, 1).await["card"]["resolution"]);
    println!("P1 merge {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p2_cancelled_owner() {
    let world = World::new("rv-p2", Delivery::Push);
    for f in ["one.txt", "two.txt"] { world.queue(f, &commit_brief(f), |_| {}); }
    let note = writes(&world, LEFT_OR_RIGHT);
    println!("P2 {:?}", as_agent(&world, "orchestrator", &["ask", "Which way?", "--item", "1", "--blocks", "2", "--note", &note], ""));
    let daemon = world.start().await;
    let addr = daemon.addr;
    settled_card(addr, 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    println!("P2 #2 before: {:?} {:?}", world.store().item(2).unwrap().state, world.store().item(2).unwrap().waiting);
    let turns = quiet_orchestrator(&world).await;
    println!("P2 cancel {}", http(addr, "POST", "/api/items/1/cancel", None).await.0);
    let two = world.wait_item(2, ItemState::Succeeded).await;
    let c = card(addr, 1).await;
    println!("P2 #2 after: {:?}; card state={} why={} told={}", two.state, c["card"]["state"], c["card"]["settled_why"], c["card"]["told"]);
    quiet_orchestrator(&world).await;
    let heard = world.orchestrator_prompts();
    println!("P2 orchestrator turns {} -> {}; mentions c1: {}", turns, heard.len(), heard[turns.min(heard.len())..].concat().contains("c1"));
    for p in &heard[turns.min(heard.len())..] { println!("P2 heard: {}", p.lines().filter(|l| l.contains("#1") || l.contains("#2") || l.contains("c1")).collect::<Vec<_>>().join(" | ")); }
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p3_dedupe_blocks() {
    let world = World::new("rv-p3", Delivery::Push);
    for f in ["one.txt", "two.txt", "three.txt"] { world.queue(f, &commit_brief(f), |_| {}); }
    let note = writes(&world, LEFT_OR_RIGHT);
    println!("P3 a {:?}", as_agent(&world, "orchestrator", &["ask", "Which way?", "--item", "1", "--blocks", "2", "--note", &note], ""));
    println!("P3 b {:?}", as_agent(&world, "orchestrator", &["ask", "Which way?", "--item", "1", "--blocks", "2,3", "--note", "#3 needs it as well"], ""));
    let daemon = world.start().await;
    let three = world.wait_item(3, ItemState::Succeeded).await;
    println!("P3 #3 {:?}; blocks {}", three.state, card(daemon.addr, 1).await["card"]["blocks"]);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p4_retarget() {
    let world = World::new("rv-p4", Delivery::Pr);
    // `production` has everything `main` has, and one commit more.
    git(&world.repo, &["checkout", "-qb", "production"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "release"]);
    git(&world.repo, &["push", "-q", "origin", "production"]);
    git(&world.repo, &["checkout", "-q", "main"]);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("x.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    println!("P4 lands {}", settled_card(addr, 1).await["card"]["lands"]);
    choose(addr, 1, "Merge").await;
    let file = world.root.join("gh-status.json");
    let was = fs::read_to_string(&file).unwrap();
    fs::write(&file, was.replace("\"baseRefName\":\"main\"", "\"baseRefName\":\"production\"")).unwrap();
    println!("P4 merge {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    println!("P4 gh {}", world.gh_log().lines().filter(|l| l.contains("merge")).collect::<String>());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p5_unwritten() {
    let world = World::new("rv-p5", Delivery::Local);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(2, ItemState::Succeeded).await;
    // Every card-agent slot is taken by other cards.
    for n in 1..=3 {
        let q = format!("Busy {n}?");
        assert!(as_agent(&world, "orchestrator", &["ask", &q, "--note", "CARD SLEEP: 30"], "").0);
    }
    wait_for("card agents", || (runs(&world).len() >= 3).then_some(())).await;
    ask_to_merge(&world, "2");
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let c = card(addr, 4).await["card"].clone();
    println!("P5 rev={} work={} lands={} has_diff={} title={} options={}", c["revision"], c["work"], c["lands"], c["has_diff"], c["title"], c["options"]);
    let (s, b) = http(addr, "POST", "/api/cards/4/resolve", Some(json!({"choice":{"label":"Merge","revision":c["revision"]}}))).await;
    println!("P5 resolve {s} {}", b["card"]["resolution"]);
    println!("P5 merge {:?} one={} two={}", as_agent(&world, "orchestrator", &["merge", "2"], ""), world.repo.join("one.txt").exists(), world.repo.join("two.txt").exists());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p6_repin_same_revision() {
    let world = World::new("rv-p6", Delivery::Pr);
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
    assert!(world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat()).0);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    let note = writes(&world, "{\"title\":\"Merge the small fix?\"}\n\nOne file.\n");
    assert!(as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1", "--note", &note], "").0);
    let read = settled_card(addr, 1).await["card"].clone();
    println!("P6 read   rev={} lands={} change={}", read["revision"], read["lands"], read["change"]);
    world.selected_pr("main", false);
    // Any question under the card has its agent look again.
    http(addr, "POST", "/api/cards/1/messages", Some(json!({"text":"Safe?\nCARD SAY: yes"}))).await;
    let now = settled_card(addr, 1).await["card"].clone();
    println!("P6 asked  rev={} lands={} change={}", now["revision"], now["lands"], now["change"]);
    http(addr, "POST", "/api/cards/1/recheck", None).await;
    let now = settled_card(addr, 1).await["card"].clone();
    println!("P6 recheck rev={} lands={} change={} problem={}", now["revision"], now["lands"], now["change"], now["problem"]);
    let (s, b) = http(addr, "POST", "/api/cards/1/resolve", Some(json!({"choice":{"label":"Merge","revision":read["revision"]}}))).await;
    println!("P6 resolve with the revision first read: {s} {}", b["card"]["resolution"]);
    println!("P6 merge {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p7_second_merge_and_moved() {
    let world = World::new("rv-p7", Delivery::Pr);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.queue("Ship it", &pr_brief("x.txt"), |_| {});
    let item = world.wait_item(1, ItemState::Succeeded).await;
    ask_to_merge(&world, "1");
    choose(addr, 1, "Merge").await;
    let branch = fs::read_to_string(world.root.join("gh-branch")).unwrap().trim().to_string();
    // Moved head.
    git(&world.repo, &["fetch", "-q", "origin", &branch]);
    git(&world.repo, &["checkout", "-q", "FETCH_HEAD"]);
    git(&world.repo, &["commit", "--allow-empty", "-qm", "sneaked in"]);
    git(&world.repo, &["push", "-q", "origin", &format!("HEAD:{branch}")]);
    println!("P7 moved: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    git(&world.repo, &["push", "-qf", "origin", &format!("{}:{branch}", item.commit_sha.clone().unwrap())]);
    git(&world.repo, &["checkout", "-q", "main"]);
    println!("P7 back: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    println!("P7 twice: {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    println!("P7 card again: {:?}", as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1"], ""));
    println!("P7 resolve twice: {:?}", http(addr, "POST", "/api/cards/1/resolve", Some(json!({"words":"again"}))).await);
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rv_p8_failed_recheck() {
    let world = World::new("rv-p8", Delivery::Pr);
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
    assert!(world.aeon(&[&["queue", "--repo", "demo"][..], &model, &work].concat()).0);
    let daemon = world.start().await;
    let addr = daemon.addr;
    world.wait_item(1, ItemState::Succeeded).await;
    // Saves once; the recheck then hangs, as a slow or stuck model would.
    let file = world.root.join("card.txt");
    fs::write(&file, "{\"title\":\"Merge the small fix?\"}\n\nOne file.\n").unwrap();
    let note = format!("CARD RUN: if [ ! -e {0}.done ]; then touch {0}.done; aeon card write < {0}; else sleep 20; fi", file.display());
    assert!(as_agent(&world, "orchestrator", &["ask", "--merge", "--item", "1", "--note", &note], "").0);
    let read = settled_card(addr, 1).await["card"].clone();
    println!("P8 read    rev={} lands={} change={}", read["revision"], read["lands"], read["change"]);
    world.selected_pr("main", false);
    http(addr, "POST", "/api/cards/1/recheck", None).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let now = card(addr, 1).await["card"].clone();
    println!("P8 recheck rev={} lands={} change={} work={} title={}", now["revision"], now["lands"], now["change"], now["work"], now["title"]);
    let (s, b) = http(addr, "POST", "/api/cards/1/resolve", Some(json!({"choice":{"label":"Merge","revision":read["revision"]}}))).await;
    println!("P8 resolve with the revision first read: {s} {}", b["card"]["resolution"]);
    println!("P8 merge {:?}", as_agent(&world, "orchestrator", &["merge", "1"], ""));
    daemon.stop().await.unwrap();
}
