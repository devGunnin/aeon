//! What a change can do to the operator, as a few facets that mean the same on every card.
//! Aeon measures the first; the card agent reads the rest, and cites the lines it read.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::draft::{line, one_line};
use super::patch::{Patch, PatchFile};
use crate::items::clip;

#[cfg(test)]
mod tests;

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
    /// Parts of an added line that throw something away for good: never a low level.
    destroys: &'static [&'static str],
}

/// Aeon counts this one itself.
pub(crate) const REACH: &str = "reach";

pub(crate) const FACETS: &[Facet] = &[
    Facet { key: REACH, label: "Reach", asks: "", paths: &[], lines: &[], destroys: &[] },
    Facet {
        key: "api",
        label: "API",
        asks: "routes, commands, flags or formats that callers use",
        paths: &["api.", "/api/", "routes", "openapi", ".proto", ".graphql", "cli."],
        lines: &[".route(", "#[arg(", "@app.", "@router.", "app.get(", "app.post("],
        destroys: &[],
    },
    Facet {
        key: "data",
        label: "Data",
        asks: "schema, migrations, stored formats, deletions",
        paths: &["migration", ".sql", "schema"],
        lines: &[
            "create table",
            "alter table",
            "create index",
            "add column",
            "add_column",
            "create_table",
            "remove_file",
            "remove_dir_all",
            "rmtree(",
            "unlink(",
            "rm -rf",
        ],
        destroys: &[
            "drop table",
            "drop column",
            "drop database",
            "delete from",
            "truncate table",
            "drop_table",
            "drop_column",
            "remove_column",
        ],
    },
    Facet {
        key: "access",
        label: "Access",
        asks: "secrets, permissions, origins, sandboxing, CI rights",
        paths: &["auth", "permission", "credential", ".env", "codeowners", ".github/workflows/"],
        lines: &[
            "secret",
            "credential",
            "password",
            "api_key",
            "private_key",
            "chmod",
            "sudo ",
            "allow_origin",
            "allow-origin",
            "sandbox",
        ],
        destroys: &[],
    },
    Facet {
        key: "network",
        label: "Network",
        asks: "new calls out, listeners, hosts",
        paths: &[],
        lines: &[
            "http://",
            "https://",
            "fetch(",
            "websocket",
            "eventsource",
            "xmlhttprequest",
            "sendbeacon",
            "axios",
            "import requests",
            "requests.get(",
            "requests.post(",
            "requests.put(",
            "requests.patch(",
            "requests.delete(",
            "requests.request(",
            "requests.session(",
            "urllib",
            "httpx",
            "aiohttp",
            "http.client",
            "reqwest",
            "tcpstream",
            "tcplistener",
            "socket(",
            "curl ",
            "wget ",
        ],
        destroys: &[],
    },
    Facet {
        key: "prompts",
        label: "Prompts",
        asks: "text that agents read, and so what they do and cost",
        paths: &["prompt", "agents.md", "claude.md", "skill.md"],
        lines: &["_prompt"],
        destroys: &[],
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
            "bun.lock",
            "deno.json",
            "deno.lock",
            "requirements",
            "pyproject",
            "poetry.lock",
            "uv.lock",
            "pipfile",
            "setup.py",
            "setup.cfg",
            "go.mod",
            "go.sum",
            "gemfile",
            ".gemspec",
            "build.gradle",
            "libs.versions.toml",
            "pom.xml",
            "composer.",
            ".csproj",
            "package.swift",
            "podfile",
            "pubspec",
            "mix.exs",
        ],
        lines: &[
            "<script src",
            "cdn.",
            "unpkg.com",
            "pip install",
            "npm install",
            "npm i ",
            "cargo install",
            "apt install",
            "apt-get install",
        ],
        destroys: &[],
    },
];

/// Prose names hosts and secrets without using them.
const PROSE: [&str; 5] = [".md", ".txt", ".svg", ".json", ".lock"];
const MAX_LEVEL: u8 = 3;
pub(super) const VALUE_CHARS: usize = 28;
const LABEL_CHARS: usize = 24;
/// More are no longer read at a glance.
const MAX_OWN: usize = 8;
const MAX_CITES: usize = 3;
const MIN_QUOTE_CHARS: usize = 4;
const QUOTE_CHARS: usize = 200;
const SIGNS_SHOWN: usize = 3;
const MISSED_KEPT: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Basis {
    /// Counted by Aeon.
    Measured,
    /// The card agent's words about lines that Aeon found in the diff. Nobody checked that the
    /// words fit the lines.
    Cited,
    /// The card agent's judgement, as is every "none seen".
    Inferred,
}

/// A place in the card's own diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub file: String,
    /// The line of the patch text, counted from 1.
    pub at: usize,
}

/// Files with a sign of the facet that the card agent did not cite.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Missed {
    pub files: usize,
    /// Where to look in the first of them.
    pub places: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reading {
    /// 0 is nothing seen, 3 is hard to undo.
    pub level: u8,
    pub value: String,
    pub basis: Basis,
    pub evidence: Vec<Evidence>,
    pub missed: Missed,
}

pub(crate) type Readings = BTreeMap<String, Reading>;

/// A facet the card agent made up for one card, such as what an option costs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Own {
    pub label: String,
    pub reading: Reading,
}

/// The facets of a card, where its agent chose to draw them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Drawn {
    /// Whether they are about the diff. Then every known facet shows, read or not.
    pub of_change: bool,
    pub known: Readings,
    pub own: Vec<Own>,
}

impl Drawn {
    /// Whether anything here cites the diff, and so is about that one only.
    pub fn reads_lines(&self) -> bool {
        !self.known.is_empty() || self.own.iter().any(|own| !own.reading.evidence.is_empty())
    }

    pub fn forget_lines(&mut self) {
        self.known.clear();
        self.own.retain(|own| own.reading.evidence.is_empty());
    }
}

/// What the card agent says about one facet: a known one by its key or label, or its own.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {
    facet: String,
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
    pub at: usize,
    pub line: &'a str,
    destroys: bool,
}

impl Sign<'_> {
    fn name(&self) -> String {
        format!("{} (`{}`)", self.file, clip(self.line, 80))
    }
}

impl Facet {
    fn find(name: &str) -> Option<&'static Facet> {
        let named = |known: &str| known.eq_ignore_ascii_case(name.trim());
        FACETS.iter().find(|facet| named(facet.key) || named(facet.label))
    }

    /// The most telling line of a file, if the file has anything to do with the facet.
    fn sign<'a>(&self, file: &'a PatchFile<'a>) -> Option<Sign<'a>> {
        let path = file.path.to_lowercase();
        let named = self.paths.iter().any(|part| path.contains(part));
        let prose = PROSE.iter().any(|ending| path.ends_with(ending));
        let code = if prose { &[] } else { file.changes.as_slice() };
        let destroys = code.iter().find(|change| change.added && change.holds(self.destroys));
        let told = destroys.or_else(|| code.iter().find(|change| change.holds(self.lines)));
        if told.is_none() && !named {
            return None;
        }
        let change = told.or(file.changes.first());
        Some(Sign {
            file: &file.path,
            at: change.map_or(file.at, |change| change.at),
            line: change.map_or("", |change| change.text.trim()),
            destroys: destroys.is_some(),
        })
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
    let (basis, evidence, missed) = (Basis::Measured, Vec::new(), Missed::default());
    Reading { level, value, basis, evidence, missed }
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

/// Turns claims into readings the operator can rely on. What cannot be shown reads as not
/// checked, and `notes` tell the card agent why.
pub(crate) fn draw(claims: &[Claim], patch: Option<&Patch>, notes: &mut Vec<String>) -> Drawn {
    let mut drawn = Drawn { of_change: patch.is_some() && claims.is_empty(), ..Drawn::default() };
    for claim in claims {
        let taken = match (Facet::find(&claim.facet), patch) {
            (Some(facet), Some(_)) if facet.key == REACH => {
                drawn.of_change = true;
                Err("Aeon counts it itself".into())
            }
            (Some(facet), Some(patch)) => {
                drawn.of_change = true;
                facet.reading(claim, patch).map(|reading| {
                    drawn.known.extend(reading.map(|reading| (facet.key.to_string(), reading)));
                })
            }
            (known, _) => claim.own(known, patch).and_then(|own| {
                let seen = drawn.own.iter().any(|other| other.label == own.label);
                match () {
                    () if seen => Err("is there already".into()),
                    () if drawn.own.len() == MAX_OWN => {
                        Err(format!("at most {MAX_OWN} of your own"))
                    }
                    () => Ok(drawn.own.push(own)),
                }
            }),
        };
        if let Err(why) = taken {
            notes.push(format!("facet {}: {why}", clip(&claim.facet, LABEL_CHARS)));
        }
    }
    drawn
}

impl Claim {
    /// A facet that only this card has. Nothing says what it should cite, so without a line of
    /// the diff it is the agent's judgement.
    fn own(&self, known: Option<&Facet>, patch: Option<&Patch>) -> Result<Own, String> {
        if self.level > MAX_LEVEL {
            return Err(format!("level is 0 to {MAX_LEVEL}"));
        }
        let name = known.map_or(self.facet.as_str(), |facet| facet.label);
        let label = line(name, LABEL_CHARS).map_err(|why| format!("its name {why}"))?;
        let level = ["none", "little", "some", "a lot"][usize::from(self.level)];
        let value = one_line(&self.value, VALUE_CHARS).unwrap_or_else(|| level.into());
        let cites = match patch {
            Some(patch) => self.evidence.iter().map(|cite| cite.find(patch)).collect(),
            None if self.evidence.is_empty() => Ok(Vec::new()),
            None => Err("there is no diff to cite".into()),
        };
        let evidence: Vec<Evidence> = cites?;
        let cited = !evidence.is_empty() && !self.inferred;
        let basis = if cited { Basis::Cited } else { Basis::Inferred };
        let missed = Missed::default();
        Ok(Own { label, reading: Reading { level: self.level, value, basis, evidence, missed } })
    }
}

impl Facet {
    fn reading(&self, claim: &Claim, patch: &Patch) -> Result<Option<Reading>, String> {
        if claim.level > MAX_LEVEL {
            return Err(format!("level is 0 to {MAX_LEVEL}"));
        }
        let signs = self.signs(patch);
        let most = MAX_CITES.max(signs.len());
        if claim.evidence.len() > most {
            return Err(format!("cite at most {most} places"));
        }
        let cites = claim.evidence.iter().map(|cite| cite.find(patch));
        let evidence = cites.collect::<Result<Vec<_>, _>>()?;
        self.owns_up(claim, patch, &signs, &evidence)?;
        let uncited = |sign: &&Sign| !evidence.iter().any(|cite| cite.file == sign.file);
        let missed: Vec<&Sign> = signs.iter().filter(uncited).collect();
        if claim.level == 0 {
            return none_seen(patch, &missed, evidence);
        }
        let value = line(&claim.value, VALUE_CHARS)
            .map_err(|why| format!("value {why}, such as `2 routes added`"))?;
        if evidence.is_empty() {
            return Err("level 1 and up needs evidence: {\"file\", \"quote\"} from the diff".into());
        }
        let basis = if claim.inferred { Basis::Inferred } else { Basis::Cited };
        let place = |sign: &&Sign| Evidence { file: sign.file.to_string(), at: sign.at };
        let places = missed.iter().take(MISSED_KEPT).map(place).collect();
        let missed = Missed { files: missed.len(), places };
        Ok(Some(Reading { level: claim.level, value, basis, evidence, missed }))
    }

    /// A line that throws data away is cited, and is level 3 unless the agent says that it is
    /// its own judgement.
    fn owns_up(
        &self,
        claim: &Claim,
        patch: &Patch,
        signs: &[Sign],
        evidence: &[Evidence],
    ) -> Result<(), String> {
        let Some(worst) = signs.iter().find(|sign| sign.destroys) else { return Ok(()) };
        let destroys = |cite: &Evidence| {
            let changes = patch.file(&cite.file).map_or(&[][..], |file| &file.changes);
            changes.iter().any(|c| c.at == cite.at && c.added && c.holds(self.destroys))
        };
        if !evidence.iter().any(destroys) {
            return Err(format!("cite the line that throws data away: {}", worst.name()));
        }
        if claim.level < MAX_LEVEL && !claim.inferred {
            return Err(format!(
                "{} throws data away: level {MAX_LEVEL}, or \"inferred\": true if you judge it \
                 harmless",
                worst.name()
            ));
        }
        Ok(())
    }
}

/// Nothing proves an absence, so this is always a judgement. It needs a whole diff, and an
/// account of every file that has a sign.
fn none_seen(
    patch: &Patch,
    missed: &[&Sign],
    evidence: Vec<Evidence>,
) -> Result<Option<Reading>, String> {
    if !patch.complete {
        return Ok(None);
    }
    if !missed.is_empty() {
        let named: Vec<String> = missed.iter().take(SIGNS_SHOWN).map(|sign| sign.name()).collect();
        let more = match missed.len() - named.len() {
            0 => String::new(),
            more => format!(" and {more} more files"),
        };
        return Err(format!(
            "level 0, but there are signs in {}{more}: cite a line of each as evidence for why it \
             does not count, raise the level, or leave the facet out",
            named.join(", ")
        ));
    }
    let (value, basis) = ("none seen".into(), Basis::Inferred);
    Ok(Some(Reading { level: 0, value, basis, evidence, missed: Missed::default() }))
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
