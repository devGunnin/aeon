//! The `agora` command: the daemon (`serve`) and the orchestrator's tools. The tools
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
use crate::orchestrator::AGENT_ENV;
use crate::origin::AllowedOrigin;
use crate::profile::{MODE, budget_note};
use crate::shell::Shell;
use crate::store::{SETTINGS, Store};
use crate::{chat, ship};

#[derive(Parser)]
#[command(name = "agora", version, about = "One orchestrator, a work queue, long-term memory.")]
pub struct Cli {
    /// Where Agora keeps its database and worktrees [default: $AGORA_HOME or ~/.local/share/agora]
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon: the queue, the orchestrator and the API on 127.0.0.1
    Serve {
        #[arg(long, default_value_t = 7420)]
        port: u16,
        /// The pneuma binary [default: $AGORA_PNEUMA or `pneuma` on PATH]
        #[arg(long)]
        pneuma: Option<PathBuf>,
        /// Serve the web app from this directory instead of the built-in copy, for working
        /// on it
        #[arg(long, value_name = "DIR")]
        web: Option<PathBuf>,
        /// Allow a reverse proxy origin (repeatable, overrides $AGORA_ALLOW_ORIGIN and allow_origin)
        #[arg(long, value_name = "ORIGIN", value_parser = AllowedOrigin::parse)]
        allow_origin: Vec<AllowedOrigin>,
    },
    /// Delegate a review, tests, investigation or coding without waiting for the worker
    Queue(QueueArgs),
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
    /// Retry failed, cancelled or blocked work, or resume a succeeded worker with --message
    Retry {
        id: i64,
        /// Start over from the base: drop the worktree, the branch and the session
        #[arg(long)]
        fresh: bool,
        /// Give a succeeded worker a follow-up in the same session, branch and open PR
        #[arg(long, value_name = "TEXT", conflicts_with = "fresh")]
        message: Option<String>,
    },
    /// Merge a shipped item. Only when the operator asked for it in chat
    Merge {
        id: i64,
        /// The operator's words asking for this merge, quoted from the chat
        #[arg(long)]
        asked: String,
    },
    /// Send the operator a message right now
    Notify { text: String },
    /// Save a memory for later sessions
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
    /// Standing directives: the operator's lasting instructions, in their words
    Directive {
        #[command(subcommand)]
        action: DirectiveAction,
    },
    /// Show, edit or suggest an update to the operator profile
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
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
    /// Say something to the orchestrator as the operator (also `/calm`, `/status`)
    Chat { text: String },
}

#[derive(Args)]
struct QueueArgs {
    /// Name of a registered repo (see `agora repos`)
    #[arg(long)]
    repo: String,
    #[arg(long)]
    title: String,
    /// All the worker will know. `-` reads it from stdin
    #[arg(long)]
    brief: String,
    /// Higher runs first
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    priority: i64,
    /// Ids of items that must succeed first
    #[arg(long, value_delimiter = ',')]
    after: Vec<i64>,
    /// Build on the branch of this item, once it succeeded
    #[arg(long)]
    stack: Option<i64>,
    /// Work on an existing branch or PR. Use --onto '#N' to review and fix PR #N in place
    #[arg(long)]
    onto: Option<String>,
    /// claude-code or codex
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
    /// Save a directive
    Set {
        text: String,
        /// Id of the directive this one replaces
        #[arg(long)]
        replaces: Option<String>,
    },
    /// Remove a directive
    Clear { id: String },
    /// Print all directives
    List,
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
enum ProfileAction {
    Show {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Replace the Markdown; changes from the orchestrator follow the approval setting
    Set(ProfileWrite),
    /// Propose a replacement, or apply it in auto mode
    Suggest(ProfileWrite),
}

#[derive(Args)]
struct ProfileWrite {
    #[arg(long)]
    repo: Option<String>,
    /// Full Markdown to save. `-` reads it from stdin
    #[arg(allow_hyphen_values = true)]
    text: String,
}

pub fn home_dir(given: Option<PathBuf>) -> Result<PathBuf> {
    let home = match given.or_else(|| std::env::var_os("AGORA_HOME").map(PathBuf::from)) {
        Some(home) => home,
        None => {
            let user =
                std::env::var_os("HOME").context("neither --home, AGORA_HOME nor HOME is set")?;
            PathBuf::from(user).join(".local/share/agora")
        }
    };
    std::fs::create_dir_all(&home)
        .with_context(|| format!("could not create {}", home.display()))?;
    home.canonicalize().with_context(|| format!("could not resolve {}", home.display()))
}

/// An id as the orchestrator sees it (`m12`, `d3`, `#7`) or bare (`12`).
fn parse_id(text: &str) -> Result<i64> {
    let digits = text.trim_start_matches(['m', 'd', '#']);
    digits.parse().with_context(|| format!("`{text}` is not an id"))
}

// Pneuma launches the engines from its server and identifies the caller with PNEUMA_RUN.
fn agent_role() -> Option<String> {
    let caller = std::env::var(AGENT_ENV).ok();
    if caller.as_deref() != Some("bus") {
        return caller;
    }
    let root = std::env::var_os("PNEUMA_PARENT").is_none();
    let orchestrator = root && std::env::var("PNEUMA_RUN").as_deref() == Ok("orchestrator");
    Some(if orchestrator { "orchestrator" } else { "worker" }.into())
}

pub async fn run(cli: Cli) -> Result<()> {
    let home = home_dir(cli.home)?;
    if let Command::Serve { port, pneuma, web, allow_origin } = cli.command {
        return serve(home, port, pneuma, web, allow_origin).await;
    }
    let store = Store::open(&home.join("agora.db"))?;
    if let Ok(url) = std::env::var("PNEUMA_BUS") {
        store.redactor.set_bus(&url);
    }
    run_tool(cli.command, &home, store).await
}

async fn run_tool(command: Command, home: &Path, store: Store) -> Result<()> {
    let caller = agent_role();
    match command {
        Command::Serve { .. } => unreachable!("handled above"),
        Command::Queue(args) => queue(&store, args, caller.as_deref()).await?,
        Command::List { all } => {
            store.items(all)?.iter().for_each(|item| println!("{}", line(item)))
        }
        Command::Show { id } => show(&store, id)?,
        Command::Cancel { id } => println!("{}", line(&store.cancel_item(id)?)),
        Command::Retry { id, message, fresh } => {
            let _lock = delivery_lock(home, id)?;
            let item = retry(&store, id, fresh, message.as_deref(), caller.as_deref()).await?;
            println!("{}", line(&item));
        }
        Command::Merge { id, asked } => {
            ensure!(caller.as_deref() != Some("worker"), "only the orchestrator merges");
            let _lock = delivery_lock(home, id)?;
            println!("{}", ship::merge(&store, &Shell::default(), id, &asked).await?)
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
        Command::Profile { action } => profile(&store, action, caller.as_deref())?,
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
            let added = chat::operator_says(&store, &text)?;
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

async fn retry(
    store: &Store,
    id: i64,
    fresh: bool,
    message: Option<&str>,
    caller: Option<&str>,
) -> Result<Item> {
    let item = store.item(id)?;
    if message.is_none() && (fresh || item.state != ItemState::Succeeded) {
        return store.retry_item(id, fresh);
    }
    ensure!(caller != Some("worker"), "ask the orchestrator to follow up");
    ensure!(
        message.is_none_or(|text| !text.trim().is_empty()),
        "--message needs a nonempty follow-up"
    );
    ensure!(
        item.state == ItemState::Succeeded,
        "item #{id} is {}, --message requires a succeeded item",
        item.state.as_str()
    );
    ensure!(item.merged_at.is_none(), "item #{id} is already merged, use `agora queue`");
    ensure!(
        item.session.as_deref().is_some_and(|id| !id.trim().is_empty()),
        "item #{id} has no saved session to resume, use `agora queue --onto`"
    );
    let new_request = match message {
        Some(_) => true,
        None => store
            .follow_up(id)?
            .with_context(|| format!("item #{id} succeeded, use --message TEXT to follow up"))?
            .message
            .is_some(),
    };
    let repo = store.repo(&item.repo)?;
    ship::check_follow_up(&Shell::default(), &repo, &item, new_request).await?;
    store.queue_follow_up(&item, message)
}

async fn serve(
    home: PathBuf,
    port: u16,
    pneuma: Option<PathBuf>,
    web_dir: Option<PathBuf>,
    allow_origin: Vec<AllowedOrigin>,
) -> Result<()> {
    let from_env = std::env::var_os("AGORA_PNEUMA").map(PathBuf::from);
    let pneuma = pneuma.or(from_env).unwrap_or_else(|| PathBuf::from("pneuma"));
    let exe = std::env::current_exe().context("could not find the agora binary")?;
    let agora_dir = exe.parent().context("the agora binary has no directory")?.to_path_buf();
    let config = Config {
        home: home.clone(),
        port,
        pneuma,
        tick: Duration::from_millis(500),
        path_prefix: Vec::new(),
        agora_dir,
        web_dir,
        allow_origins: serve_origins(allow_origin)?,
    };
    let daemon = Daemon::start(config).await?;
    println!("agora: serving http://{} (home {})", daemon.addr, home.display());
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result.context("could not wait for Ctrl-C")?,
        _ = terminate.recv() => {}
    }
    println!("agora: stopping; running items go back to the queue");
    daemon.stop().await
}

fn serve_origins(flags: Vec<AllowedOrigin>) -> Result<Option<Vec<AllowedOrigin>>> {
    if !flags.is_empty() {
        return Ok(Some(flags));
    }
    match std::env::var("AGORA_ALLOW_ORIGIN") {
        Ok(list) => {
            AllowedOrigin::parse_list(&list).map(Some).context("invalid AGORA_ALLOW_ORIGIN")
        }
        Err(VarError::NotPresent) => Ok(None),
        Err(err) => Err(err).context("could not read AGORA_ALLOW_ORIGIN"),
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
        "ask the orchestrator to queue work with `pneuma send orchestrator TEXT`"
    );
    if let Some(item) = store.item_by_key(args.key.as_deref())? {
        println!("already queued under this key: {}", line(&item));
        print_repo_profile(store, &item.repo);
        return Ok(());
    }
    let (onto, onto_pr) = queue_target(store, &args.repo, args.onto).await?;
    let new = NewItem {
        key: args.key,
        repo: args.repo,
        title: args.title,
        brief: argument_text(&args.brief, "brief")?,
        priority: args.priority,
        depends_on: args.after,
        stack_on: args.stack,
        onto,
        onto_pr,
        engine: args.engine,
        model: args.model,
        effort: args.effort,
        heavy: args.heavy,
        time_limit_secs: args.time_limit,
        spend_limit_usd: args.spend_limit,
    };
    let (item, created) = store.queue_item(&new)?;
    let note = if created { "queued" } else { "already queued under this key" };
    println!("{note}: {}", line(&item));
    print_repo_profile(store, &item.repo);
    Ok(())
}

async fn queue_target(
    store: &Store,
    repo: &str,
    onto: Option<String>,
) -> Result<(Option<String>, Option<crate::model::PullRequestTarget>)> {
    let Some(number) = onto.as_deref().and_then(|onto| onto.strip_prefix('#')) else {
        return Ok((onto, None));
    };
    ensure!(number.bytes().all(|c| c.is_ascii_digit()), "`#{number}` is no pull request number");
    let number = number
        .parse::<i64>()
        .ok()
        .filter(|number| *number > 0)
        .with_context(|| format!("`#{number}` is no pull request number"))?;
    let repo = store.repo(repo)?;
    let (branch, target) =
        ship::select_pull_request(&Shell::default(), Path::new(&repo.path), number).await?;
    Ok((Some(branch), Some(target)))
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
            println!("directive d{} set", store.set_directive(&text, replaces)?.id);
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
