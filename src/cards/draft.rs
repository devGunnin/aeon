//! What the card agent writes. A refusal names everything wrong at once, so that a short card
//! takes one try and a long one cannot be saved. What is merely missing is never refused.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::facets::{self, Claim, Readings};
use super::patch::Patch;
use super::proof::{self, Piece, Proof, Sources};

pub(crate) const TITLE_CHARS: usize = 72;
pub(crate) const ABOUT_CHARS: usize = 160;
pub(crate) const REASON_CHARS: usize = 80;
pub(crate) const LABEL_CHARS: usize = 28;
pub(crate) const DETAIL_CHARS: usize = 80;
/// On each side.
pub(crate) const MAX_REASONS: usize = 3;
pub(crate) const MAX_OPTIONS: usize = 4;
pub(crate) const VALUE_CHARS: usize = 28;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    title: String,
    #[serde(default)]
    about: String,
    #[serde(default)]
    pros: Vec<String>,
    #[serde(default)]
    cons: Vec<String>,
    #[serde(default)]
    options: Vec<Offer>,
    #[serde(default)]
    suggest: Option<String>,
    #[serde(default)]
    facets: BTreeMap<String, Claim>,
    #[serde(default)]
    proof: Vec<Piece>,
}

/// One answer the card agent offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Offer {
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub pros: Vec<String>,
    #[serde(default)]
    pub cons: Vec<String>,
}

/// A card as the card agent wrote it and Aeon checked it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Body {
    pub title: String,
    /// What this is, for somebody who has not heard of it.
    pub about: Option<String>,
    /// For and against going ahead with what the title asks.
    pub pros: Vec<String>,
    pub cons: Vec<String>,
    pub options: Vec<Offer>,
    pub suggest: Option<String>,
    pub facets: Readings,
    pub proof: Vec<Proof>,
}

/// What a card of this kind allows.
pub(crate) struct Rules<'a> {
    /// Answers the card always has; the agent adds its own beside them.
    pub fixed: &'a [&'a str],
    pub min_options: usize,
    pub max_options: usize,
    pub patch: Option<&'a Patch<'a>>,
    pub sources: Sources<'a>,
}

/// Characters that show nothing, or turn around the text that follows them.
pub(super) fn is_hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// One trimmed line of at most `max` characters, without its full stop.
pub(crate) fn line(text: &str, max: usize) -> Result<String, String> {
    let text = text.trim();
    let text = text.strip_suffix('.').filter(|rest| !rest.ends_with('.')).unwrap_or(text);
    let length = text.chars().count();
    if text.is_empty() {
        return Err("is empty".into());
    }
    if text.chars().any(|c| c.is_control() || is_hidden(c)) {
        return Err("must be one line of plain text".into());
    }
    if length > max {
        return Err(format!("has {length} characters, at most {max}"));
    }
    Ok(text.to_string())
}

/// A line that is read as prose ends as prose does.
fn sentence(line: String) -> String {
    if line.ends_with(['.', '!', '?', '…']) { line } else { line + "." }
}

/// Checks the card's lines, keeping what is wrong with any of them.
struct Lines {
    errors: Vec<String>,
}

impl Lines {
    fn take(&mut self, what: &str, text: &str, max: usize) -> String {
        line(text, max).unwrap_or_else(|why| {
            self.errors.push(format!("{what} {why}"));
            String::new()
        })
    }

    /// As `take`, for a text that may be left out.
    fn take_any(&mut self, what: &str, text: &str, max: usize) -> Option<String> {
        (!text.trim().is_empty()).then(|| self.take(what, text, max))
    }

    fn reasons(&mut self, what: &str, reasons: &[String]) -> Vec<String> {
        if reasons.len() > MAX_REASONS {
            self.errors.push(format!("{what}: at most {MAX_REASONS}, the ones that weigh most"));
        }
        let taken = reasons.iter().enumerate();
        taken.map(|(at, text)| self.take(&format!("{what}[{at}]"), text, REASON_CHARS)).collect()
    }
}

impl Draft {
    pub fn check(self, rules: &Rules) -> Result<Body, Vec<String>> {
        let mut lines = Lines { errors: Vec::new() };
        let title = lines.take("title", &self.title, TITLE_CHARS);
        let about = lines.take_any("about", &self.about, ABOUT_CHARS).map(sentence);
        let pros = lines.reasons("pros", &self.pros);
        let cons = lines.reasons("cons", &self.cons);
        let mut options = Vec::new();
        for (index, offer) in self.options.iter().enumerate() {
            let name = |part: &str| format!("options[{index}].{part}");
            let detail = lines.take_any(&name("detail"), &offer.detail, DETAIL_CHARS);
            options.push(Offer {
                label: lines.take(&name("label"), &offer.label, LABEL_CHARS),
                detail: detail.unwrap_or_default(),
                pros: lines.reasons(&name("pros"), &offer.pros),
                cons: lines.reasons(&name("cons"), &offer.cons),
            });
        }
        let mut errors = lines.errors;
        check_options(&options, rules, &mut errors);
        let suggest = self.suggest.map(|label| label.trim().to_string());
        if let Some(label) = &suggest
            && !options.iter().map(|offer| offer.label.as_str()).any(|known| known == label)
            && !rules.fixed.contains(&label.as_str())
        {
            errors.push(format!("suggest: `{label}` is not the label of an option"));
        }
        let proof = proof::check(self.proof, &rules.sources, &mut errors);
        let facets = facets::check(&self.facets, rules.patch, &mut errors);
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Body { title, about, pros, cons, options, suggest, facets, proof })
    }
}

fn check_options(options: &[Offer], rules: &Rules, errors: &mut Vec<String>) {
    let (min, max) = (rules.min_options, rules.max_options);
    if !(min..=max).contains(&options.len()) {
        errors.push(match (min, max) {
            (_, 0) => format!("options: this card has only {}", rules.fixed.join(" and ")),
            (0, _) => format!("options: at most {max}"),
            _ => format!("options: {min} to {max} answers to choose between"),
        });
    }
    let mut seen: Vec<String> = rules.fixed.iter().map(|label| label.to_lowercase()).collect();
    for label in options.iter().map(|offer| &offer.label).filter(|label| !label.is_empty()) {
        if seen.contains(&label.to_lowercase()) {
            errors.push(format!("options: `{label}` is there already"));
        }
        seen.push(label.to_lowercase());
    }
}
