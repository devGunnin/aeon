//! A document and the text a pack would put in its place, line by line: the one sequence the
//! import preview shows, and from which a merge and an overwrite are both read.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::Range;

use serde::Serialize;

/// Gaps without a unique line in common are matched cell by cell up to this size; past it, a gap
/// is shown as removed and added. Bounds memory on a large profile to a few megabytes.
const MAX_CELLS: usize = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Tag {
    /// In both.
    Same,
    /// The operator's alone: a merge keeps it, an overwrite removes it.
    Mine,
    /// New from the pack: written either way.
    Add,
    /// The pack's, at a place where the operator has the same line elsewhere: an overwrite alone
    /// writes it here.
    Theirs,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Line {
    pub tag: Tag,
    pub text: String,
}

/// The sequence, and what a merge writes. An overwrite writes the pack's text as it is.
#[derive(Debug)]
pub(super) struct Union {
    pub lines: Vec<Line>,
    pub merged: String,
}

impl Union {
    /// Lines with words on them that a mode adds and removes.
    pub fn counts(&self, overwrite: bool) -> (usize, usize) {
        let words = |tag| {
            self.lines.iter().filter(|line| line.tag == tag && !line.text.trim().is_empty()).count()
        };
        if overwrite {
            (words(Tag::Add) + words(Tag::Theirs), words(Tag::Mine))
        } else {
            (words(Tag::Add), 0)
        }
    }
}

/// `mine` against `target`. `keep` is a run of `mine`'s lines that `target` ends with, verbatim,
/// and that a merge must leave whole: nothing is ever inserted into it or directly after it.
pub(super) fn union(mine: &str, target: &str, keep: Option<Range<usize>>) -> Union {
    let ours = split(mine);
    let theirs = split(target);
    let ours_units = units(ours.len(), keep.clone());
    let kept_unit = keep.as_ref().and_then(|kept| ours_units.iter().position(|unit| unit == kept));
    let theirs_units = units(
        theirs.len(),
        keep.map(|kept| {
            let start = theirs.len() - kept.len();
            start..theirs.len()
        }),
    );
    let key = |lines: &[&str], unit: &Range<usize>| -> String {
        let parts = lines[unit.clone()].iter().map(|line| line.trim_end());
        parts.collect::<Vec<_>>().join("\n")
    };
    let ours_keys: Vec<String> = ours_units.iter().map(|unit| key(&ours, unit)).collect();
    let theirs_keys: Vec<String> = theirs_units.iter().map(|unit| key(&theirs, unit)).collect();
    let present: HashSet<&str> = ours.iter().map(|line| line.trim_end()).collect();

    // Raw lines as they will be written, each with its tag.
    let mut raw: Vec<(Tag, &str)> = Vec::new();
    let mut kept_at: Option<Range<usize>> = None;
    for op in diff(&ours_keys, &theirs_keys) {
        match op {
            Op::Same(at, _) | Op::Del(at) => {
                let tag = if matches!(op, Op::Same(..)) { Tag::Same } else { Tag::Mine };
                let unit = &ours_units[at];
                if kept_unit == Some(at) {
                    let start = raw.len();
                    kept_at = Some(start..start + unit.len());
                }
                raw.extend(ours[unit.clone()].iter().map(|&line| (tag, line)));
            }
            Op::Ins(at) => {
                for &line in &theirs[theirs_units[at].clone()] {
                    let elsewhere = !line.trim().is_empty() && present.contains(line.trim_end());
                    raw.push((if elsewhere { Tag::Theirs } else { Tag::Add }, line));
                }
            }
        }
    }
    if let Some(kept) = kept_at {
        move_out_of(&mut raw, kept);
    }
    drop_doubled_blanks(&mut raw);

    let merged_lines: Vec<&str> =
        raw.iter().filter(|(tag, _)| *tag != Tag::Theirs).map(|&(_, line)| line).collect();
    let last_is_new =
        raw.iter().rfind(|(tag, _)| *tag != Tag::Theirs).is_some_and(|(tag, _)| *tag == Tag::Add);
    let ends =
        if mine.is_empty() || last_is_new { target.ends_with('\n') } else { mine.ends_with('\n') };
    let mut merged = merged_lines.join("\n");
    if ends && !merged.is_empty() {
        merged.push('\n');
    }
    let lines = raw
        .into_iter()
        .map(|(tag, line)| Line { tag, text: line.trim_end_matches('\r').to_string() })
        .collect();
    Union { lines, merged }
}

/// The lines of a text without their `\n`, each as written otherwise.
fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').map(|line| line.strip_suffix('\n').unwrap_or(line)).collect()
}

/// One unit a line, except the kept run, which is one unit whole.
fn units(count: usize, keep: Option<Range<usize>>) -> Vec<Range<usize>> {
    let mut units = Vec::with_capacity(count);
    let mut at = 0;
    while at < count {
        match &keep {
            Some(kept) if kept.start == at && !kept.is_empty() => {
                units.push(kept.clone());
                at = kept.end;
            }
            _ => {
                units.push(at..at + 1);
                at += 1;
            }
        }
    }
    units
}

/// Lines the pack inserts directly after the kept run go directly before it instead, so that
/// they cannot become part of it.
fn move_out_of(raw: &mut Vec<(Tag, &str)>, kept: Range<usize>) {
    let inserted = |(tag, _): &(Tag, &str)| matches!(tag, Tag::Add | Tag::Theirs);
    let after = raw[kept.end..].iter().take_while(|line| inserted(line)).count();
    if after > 0 {
        let moved: Vec<_> = raw.drain(kept.end..kept.end + after).collect();
        raw.splice(kept.start..kept.start, moved);
    }
}

/// A blank line the pack would add next to one of the operator's blank lines only doubles it:
/// a merge leaves it out. An overwrite writes the pack's text, so it is the pack's there.
fn drop_doubled_blanks(raw: &mut [(Tag, &str)]) {
    let blank = |line: &str| line.trim().is_empty();
    for at in 0..raw.len() {
        let (tag, line) = raw[at];
        if tag != Tag::Add || !blank(line) {
            continue;
        }
        let operator_blank = |other: Option<&(Tag, &str)>| {
            other.is_some_and(|&(tag, line)| matches!(tag, Tag::Same | Tag::Mine) && blank(line))
        };
        let before = raw[..at].iter().rfind(|(tag, _)| *tag != Tag::Theirs);
        let after = raw[at + 1..].iter().find(|(tag, _)| *tag != Tag::Theirs);
        if operator_blank(before) || operator_blank(after) {
            raw[at].0 = Tag::Theirs;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Same(usize, usize),
    Del(usize),
    Ins(usize),
}

enum Task {
    Range(usize, usize, usize, usize),
    Op(Op),
}

/// Patience diff: lines unique to both sides anchor the match, gaps between them are matched the
/// same way, and a gap with no unique line in common by longest common subsequence.
fn diff<K: Hash + Eq>(a: &[K], b: &[K]) -> Vec<Op> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    // A stack, not recursion: a long document must not run out of stack.
    let mut work = vec![Task::Range(0, a.len(), 0, b.len())];
    while let Some(task) = work.pop() {
        let (mut a0, mut a1, mut b0, mut b1) = match task {
            Task::Op(op) => {
                out.push(op);
                continue;
            }
            Task::Range(a0, a1, b0, b1) => (a0, a1, b0, b1),
        };
        let mut seq = Vec::new();
        while a0 < a1 && b0 < b1 && a[a0] == b[b0] {
            seq.push(Task::Op(Op::Same(a0, b0)));
            a0 += 1;
            b0 += 1;
        }
        let mut tail = Vec::new();
        while a0 < a1 && b0 < b1 && a[a1 - 1] == b[b1 - 1] {
            a1 -= 1;
            b1 -= 1;
            tail.push(Task::Op(Op::Same(a1, b1)));
        }
        if a0 == a1 || b0 == b1 {
            seq.extend((a0..a1).map(|i| Task::Op(Op::Del(i))));
            seq.extend((b0..b1).map(|j| Task::Op(Op::Ins(j))));
        } else {
            let anchors = anchors(a, a0..a1, b, b0..b1);
            if anchors.is_empty() {
                seq.extend(lcs(&a[a0..a1], &b[b0..b1]).into_iter().map(|op| {
                    Task::Op(match op {
                        Op::Same(i, j) => Op::Same(a0 + i, b0 + j),
                        Op::Del(i) => Op::Del(a0 + i),
                        Op::Ins(j) => Op::Ins(b0 + j),
                    })
                }));
            } else {
                let (mut i, mut j) = (a0, b0);
                for (ai, bj) in anchors {
                    seq.push(Task::Range(i, ai, j, bj));
                    seq.push(Task::Op(Op::Same(ai, bj)));
                    (i, j) = (ai + 1, bj + 1);
                }
                seq.push(Task::Range(i, a1, j, b1));
            }
        }
        seq.extend(tail.into_iter().rev());
        work.extend(seq.into_iter().rev());
    }
    out
}

/// Lines once in each range, matched in an order both sides agree on (longest increasing run).
fn anchors<K: Hash + Eq>(
    a: &[K],
    ra: Range<usize>,
    b: &[K],
    rb: Range<usize>,
) -> Vec<(usize, usize)> {
    let mut seen: HashMap<&K, (usize, usize, usize, usize)> = HashMap::new();
    for i in ra {
        let entry = seen.entry(&a[i]).or_insert((0, 0, i, 0));
        entry.0 += 1;
    }
    for j in rb {
        if let Some(entry) = seen.get_mut(&b[j]) {
            entry.1 += 1;
            entry.3 = j;
        }
    }
    let mut pairs: Vec<(usize, usize)> = seen
        .into_values()
        .filter(|&(na, nb, _, _)| na == 1 && nb == 1)
        .map(|(_, _, i, j)| (i, j))
        .collect();
    pairs.sort_unstable();
    // Patience sorting over `j`, keeping back links to read the run out.
    let mut tops: Vec<usize> = Vec::new();
    let mut back: Vec<Option<usize>> = vec![None; pairs.len()];
    for (at, &(_, j)) in pairs.iter().enumerate() {
        let pile = tops.partition_point(|&top| pairs[top].1 < j);
        back[at] = pile.checked_sub(1).map(|prev| tops[prev]);
        if pile == tops.len() {
            tops.push(at);
        } else {
            tops[pile] = at;
        }
    }
    let mut run = Vec::with_capacity(tops.len());
    let mut at = tops.last().copied();
    while let Some(index) = at {
        run.push(pairs[index]);
        at = back[index];
    }
    run.reverse();
    run
}

fn lcs<K: Eq>(a: &[K], b: &[K]) -> Vec<Op> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > MAX_CELLS {
        let mut ops: Vec<Op> = (0..n).map(Op::Del).collect();
        ops.extend((0..m).map(Op::Ins));
        return ops;
    }
    // `table[i][j]`: the longest common run of `a[i..]` and `b[j..]`. At most a thousand lines.
    let width = m + 1;
    let mut table = vec![0u16; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * width + j] = if a[i] == b[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push(Op::Same(i, j));
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            ops.push(Op::Del(i));
            i += 1;
        } else {
            ops.push(Op::Ins(j));
            j += 1;
        }
    }
    ops.extend((i..n).map(Op::Del));
    ops.extend((j..m).map(Op::Ins));
    ops
}
