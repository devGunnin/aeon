//! What the card agent writes: the ask as a JSON object, then its canvas. Answers are read from
//! the ask, so a wrong one is refused; nothing merely missing is, and nothing on the canvas.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::canvas::Block;
use super::facets::Drawn;
use super::kind::{Kind, MERGE};
use super::rewrite::Rewrite;
use crate::items::clip;
use crate::redact::Redactor;

/// What a row of the inbox shows of a title on a wide screen.
pub(super) const TITLE_FITS: usize = 72;
const TITLE_CHARS: usize = 200;
pub(super) const LABEL_FITS: usize = 28;
const LABEL_CHARS: usize = 60;
pub(super) const DETAIL_FITS: usize = 80;
const DETAIL_CHARS: usize = 200;

/// One answer the card agent offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Offer {
    pub label: String,
    #[serde(default)]
    pub detail: String,
    /// Only a fixed Merge extended with an instruction. Never infer this from saved prose.
    #[serde(default)]
    pub merge: bool,
}

/// What is asked. All of it may be left out: the card's question and its fixed answers stay.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Ask {
    title: Option<String>,
    options: Vec<Offered>,
    suggest: Option<String>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
struct Offered {
    label: String,
    also: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// A card as its agent wrote it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Body {
    pub title: Option<String>,
    pub options: Vec<Offer>,
    pub suggest: Option<String>,
    pub canvas: Vec<Block>,
    /// The facets the canvas shows, if it shows any.
    pub facets: Option<Drawn>,
    /// Set once a later run of its agent changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<Rewrite>,
}

/// Characters that show nothing, or turn around the text that follows them.
pub(super) fn is_hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// One trimmed line of at most `max` characters, without its full stop.
pub(super) fn line(text: &str, max: usize) -> Result<String, String> {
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

/// `text` as one line, cut at `max` characters. `None` when nothing is left to read.
pub(super) fn one_line(text: &str, max: usize) -> Option<String> {
    let plain: String = text.chars().filter(|c| !is_hidden(*c)).collect();
    let words = plain.split(|c: char| c.is_whitespace() || c.is_control());
    let joined = words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    let joined = joined.strip_suffix('.').filter(|rest| !rest.ends_with('.')).unwrap_or(&joined);
    (!joined.is_empty()).then(|| clip(joined, max))
}

/// Takes the JSON object off the start of `text`. What follows it is the canvas.
pub(super) fn split(text: &str) -> Result<(Ask, &str), String> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !text.starts_with('{') {
        return Ok((Ask::default(), text));
    }
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Ask>();
    let ask = values.next().expect("an opening brace starts a value");
    let ask = ask.map_err(|err| format!("the JSON object at the start: {err}"))?;
    Ok((ask, &text[values.byte_offset()..]))
}

/// First words that put a merge off or set a condition, as in "later" or "but only if CI is green".
const HOLDS_BACK: &[&str] = &[
    "after", "before", "if", "later", "long", "never", "not", "once", "pending", "provided",
    "soon", "tomorrow", "unless", "until", "wait", "when",
];

/// Whether `also` starts by holding back the merge it stands beside: that must not authorize it.
/// A time named further on, as in "tag it once CI is green", is about what follows the merge.
fn holds_back(also: &str) -> bool {
    let words = also.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let mut words = words.map(str::to_lowercase);
    let first = words.find(|word| !["but", "and", "only", "as"].contains(&word.as_str()));
    first.is_some_and(|word| HOLDS_BACK.contains(&word.as_str()))
}

impl Ask {
    /// Returns the checked title, options and suggestion, or everything that is wrong. `notes`
    /// get what was saved differently from how it was written.
    pub fn check(
        self,
        kind: Kind,
        redactor: &Redactor,
        notes: &mut Vec<String>,
    ) -> Result<Body, Vec<String>> {
        let mut errors = Vec::new();
        let title = self.title.and_then(|title| one_line(&redactor.redact(&title), TITLE_CHARS));
        match &title {
            None => notes.push("title: none, so the card shows the bare question".into()),
            Some(title) if title.chars().count() > TITLE_FITS => notes.push(format!(
                "title: {} characters, the list shows {TITLE_FITS}",
                title.chars().count()
            )),
            Some(_) => {}
        }
        let inner = self.options.iter().flat_map(|offer| offer.more.keys());
        let unknown: Vec<&str> = self.more.keys().chain(inner).map(String::as_str).collect();
        if !unknown.is_empty() {
            notes.push(format!(
                "{}: not shown; whatever you want to say goes on the canvas below the JSON",
                unknown.join(", ")
            ));
        }
        let mut options = Vec::new();
        for (at, offer) in self.options.into_iter().enumerate() {
            let also = offer.also.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let (label, merge) = match also {
                Some(also) if kind == Kind::Merge && offer.label == MERGE.label => {
                    let held = holds_back(also);
                    if held {
                        notes.push(format!(
                            "options[{at}] only answers: `{also}` puts the merge off or sets a \
                             condition. `also` is for what to do beside a merge now"
                        ));
                    }
                    (format!("Merge, {also}"), !held)
                }
                _ => {
                    if also.is_some() || kind == Kind::Merge && offer.label.starts_with("Merge,") {
                        notes.push(format!(
                            "options[{at}] only answers. For a merge plus an instruction on a \
                             merge card use `{{\"label\":\"Merge\",\"also\":\"…\"}}`"
                        ));
                    }
                    (offer.label, false)
                }
            };
            match line(&redactor.redact(&label), LABEL_CHARS) {
                Ok(label) => {
                    let detail = offer.detail.map(|detail| redactor.redact(&detail));
                    let detail = detail.and_then(|detail| one_line(&detail, DETAIL_CHARS));
                    options.push(Offer { label, detail: detail.unwrap_or_default(), merge });
                }
                Err(why) => errors.push(format!("options[{at}].label {why}")),
            }
        }
        check_options(&options, kind, &mut errors);
        let suggest = self.suggest.and_then(|label| one_line(&label, LABEL_CHARS));
        if let Some(label) = &suggest {
            let fixed = kind.fixed().iter().map(|fixed| fixed.label);
            let mut known = options.iter().map(|offer| offer.label.as_str()).chain(fixed);
            if !known.any(|known| known == label) {
                errors.push(format!("suggest: `{label}` is not the label of an option"));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Body { title, options, suggest, canvas: Vec::new(), facets: None, rewrite: None })
    }
}

/// An answer comes back by its label, so every label names one option.
fn check_options(options: &[Offer], kind: Kind, errors: &mut Vec<String>) {
    let fixed: Vec<&str> = kind.fixed().iter().map(|fixed| fixed.label).collect();
    match kind.own_options() {
        0 if !options.is_empty() => {
            errors.push(format!("options: this card has only {}", fixed.join(" and ")));
        }
        most if options.len() > most => errors.push(format!("options: at most {most}")),
        _ => {}
    }
    let mut seen: Vec<String> = fixed.iter().map(|label| label.to_lowercase()).collect();
    for label in options.iter().map(|offer| &offer.label) {
        if seen.contains(&label.to_lowercase()) {
            errors.push(format!("options: `{label}` is there already"));
        }
        seen.push(label.to_lowercase());
    }
}
