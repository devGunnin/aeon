//! The inbox from the command line: the orchestrator asks, the card agent writes.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};

use super::{argument_text, parse_id};
use crate::cards::{self, Author, Card, Effect, Raised, Referent, Resolution};
use crate::shell::Shell;
use crate::ship;
use crate::store::Store;

#[derive(Args)]
pub(super) struct AskArgs {
    /// The open question in one line. With --merge it may be left out
    #[arg(required_unless_present = "merge")]
    question: Option<String>,
    /// The item it is about
    #[arg(long, value_name = "ID")]
    item: Option<i64>,
    /// The repo it is about, when no item is
    #[arg(long, conflicts_with = "item")]
    repo: Option<String>,
    /// An open pull request of that repo
    #[arg(long, value_name = "N", requires = "repo")]
    pr: Option<i64>,
    /// Ask to merge the item. The answer is the operator's authorization
    #[arg(long, requires = "item")]
    merge: bool,
    /// What only you know. The card agent reads the item, its diff, report and log itself
    #[arg(long)]
    note: Option<String>,
    /// Items that wait for the answer: they stay in the queue until then, and are told it
    #[arg(long, value_name = "IDS", value_delimiter = ',')]
    blocks: Vec<i64>,
}

#[derive(Subcommand)]
pub(super) enum CardAction {
    /// Print a card and the talk under it
    Show { id: String },
    /// Take back a card that stopped mattering
    Withdraw {
        id: String,
        /// Why, for the operator
        why: Option<String>,
    },
    /// Print or replace how the operator wants cards made. Every card agent follows it
    #[command(visible_alias = "prefs")]
    Preferences {
        /// The full Markdown, replacing what is there. `-` reads it from stdin, "" clears it
        #[arg(allow_hyphen_values = true)]
        text: Option<String>,
    },
    /// Save the card from stdin, the ask as JSON and then the canvas. Only its own agent can
    Write,
}

pub(super) async fn ask(store: &Store, args: AskArgs) -> Result<()> {
    let pr_url = match (&args.repo, args.pr) {
        (Some(repo), Some(number)) => {
            let repo = store.repo(repo)?;
            let dir = Path::new(&repo.path);
            let (_, pr) = ship::select_pull_request(&Shell::default(), dir, number).await?;
            Some(pr.url)
        }
        _ => None,
    };
    if let Some(repo) = &args.repo {
        store.repo(repo)?;
    }
    let question = args.question.or_else(|| Some(format!("Merge #{}?", args.item?)));
    let (card, raised) = store.raise_card(&Referent {
        question: question.context("a card needs a question")?,
        merge: args.merge,
        item: args.item,
        repo: args.repo,
        pr_url,
        note: args.note,
        blocks: args.blocks,
    })?;
    println!("in the inbox{}: {}", already(&raised), line(&card));
    Ok(())
}

/// What became of a question that was asked before.
fn already(raised: &Raised) -> String {
    let Raised::Added { blocks, note } = raised else {
        return if *raised == Raised::New { String::new() } else { " already".into() };
    };
    let blocks: Vec<_> = blocks.iter().map(|id| format!("#{id}")).collect();
    let added = match (blocks.is_empty(), note) {
        (true, _) => "your note".into(),
        (false, true) => format!("{} and your note", blocks.join(", ")),
        (false, false) => blocks.join(", "),
    };
    format!(" already, now with {added}")
}

pub(super) fn list(store: &Store, all: bool) -> Result<()> {
    let cards = store.cards(all)?;
    cards.iter().for_each(|card| println!("{}", line(card)));
    if cards.is_empty() {
        println!("no cards");
    }
    Ok(())
}

pub(super) fn run(
    store: &Store,
    home: &Path,
    action: CardAction,
    caller: Option<&str>,
) -> Result<()> {
    match action {
        CardAction::Show { id } => show(store, parse_id(&id)?)?,
        CardAction::Withdraw { id, why } => {
            println!("{}", line(&store.withdraw_card(parse_id(&id)?, why.as_deref())?));
        }
        CardAction::Preferences { text: None } => {
            let text = store.card_preferences()?;
            println!("{}", if text.is_empty() { "no card preferences" } else { text.trim_end() });
        }
        CardAction::Preferences { text: Some(text) } => {
            let text = argument_text(&text, "card preferences")?;
            let author = if caller.is_some() { Author::Orchestrator } else { Author::Operator };
            match store.set_card_preferences(&text, None, author)? {
                Some(diff) => {
                    print!("saved; every card agent follows them from its next turn\n{diff}")
                }
                None => println!("the card preferences already say that"),
            }
        }
        CardAction::Write => {
            let id = own_card().context("only the agent Aeon started for a card writes it")?;
            let (_, notes) = store.write_card(id, home, &argument_text("-", "card")?)?;
            println!("saved{}", to_look_at(&notes));
        }
    }
    Ok(())
}

/// The card this process was started for. Tau names the run in `TAU_RUN`.
fn own_card() -> Option<i64> {
    let names = ["TAU_RUN", "TAU_NAME"].into_iter().filter_map(|name| std::env::var(name).ok());
    names.filter_map(|name| name.strip_prefix(cards::NAME_PREFIX)?.parse().ok()).next()
}

/// What its agent may not have meant, so that it gets one more look.
fn to_look_at(notes: &[String]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    format!(
        ". Worth a look:\n- {}\nSave again if you can do better. Leave it when the material has no \
         more: never make anything up",
        notes.join("\n- ")
    )
}

/// One card on one line.
fn line(card: &Card) -> String {
    let mut text = format!("c{} {} {}", card.id, card.state.as_str(), card.kind.as_str());
    if let Some(item) = card.item_id {
        text.push_str(&format!(" #{item}"));
    }
    text.push_str(&format!(" \"{}\"", card.title.as_ref().unwrap_or(&card.question)));
    if !card.blocks.is_empty() {
        let blocks: Vec<_> = card.blocks.iter().map(|id| format!("#{id}")).collect();
        text.push_str(&format!(" | blocks {}", blocks.join(", ")));
    }
    let answer = card.resolution.as_ref().and_then(|r| match r.effect {
        Effect::Approve => Some("Approved"),
        Effect::Reject => Some("Rejected"),
        _ => r.label.as_deref().or(r.words.as_deref()),
    });
    for note in [answer, card.stale.as_deref(), card.settled_why.as_deref()].into_iter().flatten() {
        text.push_str(&format!(" | {}", crate::items::clip(note, 160)));
    }
    if let Some(Resolution { effect: Effect::Reject, words: Some(note), .. }) = &card.resolution {
        text.push_str(&format!(" | note {:?}", crate::items::clip(note, 160)));
    }
    text
}

fn show(store: &Store, id: i64) -> Result<()> {
    let card = store.card(id)?;
    println!("{}\nasked: {}", line(&card), card.question);
    if card.kind == cards::Kind::Vision {
        let change = store.vision_change(id)?;
        println!(
            "Rationale: {}\nTradeoffs: {}\n{}",
            change.rationale, change.tradeoffs, change.diff
        );
    }
    if let (Some(repo), Some(grants)) = (&card.repo, &card.grants) {
        println!("Approving lets the orchestrator merge in {repo} without asking:\n{grants}");
    }
    for choice in &card.options {
        println!("[{}] {}", choice.label, choice.detail);
    }
    card.canvas.iter().for_each(|block| println!("{block}"));
    for message in store.card_messages(id)? {
        println!("{}: {}", message.role, message.text);
    }
    Ok(())
}

/// Aeon's own state is all a card agent may read, and its card all it may write.
pub(super) fn check_card_agent(allowed: bool) -> Result<()> {
    ensure!(allowed, "a card agent only reads (show, list, recall, status) and writes its card");
    Ok(())
}
