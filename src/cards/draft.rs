//! What the card agent writes. Every limit is here, and a refusal names all of them at once,
//! so that a short card takes one try and a long one cannot be saved.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::facets::{self, Claim, Readings};
use super::patch::Patch;

pub(crate) const TITLE_CHARS: usize = 72;
pub(crate) const POINT_CHARS: usize = 96;
pub(crate) const LABEL_CHARS: usize = 28;
pub(crate) const DETAIL_CHARS: usize = 80;
pub(crate) const MAX_POINTS: usize = 3;
pub(crate) const MAX_OPTIONS: usize = 4;
pub(crate) const MAX_SHOWN: usize = 4;
pub(crate) const VALUE_CHARS: usize = 28;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    title: String,
    #[serde(default)]
    points: Vec<String>,
    #[serde(default)]
    options: Vec<Offer>,
    #[serde(default)]
    suggest: Option<String>,
    #[serde(default)]
    facets: BTreeMap<String, Claim>,
    #[serde(default)]
    show: Vec<String>,
}

/// One answer the card agent offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Offer {
    pub label: String,
    #[serde(default)]
    pub detail: String,
}

/// A card as the card agent wrote it and Aeon checked it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Body {
    pub title: String,
    pub points: Vec<String>,
    pub options: Vec<Offer>,
    pub suggest: Option<String>,
    pub facets: Readings,
    /// Files on the item's asset shelf.
    pub show: Vec<String>,
}

/// What a card of this kind allows.
pub(crate) struct Rules<'a> {
    /// Answers the card always has; the agent adds its own beside them.
    pub fixed: &'a [&'a str],
    pub min_options: usize,
    pub max_options: usize,
    pub patch: Option<&'a Patch<'a>>,
    pub on_shelf: &'a dyn Fn(&str) -> std::io::Result<bool>,
}

/// Characters that show nothing, or turn around the text that follows them.
fn is_hidden(c: char) -> bool {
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

impl Draft {
    pub fn check(self, rules: &Rules) -> Result<Body, Vec<String>> {
        let mut errors = Vec::new();
        let mut take = |what: &str, text: &str, max: usize| {
            line(text, max).unwrap_or_else(|why| {
                errors.push(format!("{what} {why}"));
                String::new()
            })
        };
        let title = take("title", &self.title, TITLE_CHARS);
        let points: Vec<_> = self
            .points
            .iter()
            .enumerate()
            .map(|(index, text)| take(&format!("points[{index}]"), text, POINT_CHARS))
            .collect();
        let options: Vec<_> = self
            .options
            .iter()
            .enumerate()
            .map(|(index, offer)| Offer {
                label: take(&format!("options[{index}].label"), &offer.label, LABEL_CHARS),
                detail: match offer.detail.trim() {
                    "" => String::new(),
                    text => take(&format!("options[{index}].detail"), text, DETAIL_CHARS),
                },
            })
            .collect();
        if points.len() > MAX_POINTS {
            errors.push(format!("points: at most {MAX_POINTS}"));
        }
        check_options(&options, rules, &mut errors);
        let suggest = self.suggest.map(|label| label.trim().to_string());
        if let Some(label) = &suggest
            && !options.iter().map(|offer| offer.label.as_str()).any(|known| known == label)
            && !rules.fixed.contains(&label.as_str())
        {
            errors.push(format!("suggest: `{label}` is not the label of an option"));
        }
        if self.show.len() > MAX_SHOWN {
            errors.push(format!("show: at most {MAX_SHOWN} files"));
        }
        for path in &self.show {
            match (rules.on_shelf)(path) {
                Ok(true) => {}
                Ok(false) => errors.push(format!("show: `{path}` is not on the asset shelf")),
                Err(err) => errors.push(format!("show: `{path}` cannot be read: {err}")),
            }
        }
        let facets = facets::check(&self.facets, rules.patch, &mut errors);
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Body { title, points, options, suggest, facets, show: self.show })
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
