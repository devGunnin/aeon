//! The evidence on a card: pictures and recordings from the asset shelf, measurements, and
//! copied output. Aeon looks for what it can in the worker's own words and says where it was.

use std::fs::File;
use std::io::{self, BufReader, Seek};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::draft::{is_hidden, line};
use crate::assets::{self, Asset};

pub(crate) const MAX_PROOF: usize = 4;
pub(crate) const CAPTION_CHARS: usize = 80;
pub(crate) const MEASURE_CHARS: usize = 40;
pub(crate) const QUOTE_LINES: usize = 8;
const QUOTE_LINE_CHARS: usize = 160;
const UNIT_CHARS: usize = 12;
/// Past this a number is not one that somebody measured, and its digits would not be exact.
const MAX_NUMBER: f64 = 1e15;

/// One piece as the card agent writes it: which keys it has says what it is.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Piece {
    before: Option<Side>,
    after: Option<Side>,
    file: Option<String>,
    measure: Option<String>,
    unit: Option<String>,
    quote: Option<String>,
    caption: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Side {
    Number(f64),
    Path(String),
}

/// One piece of evidence as a card shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Proof {
    /// The same thing without and with the change.
    Pair {
        before: Shown,
        after: Shown,
        caption: Option<String>,
    },
    File {
        file: Shown,
        caption: Option<String>,
    },
    Measure {
        label: String,
        before: Option<f64>,
        after: f64,
        unit: String,
        /// The words the numbers were read in.
        quote: Option<String>,
        source: Option<Source>,
    },
    Quote {
        text: String,
        caption: Option<String>,
        source: Option<Source>,
    },
}

/// A file of the shelf.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub path: String,
    /// The size of a picture, so that its place is there before it is.
    pub width: Option<usize>,
    pub height: Option<usize>,
    /// A picture that plays by itself.
    pub moves: bool,
}

/// Where Aeon itself found the words. Without one there is only the card agent's say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Report,
    Log,
}

/// What evidence is checked against.
pub(crate) struct Sources<'a> {
    pub shelf: &'a dyn Fn(&str) -> io::Result<Option<File>>,
    /// Which of the worker's words hold these, if any do.
    pub said: &'a dyn Fn(&str) -> Result<Option<Source>>,
}

pub(super) fn check(pieces: Vec<Piece>, from: &Sources, errors: &mut Vec<String>) -> Vec<Proof> {
    if pieces.len() > MAX_PROOF {
        errors.push(format!("proof: at most {MAX_PROOF} pieces, the strongest ones"));
    }
    let mut proof = Vec::new();
    for (index, piece) in pieces.into_iter().enumerate() {
        match piece.check(from) {
            Ok(piece) => proof.push(piece),
            Err(why) => errors.push(format!("proof[{index}]{why}")),
        }
    }
    proof
}

impl Piece {
    fn check(self, from: &Sources) -> Result<Proof, String> {
        let caption = text(self.caption, ".caption", CAPTION_CHARS)?;
        match (self.before, self.after, self.file, self.measure, self.unit, self.quote) {
            (Some(Side::Path(before)), Some(Side::Path(after)), None, None, None, None) => {
                pair(&before, &after, caption, from)
            }
            (None, None, Some(file), None, None, None) => {
                Ok(Proof::File { file: shown(&file, from)?, caption })
            }
            (before, Some(Side::Number(after)), None, Some(label), unit, quote) => {
                let before = match before {
                    None => None,
                    Some(Side::Number(before)) => Some(before),
                    Some(Side::Path(_)) => return Err(".before: is a number, as `after` is".into()),
                };
                let label = line(&label, MEASURE_CHARS).map_err(|why| format!(".measure {why}"))?;
                let unit = text(unit, ".unit", UNIT_CHARS)?.unwrap_or_default();
                measured(label, before, after, unit, quote, from)
            }
            (None, None, None, None, None, Some(quote)) => {
                let text = copied(&quote)?;
                let source = (from.said)(&text).map_err(|err| format!(".quote: {err:#}"))?;
                Ok(Proof::Quote { text, caption, source })
            }
            _ => Err(": give `before` and `after` files, or one `file`, or a `measure` with the \
                      number `after`, or a `quote`"
                .into()),
        }
    }
}

fn text(text: Option<String>, name: &str, max: usize) -> Result<Option<String>, String> {
    match text.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => line(text, max).map(Some).map_err(|why| format!("{name} {why}")),
    }
}

fn pair(
    before: &str,
    after: &str,
    caption: Option<String>,
    from: &Sources,
) -> Result<Proof, String> {
    if before == after {
        return Err(": `before` and `after` are the same file".into());
    }
    let kinds = (assets::Kind::of_name(before), assets::Kind::of_name(after));
    if !matches!(kinds, (Some(a), Some(b)) if a == b && a.is_visual()) {
        return Err(": `before` and `after` are two pictures or two recordings".into());
    }
    Ok(Proof::Pair { before: shown(before, from)?, after: shown(after, from)?, caption })
}

fn measured(
    label: String,
    before: Option<f64>,
    after: f64,
    unit: String,
    quote: Option<String>,
    from: &Sources,
) -> Result<Proof, String> {
    let numbers: Vec<f64> = before.into_iter().chain([after]).collect();
    if numbers.iter().any(|number| !number.is_finite() || number.abs() > MAX_NUMBER) {
        return Err(": no measurement is that large".into());
    }
    let quote = quote.as_deref().map(copied).transpose()?;
    let mut source = None;
    if let Some(quote) = &quote {
        let said = numbers_in(quote);
        if let Some(number) = numbers.iter().find(|number| !said.contains(number)) {
            return Err(format!(".quote: does not say {number}; copy the words that do"));
        }
        source = (from.said)(quote).map_err(|err| format!(".quote: {err:#}"))?;
    }
    Ok(Proof::Measure { label, before, after, unit, quote, source })
}

/// Copied output: a few lines as they were, without what would change how they read.
fn copied(text: &str) -> Result<String, String> {
    let lines: Vec<String> =
        text.trim_matches('\n').lines().map(|line| line.trim_end().replace('\t', "    ")).collect();
    if lines.iter().all(|line| line.is_empty()) {
        return Err(".quote is empty".into());
    }
    if lines.len() > QUOTE_LINES {
        return Err(format!(".quote has {} lines, at most {QUOTE_LINES}", lines.len()));
    }
    for line in &lines {
        if line.chars().any(|c| c.is_control() || is_hidden(c)) {
            return Err(".quote must be plain text".into());
        }
        let length = line.chars().count();
        if length > QUOTE_LINE_CHARS {
            return Err(format!(
                ".quote has a line of {length} characters, at most {QUOTE_LINE_CHARS}"
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// The numbers in a text. `1,240` is one, and so is the 90 of `90ms`.
fn numbers_in(text: &str) -> Vec<f64> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let mut numbers = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if !digit(at) {
            at += 1;
            continue;
        }
        let minus = at > 0
            && matches!(chars[at - 1], '-' | '−')
            && !at.checked_sub(2).is_some_and(|before| chars[before].is_alphanumeric());
        let mut number = String::from(if minus { "-" } else { "" });
        while digit(at) || (matches!(chars.get(at), Some('.' | ',')) && digit(at + 1)) {
            if chars[at] != ',' {
                number.push(chars[at]);
            }
            at += 1;
        }
        // A version such as 1.2.3 is no number.
        numbers.extend(number.parse::<f64>().ok());
    }
    numbers
}

/// Whether `text` holds `quote`, however either of them breaks its lines.
pub(super) fn holds(text: &str, quote: &str) -> bool {
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let quote = plain(quote);
    !quote.is_empty() && plain(text).contains(&quote)
}

fn shown(path: &str, from: &Sources) -> Result<Shown, String> {
    let read = |err: io::Error| format!(": `{path}` cannot be read: {err}");
    let file = (from.shelf)(path).map_err(read)?;
    let mut file = file.ok_or_else(|| format!(": `{path}` is not on the asset shelf"))?;
    let mut shown = Shown { path: path.into(), width: None, height: None, moves: false };
    // The other pictures, SVG and AVIF, say their size too late to be worth reading.
    if !["png", "apng", "jpg", "jpeg", "webp", "gif"].contains(&assets::extension(path).as_str()) {
        return Ok(shown);
    }
    let head = assets::read_head(&mut file).map_err(read)?;
    file.rewind().map_err(read)?;
    // A failed download is often an error page under the picture's name.
    let size = imagesize::reader_size(BufReader::new(file))
        .map_err(|_| format!(": `{path}` is no picture; look at what is in it"))?;
    (shown.width, shown.height) = (Some(size.width), Some(size.height));
    shown.moves = moves(&head);
    Ok(shown)
}

/// Whether a picture is an animation: an animated WebP, a looping GIF or an APNG.
fn moves(head: &[u8]) -> bool {
    let has = |mark: &[u8]| head.windows(mark.len()).any(|bytes| bytes == mark);
    match head {
        [b'R', b'I', b'F', b'F', ..] => {
            head.get(12..16) == Some(b"VP8X") && head.get(20).is_some_and(|flags| flags & 2 != 0)
        }
        [b'G', b'I', b'F', ..] => has(b"NETSCAPE2.0"),
        _ => head.starts_with(b"\x89PNG") && has(b"acTL"),
    }
}

/// Files whose names say that they are the same thing before and after.
pub(super) fn pairs(assets: &[Asset]) -> Vec<(&str, &str)> {
    let stem = |path: &str| {
        let end = path.len() - assets::extension(path).len();
        path[..end].to_lowercase()
    };
    let twin = |before: &Asset| {
        let name = stem(&before.path).replace("before", "after");
        assets
            .iter()
            .find(|after| after.kind == before.kind && stem(&after.path) == name)
            .map(|after| after.path.as_str())
    };
    assets
        .iter()
        .filter(|asset| asset.kind.is_visual() && stem(&asset.path).contains("before"))
        .filter_map(|before| Some((before.path.as_str(), twin(before)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_the_way_people_write_them() {
        assert_eq!(numbers_in("from 1,240 to 90ms (-92.7%), v1.2.3"), [1240.0, 90.0, -92.7]);
        assert_eq!(numbers_in("10-20 and a−3"), [10.0, 20.0, 3.0], "a dash between is no minus");
        assert_eq!(numbers_in("ended at 12. Then"), [12.0]);
    }

    #[test]
    fn an_animation_is_told_from_a_still() {
        let webp = |flags: u8| [b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".as_slice(), &[flags]].concat();
        assert!(moves(&webp(0x12)) && !moves(&webp(0x10)));
        assert!(moves(b"GIF89a..\x21\xff\x0bNETSCAPE2.0") && !moves(b"GIF89a.."));
        assert!(moves(b"\x89PNG....acTL..") && !moves(b"\x89PNG....IDAT.."));
        assert!(!moves(b"") && !moves(b"RIFF"));
    }
}
