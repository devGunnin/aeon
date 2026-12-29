//! The `AGENTS.md` in the orchestrator's directory. Codex and agy have no system prompt to set.
//! They read this file when a session starts, resumes and compacts, so it holds what Claude Code
//! gets in its system prompt.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

use crate::context::directive_ids;
use crate::model::Directive;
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

    /// What a turn says after its rules if they could not be saved, as the engine still reads the
    /// old file. Codex goes on with old rules unless each one is named. This is only about that
    /// turn: the next one may save the file again.
    pub(super) fn replacement(&self, rules: &str, directives: &[Directive]) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let old = std::fs::read(&self.path).unwrap_or_default();
        let old = String::from_utf8_lossy(&old).replace('\0', "");
        let mut text = format!(
            "\n# This message replaces {name}\n\
             Aeon could not update {name}, so your copy is out of date. For this message, ignore \
             all of it and follow only the rules given here.\n"
        );
        let managed = old.split_once(END).map_or("", |(managed, _)| managed);
        for heading in managed.lines().filter(|line| line.starts_with('#')) {
            if !rules.lines().any(|line| line == heading) {
                text.push_str(&format!("\n{heading}\n[Withdrawn. No longer applies.]\n(none)\n"));
            }
        }
        // If any directives remain, the heading alone cannot tell the engine which ones went away.
        if !directives.is_empty() {
            for id in directive_ids(managed) {
                if !directives.iter().any(|d| d.id == id) {
                    text.push_str(&format!("\n[d{id}]\n[Withdrawn. No longer applies.]\n(none)\n"));
                }
            }
        }
        // The engine reads no more than this of it either.
        let own: String = own_text(&old).chars().take(self.limit).collect();
        if !own.trim().is_empty() {
            text.push_str(&format!(
                "\n# The operator's own text in {name}, which still applies\n{own}\n"
            ));
        }
        text
    }

    /// How many bytes of rules fit beside the operator's own text.
    pub(super) fn room(&self) -> usize {
        let own = self.now.as_deref().map_or(0, |now| own_text(now).len());
        self.limit.saturating_sub(END.len() + own)
    }

    pub(super) fn save(&self, rules: &str) -> Result<()> {
        let now = self.now.as_ref().map_err(|err| anyhow!("{err:#}"))?;
        let next = format!("{rules}{END}{}", own_text(now));
        if next == *now { Ok(()) } else { write_markdown(&self.path, &next) }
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
