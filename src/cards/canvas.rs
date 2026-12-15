//! What the card agent composes between title and answers: Markdown, with fences for the rest, down
//! to a page of its own. What cannot be shown stays, with the reason, and the agent is told.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::draft::{is_hidden, one_line};
use super::facets::Claim;
use super::page::{Page, has_script};
use super::proof::{self, Shown, Source, Sources};
use crate::assets::{Kind, LINK};
use crate::items::clip;

#[cfg(test)]
mod tests;

/// For what is written on the card itself; pages are files and have their own limit.
pub(super) const TEXT_BYTES: usize = 32 * 1024;
const MAX_BLOCKS: usize = 200;
pub(super) const MAX_PAGES: usize = 12;
const CAPTION_CHARS: usize = 200;
/// How much of a part that cannot be shown stays readable.
const BROKEN_CHARS: usize = 2000;
/// How tall a page is, in pixels, when the agent does not say or says too much.
pub(super) const PAGE_HEIGHT: u16 = 360;
const PAGE_HEIGHTS: std::ops::RangeInclusive<u16> = 60..=1600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    /// Markdown.
    Text { text: String },
    /// A file of the asset shelf, shown the way the shelf shows it.
    File {
        file: Shown,
        caption: Option<String>,
        /// Set for a page: it cannot say itself how tall it is.
        height: Option<u16>,
        /// A page with scripts, which run only once the operator opens and runs it.
        scripted: bool,
    },
    /// The same thing without and with the change.
    Pair { before: Shown, after: Shown, caption: Option<String> },
    Measure {
        label: String,
        before: Option<f64>,
        after: f64,
        unit: String,
        /// The words the numbers were read in.
        quote: Option<String>,
        source: Option<Source>,
    },
    /// Copied output.
    Quote { text: String, caption: Option<String>, source: Option<Source> },
    /// For and against.
    Sides { title: Option<String>, pros: Vec<String>, cons: Vec<String> },
    /// Lines of a patch, as the agent copied or wrote them.
    Diff { text: String, caption: Option<String> },
    /// Where the card's facets stand.
    Facets,
    /// What the agent meant to show, and why it is not.
    Broken { what: String, why: String, text: String },
}

impl Block {
    /// Whether the operator can see something for themselves here, not just read about it.
    pub fn is_evidence(&self) -> bool {
        match self {
            Block::File { .. }
            | Block::Pair { .. }
            | Block::Measure { .. }
            | Block::Quote { .. }
            | Block::Diff { .. } => true,
            Block::Text { .. } | Block::Sides { .. } | Block::Facets | Block::Broken { .. } => {
                false
            }
        }
    }

    /// The one file this block shows.
    pub fn file(&self) -> Option<&str> {
        match self {
            Block::File { file, .. } => Some(&file.path),
            _ => None,
        }
    }

    /// The file this block shows, if it made it for this card.
    pub fn page(&self) -> Option<&str> {
        match self {
            Block::File { file, height: Some(_), .. } => Some(&file.path),
            _ => None,
        }
    }
}

/// As the command line shows it.
impl fmt::Display for Block {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        let titled = |text: &Option<String>| match text {
            Some(text) => format!("{text}: "),
            None => String::new(),
        };
        match self {
            Block::Text { text } => write!(out, "{text}"),
            Block::File { file, caption, .. } => write!(out, "{}{}", titled(caption), file.path),
            Block::Pair { before, after, caption } => {
                write!(out, "{}{} -> {}", titled(caption), before.path, after.path)
            }
            Block::Measure { label, before, after, unit, .. } => {
                let before = before.map(|before| format!("{before} -> ")).unwrap_or_default();
                write!(out, "{label}: {before}{after} {unit}")
            }
            Block::Quote { text, caption, .. } | Block::Diff { text, caption } => {
                write!(out, "{}\n{text}", titled(caption))
            }
            Block::Sides { title, pros, cons } => {
                write!(out, "{}", titled(title))?;
                let pros = pros.iter().map(|reason| ('+', reason));
                let cons = cons.iter().map(|reason| ('-', reason));
                pros.chain(cons).try_for_each(|(sign, reason)| write!(out, "\n{sign} {reason}"))
            }
            Block::Facets => write!(out, "(facets)"),
            Block::Broken { what, why, .. } => write!(out, "({what} not shown: {why})"),
        }
    }
}

/// A canvas as it was read, with what has to be done before it can be shown.
#[derive(Default)]
pub(super) struct Canvas {
    pub blocks: Vec<Block>,
    /// What the `facets` fences say. An empty list asks for the card's facets, all unread.
    pub claims: Option<Vec<Claim>>,
    /// Files its blocks show that are not on the shelf yet.
    pub pages: Vec<Page>,
    pub notes: Vec<String>,
}

impl Canvas {
    /// Bytes that go onto the card itself.
    pub fn written(&self) -> usize {
        let size = |block: &Block| serde_json::to_string(block).map_or(usize::MAX, |b| b.len());
        self.blocks.iter().map(size).fold(0, usize::saturating_add)
    }
}

/// Takes out what would show nothing or reorder the text around it.
pub(super) fn plain(text: &str) -> String {
    let kept = |c: &char| matches!(c, '\n' | '\t') || !(c.is_control() || is_hidden(*c));
    text.chars().filter(kept).collect()
}

/// Reads a canvas. `dir` is the card's own directory on the shelf.
pub(super) fn read(text: &str, dir: &str, from: &Sources) -> Canvas {
    let mut reader = Reader { canvas: Canvas::default(), prose: Vec::new(), dir, from };
    let lines: Vec<&str> = text.lines().collect();
    let mut at = 0;
    while at < lines.len() {
        let Some(fence) = Fence::opened_by(lines[at]) else {
            reader.line(lines[at]);
            at += 1;
            continue;
        };
        let rest = &lines[at + 1..];
        let length = rest.iter().position(|line| fence.closed_by(line)).unwrap_or(rest.len());
        let end = lines.len().min(at + length + 2);
        if !reader.fence(&fence, &rest[..length]) {
            reader.prose.extend(&lines[at..end]);
        }
        at = end;
    }
    reader.end_prose();
    reader.canvas
}

/// The line that opens a fence, as Markdown has it: ```` ```word and more ````.
struct Fence<'a> {
    mark: char,
    length: usize,
    word: String,
    info: &'a str,
}

impl Fence<'_> {
    fn opened_by(line: &str) -> Option<Fence<'_>> {
        let (mark, length, rest) = run_of_marks(line)?;
        // Backticks after it: code within a line.
        if mark == '`' && rest.contains('`') {
            return None;
        }
        let (word, info) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
        Some(Fence { mark, length, word: word.to_lowercase(), info: info.trim() })
    }

    fn closed_by(&self, line: &str) -> bool {
        run_of_marks(line).is_some_and(|(mark, length, rest)| {
            mark == self.mark && length >= self.length && rest.trim().is_empty()
        })
    }
}

/// Three or more backticks or tildes at the start of a line, and what follows them.
fn run_of_marks(line: &str) -> Option<(char, usize, &str)> {
    let text = line.trim_start_matches(' ');
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    let length = text.len() - rest.len();
    (length >= 3 && line.len() - text.len() <= 3).then_some((mark, length, rest))
}

struct Reader<'a> {
    canvas: Canvas,
    /// Lines since the last block, which stay one piece of Markdown.
    prose: Vec<&'a str>,
    dir: &'a str,
    from: &'a Sources<'a>,
}

impl<'a> Reader<'a> {
    fn line(&mut self, line: &'a str) {
        match Picture::of(line) {
            Some(picture) => self.show("picture", line, |reader| reader.file(&picture)),
            None => self.prose.push(line),
        }
    }

    /// Adds what a fence stands for. `false`: it is plain code, and stays in the text.
    fn fence(&mut self, fence: &Fence, lines: &[&'a str]) -> bool {
        let text = lines.join("\n");
        let caption = || one_line(fence.info, CAPTION_CHARS);
        match fence.word.as_str() {
            "compare" => self.show("compare", &text, |reader| reader.compare(lines, caption())),
            "measure" => self.measures(lines),
            "quote" => self.show("quote", &text, |reader| {
                let text = text.trim_matches('\n').to_string();
                let source = proof::source(&text, reader.from)?;
                Ok(Block::Quote { text, caption: caption(), source })
            }),
            "sides" => self.show("sides", &text, |_| sides(lines, caption())),
            "diff" => self.show("diff", &text, |_| {
                Ok(Block::Diff { text: text.trim_matches('\n').to_string(), caption: caption() })
            }),
            "facets" => self.facets(&text),
            "html" | "svg" => {
                let what = fence.word.clone();
                self.show(&what, &text, |reader| reader.page(&what, fence.info, &text));
            }
            _ => return false,
        }
        true
    }

    fn end_prose(&mut self) {
        let text = std::mem::take(&mut self.prose).join("\n");
        let text = text.trim_matches('\n').trim_end();
        if !text.trim().is_empty() {
            self.push(Block::Text { text: text.to_string() });
        }
    }

    fn push(&mut self, block: Block) {
        let room = MAX_BLOCKS.saturating_sub(self.canvas.blocks.len());
        if room > 1 {
            self.canvas.blocks.push(block);
        } else if room == 1 {
            let why = format!("a card holds {MAX_BLOCKS} parts");
            self.canvas.notes.push(format!("the rest of the canvas: {why}"));
            let what = "the rest".into();
            self.canvas.blocks.push(Block::Broken { what, why, text: String::new() });
        }
    }

    /// Adds what `make` makes, or the reason it could not.
    fn show(
        &mut self,
        what: &str,
        text: &str,
        make: impl FnOnce(&mut Self) -> Result<Block, String>,
    ) {
        self.end_prose();
        let made = if text.trim().is_empty() { Err("it is empty".into()) } else { make(self) };
        let block = made.unwrap_or_else(|why| self.broken(what, why, text));
        self.push(block);
    }

    fn broken(&mut self, what: &str, why: String, text: &str) -> Block {
        self.canvas.notes.push(format!("{what}: {why}"));
        Block::Broken { what: what.into(), why, text: clip(text.trim(), BROKEN_CHARS) }
    }

    fn file(&mut self, picture: &Picture) -> Result<Block, String> {
        let file = proof::shown(&picture.path, self.from)?;
        let caption = one_line(&picture.caption, CAPTION_CHARS);
        if Kind::of_name(&file.path) != Some(Kind::Html) {
            return Ok(Block::File { file, caption, height: None, scripted: false });
        }
        let scripted = proof::read_page(&file.path, self.from)?;
        let height = Some(page_height(picture.height));
        Ok(Block::File { file, caption, height, scripted })
    }

    fn compare(&mut self, lines: &[&str], caption: Option<String>) -> Result<Block, String> {
        let sides = lines.iter().flat_map(|line| line.split("->")).map(str::trim);
        let sides: Vec<String> = sides.filter(|side| !side.is_empty()).map(side_path).collect();
        let [before, after] = sides.as_slice() else {
            return Err("name two files: `before.png -> after.png`".into());
        };
        proof::pair(before, after, caption, self.from)
    }

    fn measures(&mut self, lines: &[&str]) {
        self.end_prose();
        let mut lines = lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty());
        let mut next = lines.next();
        if next.is_none() {
            let block = self.broken("measure", "it is empty".into(), "");
            self.push(block);
        }
        while let Some(line) = next {
            next = lines.next();
            let quote = next.and_then(|line| line.strip_prefix('>'));
            if quote.is_some() {
                next = lines.next();
            }
            let block = match proof::measure(line, quote, self.from) {
                Ok((block, note)) => {
                    self.canvas.notes.extend(note);
                    block
                }
                Err(why) => self.broken("measure", why, line),
            };
            self.push(block);
        }
    }

    fn facets(&mut self, text: &str) {
        self.end_prose();
        let claims = match text.trim() {
            "" => Ok(Vec::new()),
            text => serde_json::from_str::<Vec<Claim>>(text),
        };
        match claims {
            Ok(claims) => {
                if self.canvas.claims.is_none() {
                    self.push(Block::Facets);
                }
                self.canvas.claims.get_or_insert_default().extend(claims);
            }
            Err(err) => {
                let block = self.broken("facets", format!("not a JSON list: {err}"), text);
                self.push(block);
            }
        }
    }

    fn page(&mut self, word: &str, info: &str, text: &str) -> Result<Block, String> {
        if self.canvas.pages.len() == MAX_PAGES {
            return Err(format!("a card holds {MAX_PAGES} pages"));
        }
        let (height, caption) = match info.split_once(char::is_whitespace).unwrap_or((info, "")) {
            (number, caption) if pixels(number).is_some() => (pixels(number), caption),
            _ => (None, info),
        };
        let caption = one_line(caption, CAPTION_CHARS);
        let page = Page::new(self.dir, word, text, caption.clone())?;
        let file = Shown::plain(&page.path);
        self.canvas.pages.push(page);
        let height = Some(page_height(height));
        Ok(Block::File { file, caption, height, scripted: has_script(text) })
    }
}

fn pixels(text: &str) -> Option<u16> {
    let number = text.strip_suffix("px").unwrap_or(text);
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| number.parse().unwrap_or(u16::MAX))
}

fn page_height(asked: Option<u16>) -> u16 {
    asked.unwrap_or(PAGE_HEIGHT).clamp(*PAGE_HEIGHTS.start(), *PAGE_HEIGHTS.end())
}

/// A line that is nothing but `![caption](path)`, or with a page `![caption](page.html 420)`.
struct Picture {
    caption: String,
    path: String,
    height: Option<u16>,
}

impl Picture {
    fn of(line: &str) -> Option<Picture> {
        let (caption, target) = image(line.trim())?;
        // What is not on the shelf, a page may not load: it stays a link in the text.
        if target.contains("://") || target.starts_with("data:") {
            return None;
        }
        let sized = target.rsplit_once(' ').and_then(|(path, size)| Some((path, pixels(size)?)));
        let (path, height) = match sized {
            Some((path, height)) => (path.trim_end(), Some(height)),
            None => (target, None),
        };
        Some(Picture { caption: caption.into(), path: shelf_path(path), height })
    }
}

/// The two parts of `![text](target)`, when that is all there is.
fn image(text: &str) -> Option<(&str, &str)> {
    let (caption, target) = text.strip_prefix("![")?.strip_suffix(')')?.split_once("](")?;
    let target = target.trim().trim_start_matches('<').trim_end_matches('>');
    (!target.is_empty() && !target.contains("](")).then_some((caption, target))
}

/// Agents know the shelf by its link in their directory; a card names files below it.
fn shelf_path(path: &str) -> String {
    let below = path.split_once(LINK).map_or(path, |(_, below)| below.trim_start_matches('/'));
    below.trim_start_matches("./").to_string()
}

/// `before: a.png`, `a.png` and `![](a.png)` name the same file.
fn side_path(side: &str) -> String {
    let named = ["before:", "after:", "Before:", "After:"].iter();
    let path = named.filter_map(|name| side.strip_prefix(name)).next().unwrap_or(side).trim();
    shelf_path(image(path).map_or(path, |(_, target)| target).trim_matches('`'))
}

fn sides(lines: &[&str], title: Option<String>) -> Result<Block, String> {
    let (mut pros, mut cons) = (Vec::<String>::new(), Vec::<String>::new());
    let mut last_is_pro = None;
    for line in lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty()) {
        if let Some(reason) = line.strip_prefix('+') {
            pros.push(reason.trim().into());
            last_is_pro = Some(true);
        } else if let Some(reason) = line.strip_prefix(['-', '−', '–']) {
            cons.push(reason.trim().into());
            last_is_pro = Some(false);
        } else {
            let side = match last_is_pro {
                Some(true) => &mut pros,
                Some(false) => &mut cons,
                None => return Err("start each line with + for or - against".into()),
            };
            let reason = side.last_mut().expect("a side has the reason that began it");
            reason.push(' ');
            reason.push_str(line);
        }
    }
    let side = |reasons: Vec<String>| -> Vec<String> {
        reasons.iter().filter_map(|reason| one_line(reason, CAPTION_CHARS)).collect()
    };
    Ok(Block::Sides { title, pros: side(pros), cons: side(cons) })
}
