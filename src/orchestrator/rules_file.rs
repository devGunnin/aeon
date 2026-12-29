//! The `AGENTS.md` in the orchestrator's directory. Codex and agy have no system prompt to set.
//! They read this file when a session starts, resumes and compacts, so it holds what Claude Code
//! gets in its system prompt.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::profile::write_markdown;

/// The operator may keep text of their own in the file. It stays, below this line.
const END: &str =
    "\n\n<!-- Aeon rewrites everything above this line. Your own text can go below. -->\n";

pub(super) struct RulesFile {
    path: PathBuf,
    now: String,
}

impl RulesFile {
    pub(super) fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("AGENTS.md");
        let now = match std::fs::read_to_string(&path) {
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            read => read.with_context(|| format!("could not read {}", path.display()))?,
        };
        Ok(Self { path, now })
    }

    fn own_text(&self) -> &str {
        self.now.split_once(END).map_or(&self.now, |(_, own)| own)
    }

    /// How many bytes of rules `engine` reads from this file; `None` if it has a system prompt.
    pub(super) fn room(&self, engine: &str) -> Option<usize> {
        // What Codex 0.180 and agy 1.6.5 read of one file. They cut off the rest.
        let limit: usize = match engine {
            "codex" => 32 * 1024,
            "agy" => 24_000,
            _ => return None,
        };
        Some(limit.saturating_sub(END.len() + self.own_text().len()))
    }

    /// Puts `rules` in the file. Without any, only the operator's own text stays.
    pub(super) fn save(&self, rules: &str) -> Result<()> {
        let own = self.own_text();
        let next = if rules.is_empty() { own.to_owned() } else { format!("{rules}{END}{own}") };
        if next == self.now {
            Ok(())
        } else if next.is_empty() {
            std::fs::remove_file(&self.path)
                .with_context(|| format!("could not remove {}", self.path.display()))
        } else {
            write_markdown(&self.path, &next)
        }
    }
}
