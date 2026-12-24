//! The `aeon` command: the daemon (`serve`) and the orchestrator's tools. The tools
//! work on the store directly, so they need no running daemon.

use std::env::VarError;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};

use crate::context::{ContextParts, session_start};
use crate::daemon::{Config, Daemon};
use crate::model::{Delivery, Item, ItemState, NewItem, Repo};
use crate::orchestrator::{AGENT_ENV, SETUP_ROLE, role_of};
use crate::origin::AllowedOrigin;
use crate::profile::{MODE, budget_note};
use crate::shell::Shell;
use crate::store::{SETTINGS, Store};
use crate::wakeup::{next_local_time, parse_span};
use crate::{chat, ship};

mod card;
mod target;

#[derive(Parser)]
#[command(name = "aeon", version, about = "One orchestrator, a work queue, long-term memory.")]
pub struct Cli {
    /// Where Aeon keeps its database and worktrees [default: $AEON_HOME or ~/.local/share/aeon]
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon: the queue, the orchestrator and the API on 127.0.0.1
    Serve {
        /// Confine signals to the daemon and its descendants (Linux with bwrap, or macOS)
        #[arg(long)]
        isolate_signals: bool,
        #[arg(long, default_value_t = 7420)]
        port: u16,
        /// The tau binary [default: $AEON_TAU or `tau` on PATH]
        #[arg(long)]
        tau: Option<PathBuf>,
        /// Serve the web app from this directory instead of the built-in copy, for working
        /// on it
        #[arg(long, value_name = "DIR")]
        web: Option<PathBuf>,
        /// Allow a reverse proxy origin (repeatable, overrides $AEON_ALLOW_ORIGIN and allow_origin)
        #[arg(long, value_name = "ORIGIN", value_parser = AllowedOrigin::parse)]
        allow_origin: Vec<AllowedOrigin>,
        /// Discover both origins from private HTTPS Tailscale Serve routes, overriding saved origins
        #[arg(long, conflicts_with = "allow_origin")]
        tailscale: bool,
        /// Minutes between subscription usage checks for the Usage tab (0 = off)
        #[arg(long, value_name = "MINUTES", default_value_t = 15)]
        usage_every: u64,
    },
    /// Delegate a review, tests, investigation or coding without waiting for the worker
    Queue(Box<QueueArgs>),
    /// List open items, one line each
    List {
        /// Include settled items
        #[arg(long)]
        all: bool,
    },
    /// Show everything about one item
    Show { id: i64 },
    /// Cancel an item; a running agent is stopped
    Cancel { id: i64 },
    /// Retry failed, cancelled or blocked work, or follow up on succeeded work
    Retry {
        id: i64,
        /// Start over from the base: drop the worktree, the branch and the session
        #[arg(long)]
        fresh: bool,
        /// Resume a failed or succeeded worker with instructions in the same session and branch
        #[arg(long, value_name = "TEXT", conflicts_with = "fresh")]
        message: Option<String>,
        /// Operator messages from this turn (1-based, default all, 0 for none)
        #[arg(long, value_delimiter = ',', value_name = "N")]
        operator: Vec<usize>,
    },
    /// Merge a shipped item. Only when the operator asked for it or granted standing authority
    Merge {
        id: i64,
        /// Quoted from the chat. Not needed once the operator answered the item's merge card, or
        /// while they approve the "Standing merge authority" section of the repo's profile
        #[arg(long)]
        asked: Option<String>,
        /// Succeeded independent review item naming the current full PR head SHA
        #[arg(long, value_name = "ID")]
        reviewed_by: Option<i64>,
    },
    /// Put a question in the operator's inbox. Say what it is about; a card agent does the rest
    Ask(card::AskArgs),
    /// List the cards waiting for the operator
    Cards {
        /// Include settled cards
        #[arg(long)]
        all: bool,
    },
    /// Show or withdraw a card
    Card {
        #[command(subcommand)]
        action: card::CardAction,
    },
    /// Send the operator a message right now
    Notify { text: String },
    /// Save a fact or decision for later sessions. Rules go in the profile
    Remember {
        text: String,
        /// Id of the memory this one supersedes
        #[arg(long)]
        replaces: Option<String>,
    },
    /// Delete a memory
    Forget { id: String },
    /// Print memories in full: by id, by words, or all
    Recall { query: Vec<String> },
    /// The operator's temporary instructions, in their words. Lasting rules go in the profile
    Directive {
        #[command(subcommand)]
        action: DirectiveAction,
    },
    /// Read approved project direction or propose a lasting change in the Inbox
    Vision {
        #[command(subcommand)]
        action: VisionAction,
    },
    /// The operator's lasting rules and preferences, global or for one repo
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Wake the orchestrator later: Aeon starts a turn with the note as an event
    Wakeup {
        #[command(subcommand)]
        action: WakeupAction,
    },
    /// Print the session start: directives, memory index, open items
    Context,
    /// List the repos items can be queued for
    Repos,
    /// Add, change or remove a repo
    Repo {
        #[command(subcommand)]
        action: RepoAction,
    },
    /// Show all settings, or one, or change one
    Config { key: Option<String>, value: Option<String> },
    /// The queue at a glance
    Status,
    /// Say something to the orchestrator as the operator (also `/calm`, `/status`, `/usage`)
    Chat { text: String },
}

#[derive(Args)]
struct QueueArgs {
    /// Name of a registered repo (see `aeon repos`)
    #[arg(long)]
    repo: String,
    #[arg(long)]
    title: String,
    /// Scope or extra context (defaults to the title). `-` reads stdin
    #[arg(long, default_value = "")]
    brief: String,
    /// Operator messages from this turn (1-based, default all, 0 for none)
    #[arg(long, value_delimiter = ',', value_name = "N")]
    operator: Vec<usize>,
    /// Higher runs first
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    priority: i64,
    /// Ids of items that must succeed first
    #[arg(long, value_delimiter = ',')]
    after: Vec<i64>,
    /// Build on the branch of this item, once it succeeded
    #[arg(long)]
    stack: Option<i64>,
    /// Work on a branch or '#N' PR in place, or start a new item branch at a commit SHA
    #[arg(long)]
    onto: Option<String>,
    /// claude-code, codex or agy
    #[arg(long)]
    engine: String,
    #[arg(long)]
    model: String,
    #[arg(long)]
    effort: String,
    /// A job that loads the machine: only one heavy item runs at a time
    #[arg(long)]
    heavy: bool,
    /// Stop the run after this many seconds (0 = no limit)
    #[arg(long)]
    time_limit: Option<i64>,
    /// Stop the run when its reported cost reaches this many dollars
    #[arg(long)]
    spend_limit: Option<f64>,
    /// Idempotency key: queueing the same key again returns the first item
    #[arg(long)]
    key: Option<String>,
}

#[derive(Subcommand)]
enum DirectiveAction {
    /// Save an instruction that ends with the current work or on a date
    Set {
        text: String,
        /// Id of the directive this one replaces
        #[arg(long)]
        replaces: Option<String>,
    },
    /// Remove a directive whose work is over or that the profile now holds
    Clear { id: String },
    /// Print all directives
    List,
}

#[derive(Subcommand)]
enum WakeupAction {
    /// Once, after a span such as 90s, 30m, 2h or 1d
    In { span: String, note: String },
    /// Once, at the next HH:MM local time
    At { time: String, note: String },
    /// Repeatedly, every span such as 30m or 1h, the first time one span from now
    Every { span: String, note: String },
    /// Print the scheduled wakeups, soonest first
    List,
    /// Remove a wakeup
    Cancel { id: String },
}

#[derive(Subcommand)]
enum RepoAction {
    /// Register a local git checkout under a name
    Add {
        name: String,
        path: PathBuf,
        #[arg(long, default_value = "main")]
        base: String,
        /// pr (push and open a pull request), push (push the branch) or local (keep the branch local)
        #[arg(long, default_value = "pr")]
        delivery: String,
    },
    Remove {
        name: String,
    },
}

#[derive(Subcommand)]
enum VisionAction {
    /// Read the current approved Markdown and its version
    Show {
        #[arg(long)]
        repo: String,
    },
    /// Orchestrator only. Propose full Markdown (or - for stdin) for explicit approval
    Propose {
        #[arg(long)]
        repo: String,
        /// Current version, or 0 for creation
        #[arg(long)]
        base: i64,
        #[arg(long)]
        rationale: String,
        /// Costs, alternatives and long-term effects
        #[arg(long)]
        tradeoffs: String,
        text: String,
    },
}

#[derive(Subcommand)]
enum ProfileAction {
    Show {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Replace the Markdown; changes from the orchestrator follow the approval setting
    Set(ProfileWrite),
    /// Propose a replacement, or apply it in auto mode
    Suggest(ProfileWrite),
    /// Drop the pending suggestion for a profile
    Withdraw {
        #[arg(long)]
        repo: Option<String>,
    },
}

#[derive(Args)]
struct ProfileWrite {
    #[arg(long)]
    repo: Option<String>,
    /// Full Markdown to save. `-` reads it from stdin
    #[arg(allow_hyphen_values = true)]
    text: String,
}

const PULLS_EVERY: Duration = Duration::from_secs(60);
const NO_INBOX: &str = "workers have no inbox: say what blocks you and what you need with \
                        `tau send orchestrator TEXT`";

pub fn home_dir(given: Option<PathBuf>) -> Result<PathBuf> {
    let home = match given.or_else(|| std::env::var_os("AEON_HOME").map(PathBuf::from)) {
        Some(home) => home,
        None => {
            let user =
                std::env::var_os("HOME").context("neither --home, AEON_HOME nor HOME is set")?;
            PathBuf::from(user).join(".local/share/aeon")
        }
    };
    std::fs::create_dir_all(&home)
        .with_context(|| format!("could not create {}", home.display()))?;
    home.canonicalize().with_context(|| format!("could not resolve {}", home.display()))
}

/// An id as the orchestrator sees it (`m12`, `d3`, `w2`, `c5`, `#7`) or bare (`12`).
fn parse_id(text: &str) -> Result<i64> {
    let digits = text.trim_start_matches(['m', 'd', 'w', 'c', '#']);
    digits.parse().with_context(|| format!("`{text}` is not an id"))
}

// Tau launches the engines from its server and identifies the caller with TAU_RUN.
fn agent_role() -> Option<String> {
    let caller = std::env::var(AGENT_ENV).ok();
    if caller.as_deref() != Some("bus") {
        return caller;
    }
    let root = std::env::var_os("TAU_PARENT").is_none();
    let run = std::env::var("TAU_RUN").ok().filter(|_| root);
    Some(role_of(run.as_deref().unwrap_or_default()).into())
}

impl Cli {
    pub fn isolate_signals(&self) -> bool {
        matches!(self.command, Command::Serve { isolate_signals: true, .. })
    }
}

pub async fn run(cli: Cli) -> Result<()> {
    // The setup assistant answers one question about a form. Nothing in its run acts for
    // anyone, whatever started there: not a hook, not a helper.
    ensure!(
        std::env::var(AGENT_ENV).as_deref() != Ok(SETUP_ROLE),
        "the setup assistant's run has no `aeon` command: it only answers questions about the \
         setup form. Use `aeon` from a terminal of your own"
    );
    let home = home_dir(cli.home)?;
    if let Command::Serve { port, tau, web, allow_origin, tailscale, usage_every, .. } = cli.command
    {
        let usage_every = (usage_every > 0).then(|| Duration::from_secs(usage_every * 60));
        return serve(home, port, tau, web, allow_origin, tailscale, usage_every).await;
    }
    let store = Store::open(&home.join("aeon.db"))?;
    if let Ok(url) = std::env::var("TAU_BUS") {
        store.redactor.set_bus(&url);
    }
    run_tool(cli.command, &home, store).await
}

async fn run_tool(command: Command, home: &Path, store: Store) -> Result<()> {
    let caller = agent_role();
    let is_agent = matches!(caller.as_deref(), Some("worker" | "card"));
    if caller.as_deref() == Some("card") {
        let reads = matches!(
            command,
            Command::Show { .. }
                | Command::List { .. }
                | Command::Recall { .. }
                | Command::Vision { action: VisionAction::Show { .. } }
                | Command::Status
                | Command::Card { action: card::CardAction::Write | card::CardAction::Show { .. } }
        );
        card::check_card_agent(reads)?;
    }
    match command {
        Command::Serve { .. } => unreachable!("handled above"),
        Command::Queue(args) => queue(&store, *args, caller.as_deref()).await?,
        Command::List { all } => {
            store.items(all)?.iter().for_each(|item| println!("{}", line(item)))
        }
        Command::Show { id } => show(&store, id)?,
        Command::Cancel { id } => println!("{}", line(&store.cancel_item(id)?)),
        Command::Retry { id, message, fresh, operator } => {
            let _lock = delivery_lock(home, id)?;
            let item = retry(&store, id, fresh, message, &operator, caller.as_deref())?;
            println!("{}", line(&item));
        }
        Command::Merge { id, asked, reviewed_by } => {
            ensure!(!is_agent, "only the orchestrator merges");
            let _lock = delivery_lock(home, id)?;
            let _review_lock = reviewed_by
                .filter(|review| *review != id)
                .map(|review| delivery_lock(home, review))
                .transpose()?;
            println!(
                "{}",
                ship::merge(&store, &Shell::default(), id, asked.as_deref(), reviewed_by).await?
            )
        }
        Command::Ask(args) => {
            ensure!(!is_agent, "{NO_INBOX}");
            card::ask(&store, args).await?
        }
        Command::Cards { all } => {
            ensure!(!is_agent, "{NO_INBOX}");
            card::list(&store, all)?
        }
        Command::Card { action } => {
            ensure!(caller.as_deref() != Some("worker"), "{NO_INBOX}");
            card::run(&store, home, action, caller.as_deref())?
        }
        Command::Notify { text } => {
            store.post_chat("orchestrator", &text, true)?;
            println!("sent");
        }
        Command::Remember { text, replaces } => {
            let replaces = replaces.as_deref().map(parse_id).transpose()?;
            println!("remembered as m{}", store.remember(&text, replaces)?.id);
        }
        Command::Forget { id } => {
            store.forget(parse_id(&id)?)?;
            println!("forgotten");
        }
        Command::Recall { query } => recall(&store, &query.join(" "))?,
        Command::Directive { action } => directive(&store, action)?,
        Command::Vision { action } => vision(&store, action, caller.as_deref())?,
        Command::Profile { action } => profile(&store, action, caller.as_deref())?,
        Command::Wakeup { action } => wakeup(&store, action)?,
        Command::Context => print!("{}", session_start(&ContextParts::load(&store)?)),
        Command::Repos => print_repos(&store)?,
        Command::Repo { action } => repo(&store, action)?,
        Command::Config { key, value } => {
            ensure!(
                key.as_deref() != Some(MODE) || value.is_none() || caller.is_none(),
                "only the operator sets {MODE}"
            );
            config(&store, key, value)?;
        }
        Command::Status => println!("{}", chat::status_text(&store)?),
        Command::Chat { text } => {
            ensure!(caller.is_none(), "only the operator chats: this is for their own terminal");
            let added = chat::operator_says_fresh(&store, &text).await?;
            added.iter().skip(1).for_each(|message| println!("{}", message.text));
        }
    }
    Ok(())
}

fn print_repos(store: &Store) -> Result<()> {
    for repo in store.repos()? {
        println!(
            "{} {} (base {}, delivery {})",
            repo.name,
            repo.path,
            repo.base,
            repo.delivery.as_str()
        );
    }
    Ok(())
}

// A merge and a follow-up both start from a succeeded item and consult Git outside SQLite.
fn delivery_lock(home: &Path, id: i64) -> Result<std::fs::File> {
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(format!("delivery-{id}.lock")))?;
    lock.try_lock().with_context(|| format!("cannot lock item #{id} for merge or follow-up"))?;
    Ok(lock)
}

fn retry(
    store: &Store,
    id: i64,
    fresh: bool,
    message: Option<String>,
    operator: &[usize],
    caller: Option<&str>,
) -> Result<Item> {
    let item = store.item(id)?;
    if message.is_none() && (fresh || item.state != ItemState::Succeeded) {
        return store.retry_item(id, fresh);
    }
    ensure!(caller != Some("worker"), "ask the orchestrator to follow up");
    ensure!(
        message.as_deref().is_none_or(|text| !text.trim().is_empty()),
        "--message needs a nonempty follow-up"
    );
    ensure!(
        matches!(item.state, ItemState::Failed | ItemState::Succeeded),
        "item #{id} is {}, --message requires a failed or succeeded item",
        item.state.as_str()
    );
    ensure!(item.merged_at.is_none(), "item #{id} is already merged, use `aeon queue`");
    ensure!(
        item.session.as_deref().is_some_and(|id| !id.trim().is_empty()),
        "item #{id} has no saved session to resume, use `aeon queue --onto`"
    );
    let message = message
        .map(|text| crate::context::worker_brief(store, caller, operator, text))
        .transpose()?;
    if item.state == ItemState::Failed {
        return store.queue_retry(id, fresh, message.as_deref());
    }
    if message.is_none() {
        store
            .follow_up(id)?
            .with_context(|| format!("item #{id} succeeded, use --message TEXT to follow up"))?;
    }
    store.queue_follow_up(&item, message.as_deref())
}

async fn serve(
    home: PathBuf,
    port: u16,
    tau: Option<PathBuf>,
    web_dir: Option<PathBuf>,
    allow_origin: Vec<AllowedOrigin>,
    tailscale: bool,
    usage_every: Option<Duration>,
) -> Result<()> {
    let from_env = std::env::var_os("AEON_TAU").map(PathBuf::from);
    let tau = tau.or(from_env).unwrap_or_else(|| PathBuf::from("tau"));
    let exe = std::env::current_exe().context("could not find the aeon binary")?;
    let aeon_dir = exe.parent().context("the aeon binary has no directory")?.to_path_buf();
    let config = Config {
        home: home.clone(),
        port,
        tau,
        tick: Duration::from_millis(500),
        path_prefix: Vec::new(),
        aeon_dir,
        web_dir,
        allow_origins: if tailscale { None } else { serve_origins(allow_origin)? },
        tailscale,
        claude_dir: None,
        claude_policy_dir: None,
        callers_untold: false,
        usage_every,
        pulls_every: PULLS_EVERY,
    };
    let daemon = Daemon::start(config).await?;
    println!("aeon: serving http://{} (home {})", daemon.addr, home.display());
    eprintln!("aeon: serving assets at http://{}", daemon.asset_addr);
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result.context("could not wait for Ctrl-C")?,
        _ = terminate.recv() => {}
    }
    println!("aeon: stopping; running items go back to the queue");
    daemon.stop().await
}

fn serve_origins(flags: Vec<AllowedOrigin>) -> Result<Option<Vec<AllowedOrigin>>> {
    if !flags.is_empty() {
        return Ok(Some(flags));
    }
    match std::env::var("AEON_ALLOW_ORIGIN") {
        Ok(list) => AllowedOrigin::parse_list(&list).map(Some).context("invalid AEON_ALLOW_ORIGIN"),
        Err(VarError::NotPresent) => Ok(None),
        Err(err) => Err(err).context("could not read AEON_ALLOW_ORIGIN"),
    }
}

fn argument_text(given: &str, what: &str) -> Result<String> {
    if given != "-" {
        return Ok(given.to_string());
    }
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .with_context(|| format!("could not read the {what} from stdin"))?;
    Ok(text)
}

async fn queue(store: &Store, args: QueueArgs, caller: Option<&str>) -> Result<()> {
    ensure!(
        caller != Some("worker"),
        "ask the orchestrator to queue work with `tau send orchestrator TEXT`"
    );
    if let Some(item) = store.item_by_key(args.key.as_deref())? {
        println!("already queued under this key: {}", line(&item));
        print_repo_profile(store, &item.repo);
        return Ok(());
    }
    let mut brief = argument_text(&args.brief, "brief")?;
    if brief.trim().is_empty() {
        brief = args.title.clone();
    }
    let brief = crate::context::worker_brief(store, caller, &args.operator, brief)?;
    let mut new = NewItem {
        key: args.key,
        repo: args.repo,
        title: args.title,
        brief,
        priority: args.priority,
        depends_on: args.after,
        stack_on: args.stack,
        onto: args.onto,
        onto_pr: None,
        onto_commit: None,
        engine: args.engine,
        model: args.model,
        effort: args.effort,
        heavy: args.heavy,
        time_limit_secs: args.time_limit,
        spend_limit_usd: args.spend_limit,
    };
    target::resolve(store, &mut new).await?;
    let (item, created) = store.queue_item(&new)?;
    let note = if created { "queued" } else { "already queued under this key" };
    println!("{note}: {}", line(&item));
    print_repo_profile(store, &item.repo);
    Ok(())
}

fn show(store: &Store, id: i64) -> Result<()> {
    let mut item = serde_json::to_value(store.item(id)?)?;
    item["run_notes"] = serde_json::to_value(store.run_notes(id)?)?;
    println!("{}", serde_json::to_string_pretty(&item)?);
    Ok(())
}

fn print_repo_profile(store: &Store, repo: &str) {
    match store.profile(Some(repo)) {
        Ok(text) if !text.trim().is_empty() => {
            println!("\n{repo} profile rules\n{text}");
            print_budget_note(Some(repo), &text);
        }
        Ok(_) => {}
        Err(err) => eprintln!("Could not print the {repo} profile: {err:#}"),
    }
}

fn vision(store: &Store, action: VisionAction, caller: Option<&str>) -> Result<()> {
    match action {
        VisionAction::Show { repo } => {
            let document = store.vision(&repo, false)?;
            println!("{} Vision v{}", document.repo, document.version);
            print!("{}", document.text);
        }
        VisionAction::Propose { repo, base, text, rationale, tradeoffs } => {
            ensure!(
                caller == Some("orchestrator"),
                "only the orchestrator proposes Vision via CLI"
            );
            let draft = crate::cards::vision::Draft {
                path: store.repo(&repo)?.path,
                base,
                text: Some(argument_text(&text, "Vision")?),
                restore: None,
                rationale,
                tradeoffs,
            };
            let card = store.propose_vision(&repo, draft, "orchestrator")?;
            println!("Vision for {repo} awaits approval in the Inbox on c{}", card.id);
        }
    }
    Ok(())
}

fn profile(store: &Store, action: ProfileAction, caller: Option<&str>) -> Result<()> {
    ensure!(caller != Some("worker"), "only the operator and orchestrator access profiles");
    match action {
        ProfileAction::Show { repo } => {
            let text = store.profile(repo.as_deref())?;
            print!("{text}");
            print_budget_note(repo.as_deref(), &text);
        }
        ProfileAction::Set(document) => write_profile(store, document, false, caller)?,
        ProfileAction::Suggest(document) => write_profile(store, document, true, caller)?,
        ProfileAction::Withdraw { repo } => {
            println!("{}", store.withdraw_profile(repo.as_deref())?);
        }
    }
    Ok(())
}

fn write_profile(
    store: &Store,
    document: ProfileWrite,
    suggest: bool,
    caller: Option<&str>,
) -> Result<()> {
    let text = argument_text(&document.text, "profile")?;
    let repo = document.repo.as_deref();
    if suggest || caller.is_some() {
        let announce_now = caller != Some("orchestrator");
        println!("{}", store.suggest_profile(repo, &text, announce_now)?);
    } else {
        store.set_profile(repo, &text, None)?;
        println!("Profile saved.");
    }
    print_budget_note(repo, &text);
    Ok(())
}

fn print_budget_note(repo: Option<&str>, text: &str) {
    if let Some(note) = budget_note(repo, text) {
        eprintln!("{note}");
    }
}

fn recall(store: &Store, query: &str) -> Result<()> {
    let found = store.recall(query)?;
    found.iter().for_each(|memory| println!("[m{}] {}", memory.id, memory.text));
    if found.is_empty() {
        println!("no memory matches");
    }
    Ok(())
}

fn directive(store: &Store, action: DirectiveAction) -> Result<()> {
    match action {
        DirectiveAction::Set { text, replaces } => {
            let replaces = replaces.as_deref().map(parse_id).transpose()?;
            let id = store.set_directive(&text, replaces)?.id;
            println!(
                "directive d{id} set until you clear it. If it should also hold on later, unrelated \
                 work, it is a rule: `aeon profile suggest` it, then clear d{id} once the profile \
                 holds it."
            );
        }
        DirectiveAction::Clear { id } => {
            store.clear_directive(parse_id(&id)?)?;
            println!("cleared");
        }
        DirectiveAction::List => {
            store.directives()?.iter().for_each(|d| println!("[d{}] {}", d.id, d.text));
        }
    }
    Ok(())
}

fn wakeup(store: &Store, action: WakeupAction) -> Result<()> {
    let now = crate::store::now();
    let (note, due_at, every) = match action {
        WakeupAction::In { span, note } => (note, now.saturating_add(parse_span(&span)?), None),
        WakeupAction::At { time, note } => (note, next_local_time(&time, now)?, None),
        WakeupAction::Every { span, note } => {
            let every = parse_span(&span)?;
            (note, now.saturating_add(every), Some(every))
        }
        WakeupAction::List => {
            let wakeups = store.wakeups()?;
            wakeups.iter().for_each(|wakeup| println!("{}", wakeup.line(now)));
            if wakeups.is_empty() {
                println!("no wakeups");
            }
            return Ok(());
        }
        WakeupAction::Cancel { id } => {
            store.cancel_wakeup(parse_id(&id)?)?;
            println!("cancelled");
            return Ok(());
        }
    };
    println!("scheduled {}", store.add_wakeup(&note, due_at, every)?.line(now));
    Ok(())
}

fn repo(store: &Store, action: RepoAction) -> Result<()> {
    match action {
        RepoAction::Add { name, path, base, delivery } => {
            let delivery = Delivery::parse(&delivery).context("delivery is pr, push or local")?;
            let path =
                path.canonicalize().with_context(|| format!("no such path {}", path.display()))?;
            ensure!(path.join(".git").exists(), "{} is not a git checkout", path.display());
            let path = path.to_str().context("the repo path is not UTF-8")?.to_string();
            store.add_repo(&Repo { name: name.clone(), path, base, delivery })?;
            println!("repo {name} added");
        }
        RepoAction::Remove { name } => {
            ensure!(store.remove_repo(&name)?, "no repo named `{name}`");
            println!("repo {name} removed");
        }
    }
    Ok(())
}

fn config(store: &Store, key: Option<String>, value: Option<String>) -> Result<()> {
    match (key, value) {
        (Some(key), Some(value)) => {
            store.set_setting(&key, &value)?;
            println!("{key} = {value}");
        }
        (Some(key), None) => println!("{}", store.setting(&key)?),
        (None, Some(_)) => bail!("a value needs a key"),
        (None, None) => {
            for (key, _, about) in SETTINGS {
                println!("{key} = {}  # {about}", store.setting(key)?);
            }
        }
    }
    Ok(())
}

/// One item on one line, for `list` and for confirmations.
fn line(item: &Item) -> String {
    let mut text = format!("#{} {} {} \"{}\"", item.id, item.state.as_str(), item.repo, item.title);
    let notes = [&item.waiting, &item.activity, &item.error, &item.pr_url];
    for note in notes.into_iter().flatten() {
        text.push_str(&format!(" | {}", crate::items::clip(note, 160)));
    }
    text
}
