//! What the operator types: a message for the orchestrator, or one of the chat commands
//! the harness answers itself (`/calm`, `/status`) without spending a model turn.

use anyhow::{Result, ensure};

use crate::items::clip;
use crate::model::{ChatMessage, ItemState};
use crate::store::Store;

pub const CALM_ON: &str =
    "Calm mode on: the orchestrator reports only outcomes, blockers and decisions, one line each.";
pub const CALM_OFF: &str = "Calm mode off.";

/// Records what the operator said and returns the messages it added to the chat: the
/// operator's own, and the harness's answer when it was a chat command.
pub fn operator_says(store: &Store, text: &str) -> Result<Vec<ChatMessage>> {
    let text = text.trim();
    ensure!(!text.is_empty(), "a chat message needs text");
    if let Some(messages) = store.profile_chat(text)? {
        return Ok(messages);
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let reply = match words.as_slice() {
        ["/status"] => Some(status_text(store)?),
        ["/calm"] => Some(set_calm(store, !store.calm()?)?),
        ["/calm", "on"] => Some(set_calm(store, true)?),
        ["/calm", "off"] => Some(set_calm(store, false)?),
        _ => None,
    };
    let said = store.post_chat("operator", text, reply.is_some())?;
    let mut added = vec![said];
    if let Some(reply) = reply {
        added.push(store.post_chat("system", &reply, true)?);
    }
    Ok(added)
}

fn set_calm(store: &Store, on: bool) -> Result<String> {
    store.set_setting("calm", if on { "on" } else { "off" })?;
    Ok(if on { CALM_ON } else { CALM_OFF }.to_string())
}

/// The queue at a glance, from the store alone.
pub fn status_text(store: &Store) -> Result<String> {
    let items = store.items(true)?;
    let count = |state: ItemState| items.iter().filter(|item| item.state == state).count();
    let counts: Vec<String> = ItemState::ALL
        .into_iter()
        .filter(|state| count(*state) > 0)
        .map(|state| format!("{} {}", count(state), state.as_str()))
        .collect();
    let summary = if counts.is_empty() { "no items".to_string() } else { counts.join(", ") };
    let calm = if store.calm()? { "on" } else { "off" };
    let mut text = format!("Queue: {summary}. Calm mode {calm}.");
    for item in items.iter().filter(|item| item.state.is_open()) {
        let note = item.waiting.as_ref().or(item.activity.as_ref());
        let note = note.map(|note| format!(" ({})", clip(note, 100))).unwrap_or_default();
        text.push_str(&format!(
            "\n#{} {} {} \"{}\"{note}",
            item.id,
            item.state.as_str(),
            item.repo,
            item.title
        ));
    }
    Ok(text)
}
