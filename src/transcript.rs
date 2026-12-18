//! The session cost Claude Code saves in its own transcript whenever it exits.
//! A stopped run ends without a priced result, so this is its only cost figure.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

const COST_MARK: &[u8] = br#""type":"cost-state""#;

/// The session's last saved total in dollars, over all its runs. `None`: nothing was saved.
pub(crate) fn saved_cost(claude_dir: &Path, session: &str) -> Result<Option<f64>> {
    let Some(path) = find(claude_dir, session)? else { return Ok(None) };
    let read = || -> Result<Option<f64>> {
        let mut reader = BufReader::new(File::open(&path)?);
        let (mut line, mut last) = (Vec::new(), None);
        while reader.read_until(b'\n', &mut line)? > 0 {
            if line.windows(COST_MARK.len()).any(|part| part == COST_MARK) {
                last = cost_in(&line)?.or(last);
            }
            line.clear();
        }
        Ok(last)
    };
    read().with_context(|| format!("reading the cost in {}", path.display()))
}

fn cost_in(line: &[u8]) -> Result<Option<f64>> {
    let entry: Value = serde_json::from_slice(line).context("invalid transcript entry")?;
    // The mark can also appear nested in an entry of another type.
    if entry["type"] != "cost-state" {
        return Ok(None);
    }
    let cost = entry["totalCostUSD"].as_f64().context("a cost entry has no total")?;
    ensure!(cost >= 0.0, "negative session cost");
    Ok(Some(cost))
}

/// Transcripts are `projects/<working directory>/<session>.jsonl`.
fn find(claude_dir: &Path, session: &str) -> Result<Option<PathBuf>> {
    let projects = claude_dir.join("projects");
    if !projects.is_dir() {
        return Ok(None);
    }
    let reading = || format!("reading {}", projects.display());
    for project in std::fs::read_dir(&projects).with_context(reading)? {
        let path = project.with_context(reading)?.path().join(format!("{session}.jsonl"));
        if path.is_file() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aeon-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("projects/-work")).unwrap();
        std::fs::write(dir.join("projects/-work/s1.jsonl"), text).unwrap();
        dir
    }

    #[test]
    fn reads_the_last_saved_total_and_nothing_that_only_mentions_one() {
        let text = r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":0.5}
{"type":"cost-state","sessionId":"s1","totalCostUSD":9.889235400000002}
{"type":"user","message":{"type":"cost-state","totalCostUSD":70}}
{"type":"user","text":"{\"type\":\"cost-state\",\"totalCostUSD\":80}"}
"#;
        let dir = transcript("saved-cost", text);
        assert_eq!(saved_cost(&dir, "s1").unwrap(), Some(9.889235400000002));
        assert_eq!(saved_cost(&dir, "s2").unwrap(), None, "no such session");
        assert_eq!(saved_cost(&dir.join("absent"), "s1").unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cut_off_cost_entry_is_an_error_not_an_older_figure() {
        let text = "{\"type\":\"cost-state\",\"totalCostUSD\":0.5}\n{\"type\":\"cost-state\",\"tot";
        let dir = transcript("cut-cost", text);
        assert!(saved_cost(&dir, "s1").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
