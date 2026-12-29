//! The `AGENTS.md` in the orchestrator's directory. Codex and agy have no system prompt to set.
//! They read this file when a session starts, resumes and compacts, so it holds what Claude Code
//! gets in its system prompt.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::profile::write_markdown;

const NAME: &str = "AGENTS.md";
/// Codex reads this one instead where it exists.
const OVERRIDE: &str = "AGENTS.override.md";
/// The operator may keep text of their own in the file. It stays, below this line.
const END: &str =
    "\n\n<!-- Aeon rewrites everything above this line. Your own text can go below. -->\n";

pub(super) struct RulesFile {
    path: PathBuf,
    /// What the engine reads of one file. It cuts off the rest.
    limit: usize,
    now: Result<String>,
}

impl RulesFile {
    /// The file `engine` reads in `dir`; `None` if it has a system prompt.
    pub(super) fn of(engine: &str, dir: &Path) -> Option<Self> {
        let over = dir.join(OVERRIDE);
        // Measured with Codex 0.180 and agy 1.6.5.
        let (path, limit) = match engine {
            "codex" if over.is_file() => (over, 32 * 1024),
            "codex" => (dir.join(NAME), 32 * 1024),
            "agy" => (dir.join(NAME), 24_000),
            _ => return None,
        };
        let now = if path.exists() { read(&path) } else { Ok(String::new()) };
        Some(Self { path, limit, now })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// How many bytes of rules fit beside the operator's own text.
    pub(super) fn room(&self) -> usize {
        let own = self.now.as_deref().map_or(0, |now| own_text(now).len());
        self.limit.saturating_sub(END.len() + own)
    }

    pub(super) fn save(self, rules: &str) -> Result<()> {
        let now = self.now?;
        let next = format!("{rules}{END}{}", own_text(&now));
        if next == now { Ok(()) } else { write_markdown(&self.path, &next) }
    }
}

/// Takes Aeon's rules out of every file but `used`, so that no engine reads old ones.
pub(super) fn clear(dir: &Path, used: Option<&Path>) {
    for path in [NAME, OVERRIDE].map(|name| dir.join(name)) {
        // A file that Aeon cannot read is not one it wrote.
        let Ok(now) = read(&path) else { continue };
        if used == Some(&path) || !now.contains(END) {
            continue;
        }
        let own = own_text(&now);
        let cleared = if own.is_empty() {
            std::fs::remove_file(&path).map_err(Into::into)
        } else {
            write_markdown(&path, own)
        };
        if let Err(err) = cleared {
            eprintln!("aeon: old rules stay in {}: {err:#}", path.display());
        }
    }
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))
}

fn own_text(now: &str) -> &str {
    now.split_once(END).map_or(now, |(_, own)| own)
}
