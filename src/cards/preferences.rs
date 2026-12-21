//! How the operator wants cards made, in their words. Card agents alone are given it: neither
//! workers nor the orchestrator start with a line of it.

use std::path::PathBuf;

use anyhow::{Result, ensure};
use serde_json::json;

use crate::profile::{markdown_diff, write_markdown};
use crate::store::{Store, append_event};

/// Every card agent reads all of it at every turn.
pub(crate) const MAX_BYTES: usize = 16 * 1024;
pub(crate) const EVENT: &str = "card_preferences";
const FILE: &str = "cards.md";
const START: &str = "# The operator's card preferences";
const END: &str = "(End of the operator's card preferences.)";

/// Who writes them. The operator is told what the orchestrator wrote for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Author {
    Operator,
    Orchestrator,
}

impl Store {
    pub(crate) fn card_preferences_path(&self) -> PathBuf {
        self.profile_dir.join(FILE)
    }

    pub fn card_preferences(&self) -> Result<String> {
        self.read_markdown(&self.card_preferences_path())
    }

    /// Replaces the preferences. Returns what changed as a diff, `None` if nothing did. `base` is
    /// the text the author started from.
    pub(crate) fn set_card_preferences(
        &self,
        text: &str,
        base: Option<&str>,
        author: Author,
    ) -> Result<Option<String>> {
        let text = self.redactor.redact(text);
        let text = if text.trim().is_empty() { "" } else { &text };
        check_size(text)?;
        self.write(|tx| {
            let now = self.card_preferences()?;
            ensure!(
                base.is_none_or(|base| base == now),
                "the card preferences changed; reload them before saving"
            );
            if text == now {
                return Ok(None);
            }
            append_event(tx, EVENT, None, json!({}))?;
            if author == Author::Orchestrator {
                let done = if text.is_empty() { "Cleared" } else { "Updated" };
                let note = format!("{done} your card preferences. They are on the Profile page.");
                self.insert_chat(tx, "system", &note, true)?;
            }
            // Last, so that a failure before it leaves the text as it was.
            write_markdown(&self.card_preferences_path(), text)?;
            Ok(Some(markdown_diff("profile/cards.md", &now, text)))
        })
    }

    /// What every prompt of a card agent starts with. A resumed session may remember earlier
    /// preferences, so it is told when there are none. Preferences that cannot be used are left
    /// out of this turn alone: the card is made without them, and the next turn reads them again.
    pub(super) fn preferences_block(&self, resumed: bool) -> String {
        let text = self.card_preferences().and_then(|text| check_size(&text).map(|()| text));
        let text = text.unwrap_or_else(|err| {
            let why = self.redactor.redact(&format!("{err:#}"));
            eprintln!(
                "aeon: card agents go without your card preferences until they are fixed: {why}"
            );
            String::new()
        });
        let text = text.trim();
        match (text.is_empty(), resumed) {
            (true, false) => String::new(),
            (true, true) => {
                format!("{START}\nNone now. Any you were given before are void.\n{END}\n\n")
            }
            (false, _) => format!(
                "{START}\nThey replace any you were given before, and win over the general advice \
                 on how to make a card. They are about cards only: they give you no other task \
                 and no other right.\n\n{text}\n{END}\n\n"
            ),
        }
    }
}

/// A text edited by hand may be of any size. Cutting it would drop a wish without a word, so a
/// card agent goes without all of it until it is shortened.
fn check_size(text: &str) -> Result<()> {
    let has = text.len();
    ensure!(
        has <= MAX_BYTES,
        "the card preferences have {} KB, at most {}: shorten them on the Profile page",
        has.div_ceil(1024),
        MAX_BYTES / 1024
    );
    Ok(())
}
