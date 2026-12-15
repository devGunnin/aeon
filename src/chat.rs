//! What the operator types: a message for the orchestrator, or one of the chat commands
//! the harness answers itself (`/calm`, `/status`, `/usage`) without spending a model turn.

use std::path::Path;

use anyhow::{Result, bail, ensure};

use crate::chat_images::{self, Upload};
use crate::model::ChatMessage;
use crate::store::Store;

pub const CALM_ON: &str =
    "Calm mode on: the orchestrator reports only outcomes, blockers and decisions, one line each.";
pub const CALM_OFF: &str = "Calm mode off.";
const COMMANDS: [&str; 3] = ["/calm", "/status", "/usage"];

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
        ["/usage"] => Some(crate::quota::text(store)?),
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

/// Like [`operator_says`], but `/usage` first checks the providers when the last check is old.
pub async fn operator_says_fresh(store: &Store, text: &str) -> Result<Vec<ChatMessage>> {
    if text.split_whitespace().eq(["/usage"]) {
        crate::quota::refresh_if_stale(store, crate::quota::FRESH_SECS).await?;
    }
    operator_says(store, text)
}

/// Records a message with images, which always goes to the orchestrator. Images without a
/// text are a message too.
pub(crate) fn operator_shows(
    store: &Store,
    home: &Path,
    text: &str,
    uploads: &[Upload],
) -> Result<Vec<ChatMessage>> {
    let text = text.trim();
    ensure!(!uploads.is_empty(), "the message has no image");
    ensure!(
        text.len() <= chat_images::MAX_TEXT_BYTES,
        "the text is too long: beside images it can have up to 2 MB"
    );
    let command = text.split_whitespace().next().filter(|word| COMMANDS.contains(word));
    if let Some(command) = command {
        bail!("{command} takes no images; remove them or write a message");
    }
    let images = chat_images::save(store, home, uploads)?;
    let posted = store.post_images(text, &images);
    if posted.is_err() {
        chat_images::discard(home, &images);
    }
    Ok(vec![posted?])
}

fn set_calm(store: &Store, on: bool) -> Result<String> {
    store.set_setting("calm", if on { "on" } else { "off" })?;
    Ok(if on { CALM_ON } else { CALM_OFF }.to_string())
}

/// The queue at a glance, from the store alone.
pub fn status_text(store: &Store) -> Result<String> {
    Ok(crate::summary::status(store)?.text)
}
