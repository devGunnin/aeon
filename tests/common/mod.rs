//! A small world for the end-to-end tests: a bare "remote", the operator's checkout of
//! it, a fake `gh`, and a daemon that runs agents through the fake Pneuma.
#![allow(dead_code)]

use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agora::daemon::{Config, Daemon};
use agora::model::{Delivery, Item, ItemState, NewItem, Repo};
use agora::store::Store;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const OPERATOR_NAME: &str = "Test Operator";
pub const OPERATOR_EMAIL: &str = "operator@example.test";
pub const PR_URL: &str = "https://example.test/demo/pull/7";
pub const SELECTED_PR_URL: &str = "https://example.test/demo/pull/12";
const WAIT: Duration = Duration::from_secs(20);

pub fn worker_notes(result: &str) -> &str {
    let (summary, notes) = result.split_once("\n\n### Worker notes before shipping\n\n").unwrap();
    assert!(summary.starts_with("Shipped ") || summary.starts_with("No new commit shipped."));
    assert!(!notes.is_empty());
    notes
}

pub fn fake_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake")
}

pub fn agora_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_agora"))
}

/// Runs git and returns its trimmed stdout; a failure fails the test.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").args(args).current_dir(dir).output().expect("git runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?} failed in {}: {stderr}", dir.display());
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub struct World {
    pub root: PathBuf,
    pub home: PathBuf,
    pub repo: PathBuf,
    pub remote: PathBuf,
    pub bin: PathBuf,
    pub pneuma: PathBuf,
}

impl World {
    /// A fresh world named after its test, with repo `demo` registered for `delivery`.
    pub fn new(test: &str, delivery: Delivery) -> World {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        let world = World {
            home: root.join("home"),
            repo: root.join("checkout"),
            remote: root.join("remote.git"),
            bin: root.join("bin"),
            pneuma: fake_dir().join("pneuma"),
            root,
        };
        for dir in [&world.home, &world.bin, &world.remote] {
            fs::create_dir_all(dir).unwrap();
        }
        git(&world.remote, &["init", "--bare", "-q", "-b", "main"]);
        git(&world.root, &["clone", "-q", "remote.git", "checkout"]);
        git(&world.repo, &["config", "user.name", OPERATOR_NAME]);
        git(&world.repo, &["config", "user.email", OPERATOR_EMAIL]);
        git(&world.repo, &["checkout", "-q", "-b", "main"]);
        fs::write(world.repo.join("README.md"), "demo\n").unwrap();
        git(&world.repo, &["add", "README.md"]);
        git(&world.repo, &["commit", "-q", "-m", "initial commit"]);
        git(&world.repo, &["push", "-q", "origin", "main"]);
        world.write_fake_gh();
        let repo = Repo {
            name: "demo".into(),
            path: world.repo.to_str().unwrap().into(),
            base: "main".into(),
            delivery,
        };
        world.store().add_repo(&repo).unwrap();
        world
    }

    /// A `gh` that records its arguments and knows no pull request until it made one.
    fn write_fake_gh(&self) {
        let script = format!(
            r#"#!/bin/sh
set -eu
root='{root}'
echo "$*" >> "$root/gh.log"
case "$*" in
    'pr list '*)
        if [ -f "$root/gh-list.json" ]; then cat "$root/gh-list.json"; else echo '[]'; fi ;;
    'pr view 12 '*--jq*) echo feature ;;
    'pr view 12 '*|'pr view {SELECTED_PR_URL} '*)
        head=$(git --git-dir="$root/remote.git" rev-parse refs/heads/feature)
        sed "s/@PR_HEAD@/$head/" "$root/gh-selected.json" ;;
    'pr view 7 '*|'pr view {PR_URL} '*)
        if [ ! -f "$root/gh-branch" ]; then cat "$root/gh-status.json"; exit 0; fi
        branch=$(cat "$root/gh-branch")
        head=$(git --git-dir="$root/remote.git" rev-parse "refs/heads/$branch")
        sed "s/@PR_HEAD@/$head/" "$root/gh-status.json" ;;
    'pr view '*headRefOid*) cat "$root/gh-status.json" ;;
    'pr view '*headRefName*) echo feature ;;
    'pr view '*)
        if [ -f "$root/gh-legacy-url" ]; then
            cat "$root/gh-legacy-url"
        else
            grep -q '^pr create ' "$root/gh.log" && echo '{PR_URL}'
        fi ;;
    'pr create '*)
        echo "$4" > "$root/gh-branch"
        printf '{{"number":7,"url":"{PR_URL}","isCrossRepository":false,"state":"OPEN","headRefName":"%s","headRefOid":"@PR_HEAD@","baseRefName":"%s"}}\n' "$4" "$6" > "$root/gh-status.json"
        echo 'Creating pull request'
        echo '{PR_URL}' ;;
    'pr merge {SELECTED_PR_URL} '*)
        sed 's/"state":"OPEN"/"state":"MERGED"/' "$root/gh-selected.json" > "$root/gh-merged.json"
        mv "$root/gh-merged.json" "$root/gh-selected.json" ;;
    'pr merge '*)
        if [ -f "$root/gh-after-merge.json" ]; then
            cp "$root/gh-after-merge.json" "$root/gh-status.json"
        else
            sed 's/"state":"OPEN"/"state":"MERGED"/' "$root/gh-status.json" > "$root/gh-merged.json"
            mv "$root/gh-merged.json" "$root/gh-status.json"
        fi ;;
    *) echo "unexpected gh arguments: $*" >&2; exit 1 ;;
esac
"#,
            root = self.root.display()
        );
        let path = self.bin.join("gh");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn gh_log(&self) -> String {
        fs::read_to_string(self.root.join("gh.log")).unwrap_or_default()
    }

    pub fn selected_pr(&self, base: &str, fork: bool) {
        assert_ne!(base, "feature", "the fixture needs distinct head and base branches");
        let pr = serde_json::json!({
            "number": 12, "state": "OPEN", "url": SELECTED_PR_URL,
            "headRefName": "feature", "baseRefName": base, "isCrossRepository": fork,
            "headRefOid": "@PR_HEAD@",
        });
        fs::write(self.root.join("gh-selected.json"), pr.to_string()).unwrap();
    }

    pub fn delay_worktree_removal(&self) {
        let path = self.bin.join("git");
        fs::write(
            &path,
            r#"#!/bin/sh
set -eu
PATH=${PATH#*:}
if [ "${3:-} ${4:-}" = 'worktree remove' ]; then sleep 1; fi
exec git "$@"
"#,
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the fake Pneuma was sent as the orchestrator, one entry per run.
    pub fn orchestrator_prompts(&self) -> Vec<String> {
        let log = fs::read_to_string(self.home.join("fake-pneuma.log")).unwrap_or_default();
        log.split("=== session=").skip(1).map(str::to_string).collect()
    }

    pub fn store(&self) -> Store {
        Store::open(&self.home.join("agora.db")).unwrap()
    }

    pub async fn start(&self) -> Daemon {
        self.start_with_web(None).await
    }

    pub async fn start_with_web(&self, web_dir: Option<PathBuf>) -> Daemon {
        let config = Config {
            home: self.home.clone(),
            port: 0,
            pneuma: self.pneuma.clone(),
            tick: Duration::from_millis(30),
            path_prefix: vec![self.bin.clone(), fake_dir()],
            agora_dir: agora_bin().parent().unwrap().to_path_buf(),
            web_dir,
            allow_origins: None,
            usage_every: None,
        };
        Daemon::start(config).await.unwrap()
    }

    /// Queues an item for `demo` whose brief is the given directive lines.
    pub fn queue(&self, title: &str, brief: &str, change: impl FnOnce(&mut NewItem)) -> Item {
        let mut new = NewItem {
            repo: "demo".into(),
            title: title.into(),
            brief: brief.into(),
            engine: "claude-code".into(),
            model: "opus".into(),
            effort: "high".into(),
            ..NewItem::default()
        };
        change(&mut new);
        self.store().queue_item(&new).unwrap().0
    }

    /// Runs the real `agora` binary against this world's home, with the fake `gh`.
    pub fn agora(&self, args: &[&str]) -> (bool, String) {
        let path = std::env::join_paths(
            std::iter::once(self.bin.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        );
        // Act as the operator even when the suite itself runs inside an Agora agent.
        let output = Command::new(agora_bin())
            .arg("--home")
            .arg(&self.home)
            .args(args)
            .env("PATH", path.unwrap())
            .env_remove("AGORA_AGENT")
            .env_remove("PNEUMA_BUS")
            .env_remove("PNEUMA_RUN")
            .env_remove("PNEUMA_PARENT")
            .output()
            .expect("agora runs");
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8_lossy(&text).trim().to_string())
    }

    /// Waits until the item exists and reaches `state`, and returns it.
    pub async fn wait_item(&self, id: i64, state: ItemState) -> Item {
        let store = self.store();
        let deadline = Instant::now() + WAIT;
        loop {
            let last = store.item(id).ok();
            if let Some(item) = last.clone().filter(|item| item.state == state) {
                return item;
            }
            assert!(Instant::now() < deadline, "item #{id} never became {state:?}: {last:#?}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// A brief that makes the fake agent commit `file` with the repository's identity.
pub fn commit_brief(file: &str) -> String {
    format!(
        "RUN: echo content > {file} && git add {file} && git commit -q -m 'add {file}'\nSAY: added {file}"
    )
}

/// Polls until `check` returns a value; panics with `what` after the deadline.
pub async fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// One HTTP request to the daemon; returns the status and the JSON body.
pub async fn http(addr: SocketAddr, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let headers = format!("Host: {addr}\r\n");
    http_with(addr, method, path, &headers, body).await
}

pub async fn http_with(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let (status, _, body) = exchange(addr, method, path, headers, body).await;
    let json = serde_json::from_str(&body).unwrap_or(Value::String(body));
    (status, json)
}

/// `http_with` as text: the status, the header block in lower case and the body.
pub async fn exchange(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &str,
    body: Option<Value>,
) -> (u16, String, String) {
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\n{headers}Connection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").expect("an HTTP response");
    let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_ascii_lowercase(), body.to_string())
}
