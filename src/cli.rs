//! The `agora` command: the daemon (`serve`) and the orchestrator's tools. The tools
//! work on the store directly, so they need no running daemon and no network.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};

use crate::context::{ContextParts, session_start};
use crate::daemon::{Config, Daemon};
use crate::model::{Delivery, Item, ItemState, NewItem, Repo};
use crate::orchestrator::AGENT_ENV;
use crate::shell::Shell;
use crate::store::{SETTINGS, Store};
use crate::{chat, ship, worker};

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
    },
    /// Queue a work item for a worker agent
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
    /// Queue a failed, cancelled or blocked item again, continuing its work
    Retry {
        id: i64,
        /// Start over from the base: drop the worktree, the branch and the session
        #[arg(long)]
        fresh: bool,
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
    /// Work on an existing branch, or on the branch of a pull request number
    #[arg(long)]
    onto: Option<String>,
    /// claude-code or codex
    #[arg(long)]
    engine: Option<String>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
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

pub async fn run(cli: Cli) -> Result<()> {
    let home = home_dir(cli.home)?;
    if let Command::Serve { port, pneuma } = cli.command {
        return serve(home, port, pneuma).await;
    }
    let store = Store::open(&home.join("agora.db"))?;
    let caller = std::env::var(AGENT_ENV).ok();
    match cli.command {
        Command::Serve { .. } => unreachable!("handled above"),
        Command::Queue(args) => queue(&store, args).await?,
        Command::List { all } => {
            store.items(all)?.iter().for_each(|item| println!("{}", line(item)))
        }
        Command::Show { id } => println!("{}", serde_json::to_string_pretty(&store.item(id)?)?),
        Command::Cancel { id } => println!("{}", line(&store.cancel_item(id)?)),
        Command::Retry { id, fresh } => retry(&store, id, fresh).await?,
        Command::Merge { id, asked } => {
            ensure!(caller.as_deref() != Some("worker"), "only the orchestrator merges");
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
        Command::Context => print!("{}", session_start(&ContextParts::load(&store)?)),
        Command::Repos => store.repos()?.iter().for_each(|repo| {
            println!(
                "{} {} (base {}, delivery {})",
                repo.name,
                repo.path,
                repo.base,
                repo.delivery.as_str()
            )
        }),
        Command::Repo { action } => repo(&store, action)?,
        Command::Config { key, value } => config(&store, key, value)?,
        Command::Status => println!("{}", chat::status_text(&store)?),
        Command::Chat { text } => {
            ensure!(caller.is_none(), "only the operator chats: this is for their own terminal");
            let added = chat::operator_says(&store, &text)?;
            added.iter().skip(1).for_each(|message| println!("{}", message.text));
        }
    }
    Ok(())
}

async fn serve(home: PathBuf, port: u16, pneuma: Option<PathBuf>) -> Result<()> {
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

fn brief_text(given: &str) -> Result<String> {
    if given != "-" {
        return Ok(given.to_string());
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).context("could not read the brief from stdin")?;
    Ok(text)
}

async fn queue(store: &Store, args: QueueArgs) -> Result<()> {
    // A pull request is named by its branch from here on: one branch, one item at a time.
    let onto = match &args.onto {
        Some(onto) => {
            let repo = store.repo(&args.repo)?;
            let shell = Shell::default();
            Some(worker::existing_branch(&shell, Path::new(&repo.path), onto).await?)
        }
        None => None,
    };
    let new = NewItem {
        key: args.key,
        repo: args.repo,
        title: args.title,
        brief: brief_text(&args.brief)?,
        priority: args.priority,
        depends_on: args.after,
        stack_on: args.stack,
        onto,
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
    Ok(())
}

/// Retries an item; `--fresh` first removes its worktree and the branch Agora made.
async fn retry(store: &Store, id: i64, fresh: bool) -> Result<()> {
    let item = store.item(id)?;
    let settled =
        matches!(item.state, ItemState::Failed | ItemState::Cancelled | ItemState::Blocked);
    ensure!(settled, "item #{id} is {}; nothing to retry", item.state.as_str());
    if fresh {
        // Before the item is queued again: the daemon may start it at once.
        let repo = store.repo(&item.repo)?;
        let (shell, repo_dir) = (Shell::default(), Path::new(&repo.path));
        if let Some(dir) = item.worktree.as_deref().filter(|dir| Path::new(dir).exists()) {
            shell.git(repo_dir, &["worktree", "remove", "--force", dir]).await?;
        }
        // Only a branch Agora made for this item; never one the item was pointed at.
        let own =
            item.onto.is_none() && item.branch.as_deref().is_some_and(|b| b.starts_with("agora/"));
        if let Some(branch) = item.branch.as_deref().filter(|_| own) {
            // The branch is absent when the earlier run never got as far as creating it.
            shell.ask("git", repo_dir, &["branch", "-D", branch]).await?;
        }
    }
    println!("{}", line(&store.retry_item(id, fresh)?));
    Ok(())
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
