//! What a change can do to the operator, as a few facets that mean the same on every card.
//! Aeon measures the first; the card agent reads the rest, and cites the lines it read.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::draft::{VALUE_CHARS, line};
use super::patch::{Patch, PatchFile};
use crate::items::clip;

/// One facet. A new one is a new row in [`FACETS`]: the card agent is asked for it, and the
/// web app draws it, without either naming it.
pub(crate) struct Facet {
    pub key: &'static str,
    pub label: &'static str,
    /// What the card agent looks for.
    pub asks: &'static str,
    /// Parts of a path, in lower case, that say this facet is touched.
    paths: &'static [&'static str],
    /// Parts of a changed line of code, in lower case, that say so.
    lines: &'static [&'static str],
}

/// Aeon counts this one itself.
pub(crate) const REACH: &str = "reach";

pub(crate) const FACETS: &[Facet] = &[
    Facet { key: REACH, label: "Reach", asks: "", paths: &[], lines: &[] },
    Facet {
        key: "api",
        label: "API",
        asks: "routes, commands, flags or formats that callers use",
        paths: &["api.", "/api/", "routes", "openapi", ".proto", ".graphql", "cli."],
        lines: &[".route(", "#[arg(", "@app.", "@router.", "app.get(", "app.post("],
    },
    Facet {
        key: "data",
        label: "Data",
        asks: "schema, migrations, stored formats, deletions",
        paths: &["migration", ".sql", "schema"],
        lines: &["create table", "alter table", "drop table", "create index", "add column"],
    },
    Facet {
        key: "access",
        label: "Access",
        asks: "secrets, permissions, origins, sandboxing, CI rights",
        paths: &["auth", "permission", "credential", ".env", "codeowners", ".github/workflows/"],
        lines: &["secret", "credential", "password", "api_key", "chmod", "allow_origin", "sandbox"],
    },
    Facet {
        key: "network",
        label: "Network",
        asks: "new calls out, listeners, hosts",
        paths: &[],
        lines: &["http://", "https://", "fetch(", "websocket", "tcpstream", "tcplistener", "curl "],
    },
    Facet {
        key: "prompts",
        label: "Prompts",
        asks: "text that agents read, and so what they do and cost",
        paths: &["prompt", "agents.md", "claude.md", "skill.md"],
        lines: &["_prompt"],
    },
    Facet {
        key: "deps",
        label: "Packages",
        asks: "dependencies added, removed or moved",
        paths: &[
            "cargo.",
            "package.json",
            "package-lock",
            "yarn.lock",
            "pnpm-lock",
            "requirements",
            "pyproject",
            "poetry.lock",
            "uv.lock",
            "go.mod",
            "go.sum",
            "gemfile",
        ],
        lines: &[],
    },
];

/// Prose names hosts and secrets without using them.
const PROSE: [&str; 5] = [".md", ".txt", ".svg", ".json", ".lock"];
const MAX_LEVEL: u8 = 3;
const MAX_CITES: usize = 3;
const MIN_QUOTE_CHARS: usize = 4;
const QUOTE_CHARS: usize = 200;
const SIGNS_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Basis {
    /// Counted by Aeon.
    Measured,
    /// Read by the card agent, in lines Aeon found in the diff.
    Checked,
    /// The card agent's judgement, not something the diff says.
    Inferred,
}

/// A place in the card's own diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub file: String,
    /// The line of the patch text, counted from 1.
    pub at: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reading {
    /// 0 is untouched, 3 is hard to undo.
    pub level: u8,
    pub value: String,
    pub basis: Basis,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
}

pub(crate) type Readings = BTreeMap<String, Reading>;

/// What the card agent says about one facet.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {
    level: u8,
    #[serde(default)]
    value: String,
    #[serde(default)]
    inferred: bool,
    #[serde(default)]
    evidence: Vec<Cite>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cite {
    file: String,
    #[serde(default)]
    quote: String,
}

/// A place that suggests a facet is touched. It proves nothing; the card agent must look.
pub(crate) struct Sign<'a> {
    pub file: &'a str,
    pub line: &'a str,
}

impl Facet {
    fn find(key: &str) -> Option<&'static Facet> {
        FACETS.iter().find(|facet| facet.key == key && facet.key != REACH)
    }

    fn sign<'a>(&self, file: &'a PatchFile<'a>) -> Option<Sign<'a>> {
        let path = file.path.to_lowercase();
        if self.paths.iter().any(|part| path.contains(part)) {
            let line = file.changes.first().map_or("", |change| change.text.trim());
            return Some(Sign { file: &file.path, line });
        }
        if PROSE.iter().any(|ending| path.ends_with(ending)) {
            return None;
        }
        let change = file.changes.iter().find(|change| {
            let text = change.text.to_lowercase();
            self.lines.iter().any(|part| text.contains(part))
        })?;
        Some(Sign { file: &file.path, line: change.text.trim() })
    }

    pub fn signs<'a>(&self, patch: &'a Patch<'a>) -> Vec<Sign<'a>> {
        patch.files.iter().filter_map(|file| self.sign(file)).collect()
    }
}

pub(crate) fn measure(patch: &Patch) -> Reading {
    let (files, lines) = (patch.files.len(), patch.changed_lines());
    // A quarter of this repository's commits change under 70 lines, a quarter over 1300.
    let level = match lines {
        _ if files == 0 => 0,
        ..100 => 1,
        100..1000 => 2,
        _ => 3,
    };
    let more = if patch.complete { "" } else { "+" };
    let count = |n: usize, unit: &str| match n {
        1 if patch.complete => format!("1 {unit}"),
        _ => format!("{n}{more} {unit}s"),
    };
    let value = format!("{}, {}", count(files, "file"), count(lines, "line"));
    Reading { level, value, basis: Basis::Measured, evidence: Vec::new() }
}

/// Lists what the search found, for the card agent to look at first.
pub(crate) fn guide(patch: &Patch) -> String {
    let mut out = String::new();
    for facet in FACETS.iter().filter(|facet| facet.key != REACH) {
        let signs = facet.signs(patch);
        out.push_str(&format!("- {}: {}.", facet.key, facet.asks));
        if signs.is_empty() {
            out.push_str(" No sign of it.\n");
            continue;
        }
        out.push_str(" Look at:\n");
        for sign in signs.iter().take(SIGNS_SHOWN) {
            out.push_str(&format!("  {}: {}\n", sign.file, clip(sign.line, 120)));
        }
        if signs.len() > SIGNS_SHOWN {
            out.push_str(&format!("  and {} more files\n", signs.len() - SIGNS_SHOWN));
        }
    }
    out
}

/// Turns claims into readings the operator can rely on. What cannot be shown stays out, and
/// reads as not checked. `errors` get what the card agent must put right.
pub(crate) fn check(
    claims: &BTreeMap<String, Claim>,
    patch: Option<&Patch>,
    errors: &mut Vec<String>,
) -> Readings {
    let Some(patch) = patch else {
        if !claims.is_empty() {
            errors.push("facets: this card has no diff to read them from, leave them out".into());
        }
        return Readings::new();
    };
    let mut readings = Readings::new();
    for (key, claim) in claims {
        let Some(facet) = Facet::find(key) else {
            let known: Vec<_> =
                FACETS.iter().map(|facet| facet.key).filter(|k| *k != REACH).collect();
            errors.push(format!("facets.{key}: not a facet, use {}", known.join(", ")));
            continue;
        };
        match facet.reading(claim, patch) {
            Ok(Some(reading)) => _ = readings.insert(key.clone(), reading),
            Ok(None) => {}
            Err(error) => errors.push(format!("facets.{key}: {error}")),
        }
    }
    readings
}

impl Facet {
    fn reading(&self, claim: &Claim, patch: &Patch) -> Result<Option<Reading>, String> {
        if claim.level > MAX_LEVEL {
            return Err(format!("level is 0 to {MAX_LEVEL}"));
        }
        if claim.evidence.len() > MAX_CITES {
            return Err(format!("cite at most {MAX_CITES} places"));
        }
        let cites = claim.evidence.iter().map(|cite| cite.find(patch));
        let evidence = cites.collect::<Result<Vec<_>, _>>()?;
        if claim.level == 0 {
            return self.untouched(claim, patch, evidence);
        }
        let value = line(&claim.value, VALUE_CHARS)
            .map_err(|why| format!("value {why}, such as `2 routes added`"))?;
        if evidence.is_empty() {
            return Err("level 1 and up needs evidence: {\"file\", \"quote\"} from the diff".into());
        }
        let basis = if claim.inferred { Basis::Inferred } else { Basis::Checked };
        Ok(Some(Reading { level: claim.level, value, basis, evidence }))
    }

    /// "Untouched" is shown only when a whole diff has no sign of the facet, or as the
    /// agent's judgement about the signs it cites.
    fn untouched(
        &self,
        claim: &Claim,
        patch: &Patch,
        evidence: Vec<Evidence>,
    ) -> Result<Option<Reading>, String> {
        if !patch.complete {
            return Ok(None);
        }
        let signs = self.signs(patch);
        let cited = evidence.iter().any(|cite| signs.iter().any(|sign| sign.file == cite.file));
        if let Some(sign) = signs.first().filter(|_| !cited) {
            return Err(format!(
                "level 0, but {} changes `{}`: raise the level, or cite that line as evidence \
                 for why it does not count",
                sign.file,
                clip(sign.line, 80)
            ));
        }
        let basis = if claim.inferred || cited { Basis::Inferred } else { Basis::Checked };
        Ok(Some(Reading { level: 0, value: "none".into(), basis, evidence }))
    }
}

impl Cite {
    fn find(&self, patch: &Patch) -> Result<Evidence, String> {
        let Some(file) = patch.file(&self.file) else {
            return Err(format!("`{}` is not a file in the diff", clip(&self.file, 120)));
        };
        // A binary or renamed file has no changed line to quote.
        if file.changes.is_empty() {
            return Ok(Evidence { file: self.file.clone(), at: file.at });
        }
        let quote = self.quote.trim().trim_start_matches(['+', '-']).trim();
        let length = quote.chars().count();
        if !(MIN_QUOTE_CHARS..=QUOTE_CHARS).contains(&length) {
            return Err(format!(
                "quote {MIN_QUOTE_CHARS} to {QUOTE_CHARS} characters of one changed line of {}",
                self.file
            ));
        }
        let found = file.changes.iter().find(|change| change.text.contains(quote));
        let Some(change) = found else {
            return Err(format!(
                "no changed line of {} contains `{}`: copy one exactly",
                self.file,
                clip(quote, 80)
            ));
        };
        Ok(Evidence { file: self.file.clone(), at: change.at })
    }
}
