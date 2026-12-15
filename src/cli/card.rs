//! The inbox from the command line: the orchestrator asks, the card agent writes.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};

use super::{argument_text, parse_id};
use crate::cards::{self, Card, Referent};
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
    /// Further items that wait for the answer. Dependents are found without it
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
    /// Save the card from JSON on stdin. Only the agent Aeon started for a card can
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
    let note = if raised { "in the inbox" } else { "in the inbox already" };
    println!("{note}: {}", line(&card));
    Ok(())
}

pub(super) fn list(store: &Store, all: bool) -> Result<()> {
    let cards = store.cards(all)?;
    cards.iter().for_each(|card| println!("{}", line(card)));
    if cards.is_empty() {
        println!("no cards");
    }
    Ok(())
}

pub(super) fn run(store: &Store, home: &Path, action: CardAction) -> Result<()> {
    match action {
        CardAction::Show { id } => show(store, parse_id(&id)?)?,
        CardAction::Withdraw { id, why } => {
            println!("{}", line(&store.withdraw_card(parse_id(&id)?, why.as_deref())?));
        }
        CardAction::Write => {
            let id = own_card().context("only the agent Aeon started for a card writes it")?;
            let card = store.write_card(id, home, &argument_text("-", "card")?)?;
            println!("saved{}", lacking(&store.card_gaps(&card, home)?));
        }
    }
    Ok(())
}

/// The card this process was started for. Tau names the run in `TAU_RUN`.
fn own_card() -> Option<i64> {
    let names = ["TAU_RUN", "TAU_NAME"].into_iter().filter_map(|name| std::env::var(name).ok());
    names.filter_map(|name| name.strip_prefix(cards::NAME_PREFIX)?.parse().ok()).next()
}

/// Names what was left out, so that a part the agent merely forgot gets a look.
fn lacking(gaps: &[String]) -> String {
    if gaps.is_empty() {
        return String::new();
    }
    format!(
        ". Not on it yet:\n- {}\nLook for these and save again. Leave out what the material does \
         not have: never make it up",
        gaps.join("\n- ")
    )
}

/// One card on one line.
fn line(card: &Card) -> String {
    let kind = serde_json::to_value(card.kind).expect("a kind is a plain name");
    let mut text = format!("c{} {} {}", card.id, card.state.as_str(), kind.as_str().unwrap());
    if let Some(item) = card.item_id {
        text.push_str(&format!(" #{item}"));
    }
    text.push_str(&format!(" \"{}\"", card.title.as_ref().unwrap_or(&card.question)));
    if !card.blocks.is_empty() {
        let blocks: Vec<_> = card.blocks.iter().map(|id| format!("#{id}")).collect();
        text.push_str(&format!(" | blocks {}", blocks.join(", ")));
    }
    let answer = card.resolution.as_ref().and_then(|r| r.label.as_ref().or(r.words.as_ref()));
    for note in [answer, card.stale.as_ref(), card.settled_why.as_ref()].into_iter().flatten() {
        text.push_str(&format!(" | {}", crate::items::clip(note, 160)));
    }
    text
}

fn show(store: &Store, id: i64) -> Result<()> {
    let card = store.card(id)?;
    println!("{}\nasked: {}", line(&card), card.question);
    if let Some(about) = &card.about {
        println!("{about}");
    }
    print_sides("", &card.pros, &card.cons);
    for choice in &card.options {
        println!("[{}] {}", choice.label, choice.detail);
        print_sides("  ", &choice.pros, &choice.cons);
    }
    for message in store.card_messages(id)? {
        println!("{}: {}", message.role, message.text);
    }
    Ok(())
}

fn print_sides(indent: &str, pros: &[String], cons: &[String]) {
    pros.iter().for_each(|reason| println!("{indent}+ {reason}"));
    cons.iter().for_each(|reason| println!("{indent}- {reason}"));
}

/// Aeon's own state is all a card agent may read, and its card all it may write.
pub(super) fn check_card_agent(allowed: bool) -> Result<()> {
    ensure!(allowed, "a card agent only reads (show, list, recall, status) and writes its card");
    Ok(())
}
