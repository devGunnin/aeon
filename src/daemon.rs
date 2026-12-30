//! The daemon: a loop that plans the queue, starts workers and orchestrator turns,
//! and feeds the API's live stream. Tau owns the bus journal.

mod snapshot;
mod tailscale;
mod talk;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::extract::ws::Utf8Bytes;
use serde_json::json;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

use crate::asset_site::{self, Site};
use crate::assets::{self, Owner, Scan};
use crate::bus::{self, Bus};
use crate::cards;
use crate::dictation::{Dictation, Needs};
use crate::items::Outcome;
use crate::log::LastOutput;
use crate::model::{AgentView, Item, ItemState};
use crate::orchestrator::{self, Session, stream_message};
use crate::origin::{self, AllowedOrigin};
use crate::planner::{self, Decision, PlanInput};
use crate::shell::Shell;
use crate::store::{Store, now};
use crate::tau::{self, Cancel};
use crate::worker::{self, Stop};

const SHUTDOWN_GRACE: Duration = Duration::from_secs(25);
const STALE_STOP_GRACE: Duration = Duration::from_secs(8);
/// The shelf of an agent that has ended is looked at once in this many ticks.
const SHELF_TURNS: i64 = 10;
/// Card agents at once, and one more for a reply: the operator is waiting for that.
const CARD_AGENTS: usize = 3;
const LOCK_TRIES: u32 = 40;
const LOCK_RETRY: Duration = Duration::from_millis(25);

#[derive(Debug, Clone)]
pub struct Config {
    /// Holds `aeon.db`, the worktrees and the orchestrator's working directory.
    pub home: PathBuf,
    /// 0 picks a free port; `Daemon::addr` tells which.
    pub port: u16,
    pub tau: PathBuf,
    pub tick: Duration,
    /// Directories put in front of `PATH` for everything the daemon starts.
    pub path_prefix: Vec<PathBuf>,
    /// Directory of the `aeon` binary the orchestrator calls.
    pub aeon_dir: PathBuf,
    /// Serve the web app from this directory instead of the built-in copy.
    pub web_dir: Option<PathBuf>,
    /// When omitted, use the allow_origin setting in this home's database.
    pub allow_origins: Option<Vec<AllowedOrigin>>,
    /// Discover both origins from Tailscale Serve instead of reading settings.
    pub tailscale: bool,
    /// Claude Code's own directory; when omitted, the one its CLI would use.
    pub claude_dir: Option<PathBuf>,
    /// Where an administrator's policy for Claude Code is looked for; when omitted, the
    /// system's own places.
    pub claude_policy_dir: Option<PathBuf>,
    /// Behave as on a system that cannot tell an agent's request from the operator's. It
    /// only ever closes what such a system closes.
    pub callers_untold: bool,
    /// How often to record subscription usage; `None` records it only when asked.
    pub usage_every: Option<Duration>,
    /// How often to ask GitHub about the pull requests of open cards.
    pub pulls_every: Duration,
}

/// What the daemon's tasks share.
pub struct Ctx {
    pub store: Arc<Store>,
    pub home: PathBuf,
    pub tau: PathBuf,
    pub shell: Shell,
    pub aeon_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    claude_dir: Option<PathBuf>,
    pub(crate) claude_policy_dir: Option<PathBuf>,
    /// Whether an agent's request can be told from the operator's here.
    pub(crate) knows_agents: bool,
    pub(crate) allow_origins: Vec<AllowedOrigin>,
    pub(crate) site: Site,
    pub(crate) talk: talk::Launcher,
    pub session: Mutex<Session>,
    pub(crate) engine_checks: Mutex<crate::engines::Checks>,
    pub(crate) setup: Mutex<crate::setup::Desk>,
    pub(crate) bus: Mutex<Bus>,
    /// Held while a worktree is added to or removed from a repository: git's own locks
    /// make two such commands at once fail.
    pub worktrees: tokio::sync::Mutex<()>,
    pub(crate) stopped: watch::Receiver<bool>,
    pub(crate) live: broadcast::Sender<LiveFrame>,
    /// Optional voice input for the chat boxes; idle until the operator sets it up and speaks.
    pub(crate) dictation: Arc<Dictation>,
}

#[derive(Clone)]
pub(crate) struct LiveFrame {
    pub event_id: Option<i64>,
    pub text: Utf8Bytes,
}

impl Ctx {
    pub(crate) fn claude_dir(&self) -> Result<PathBuf> {
        self.claude_dir.clone().map_or_else(crate::quota::claude_dir, Ok)
    }

    pub(crate) fn publish(&self, event_id: Option<i64>, text: String) {
        // Send can fail only when the last listener disconnected.
        let _ = self.live.send(LiveFrame { event_id, text: text.into() });
    }

    pub(crate) fn agent_env(
        &self,
        name: String,
        url: String,
    ) -> Result<Vec<(String, std::ffi::OsString)>> {
        let role = orchestrator::role_of(&name);
        let path = orchestrator::agent_path(self)?;
        Ok(vec![
            ("TAU_BUS".into(), url.into()),
            ("TAU_NAME".into(), name.into()),
            (orchestrator::AGENT_ENV.into(), role.into()),
            ("AEON_HOME".into(), self.home.clone().into_os_string()),
            // Login shells can reset PATH before an agent gets to run its command.
            ("AEON_PATH".into(), path.clone()),
            ("PATH".into(), path),
        ])
    }

    /// The live overview: the orchestrator, then one agent per active item.
    pub fn agents(&self) -> Result<Vec<AgentView>> {
        let selected = orchestrator::selected(&self.store)?;
        let mut orchestrator = self.session.lock().expect("session lock").view(selected);
        if self.bus.lock().unwrap().url().is_err() {
            orchestrator.activity = Some("Waiting for the Tau bus to reconnect.".into());
        }
        let mut agents = vec![orchestrator];
        let active = self.store.active_items()?.into_iter();
        let outputs = self.store.last_outputs()?;
        agents.extend(active.map(|item| worker_view(&item, outputs.get(&item.id))));
        Ok(agents)
    }
}

/// Takes the home's lock, so a second daemon cannot "recover" this one's running items.
/// Tried for a second: a child a daemon here just started holds a copy until it execs.
async fn lock_home(home: &std::path::Path) -> Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let path = home.join("daemon.lock");
    let file = std::fs::File::create(&path)
        .with_context(|| format!("could not create {}", path.display()))?;
    for attempt in 0..LOCK_TRIES {
        // SAFETY: flock only takes the descriptor of the file we own.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(file);
        }
        let busy = std::io::Error::last_os_error();
        ensure!(
            busy.kind() == std::io::ErrorKind::WouldBlock,
            "could not lock {}: {busy}",
            path.display()
        );
        if attempt + 1 < LOCK_TRIES {
            tokio::time::sleep(LOCK_RETRY).await;
        }
    }
    bail!("another aeon daemon already serves {}", home.display())
}

fn worker_view(item: &Item, last: Option<&LastOutput>) -> AgentView {
    assert!(item.state.is_active(), "item #{} has no agent", item.id);
    let output = last.filter(|last| last.kind != "note");
    let phase = match output.map(|last| last.kind.as_str()) {
        _ if item.state == ItemState::Shipping => "shipping",
        Some("tool") => "tool",
        Some(_) => "thinking",
        None => "starting",
    };
    let quiet_since = output.map(|last| last.at).or(item.started_at);
    AgentView {
        repo: Some(item.repo.clone()),
        phase: phase.into(),
        quiet_secs: quiet_since.map_or(0, |at| (now() - at).max(0)),
        id: format!("item-{}", item.id),
        kind: "worker".into(),
        item_id: Some(item.id),
        title: item.title.clone(),
        engine: item.engine.clone(),
        model: item.model.clone(),
        effort: item.effort.clone(),
        state: item.state.as_str().into(),
        started_at: item.started_at,
        elapsed_secs: item.started_at.map_or(0, |at| now() - at),
        tokens: item.tokens,
        cost_usd: item.cost_usd,
        activity: item.activity.clone(),
    }
}

pub struct Daemon {
    pub addr: SocketAddr,
    /// Serves agents' files, and nothing else.
    pub asset_addr: SocketAddr,
    pub ctx: Arc<Ctx>,
    stop: watch::Sender<bool>,
    queue: JoinHandle<()>,
    server: JoinHandle<()>,
    assets: JoinHandle<()>,
    stop_bus: tokio::sync::oneshot::Sender<()>,
    bus: JoinHandle<Result<()>>,
    usage: Option<JoinHandle<()>>,
    pulls: JoinHandle<()>,
    /// Held while the daemon lives: one daemon per home.
    _lock: std::fs::File,
}

impl Daemon {
    pub async fn start(config: Config) -> Result<Daemon> {
        ensure!(config.home.is_absolute(), "the home directory must be absolute");
        std::fs::create_dir_all(&config.home).context("could not create the home directory")?;
        if let Some(dir) = &config.web_dir {
            ensure!(dir.is_dir(), "the web directory {} is not a directory", dir.display());
        }
        let lock = lock_home(&config.home).await?;
        let store = Arc::new(Store::open(&config.home.join("aeon.db"))?);
        store.write(|tx| {
            store.announce_profile_suggestions(tx)?;
            // Suggestions announced before Aeon had an inbox.
            store.raise_profile_cards(tx)
        })?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await;
        let listener =
            listener.with_context(|| format!("could not bind 127.0.0.1:{}", config.port))?;
        let addr = listener.local_addr()?;
        assert!(addr.ip().is_loopback(), "the API must only listen on loopback");
        let asset_listener = asset_site::bind(config.port).await?;
        let asset_addr = asset_listener.local_addr()?;
        let (allow_origins, asset_origins) = if config.tailscale {
            match tailscale::discover(addr.port(), asset_addr.port()).await {
                Ok((app, assets)) => {
                    eprintln!("aeon: Tailscale Serve app {app}, assets {assets}");
                    (vec![app], vec![assets])
                }
                Err(err) => {
                    eprintln!(
                        "aeon: --tailscale: {err:#}. Serving this machine only until restart."
                    );
                    (Vec::new(), Vec::new())
                }
            }
        } else {
            let allow_origins = match config.allow_origins {
                Some(origins) => origins,
                None => AllowedOrigin::parse_list(&store.setting(origin::SETTING)?)
                    .context("invalid allow_origin setting")?,
            };
            let asset_origins = AllowedOrigin::parse_list(&store.setting(origin::ASSET_SETTING)?)
                .unwrap_or_else(|err| {
                    eprintln!("aeon: ignoring invalid asset_origin: {err:#}");
                    Vec::new()
                });
            (allow_origins, asset_origins)
        };
        let site = Site::new(asset_addr.port(), addr.port(), asset_origins, &allow_origins);
        if !allow_origins.is_empty() && !site.has_proxy_origin() {
            eprintln!(
                "aeon: allow_origin is set but asset_origin is not; card and chat images and \
                 agent files cannot be shown at the proxied address (README: Open it from another device)"
            );
        }
        let mut shell = Shell::with_path_prefix(&config.path_prefix)?;
        shell.redactor = store.redactor.clone();
        let (stop, stopped) = watch::channel(false);
        let dictation = Dictation::new(&config.home, shell.path.clone(), Needs::here());
        let ctx = Arc::new(Ctx {
            store,
            home: config.home.clone(),
            tau: config.tau.clone(),
            shell,
            aeon_dir: config.aeon_dir.clone(),
            web_dir: config.web_dir.clone(),
            claude_dir: config.claude_dir.clone(),
            claude_policy_dir: config.claude_policy_dir.clone(),
            knows_agents: crate::caller::KNOWS_AGENTS && !config.callers_untold,
            allow_origins,
            site,
            talk: talk::Launcher::new(addr.port()),
            session: Mutex::new(Session::default()),
            engine_checks: Mutex::default(),
            setup: Mutex::default(),
            bus: Mutex::default(),
            worktrees: tokio::sync::Mutex::new(()),
            live: broadcast::channel(1024).0,
            stopped: stopped.clone(),
            dictation: Arc::new(dictation),
        });
        let (stop_bus, stopping) = tokio::sync::oneshot::channel();
        bus::wait_for_journal(&ctx.home).await?;
        let process = bus::launch(&ctx).await?;
        let recovery_url = process.1.clone();
        let bus = tokio::spawn(bus::supervise(ctx.clone(), process, stopping));
        // Before a page can connect: what changes after its first read has to reach it.
        let queue = Queue::new(ctx.clone());
        let server = tokio::spawn(crate::api::serve(listener, ctx.clone(), stopped.clone()));
        let assets = tokio::spawn(asset_site::serve(asset_listener, ctx.clone(), stopped.clone()));
        let usage = config.usage_every.map(|every| {
            tokio::spawn(crate::quota::sample(ctx.store.clone(), every, stopped.clone()))
        });
        let pulls = cards::watch_pulls(ctx.clone(), config.pulls_every, stopped.clone());
        let pulls = tokio::spawn(pulls);
        let queue = tokio::spawn(queue.run(config.tick, stopped, recovery_url));
        Ok(Daemon {
            addr,
            asset_addr,
            ctx,
            stop,
            queue,
            server,
            assets,
            stop_bus,
            bus,
            usage,
            pulls,
            _lock: lock,
        })
    }

    /// Stops the agents, puts their items back in the queue and ends the tasks.
    pub async fn stop(self) -> Result<()> {
        self.stop.send_replace(true);
        self.ctx.dictation.stop();
        let queue = self.queue.await;
        let _ = self.stop_bus.send(());
        self.bus.await.context("the bus task panicked")??;
        self.server.await.context("the API task panicked")?;
        self.assets.await.context("the asset task panicked")?;
        if let Some(usage) = self.usage {
            usage.await.context("the usage task panicked")?;
        }
        self.pulls.await.context("the pull request task panicked")?;
        queue.context("the queue task panicked")
    }
}

/// The loop's own state: which agents this process runs.
struct Queue {
    ctx: Arc<Ctx>,
    workers: HashMap<i64, (Cancel<Stop>, JoinHandle<()>)>,
    orchestrator: Option<(Cancel<Stop>, JoinHandle<()>)>,
    /// Card agents. They count against neither `max_agents` nor the orchestrator's turns.
    cards: HashMap<i64, (Cancel<Stop>, JoinHandle<()>)>,
    /// The last event when open cards were compared with what they are about.
    cards_checked: i64,
    /// Sends answers to running workers, one batch at a time.
    telling: Option<JoinHandle<()>>,
    /// What the live stream last heard each open card blocks, and whether it is stale.
    cards_sent: HashMap<i64, (Vec<i64>, Option<String>)>,
    event_cursor: i64,
    log_cursor: i64,
    agents_sent: String,
    /// The last look at each shelf, also of agents that have ended: files come and go there too.
    shelves: HashMap<Owner, Scan>,
    /// Counts the looks at the shelves.
    looks: i64,
    #[cfg(target_os = "linux")]
    cache_sweep: Option<std::thread::JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    next_cache_sweep: tokio::time::Instant,
}

impl Queue {
    fn new(ctx: Arc<Ctx>) -> Queue {
        let shelves = known_shelves(&ctx.home).unwrap_or_else(|err| {
            eprintln!("aeon: only the asset shelves of running agents are watched: {err:#}");
            HashMap::new()
        });
        Queue {
            ctx,
            workers: HashMap::new(),
            orchestrator: None,
            cards: HashMap::new(),
            cards_checked: 0,
            telling: None,
            cards_sent: HashMap::new(),
            event_cursor: 0,
            log_cursor: 0,
            agents_sent: String::new(),
            shelves,
            looks: 0,
            #[cfg(target_os = "linux")]
            cache_sweep: None,
            #[cfg(target_os = "linux")]
            next_cache_sweep: tokio::time::Instant::now(),
        }
    }

    async fn run(
        mut self,
        tick: Duration,
        mut stopped: watch::Receiver<bool>,
        recovery_url: String,
    ) {
        if let Err(err) = self.recover(&recovery_url).await {
            eprintln!("aeon: recovery after restart failed: {err:#}");
        }
        loop {
            tokio::select! {
                _ = stopped.wait_for(|stop| *stop) => break,
                _ = tokio::time::sleep(tick) => {}
            }
            if let Err(err) = self.tick().await {
                eprintln!("aeon: queue tick failed: {err:#}");
            }
            if let Err(err) = self.tend_cards() {
                eprintln!("aeon: the inbox was not looked after: {err:#}");
            }
            if let Err(err) = self.hand_answers() {
                eprintln!("aeon: the operator's answers were not handed on: {err:#}");
            }
            self.watch_shelves();
            #[cfg(target_os = "linux")]
            self.reclaim_caches();
        }
        self.shut_down().await;
    }

    #[cfg(target_os = "linux")]
    fn reclaim_caches(&mut self) {
        if tokio::time::Instant::now() < self.next_cache_sweep
            || self.cache_sweep.as_ref().is_some_and(|task| !task.is_finished())
        {
            return;
        }
        self.next_cache_sweep = tokio::time::Instant::now() + Duration::from_secs(3600);
        let ctx = self.ctx.clone();
        let busy = self.workers.keys().copied().collect();
        // A detached thread can be interrupted by process shutdown; it never holds a worktree lock.
        match std::thread::Builder::new().name("aeon-cache-sweep".into()).spawn(move || {
            if let Err(err) = crate::build_cache::sweep(&ctx, busy) {
                let note = format!("Could not reclaim Cargo caches: {err:#}");
                eprintln!("aeon: {note}");
                if let Err(err) = ctx.store.post_chat("event", &note, false) {
                    eprintln!("aeon: could not report cache retention: {err:#}");
                }
            }
        }) {
            Ok(task) => self.cache_sweep = Some(task),
            Err(err) => eprintln!("aeon: could not start Cargo cache sweep: {err:#}"),
        }
    }

    /// Recover unfinished cleanup and work after a daemon restart.
    async fn recover(&mut self, bus_url: &str) -> Result<()> {
        self.ctx.store.resend_answers()?;
        self.event_cursor = self.ctx.store.last_event_id()?;
        self.log_cursor = self.ctx.store.last_log_id()?;
        let orchestrator_dir = self.ctx.home.join("orchestrator");
        let pid = std::fs::read_to_string(self.ctx.home.join(orchestrator::PID_FILE)).ok();
        let pid = pid.and_then(|text| text.trim().parse().ok());
        stop_stale_agent(pid, &orchestrator_dir.to_string_lossy()).await;
        for (id, repo_path, dir) in self.ctx.store.pending_worktree_cleanup()? {
            if let Err(err) = worker::clean_worktree(&self.ctx, id, &repo_path, &dir).await {
                eprintln!("aeon: item #{id} could not finish worktree cleanup: {err:#}");
            }
        }
        for item in self.ctx.store.active_items()? {
            match item.state {
                ItemState::Running => {
                    let id = item.id;
                    let dir = item.worktree.as_deref().unwrap_or_default();
                    stop_stale_agent(item.pid, dir).await;
                    if worker::recovery::interrupted(&self.ctx, item, bus_url).await? {
                        self.spawn(id);
                    }
                }
                ItemState::Shipping => self.spawn(item.id),
                _ => {}
            }
        }
        Ok(())
    }

    async fn tick(&mut self) -> Result<()> {
        self.reap().await;
        let snapshot = snapshot::Snapshot::load(&self.ctx.store)?;
        for id in snapshot.cancellations {
            if let Some((cancel, _)) = self.workers.get(&id) {
                cancel.cancel(Stop::Operator);
            }
        }
        if self.ctx.bus.lock().unwrap().url().is_err() {
            return self.broadcast();
        }
        if snapshot
            .items
            .iter()
            .any(|item| matches!(item.state, ItemState::Queued | ItemState::Blocked))
        {
            let input = PlanInput {
                items: snapshot.items,
                max_agents: self.ctx.store.setting_number("max_agents")? as usize,
                load: host_load()?,
                max_load: max_load(&self.ctx.store)?,
            };
            for decision in planner::plan(&input) {
                self.apply(decision, &snapshot.waiting)?;
            }
        }
        if self.orchestrator.is_none() {
            // A wakeup due during a turn waits for it to end, then fires once.
            self.ctx.store.fire_due_wakeups(now())?;
            if self.ctx.store.chat_ready_for_turn()? {
                let cancel = Cancel::default();
                let task = tokio::spawn(orchestrator::turn(self.ctx.clone(), cancel.clone()));
                self.orchestrator = Some((cancel, task));
            }
        }
        self.broadcast()
    }

    /// Closes overtaken cards and starts the agents of cards that have work for one. A step of
    /// its own, so that nothing about the inbox can hold up the queue.
    fn tend_cards(&mut self) -> Result<()> {
        let store = &self.ctx.store;
        let last = store.last_event_id()?;
        if last != self.cards_checked {
            store.overtake_cards()?;
            self.cards_checked = last;
        }
        self.cards.retain(|_, (_, task)| !task.is_finished());
        let due = store.cards_due()?;
        for (id, (cancel, _)) in &self.cards {
            // Its card was settled: nobody reads what it would still write.
            if !due.iter().any(|(due, _)| due == id) {
                cancel.cancel(Stop::Operator);
            }
        }
        if self.ctx.bus.lock().unwrap().url().is_err() {
            return Ok(());
        }
        for (id, asked) in due {
            if self.cards.len() >= CARD_AGENTS + usize::from(asked) {
                break;
            }
            self.cards.entry(id).or_insert_with(|| {
                let cancel = Cancel::default();
                let task = tokio::spawn(cards::run(self.ctx.clone(), id, cancel.clone()));
                (cancel, task)
            });
        }
        Ok(())
    }

    /// Brings answers to workers that run already; every other run starts with its own.
    fn hand_answers(&mut self) -> Result<()> {
        if self.telling.as_ref().is_some_and(|task| !task.is_finished()) {
            return Ok(());
        }
        let unread = self.ctx.store.unread_answers()?;
        if unread.is_empty() {
            return Ok(());
        }
        let (mut tell, mut missed) = (Vec::new(), Vec::new());
        let url = {
            let bus = self.ctx.bus.lock().unwrap();
            let Ok(url) = bus.url() else { return Ok(()) };
            for answer in &unread {
                // The bus decides, not the item: it knows what was read before the run ended.
                match bus.status(&format!("item-{}", answer.item)) {
                    Some("running") if answer.waits => tell.push(answer.item),
                    None if answer.ended => missed.push(answer.item),
                    _ => {}
                }
            }
            url.to_owned()
        };
        for item in missed {
            self.ctx.store.answers_missed(item)?;
        }
        if !tell.is_empty() {
            self.telling = Some(tokio::spawn(cards::tell(self.ctx.clone(), url, tell)));
        }
        Ok(())
    }

    fn apply(&mut self, decision: Decision, waiting: &HashMap<i64, String>) -> Result<()> {
        match decision {
            Decision::Start { id } => {
                // A retry can arrive while the previous worker is still cleaning up.
                if !self.workers.contains_key(&id) && self.ctx.store.start_item(id)? {
                    self.spawn(id);
                }
            }
            Decision::Wait { id, reason } => {
                if waiting.get(&id) != Some(&reason) {
                    self.ctx.store.set_waiting(id, &reason)?;
                }
            }
            Decision::Block { id, reason } => self.ctx.store.block_item(id, &reason)?,
            Decision::Unblock { id } => self.ctx.store.unblock_item(id)?,
        }
        Ok(())
    }

    fn spawn(&mut self, id: i64) {
        assert!(!self.workers.contains_key(&id), "item #{id} already has a worker");
        let cancel = Cancel::default();
        let (ctx, stop) = (self.ctx.clone(), cancel.clone());
        let task = tokio::spawn(async move {
            // The inner task turns a panic into a failed item instead of a stuck one.
            let inner = tokio::spawn(worker::run_item(ctx.clone(), id, stop));
            if let Err(panic) = inner.await {
                let error = Some(format!("internal error: {panic}"));
                let outcome = Outcome { error, ..Outcome::default() };
                if let Err(err) = ctx.store.finish_item(id, ItemState::Failed, &outcome) {
                    eprintln!("aeon: item #{id} could not be failed: {err:#}");
                }
            }
        });
        self.workers.insert(id, (cancel, task));
    }

    async fn reap(&mut self) {
        let finished: Vec<i64> = self
            .workers
            .iter()
            .filter(|(_, (_, task))| task.is_finished())
            .map(|(id, _)| *id)
            .collect();
        for id in finished {
            self.workers.remove(&id);
        }
        if self.orchestrator.as_ref().is_some_and(|(_, task)| task.is_finished()) {
            self.orchestrator = None;
        }
    }

    /// Sends new events and log rows and, when they changed, the agents overview and the
    /// orchestrator's parts to the live stream.
    fn broadcast(&mut self) -> Result<()> {
        if self.ctx.live.receiver_count() == 0 {
            let event = self.ctx.store.last_event_id()?;
            let log = self.ctx.store.last_log_id()?;
            let mut session = self.ctx.session.lock().expect("session lock");
            // A subscriber may have joined while we looked up the two cursors.
            if self.ctx.live.receiver_count() == 0 {
                self.event_cursor = event;
                self.log_cursor = log;
                self.agents_sent.clear();
                self.cards_sent.clear();
                if session.sent_parts != session.parts {
                    session.sent_parts = session.parts.clone();
                }
                return Ok(());
            }
        }
        // Read before the events: a turn's answer is stored before its parts are cleared.
        let changed = {
            let session = self.ctx.session.lock().expect("session lock");
            (session.parts != session.sent_parts).then(|| session.parts.clone())
        };
        let mut cards_may_differ = false;
        for event in self.ctx.store.events(self.event_cursor, 500)? {
            assert!(event.id > self.event_cursor, "events come back in id order");
            self.event_cursor = event.id;
            cards_may_differ |= event.item_id.is_some() || event.kind == "profile";
            if let (Some(item), "card") = (event.item_id, event.kind.as_str()) {
                // First, so that a card never shows a page the web app has not heard of.
                self.look_at_shelf(Owner::Item(item));
            }
            self.ctx
                .publish(Some(event.id), json!({ "type": "event", "event": event }).to_string());
        }
        if cards_may_differ {
            self.broadcast_cards()?;
        }
        for entry in self.ctx.store.log_after(self.log_cursor, 500)? {
            assert!(entry.id > self.log_cursor, "log rows come back in id order");
            self.log_cursor = entry.id;
            self.ctx.publish(None, json!({ "type": "log", "entry": entry }).to_string());
        }
        let agents = json!({ "type": "agents", "agents": self.ctx.agents()? }).to_string();
        if agents != self.agents_sent {
            self.ctx.publish(None, agents.clone());
            self.agents_sent = agents;
        }
        if let Some(parts) = changed {
            let mut session = self.ctx.session.lock().expect("session lock");
            self.ctx.publish(None, stream_message(&parts));
            session.sent_parts = parts;
        }
        Ok(())
    }

    /// Sends the open cards whose items moved under them: no event of their own says so.
    fn broadcast_cards(&mut self) -> Result<()> {
        let mut open = self.ctx.store.cards(false)?;
        self.cards_sent.retain(|id, _| open.iter().any(|card| card.id == *id));
        open.retain(|card| {
            let now = (card.blocks.clone(), card.stale.clone());
            self.cards_sent.insert(card.id, now.clone()) != Some(now)
        });
        if !open.is_empty() {
            self.ctx.publish(None, json!({ "type": "cards", "cards": open }).to_string());
        }
        Ok(())
    }

    /// Looks at the shelves of running agents every time, and at each of the others in turn.
    fn watch_shelves(&mut self) {
        let running = self.workers.keys().map(|id| Owner::Item(*id));
        for owner in running.chain([Owner::Orchestrator]) {
            self.shelves.entry(owner).or_default();
        }
        self.looks += 1;
        for (owner, seen) in &mut self.shelves {
            let rests = owner.item_id().is_some_and(|id| {
                let due = (id - self.looks) % SHELF_TURNS == 0;
                !due && !self.workers.contains_key(&id) && seen.is_settled()
            });
            if rests {
                continue;
            }
            if let Err(err) = publish_shelf(&self.ctx, *owner, seen) {
                eprintln!("aeon: the asset shelf of {owner:?} could not be published: {err:#}");
            }
        }
    }

    /// Sends a shelf now, also one that no running agent has: a card's agent draws on it too.
    fn look_at_shelf(&mut self, owner: Owner) {
        let seen = self.shelves.entry(owner).or_default();
        if let Err(err) = publish_shelf(&self.ctx, owner, seen) {
            eprintln!("aeon: the asset shelf of {owner:?} could not be published: {err:#}");
        }
    }

    async fn shut_down(&mut self) {
        let agents = self.workers.drain().chain(self.cards.drain()).map(|(_, pair)| pair);
        let tasks = agents.chain(self.orchestrator.take());
        let tasks: Vec<_> = tasks.collect();
        for (cancel, _) in &tasks {
            cancel.cancel(Stop::Shutdown);
        }
        let all = async {
            for (_, task) in tasks {
                // A panicked task was already reported by its wrapper.
                let _ = task.await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_GRACE, all).await.is_err() {
            eprintln!("aeon: agents did not stop in time; they are recovered at the next start");
        }
    }
}

/// What is there at the start is not news: a page reads it when it connects.
fn known_shelves(home: &Path) -> Result<HashMap<Owner, Scan>> {
    let owners = assets::owners(home)?.into_iter();
    owners.map(|owner| Ok((owner, assets::scan(home, owner)?))).collect()
}

/// Sends an agent's shelf to the live stream when its files changed since `seen`.
fn publish_shelf(ctx: &Ctx, owner: Owner, seen: &mut Scan) -> Result<()> {
    let found = assets::scan(&ctx.home, owner)?;
    if found == *seen {
        return Ok(());
    }
    let shelf = assets::describe(&ctx.home, &ctx.store, owner, &found)?;
    ctx.publish(None, json!({ "type": "assets", "shelf": shelf }).to_string());
    *seen = found;
    Ok(())
}

#[cfg(target_os = "linux")]
fn host_load() -> Result<f64> {
    let text = std::fs::read_to_string("/proc/loadavg").context("could not read /proc/loadavg")?;
    let first = text.split_whitespace().next().unwrap_or_default();
    let load: f64 = first.parse().with_context(|| format!("unexpected /proc/loadavg: {text}"))?;
    ensure!(load >= 0.0, "negative load average {load}");
    Ok(load)
}

#[cfg(not(target_os = "linux"))]
fn host_load() -> Result<f64> {
    let mut load = 0.0;
    // SAFETY: getloadavg writes at most one double into this buffer.
    let count = unsafe { libc::getloadavg(&mut load, 1) };
    ensure!(count == 1, "could not read the one-minute load average");
    ensure!(load.is_finite() && load >= 0.0, "invalid load average {load}");
    Ok(load)
}

fn max_load(store: &Store) -> Result<f64> {
    let configured = store.setting_number("max_load")?;
    if configured > 0.0 {
        return Ok(configured);
    }
    let cpus = std::thread::available_parallelism().context("could not count the CPUs")?;
    Ok(cpus.get() as f64)
}

/// Stops an agent a previous daemon left running, if `pid` still is that process: a
/// `tau` working in `dir`.
async fn stop_stale_agent(pid: Option<i64>, dir: &str) {
    let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()).filter(|pid| *pid > 1) else {
        return;
    };
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
    // Its `--cwd DIR` names a directory only Aeon's own agents work in.
    if dir.is_empty() || !cmdline.contains(&format!("--cwd {dir} ")) {
        return;
    }
    tau::signal(pid, libc::SIGTERM);
    let deadline = tokio::time::Instant::now() + STALE_STOP_GRACE;
    while tau::is_alive(pid) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if tau::is_alive(pid) {
        tau::signal(-pid, libc::SIGKILL);
    }
}
