//! Small, read-only projections for the spoken conversation. Decisions always
//! fetch their own complete card and evidence from Aeon.
use crate::dialogue::clip;
use anyhow::{Context, Result};
use serde_json::{Value, json};

const BUDGET: usize = 16_000;

fn shorten(value: &mut Value, field: &str, limit: usize) {
    if let Some(text) = value[field].as_str() {
        value[field] = clip(text, limit).into();
    }
}

// Keep whole rows, including the exact choice labels, details and effects.
// An exceptionally large row can still be read by number.
pub fn list(name: &str, mut data: Value, offset: usize) -> Result<(String, Value)> {
    let rows = data[name].as_array_mut().context("Expected a list from Aeon")?;
    let total = rows.len();
    let details: &[&str] = if name == "cards" {
        &[
            "kind", "question", "item_id", "revision", "work", "options", "blocks", "suggest",
            "change", "withheld", "problem", "stale",
        ]
    } else {
        &["waiting", "activity", "depends_on", "error", "cost_usd", "merged_at"]
    };
    let mut page = Vec::new();
    let mut remaining = BUDGET - 256;
    for row in rows.iter_mut().skip(offset) {
        let fields = row.as_object_mut().context("Expected an item or card")?;
        let tap = fields.get("grants").is_some_and(|v| !v.is_null());
        let risks: Vec<_> = fields.get("facets").into_iter().flat_map(risks).collect();
        fields.retain(|key, value| {
            !value.is_null()
                && !value.as_array().is_some_and(Vec::is_empty)
                && (matches!(key.as_str(), "id" | "repo" | "title" | "state" | "pr_url")
                    || details.contains(&key.as_str()))
        });
        if tap {
            row["requires_tap"] = true.into();
        }
        if !risks.is_empty() {
            row["risks"] = risks.into();
        }
        for key in ["title", "question", "error", "activity", "waiting", "problem"] {
            shorten(row, key, 240);
        }
        let mut size = row.to_string().len() + 1;
        if size > remaining && page.is_empty() {
            *row = json!({"id":row["id"],"truncated":true});
            size = row.to_string().len() + 1;
        }
        if size > remaining {
            break;
        }
        remaining -= size;
        page.push(row.take());
    }
    let next = offset + page.len();
    let mut out = json!({name:page, "total":total});
    if next < total {
        out["next_offset"] = next.into();
    }
    Ok((format!("{total} open {name}"), out))
}

pub fn chat(mut data: Value, latest: bool) -> Result<(String, Value)> {
    let rows = data["messages"].as_array_mut().context("Expected chat messages")?;
    let count = rows.len();
    if latest {
        rows.reverse();
    }
    if serde_json::to_vec(rows)?.len() <= BUDGET - 256 {
        return Ok((format!("{count} messages"), json!({"searched":count,"messages":rows})));
    }
    // Budget the most recent reply and request before lengthy worker events.
    // Keep the original order and IDs so "after" still works.
    let mut budget = BUDGET - 256;
    let reply = rows.iter().position(|m| m["role"] == "orchestrator");
    let mut messages: Vec<_> = rows.drain(..).enumerate().collect();
    messages.sort_by_key(|(i, m)| match m["role"].as_str() {
        _ if Some(*i) == reply => 0,
        Some("orchestrator" | "operator") => 1,
        Some("event") if m["text"].as_str().is_some_and(|s| s.starts_with("From Talk.")) => 1,
        _ => 2,
    });
    messages.retain_mut(|(_, m)| {
        shorten(m, "text", if m["role"] == "orchestrator" { 4000 } else { 1000 });
        if let Some(fields) = m.as_object_mut() {
            fields.remove("images");
        }
        let size = m.to_string().len() + 1;
        if size > budget {
            return false;
        }
        budget -= size;
        true
    });
    messages.sort_by_key(|(i, _)| *i);
    let messages: Vec<_> = messages.into_iter().map(|(_, m)| m).collect();
    Ok((format!("{count} messages"), json!({"searched":count,"messages":messages})))
}

pub fn evidence(card: &Value, data: Option<Value>) -> Value {
    let Some(mut data) = data else {
        return json!({"error":"No pinned change available"});
    };
    if card["commit_sha"].as_str().is_none_or(str::is_empty) || data["to"] != card["commit_sha"] {
        return json!({"error":"Cannot match the evidence to this revision"});
    }
    let Some(diff) = data["diff"].as_str().filter(|s| !s.is_empty()) else {
        return json!({"error":"No diff available"});
    };
    if diff.chars().nth(5000).is_some() {
        data["truncated"] = true.into();
        shorten(&mut data, "diff", 5000);
    }
    data
}

// Keep the decision ahead of long discussions, canvases and per-file citations.
pub fn observation(mut data: Value) -> String {
    // Asset URLs serve only the paired display.
    if let Some(shelves) = data.get_mut("shelves").and_then(Value::as_array_mut) {
        for shelf in shelves {
            for file in shelf["files"].as_array_mut().into_iter().flatten() {
                if let Some(fields) = file.as_object_mut() {
                    fields.remove("preview");
                }
            }
        }
    }
    let mut text = data.to_string();
    if text.len() <= BUDGET {
        return text;
    }
    if data["item"].is_object() {
        let item = &mut data["item"];
        for (key, limit) in [("brief", 3000), ("result", 6000), ("error", 2000), ("activity", 1000)]
        {
            shorten(item, key, limit);
        }
        text = data.to_string();
    } else if data["card"].is_object() {
        data["truncated"] = true.into();
        if let Some(messages) = data["messages"].as_array_mut() {
            messages.truncate(3);
            for m in messages {
                shorten(m, "text", 600);
            }
        }
        if let Some(facets) = data["card"]["facets"].as_array_mut() {
            for facet in facets {
                if let Some(fields) = facet.as_object_mut() {
                    fields.remove("evidence");
                    fields.remove("missed");
                }
            }
        }
        shorten(&mut data["card"], "question", 1200);
        shorten(&mut data, "change", 5000);
        text = data.to_string();
        if text.len() > BUDGET {
            data.as_object_mut().unwrap().remove("visuals");
            text = data.to_string();
        }
    }
    clip(&text, BUDGET)
}

// The same levels the approval reads out.
fn risks(facets: &Value) -> impl Iterator<Item = String> {
    let high = |f: &&Value| f["level"].as_u64().is_some_and(|n| n >= 2);
    facets.as_array().into_iter().flatten().filter(high).map(|f| {
        let (label, value) = (f["label"].as_str(), f["value"].as_str());
        format!("{}, {}", label.unwrap_or("unknown"), value.unwrap_or("unchecked"))
    })
}

// Markdown marks and tables are for the screen. Stop at a whole sentence.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['>', '#', '-', '*', ' ']);
        if line.is_empty() || line.starts_with('|') {
            continue;
        }
        let line = line.replace("**", "").replace('`', "");
        if !out.is_empty() && out.len() + line.len() > 500 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out += line.trim_end();
        if !out.ends_with(['.', '?', '!', ':']) {
            out.push('.');
        }
    }
    clip(&out, 500)
}

// What the card says and how far a merge reaches, ahead of the choices.
fn summary(card: &Value, canvas: &Value) -> String {
    let mut say = String::new();
    if card["kind"] == "merge" {
        if let Some(size) = card["change"].as_str() {
            say += &format!(" {size}.");
        }
        for risk in risks(&card["facets"]) {
            say += &format!(" Risk, {risk}.");
        }
    }
    let blocks = canvas.as_array().into_iter().flatten();
    if let Some(text) = blocks.filter(|b| b["kind"] == "text").find_map(|b| b["text"].as_str()) {
        say += &format!(" {}", plain(text));
    }
    say
}

// A profile or Vision card is its proposed change, so leave that to the model.
pub fn aloud(data: &Value, whole: bool) -> Option<String> {
    let card = &data["card"];
    if matches!(card["kind"].as_str(), Some("profile" | "vision")) {
        return None;
    }
    readout(card, if whole { summary(card, &data["visuals"]) } else { String::new() })
}

pub fn options(card: &Value) -> Option<String> {
    readout(card, String::new())
}

// A readout is speech only. It cannot arm a ticket or select an answer.
fn readout(card: &Value, summary: String) -> Option<String> {
    if card["state"] != "open" {
        return None;
    }
    let id = card["id"].as_u64()?;
    let question = card["question"].as_str().or_else(|| card["title"].as_str())?;
    let mut say = format!("Card {id}. {}", question.trim_end());
    if !say.ends_with(['.', '?', '!']) {
        say.push('.');
    }
    if !card["grants"].is_null() {
        say.push_str(" Standing merge permission needs your tap in Inbox.");
    }
    if card["kind"] == "merge" {
        if let Some(repo) = card["repo"].as_str() {
            say += &format!(" Repository {repo}.");
        }
        if let Some(item) = card["item_id"].as_u64() {
            say += &format!(" Item {item}.");
        }
        if let Some(number) = card["pr_url"]
            .as_str()
            .and_then(|url| url.trim_end_matches('/').rsplit_once("/pull/"))
            .and_then(|(_, n)| n.parse::<u64>().ok())
        {
            say += &format!(" PR {number}.");
        }
        if let Some(target) = card["lands"]["into"].as_str() {
            say += &format!(" Target {target}.");
        }
    }
    say += &summary;
    for key in ["work", "problem", "stale", "withheld"] {
        if let Some(reason) = card[key].as_str() {
            say += &format!(" {}.", reason.trim_end_matches('.'));
        }
    }
    let options = card["options"].as_array()?;
    if options.is_empty() {
        say += " No choices available yet. Ask me to read it again later.";
    }
    for (i, option) in options.iter().enumerate() {
        let label = option["label"].as_str()?;
        say += &format!(" Option {}, {label}", i + 1);
        if let Some(detail) = option["detail"].as_str().filter(|s| !s.is_empty()) {
            say += &format!(", {detail}");
        }
        if !say.ends_with(['.', '?', '!']) {
            say.push('.');
        }
        if card["kind"] == "merge" && option["effect"] == "answer" {
            say += " This closes the card and revokes unused permission. Skip to leave it open.";
        }
    }
    if let Some(suggest) = card["suggest"].as_str()
        && options.iter().any(|o| o["label"] == suggest)
    {
        say += &format!(" The agent suggests {suggest}.");
    }
    Some(say)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_inbox_keeps_whole_choices_and_accurate_counts() {
        let cards: Vec<_> = (1..=88).map(|id| json!({
            "id":id, "kind":"merge","revision":4,"title":"Export samples","blocks":[322,323],
            "withheld":"Branch moved", "options":[{"label":"Not yet","detail":"Nothing merges","effect":"answer"}],
            "facets":[{"label":"Data","level":2,"value":"busy table"},{"label":"API","level":1,"value":"1 route"}],
            "canvas":["a".repeat(300)]
        })).collect();
        let mut offset = 0;
        while offset < cards.len() {
            let (_, page) = list("cards", json!({"cards":cards}), offset).unwrap();
            assert_eq!(page["total"], 88);
            assert!(page.to_string().len() <= BUDGET);
            let rows = page["cards"].as_array().unwrap();
            assert!(!rows.is_empty());
            for row in rows {
                let card = &cards[offset];
                for key in ["id", "blocks", "revision", "options", "withheld"] {
                    assert_eq!(row[key], card[key]);
                }
                assert_eq!(row["risks"], json!(["Data, busy table"]));
                assert!(row.get("canvas").is_none());
                offset += 1;
            }
            if offset < cards.len() {
                assert_eq!(page["next_offset"], offset);
            } else {
                assert!(page.get("next_offset").is_none());
            }
        }
    }

    #[test]
    fn a_whole_card_gives_its_risks_and_recommendation_before_the_choices() {
        let mut data = json!({"card":{"id":1,"kind":"merge","state":"open","question":"Merge the export?",
            "change":"6 files, 81 lines","facets":[{"label":"Access","level":3,"value":"emails leave"},
                {"label":"API","level":1,"value":"1 route"}],
            "options":[{"label":"Merge","detail":"this commit","effect":"merge"}]}, "visuals":[{"kind":"facets"},{"kind":"text","text":"Saves a `CSV`.\n\n> **Drop the index first.**\n| a | b |"}]});
        let say = aloud(&data, true).unwrap();
        assert!(say.contains(
            "6 files, 81 lines. Risk, Access, emails leave. Saves a CSV. Drop the index first. Option 1"
        ), "{say}");
        assert!(!aloud(&data, false).unwrap().contains("Risk"));
        // Without the change itself, "Approve" would be a choice about nothing.
        data["card"]["kind"] = "profile".into();
        assert!(aloud(&data, true).is_none());
    }

    #[test]
    fn long_reports_leave_room_for_replies_and_results() {
        let mut messages = vec![
            json!({"role":"orchestrator","id":1,"text":"Hold release"}),
            json!({"role":"event","id":2,"text":"From Talk. Ship today?"}),
        ];
        messages.extend((3..=30).map(|id| json!({"role":"event","id":id,"text":"a".repeat(3500)})));
        let (_, chat) = chat(json!({"messages":messages}), true).unwrap();
        let rows = chat["messages"].as_array().unwrap();
        assert_eq!(chat["searched"], 30);
        assert_eq!(rows.last().unwrap()["text"], "Hold release");
        assert_eq!(rows[rows.len() - 2]["id"], 2);
        assert!(chat.to_string().len() <= BUDGET);
        let data =
            observation(json!({"item":{"brief":"b".repeat(20000),"result":"Done","merged_at":1}}));
        let item: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(item["item"]["result"], "Done");
        assert_eq!(item["item"]["merged_at"], 1);
    }

    #[test]
    fn every_shape_of_read_reaches_the_model() {
        // Recall returns a bare list. Indexing one by name panics.
        let hits = json!([{"dialogue":3,"id":9,"title":"Icons","text":"Use sprites"}]);
        assert_eq!(observation(hits.clone()), hits.to_string());
        assert_eq!(observation(json!([])), "[]");
        assert!(observation(json!(["é".repeat(BUDGET)])).ends_with("[truncated]"));
        // Looking for shelves must not add an empty one.
        assert_eq!(observation(json!({"text":"Idle"})), r#"{"text":"Idle"}"#);
    }

    #[test]
    fn merge_explanation_needs_matching_evidence_and_marks_a_partial_diff() {
        let card = json!({"commit_sha":"a".repeat(40)});
        let diff = json!({"to":card["commit_sha"],"diff":"retryHours = 24".repeat(500)});
        let evidence = evidence(&card, Some(diff.clone()));
        assert_eq!(evidence["truncated"], true);
        assert!(evidence["diff"].as_str().unwrap().starts_with("retryHours = 24"));
        let other = json!({"commit_sha":"b".repeat(40)});
        assert!(super::evidence(&other, Some(diff)).get("diff").is_none());
        assert!(super::evidence(&card, None)["error"].is_string());
    }
}
