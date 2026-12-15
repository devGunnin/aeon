//! The evidence on a card: files of the asset shelf, measurements and copied output. Aeon looks
//! for what it can in the worker's own words and says where it was.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::canvas::Block;
use super::draft::one_line;
use super::page::{PAGE_BYTES, has_script};
use crate::assets;

const LABEL_CHARS: usize = 80;
const UNIT_CHARS: usize = 12;
/// Past this a number is not one that somebody measured, and its digits would not be exact.
const MAX_NUMBER: f64 = 1e15;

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

impl Shown {
    /// A file that says nothing of its size.
    pub fn plain(path: &str) -> Shown {
        Shown { path: path.into(), width: None, height: None, moves: false }
    }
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

pub(super) fn source(quote: &str, from: &Sources) -> Result<Option<Source>, String> {
    (from.said)(quote).map_err(|err| format!("the worker's words could not be read: {err:#}"))
}

pub(super) fn pair(
    before: &str,
    after: &str,
    caption: Option<String>,
    from: &Sources,
) -> Result<Block, String> {
    if before == after {
        return Err("before and after are the same file".into());
    }
    let kinds = (assets::Kind::of_name(before), assets::Kind::of_name(after));
    if !matches!(kinds, (Some(a), Some(b)) if a == b && a.is_visual()) {
        return Err("before and after are two pictures or two recordings".into());
    }
    Ok(Block::Pair { before: shown(before, from)?, after: shown(after, from)?, caption })
}

/// Reads `Sign-in check: 12 -> 4 ms`. Words quoted for it count only if they hold its numbers;
/// the second value says so when they do not.
pub(super) fn measure(
    line: &str,
    quote: Option<&str>,
    from: &Sources,
) -> Result<(Block, Option<String>), String> {
    let shape = || "write it as `Sign-in check: 12 -> 4 ms`".to_string();
    let (label, numbers) = line.rsplit_once(':').ok_or_else(shape)?;
    let label = one_line(label.trim_start_matches(['-', '*', ' ']), LABEL_CHARS);
    let label = label.ok_or_else(shape)?;
    let arrow = ["->", "→", "=>"].into_iter().find_map(|arrow| numbers.split_once(arrow));
    let amount = |text: &str| amount(text).ok_or_else(shape);
    let (before, after) = match arrow {
        Some((before, after)) => (Some(amount(before)?), amount(after)?),
        None => (None, amount(numbers)?),
    };
    let (before, unit) = match before {
        Some((_, unit)) if !unit.is_empty() && unit != after.1 => {
            return Err(format!("one number is in `{unit}` and the other in `{}`", after.1));
        }
        before => (before.map(|(number, _)| number), after.1),
    };
    let after = after.0;
    let quote = quote.map(str::trim).filter(|quote| !quote.is_empty());
    let said = quote.map(numbers_in).unwrap_or_default();
    let unsaid = before.into_iter().chain([after]).find(|number| !said.contains(number));
    let (quote, note) = match (quote, unsaid) {
        (Some(_), Some(number)) => {
            let note = format!("measure `{label}`: the quote does not say {number}, so it is out");
            (None, Some(note))
        }
        (quote, _) => (quote.map(String::from), None),
    };
    let source = quote.as_deref().map(|quote| source(quote, from)).transpose()?.flatten();
    Ok((Block::Measure { label, before, after, unit, quote, source }, note))
}

/// The number and the unit of `1,240 ms`, `-3 %` or `~90ms`.
fn amount(text: &str) -> Option<(f64, String)> {
    let text = text.trim().trim_start_matches(['~', '≈']).trim();
    let more = |c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | '−' | '+'));
    let (number, unit) = text.split_at(text.find(more).unwrap_or(text.len()));
    // The power of ten in `1e3` is no unit.
    let digits = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit() || "+-".contains(c));
    if unit.strip_prefix(['e', 'E']).is_some_and(digits) {
        return None;
    }
    let number: f64 = number.replace(',', "").replace('−', "-").parse().ok()?;
    let fits = number.is_finite() && number.abs() <= MAX_NUMBER;
    let unit = one_line(unit, UNIT_CHARS + 1).unwrap_or_default();
    (fits && unit.chars().count() <= UNIT_CHARS).then_some((number, unit))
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

fn open(path: &str, from: &Sources) -> Result<File, String> {
    let file = (from.shelf)(path).map_err(|err| format!("`{path}` cannot be read: {err}"))?;
    file.ok_or_else(|| format!("`{path}` is not on the asset shelf"))
}

pub(super) fn shown(path: &str, from: &Sources) -> Result<Shown, String> {
    let read = |err: io::Error| format!("`{path}` cannot be read: {err}");
    let mut file = open(path, from)?;
    let mut shown = Shown::plain(path);
    // The other pictures, SVG and AVIF, say their size too late to be worth reading.
    if !["png", "apng", "jpg", "jpeg", "webp", "gif"].contains(&assets::extension(path).as_str()) {
        return Ok(shown);
    }
    let head = assets::read_head(&mut file).map_err(read)?;
    file.rewind().map_err(read)?;
    // A failed download is often an error page under the picture's name.
    let size = imagesize::reader_size(BufReader::new(file))
        .map_err(|_| format!("`{path}` is no picture; look at what is in it"))?;
    (shown.width, shown.height) = (Some(size.width), Some(size.height));
    shown.moves = moves(&head);
    Ok(shown)
}

/// Whether a page of the shelf has scripts.
pub(super) fn read_page(path: &str, from: &Sources) -> Result<bool, String> {
    let mut start = Vec::new();
    let read = open(path, from)?.take(PAGE_BYTES as u64).read_to_end(&mut start);
    read.map_err(|err| format!("`{path}` cannot be read: {err}"))?;
    Ok(has_script(&String::from_utf8_lossy(&start)))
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
pub(super) fn pairs<'a>(files: &[&'a str]) -> Vec<(&'a str, &'a str)> {
    let stem = |path: &str| {
        let end = path.len() - assets::extension(path).len();
        path[..end].to_lowercase()
    };
    let visual = |path: &str| assets::Kind::of_name(path).filter(|kind| kind.is_visual());
    let twin = |before: &str| {
        let name = stem(before).replace("before", "after");
        let same = |after: &&&str| visual(after) == visual(before) && stem(after) == name;
        files.iter().find(same).copied()
    };
    files
        .iter()
        .filter(|path| visual(path).is_some() && stem(path).contains("before"))
        .filter_map(|before| Some((*before, twin(before)?)))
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
    fn an_amount_is_a_number_and_its_unit() {
        assert_eq!(amount(" 1,240 ms "), Some((1240.0, "ms".into())));
        assert_eq!(amount("~-3.5%"), Some((-3.5, "%".into())));
        assert_eq!(amount("12"), Some((12.0, String::new())));
        for text in ["", "ms", "1.2.3", "fast", "1e3", "1e99999", "9,000,000,000,000,000,000"] {
            assert_eq!(amount(text), None, "{text}");
        }
        assert_eq!(amount("4 sign-ins a second"), None, "a sentence is no unit");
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
