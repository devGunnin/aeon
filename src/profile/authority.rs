//! The "Standing merge authority" section of a repo's profile. The file is writable by agents,
//! so the section counts only while it reads as the operator last approved it.

use std::ops::Range;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::store::Store;

const TITLE: &str = "standing merge authority";
/// A section that opens with one of these withholds the authority its title names.
const WITHHELD: [&str; 7] = ["no", "none", "not", "never", "nothing", "revoked", "withdrawn"];

#[derive(Debug, PartialEq)]
pub(crate) enum MergeAuthority {
    Approved(String),
    Unapproved,
    Absent,
}

impl Store {
    pub(crate) fn merge_authority(&self, repo: &str) -> Result<MergeAuthority> {
        self.read(|conn| {
            let profile = self.read_profile_file(Some(repo))?;
            Ok(match granted(&profile) {
                None => MergeAuthority::Absent,
                Some(text) if approved(conn, repo)?.as_ref() == Some(&text) => {
                    MergeAuthority::Approved(text)
                }
                Some(_) => MergeAuthority::Unapproved,
            })
        })
    }
}

/// Whether `text` grants what the profile `base` does not grant with the operator's approval.
pub(super) fn needs_approval(
    conn: &Connection,
    repo: Option<&str>,
    base: &str,
    text: &str,
) -> Result<bool> {
    let (Some(repo), Some(grant)) = (repo, granted(text)) else { return Ok(false) };
    let in_force = granted(base).as_ref() == Some(&grant) && approved(conn, repo)? == Some(grant);
    Ok(!in_force)
}

/// `base` as the operator should see it beside `text`: what they never approved is no part of
/// it, so that the diff shows them all of the section they would approve.
pub(super) fn reviewed_base(
    conn: &Connection,
    repo: Option<&str>,
    base: String,
    text: &str,
) -> Result<String> {
    // The two are equal when only the approval was missing.
    let unseen = base == text
        || needs_approval(conn, repo, &base, text)? && needs_approval(conn, repo, &base, &base)?;
    Ok(if unseen { without_sections(&base) } else { base })
}

/// Records the section of a text that the operator approved or wrote, or that it has none.
pub(super) fn approve(tx: &Transaction, repo: Option<&str>, text: &str) -> Result<()> {
    let Some(repo) = repo else { return Ok(()) };
    match granted(text) {
        Some(grant) => {
            let sql = "INSERT INTO merge_authority (repo, text) VALUES (?1, ?2)
                       ON CONFLICT(repo) DO UPDATE SET text = excluded.text";
            tx.execute(sql, params![repo, grant])?;
        }
        None => withdraw(tx, repo)?,
    }
    Ok(())
}

pub(crate) fn withdraw(tx: &Transaction, repo: &str) -> Result<()> {
    tx.execute("DELETE FROM merge_authority WHERE repo = ?1", [repo])?;
    Ok(())
}

fn approved(conn: &Connection, repo: &str) -> Result<Option<String>> {
    let sql = "SELECT text FROM merge_authority WHERE repo = ?1";
    Ok(conn.query_row(sql, [repo], |row| row.get(0)).optional()?)
}

/// The first section with the title, unless it is empty or withholds the authority.
fn granted(profile: &str) -> Option<String> {
    let lines: Vec<&str> = profile.lines().map(str::trim_end).collect();
    let text = lines[section(&lines)?].join("\n");
    let body = &titled(&text)?;
    // The title may be followed by a remark, as in "(operator): merge when green".
    let body = body.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(');
    let body = match body.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        Some((_, rest)) => rest,
        None => body,
    };
    let first = body.split(|c: char| !c.is_alphanumeric()).find(|word| !word.is_empty())?;
    (!WITHHELD.contains(&first)).then(|| text.trim_end().to_string())
}

fn without_sections(profile: &str) -> String {
    let mut lines: Vec<&str> = profile.split_inclusive('\n').collect();
    while let Some(range) = section(&lines) {
        lines.drain(range);
    }
    lines.concat()
}

/// Lines of the first section: a heading with all below it, or a paragraph or list item.
fn section(lines: &[&str]) -> Option<Range<usize>> {
    let start = lines.iter().position(|line| titled(line).is_some())?;
    let level = heading(lines[start]);
    let ends = |line: &&str| match level {
        0 => line.trim().is_empty() || heading(line) > 0 || is_list_item(line),
        level => (1..=level).contains(&heading(line)),
    };
    let rest = &lines[start + 1..];
    let length = rest.iter().position(ends).unwrap_or(rest.len());
    Some(start..start + 1 + length)
}

/// What follows the title, in lower case, if the text opens with it.
fn titled(text: &str) -> Option<String> {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "#-*+_>".contains(c));
    text.to_lowercase().strip_prefix(TITLE).map(str::to_owned)
}

/// The level of a Markdown heading, 0 for any other line.
fn heading(line: &str) -> usize {
    let rest = line.trim_start_matches('#');
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        line.len() - rest.len()
    } else {
        0
    }
}

fn is_list_item(line: &str) -> bool {
    ["- ", "* ", "+ "].iter().any(|mark| line.trim_start().starts_with(mark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_what_stands_under_its_title() {
        let cases = [
            (
                "## Standing merge authority\n\nGo.\n\n### When\n\nGreen.\n\n## Else\nx\n",
                Some("## Standing merge authority\n\nGo.\n\n### When\n\nGreen."),
            ),
            (
                "- a\n- **Standing merge authority** (operator): merge\n  when green.\n- b\n",
                Some("- **Standing merge authority** (operator): merge\n  when green."),
            ),
            ("# Standing Merge Authority\r\nGo.\r\n", Some("# Standing Merge Authority\nGo.")),
            ("## Standing merge authority\n\n## Else\nMerge it all.\n", None),
            ("## Standing merge authority\n\nNone. Ask every time.\n", None),
            ("Standing merge authority (operator): never.\n", None),
            ("There is no standing merge authority here.\n", None),
            ("", None),
        ];
        for (profile, expected) in cases {
            assert_eq!(granted(profile).as_deref(), expected, "{profile:?}");
        }
    }

    #[test]
    fn the_base_for_review_keeps_everything_but_the_sections() {
        let profile = "# demo\n\n## Standing merge authority\n\nGo.\n\n## Rules\n\
                       - Standing merge authority: go.\n- Test.";
        assert_eq!(without_sections(profile), "# demo\n\n## Rules\n- Test.");
    }
}
