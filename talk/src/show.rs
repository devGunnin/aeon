//! Compact Aeon observations and separate display snapshots for the paired page.
//! Derive both from the read while the original fields are still available.
use crate::dialogue::clip;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn cents(value: &Value) -> Option<f64> {
    Some((value.as_f64()? * 100.).round() / 100.)
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn minutes_since(at: &Value) -> Option<i64> {
    at.as_i64().map(|at| ((now() - at).max(0) + 30) / 60)
}

fn rows<'a>(data: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    data[key].as_array().into_iter().flatten()
}

/// Drop what is empty, so a quiet Aeon costs few tokens.
fn compact(mut row: Value) -> Value {
    if let Some(fields) = row.as_object_mut() {
        fields.retain(|_, v| !(v.is_null() || *v == "" || v.as_array().is_some_and(Vec::is_empty)));
    }
    row
}

// Inline marks only. Code keeps its contents, and a mark without a partner stays,
// unless the text was cut before the partner.
fn unmarked(line: &str, out: &mut String) {
    let cut = line.ends_with("… [truncated]");
    let mut rest = line;
    let mut last = ' ';
    while let Some(next) = rest.chars().next() {
        if next == '`' {
            let body = &rest[1..];
            if let Some(end) = body.find('`') {
                *out += &body[..end];
                rest = &body[end + 1..];
                last = '`';
                continue;
            } else if cut {
                rest = body;
                continue;
            }
        } else if next == '*' {
            let mark = if rest.starts_with("**") { "**" } else { "*" };
            let body = &rest[mark.len()..];
            let opens = body.starts_with(|c: char| !c.is_whitespace() && c != '*')
                && (mark == "**" || !(last.is_alphanumeric() || last == '/'));
            let end = body.find('*').filter(|end| {
                body[*end..].starts_with(mark) && !body[..*end].ends_with(char::is_whitespace)
            });
            if opens && let Some(end) = end {
                unmarked(&body[..end], out);
                rest = &body[end + mark.len()..];
                last = '*';
                continue;
            } else if opens && cut && mark == "**" && !body.contains('*') {
                rest = body;
                continue;
            }
        } else if next == '[' || rest.starts_with("![") {
            // A label ends at the next bracket, so a run of them is read once.
            let body = &rest[if next == '!' { 2 } else { 1 }..];
            let end = body.find(['[', ']']).unwrap_or(body.len());
            if let Some((target, after)) =
                body[end..].strip_prefix("](").and_then(|link| link.split_once(')'))
                && !target.contains(char::is_whitespace)
                && (next == '!' || target.starts_with("http"))
            {
                unmarked(&body[..end], out);
                rest = after;
                last = ')';
                continue;
            }
        }
        // Keep an unmatched pair whole, or its second half could open emphasis.
        let kept = if rest.starts_with("**") { 2 } else { next.len_utf8() };
        *out += &rest[..kept];
        last = next;
        rest = &rest[kept..];
    }
}

/// Text that Aeon itself renders as Markdown, for a page that shows plain text.
/// Never use it on a question, choice, quote, diff, note or document: those are
/// shown exactly as written, because they are what the Captain approves.
fn prose(text: &str, limit: usize) -> String {
    // A report has any length. Read only what could fill the excerpt.
    let text = clip(text, limit * 4);
    let mut out = String::new();
    let mut code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            out += line;
            out.push('\n');
            continue;
        }
        let mut line = line.trim_end();
        while let Some(quoted) = line.trim_start().strip_prefix('>') {
            line = quoted.strip_prefix(' ').unwrap_or(quoted);
        }
        let body = line.trim_start();
        let heading = body.trim_start_matches('#');
        let solid: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        let rule = |c: char| solid.len() > 2 && solid.chars().all(|each| each == c);
        if ['-', '*', '_'].into_iter().any(rule) {
            continue;
        }
        if body.len() > 1 && body.starts_with('|') && body.ends_with('|') {
            if body.contains("--") && body.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
                continue;
            }
            let cells: Vec<_> = body.trim_matches('|').split('|').map(str::trim).collect();
            unmarked(&cells.join(" · "), &mut out);
        } else if heading.len() < body.len() && heading.starts_with(' ') {
            unmarked(heading.trim_start(), &mut out);
        } else if let Some(point) = ["- ", "* ", "+ "].iter().find_map(|b| body.strip_prefix(b)) {
            out += &line[..line.len() - body.len()];
            out += "• ";
            unmarked(point, &mut out);
        } else {
            unmarked(line, &mut out);
        }
        out.push('\n');
    }
    clip(out.trim_matches('\n'), limit)
}

pub fn agents(data: &Value) -> Value {
    let list: Vec<_> = rows(data, "agents")
        .map(|a| {
            let who = match a["item_id"].as_u64() {
                Some(id) => format!("item {id}"),
                None => text(&a["kind"]).to_owned(),
            };
            compact(json!({
                "who": who, "title": a["title"], "repo": a["repo"], "state": a["state"],
                "activity": clip(text(&a["activity"]), 160),
                "model": format!("{} {}", text(&a["model"]), text(&a["effort"])).trim(),
                "minutes": a["elapsed_secs"].as_i64().map(|s| (s + 30) / 60),
                "quiet_minutes": a["quiet_secs"].as_i64().map(|s| s / 60).filter(|m| *m >= 5),
                "cost_usd": cents(&a["cost_usd"]),
            }))
        })
        .collect();
    json!({"agents": list})
}

pub fn usage(data: &Value) -> Value {
    let providers: Vec<_> = rows(data, "providers")
        .map(|p| {
            let windows: Vec<_> = rows(p, "windows")
                .map(|w| {
                    compact(json!({
                        "window": w["label"], "status": w["status"], "note": w["note"],
                        "used_percent": w["used"].as_f64().map(f64::round),
                    }))
                })
                .collect();
            compact(json!({"provider": p["provider"], "plan": p["plan"], "error": p["error"],
                "windows": windows}))
        })
        .collect();
    json!({"checked_minutes_ago": minutes_since(&data["checked_at"]), "providers": providers})
}

pub fn notes(data: &Value, key: &str) -> Value {
    let list: Vec<_> = rows(data, key)
        .map(|n| json!({"id": n["id"], "text": clip(text(&n["text"]), 400)}))
        .collect();
    json!({"total": list.len(), key: list})
}

pub fn assets(data: &Value, item: Option<u64>) -> Value {
    let shelves: Vec<_> = rows(data, "shelves")
        .filter(|s| item.is_none_or(|id| s["item_id"] == id))
        .take(12)
        .map(|s| {
            let files: Vec<_> = rows(s, "assets")
                .take(20)
                .map(|f| {
                    compact(json!({"name": f["path"], "kind": f["kind"], "title": f["title"],
                        "caption":clip(text(&f["caption"]),180), "problem":f["problem"],
                        "writing":f["writing"].as_bool().filter(|b| *b),
                        "preview": f["src"].as_str().filter(|_| f["kind"]=="image")}))
                })
                .collect();
            json!({"item": s["item_id"], "repo": s["repo"], "title": s["title"],
                "count": rows(s, "assets").count(), "files": files})
        })
        .collect();
    json!({"shelves": shelves})
}

pub fn settings(settings: &Value, repos: &Value) -> Value {
    let pairs: serde_json::Map<_, _> = rows(settings, "settings")
        .filter(|s| !text(&s["value"]).is_empty())
        .map(|s| (text(&s["key"]).to_owned(), s["value"].clone()))
        .collect();
    let repos: Vec<_> = rows(repos, "repos")
        .map(|r| json!({"name": r["name"], "base": r["base"], "delivery": r["delivery"]}))
        .collect();
    let session = &settings["orchestrator"];
    json!({"settings": pairs, "repositories": repos,
        "orchestrator_session": {"busy": session["busy"], "turns": session["turns"],
            "max_turns": session["max_turns"]}})
}

/// Which files an item touched and by how much, ahead of a clipped diff.
pub fn changes(data: Option<Value>) -> Value {
    let Some(diff) = data.as_ref().and_then(|d| d["diff"].as_str()).filter(|d| !d.is_empty())
    else {
        return json!({"error": "No changes recorded for this item yet"});
    };
    let mut files: Vec<(String, u32, u32)> = Vec::new();
    let mut hunk = false;
    for line in diff.lines() {
        if let Some(names) = line.strip_prefix("diff --git a/") {
            hunk = false;
            let name = names.split_once(" b/").map_or(names, |(_, new)| new);
            files.push((name.to_owned(), 0, 0));
        } else if line.starts_with("@@ ") {
            hunk = true;
        } else if hunk && let Some(file) = files.last_mut() {
            if line.starts_with('+') {
                file.1 += 1;
            } else if line.starts_with('-') {
                file.2 += 1;
            }
        }
    }
    let list: Vec<_> = files
        .iter()
        .take(40)
        .map(|(file, added, removed)| json!({"file": file, "added": added, "removed": removed}))
        .collect();
    let truncated = data.as_ref().is_some_and(|d| d["truncated"] == true);
    let mut out = json!({"files_total": files.len(), "files": list, "diff": clip(diff, 3000),
        "partial_diff": diff.chars().nth(3000).is_some() || truncated});
    // A long diff loses only its excerpt here. Files go missing when Aeon cut it, or past 40.
    if truncated || files.len() > 40 {
        out["partial_files"] = true.into();
    }
    out
}

pub fn steps(data: Option<Value>) -> Value {
    let Some(data) = data else { return json!({"error": "No log available"}) };
    rows(&data, "log")
        .map(|l| {
            json!({"kind": l["kind"], "minutes_ago": minutes_since(&l["at"]),
            "text": clip(text(&l["text"]), 200)})
        })
        .collect()
}

pub struct Parts {
    pub status: Value,
    pub cards: Value,
    pub agents: Value,
    pub items: Value,
    pub chat: Value,
    pub directives: Value,
    pub last_talked: Option<i64>,
}

/// Everything a returning Captain asks first, in one read.
pub fn brief(parts: Parts) -> Value {
    let Parts { status, cards, agents: working, items, chat, directives, last_talked } = parts;
    let waiting: Vec<_> = rows(&cards, "cards")
        .map(|c| {
            compact(json!({"card": c["id"], "kind": c["kind"], "repo": c["repo"],
                "title": clip(text(&c["title"]), 140), "blocks_items": c["blocks"],
                "suggest": c["suggest"], "item": c["item_id"]}))
        })
        .collect();
    let (mut open, mut recent) = (Vec::new(), Vec::new());
    let mut spent = None;
    for item in rows(&items, "items") {
        if let Some(cost) = item["cost_usd"].as_f64() {
            *spent.get_or_insert(0.) += cost;
        }
        let state = text(&item["state"]);
        let mut row = json!({"item": item["id"], "repo": item["repo"], "state": state,
            "title": clip(text(&item["title"]), 120)});
        if matches!(state, "succeeded" | "failed" | "cancelled") {
            row["minutes_ago"] = minutes_since(&item["finished_at"]).into();
            row["merged"] = (!item["merged_at"].is_null()).into();
            row["error"] = clip(text(&item["error"]), 200).into();
            row["report"] = clip(report(text(&item["result"])), 260).into();
            recent.push((item["finished_at"].as_i64().unwrap_or(0), compact(row)));
        } else {
            row["doing"] = clip(text(&item["activity"]), 140).into();
            row["waiting"] = clip(text(&item["waiting"]), 140).into();
            row["after_items"] = item["depends_on"].clone();
            open.push(compact(row));
        }
    }
    recent.sort_by_key(|(at, _)| -at);
    let recent: Vec<_> = recent.into_iter().take(6).map(|(_, row)| row).collect();
    let orchestrator = rows(&working, "agents").find(|a| a["kind"] == "orchestrator");
    let orchestrator_cost = orchestrator.and_then(|a| a["cost_usd"].as_f64());
    let said = rows(&chat, "messages").filter(|m| m["role"] == "orchestrator").last();
    let mut out = json!({
        "counts": status["items"], "calm_mode": status["calm"], "max_agents": status["max_agents"],
        "waiting_on_captain": waiting, "open_work": open, "recently_finished": recent,
        "reported_usd": {"open_and_last_50_finished": cents(&spent.into()), "orchestrator_since_start": cents(&orchestrator_cost.into())},
        "directives_active": rows(&directives, "directives").count(),
    });
    if let Some(o) = orchestrator {
        out["orchestrator"] = compact(json!({"state": o["state"],
            "model": format!("{} {}", text(&o["model"]), text(&o["effort"])).trim()}));
    }
    if let Some(m) = said {
        out["orchestrator_last_message"] = json!({"id": m["id"],
            "minutes_ago": minutes_since(&m["at"]), "text": clip(text(&m["text"]), 700)});
    }
    if let Some(at) = last_talked {
        out["captain_last_talked_minutes_ago"] = minutes_since(&at.into()).into();
    }
    out
}

/// What the Captain may mean without saying where it is: the repositories and the start of
/// their Visions, the work under way and the latest exchange with the orchestrator. It is
/// small and holds no clocks or live activity, so the same question makes the same prompt.
pub fn around(repos: Vec<(String, Option<Value>)>, items: &Value, chat: &Value) -> Value {
    let repos: Vec<_> = repos
        .into_iter()
        .map(|(name, vision)| {
            let vision = vision.as_ref().map_or("", |v| text(&v["text"]));
            compact(json!({"name": name, "vision_starts": clip(vision, 500)}))
        })
        .collect();
    let work: Vec<_> = rows(items, "items")
        .filter(|i| !matches!(text(&i["state"]), "succeeded" | "failed" | "cancelled"))
        .take(12)
        .map(|i| {
            compact(json!({"item": i["id"], "repo": i["repo"], "state": i["state"],
                "title": clip(text(&i["title"]), 100)}))
        })
        .collect();
    let spoken = |m: &&Value| match text(&m["role"]) {
        "operator" | "orchestrator" => true,
        _ => text(&m["text"]).starts_with("From Talk."),
    };
    let mut said: Vec<_> = rows(chat, "messages").filter(spoken).collect();
    said.drain(..said.len().saturating_sub(6));
    let said: Vec<_> = said
        .into_iter()
        .map(|m| {
            let from = if m["role"] == "orchestrator" { "orchestrator" } else { "captain" };
            json!({"id": m["id"], "from": from, "text": clip(text(&m["text"]), 400)})
        })
        .collect();
    compact(json!({"repositories": repos, "open_work": work, "latest_chat": said}))
}

// The harness line about the recorded commit is for the screen in Aeon.
fn report(result: &str) -> &str {
    result.split_once("### Worker report").map_or(result, |(_, rest)| rest).trim()
}

fn row(lead: impl Into<String>, title: &str) -> Value {
    json!({"lead": lead.into(), "title": title})
}

fn tone(state: &str) -> &'static str {
    match state {
        "running" | "working" | "shipping" => "live",
        "failed" | "blocked" => "bad",
        "succeeded" | "on_pace" => "ok",
        _ => "",
    }
}

fn meters(providers: &Value) -> Vec<Value> {
    providers
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|p| {
            rows(p, "windows").filter(|w| w["used_percent"].is_number()).map(move |w| {
                json!({"label": format!("{} · {}", title_case(text(&p["provider"])), text(&w["window"])),
                    "used": w["used_percent"], "note": w["note"],
                    "tone": if matches!(text(&w["status"]), "on_pace" | "unknown") { "ok" } else { "warn" }})
            })
        })
        .collect()
}

fn title_case(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn item_row(item: &Value) -> Value {
    let id = item["item"].as_u64().or(item["id"].as_u64()).unwrap_or(0);
    let state = text(&item["state"]);
    let detail = ["doing", "activity", "waiting", "error", "report"]
        .iter()
        .map(|key| (key, text(&item[*key])))
        .find(|(_, s)| !s.is_empty())
        .map_or(
            String::new(),
            |(key, s)| if *key == "report" { prose(s, 300) } else { s.to_owned() },
        );
    let ask = match state {
        "failed" => format!("Why did item {id} fail?"),
        "blocked" => format!("What is item {id} blocked on?"),
        "succeeded" => format!("What did item {id} deliver?"),
        _ => format!("How is item {id} going?"),
    };
    let mut out = row(format!("#{id}"), text(&item["title"]));
    out["item"] = id.into();
    out["detail"] = detail.into();
    out["meta"] = [text(&item["repo"]), state].join(" · ").into();
    out["tone"] = tone(state).into();
    out["ask"] = ask.into();
    out["link"] = format!("item/{id}").into();
    out
}

fn card_row(card: &Value) -> Value {
    let id = card["card"].as_u64().or(card["id"].as_u64()).unwrap_or(0);
    let mut out = row(format!("Card {id}"), text(&card["title"]));
    let blocks = card["blocks_items"].as_array().or(card["blocks"].as_array());
    let mut detail = Vec::new();
    if let Some(blocks) = blocks.filter(|b| !b.is_empty()) {
        let ids: Vec<_> = blocks.iter().map(|b| format!("#{b}")).collect();
        detail.push(format!("Holds up {}", ids.join(", ")));
    }
    if let Some(suggest) = card["suggest"].as_str() {
        detail.push(format!("Suggests {suggest}"));
    }
    out["detail"] = detail.join(" · ").into();
    out["meta"] = [text(&card["kind"]), text(&card["repo"])].join(" · ").into();
    out["card"] = id.into();
    out["tone"] = if detail.is_empty() { "" } else { "warn" }.into();
    out
}

/// Keep identity and the evidence snapshot together, separate from observations.
pub fn source(action: &Value, data: &Value, receipt: &str) -> Value {
    let name = text(&action["tool"]);
    let mut out = view(name, data).unwrap_or_else(|| json!({"title":receipt,"sections":[]}));
    out["tool"] = name.into();
    out["id"] = action["id"]
        .as_u64()
        .map(Value::from)
        .or_else(|| action["repo"].as_str().map(Value::from))
        .unwrap_or_default();
    out["revision"] = match name {
        "card" => data["card"]["revision"].clone(),
        "item" => data["item"]["commit_sha"].clone(),
        "vision" => data["version"].clone(),
        _ => Value::Null,
    };
    if name == "assets"
        && let Some(id) = action["id"].as_u64()
    {
        out["link"] = format!("item/{id}").into();
        out["title"] = format!("Assets · Item {id}").into();
    }
    out["receipt"] = receipt.into();
    out
}

/// Only chart values present on the card. File paths are resolved against
/// Aeon's shelf when a preview comes into view.
pub fn evidence(card: &Value, canvas: &Value) -> Vec<Value> {
    let mut parts = Vec::new();
    for (index, block) in canvas.as_array().into_iter().flatten().enumerate() {
        // Aeon limits the number of pages separately. Keep even a late drawing.
        if block["kind"] == "file"
            && let Some(height @ 60..=1600) = block["height"].as_u64()
            && let Some(path) = block["file"]["path"].as_str()
        {
            parts.push(json!({"title":block["caption"], "page":{
                "item":card["item_id"], "path":path, "height":height}}));
            continue;
        }
        if index >= 12 {
            continue;
        }
        let caption = clip(text(&block["caption"]), 240);
        match text(&block["kind"]) {
            "measure" if block["after"].is_number() => {
                parts.push(json!({"title":block["label"],"measure":{
                    "before":block["before"], "after":block["after"], "unit":block["unit"],
                    "source":block["source"]}, "text":clip(text(&block["quote"]),300)}));
            }
            "file" | "pair" => {
                let mut files = Vec::new();
                for key in ["file", "before", "after"] {
                    if let Some(path) = block[key]["path"].as_str() {
                        files.push(json!({"lead":title_case(key), "title":path,
                            "image":{"item":card["item_id"], "path":path}}));
                    }
                }
                parts.push(json!({"title":caption,"rows":files}));
            }
            "quote" => parts.push(json!({"title":caption,"text":clip(text(&block["text"]),500)})),
            "text" => parts.push(json!({"title":caption,"text":prose(text(&block["text"]), 500)})),
            _ => {}
        }
    }
    parts
}

pub fn view(tool: &str, data: &Value) -> Option<Value> {
    let section = |title: &str, list: Vec<Value>| json!({"title": title, "rows": list});
    Some(match tool {
        "status" => {
            json!({"title":"Status","link":"queue","sections":[{"text":clip(text(&data["text"]),900)}]})
        }
        "recall" => {
            let list = data
                .as_array()?
                .iter()
                .map(|hit| row(text(&hit["title"]), text(&hit["text"])))
                .collect();
            json!({"title":"Saved conversations","sections":[section("",list)]})
        }
        "card" => {
            let card = &data["card"];
            let id = card["id"].as_u64()?;
            let mut parts = vec![json!({"text":clip(text(&card["question"]),500)})];
            parts.extend(evidence(card, &data["visuals"]));
            for diff in [&data["change"], &data["evidence"]["diff"]] {
                if let Some(diff) = diff.as_str() {
                    parts.push(json!({"title":"Change excerpt","text":clip(diff,600)}));
                }
            }
            for m in rows(data, "messages").take(3) {
                let said = text(&m["text"]);
                let said = if m["role"] == "agent" { prose(said, 300) } else { clip(said, 300) };
                parts.push(json!({"title":m["role"],"text":said}));
            }
            json!({"title":format!("Card {id} · {}",text(&card["title"])), "link":format!("inbox/{id}"), "sections":parts})
        }
        "brief" => {
            let count = |key: &str| data["counts"][key].as_u64().unwrap_or(0);
            let waiting = rows(data, "waiting_on_captain").count();
            let trouble = count("blocked");
            let mut sections = vec![json!({"stats": [
                {"label": "Waiting on you", "value": waiting, "tone": if waiting > 0 { "warn" } else { "" }},
                {"label": "Running", "value": count("running"), "tone": if count("running") > 0 { "live" } else { "" }},
                {"label": "Queued", "value": count("queued")},
                {"label": "Blocked", "value": trouble, "tone": if trouble > 0 { "bad" } else { "" }},
            ]})];
            if waiting > 0 {
                sections.push(section(
                    "Waiting on you",
                    rows(data, "waiting_on_captain").map(card_row).collect(),
                ));
            }
            if rows(data, "open_work").next().is_some() {
                sections
                    .push(section("In progress", rows(data, "open_work").map(item_row).collect()));
            }
            if rows(data, "recently_finished").next().is_some() {
                sections.push(section(
                    "Recently finished",
                    rows(data, "recently_finished").map(item_row).collect(),
                ));
            }
            if let Some(message) = data["orchestrator_last_message"].as_object() {
                let mut said = row("Chat", &prose(text(&message["text"]), 220));
                said["meta"] = format!("Orchestrator · {} min ago", message["minutes_ago"]).into();
                said["ask"] = "What did the orchestrator say?".into();
                said["link"] = "chat".into();
                sections.push(section("Orchestrator", vec![said]));
            }
            let costs = &data["reported_usd"];
            let mut reported = Vec::new();
            if let Some(work) = costs["open_and_last_50_finished"].as_f64() {
                reported.push(row(format!("${work:.2}"), "Open and last 50 finished items"));
            }
            if let Some(orch) = costs["orchestrator_since_start"].as_f64() {
                reported.push(row(format!("${orch:.2}"), "Orchestrator since startup"));
            }
            if !reported.is_empty() {
                sections.push(section("Reported cost", reported));
            }
            json!({"title": "Aeon now", "link":"queue", "sections": sections})
        }
        "agents" => {
            let list = rows(data, "agents")
                .map(|a| {
                    let who = text(&a["who"]);
                    let id = who.strip_prefix("item ");
                    let mut out =
                        row(id.map_or("Orch".into(), |id| format!("#{id}")), text(&a["title"]));
                    if text(&a["title"]).is_empty() {
                        out["title"] = title_case(who).into();
                    }
                    out["detail"] = a["activity"].clone();
                    out["meta"] = [
                        a["model"].as_str().map(str::to_owned),
                        a["minutes"].as_i64().map(|m| format!("{m} min")),
                        a["cost_usd"].as_f64().map(|v| format!("${v:.2}")),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ")
                    .into();
                    out["tone"] = tone(text(&a["state"])).into();
                    if let Some(id) = id {
                        out["ask"] = format!("How is item {id} going?").into();
                        out["link"] = format!("item/{id}").into();
                    }
                    out
                })
                .collect();
            json!({"title": "Agents", "link": "agents", "sections": [section("", list)]})
        }
        "usage" => json!({"title": "Subscription limits", "link": "usage",
            "note": data["checked_minutes_ago"].as_i64().map(|m| format!("Checked {m} min ago")),
            "sections": [{"meters": meters(&data["providers"])},
                {"text":rows(data,"providers").filter_map(|p|p["error"].as_str()).collect::<Vec<_>>().join("\n")}]}),
        "memory" | "directives" => {
            let lead = if tool == "memory" { "M" } else { "D" };
            let list = rows(data, tool)
                .map(|n| row(format!("{lead}{}", n["id"]), text(&n["text"])))
                .collect();
            json!({"title": if tool == "memory" { "Aeon’s memory" } else { "Directives" }, "link": tool,
                "sections": [section("", list)]})
        }
        "assets" => {
            let sections: Vec<_> = rows(data, "shelves")
                .map(|s| {
                    let files = rows(s, "files")
                        .map(|f| {
                            let name = f["title"].as_str().unwrap_or(text(&f["name"]));
                            let mut out = row(text(&f["kind"]).to_uppercase(), name);
                            out["link"] = s["item"]
                                .as_u64()
                                .map_or("chat".into(), |id| format!("item/{id}"))
                                .into();
                            out["detail"] = if f["writing"] == true {
                                "Still being written".into()
                            } else {
                                f["problem"].as_str().unwrap_or(text(&f["caption"])).into()
                            };
                            if f["preview"].is_string() {
                                out["image"] =
                                    json!({"item":s["item"],"path":f["name"],"src":f["preview"]});
                            }
                            out
                        })
                        .collect();
                    section(
                        &s["item"].as_u64().map_or("Orchestrator".into(), |id| {
                            format!("#{id} {}", text(&s["title"]))
                        }),
                        files,
                    )
                })
                .collect();
            json!({"title": "Assets", "sections": sections})
        }
        "settings" => {
            let pairs = data["settings"].as_object()?;
            let shown = [
                ("max_agents", "Agents at once"),
                ("calm", "Calm mode"),
                ("orchestrator_model", "Orchestrator model"),
                ("orchestrator_effort", "Orchestrator effort"),
                ("merge_method", "Merge method"),
                ("profile_updates", "Profile updates"),
            ];
            let list = shown
                .iter()
                .filter_map(|(key, label)| {
                    Some(json!({"title": label, "meta": pairs.get(*key)?.as_str()?}))
                })
                .collect();
            let repos = rows(data, "repositories")
                .map(|r| {
                    let mut out = row("Repo", text(&r["name"]));
                    out["meta"] = format!("{} · {}", text(&r["base"]), text(&r["delivery"])).into();
                    out
                })
                .collect();
            json!({"title": "Settings", "link":"agents", "sections": [section("", list), section("Repositories", repos)]})
        }
        "items" => json!({"title": "Queue", "link": "queue",
            "sections": [section("", rows(data, "items").map(item_row).collect())]}),
        "inbox" => json!({"title": "Waiting on you", "link": "inbox", "total":data["total"],
            "sections": [section("", rows(data, "cards").map(card_row).collect())]}),
        "item" => {
            let item = &data["item"];
            let state = text(&item["state"]);
            let body = ["error", "activity", "waiting"]
                .iter()
                .map(|k| text(&item[*k]))
                .find(|s| !s.is_empty());
            let mut sections = vec![json!({"stats": [
                {"label": "State", "value": title_case(state), "tone": tone(state)},
                {"label": "Repository", "value": item["repo"]},
                {"label": "Cost", "value": item["cost_usd"].as_f64().map_or("—".into(),|v|format!("${v:.2}"))},
            ]})];
            if let Some(body) = body {
                sections.push(json!({"title": if state == "failed" { "What went wrong" } else { "Right now" }, "text": clip(body, 500)}));
            }
            let result = report(text(&item["result"]));
            if !result.is_empty() {
                sections.push(json!({"title": "Worker report", "text": prose(result, 700)}));
            }
            if data["changes"]["files"].is_array() {
                let files = rows(&data["changes"], "files")
                    .map(|f| {
                        json!({"lead":format!("+{} −{}",f["added"],f["removed"]),
                        "title":f["file"],"added":f["added"],"removed":f["removed"]})
                    })
                    .collect();
                sections.push(section(
                    if data["changes"]["partial_files"] == true {
                        "Files changed · partial"
                    } else {
                        "Files changed"
                    },
                    files,
                ));
            }
            if data["latest_steps"].is_array() {
                let steps = rows(data, "latest_steps")
                    .map(|l| {
                        let mut out = row(text(&l["kind"]), text(&l["text"]));
                        out["meta"] = format!("{} min ago", l["minutes_ago"]).into();
                        out
                    })
                    .collect();
                sections.push(section("Latest steps", steps));
            }
            for key in ["changes", "latest_steps"] {
                if let Some(error) = data[key]["error"].as_str() {
                    sections.push(json!({"text":error}));
                }
            }
            json!({"title": format!("#{} {}", item["id"], text(&item["title"])),
                "link": format!("item/{}", item["id"]), "sections": sections})
        }
        "chat" => {
            let list = rows(data, "messages")
                .filter(|m| matches!(text(&m["role"]), "orchestrator" | "operator"))
                .take(5)
                .map(|m| {
                    let said = text(&m["text"]);
                    if m["role"] == "orchestrator" {
                        row("Orch", &prose(said, 260))
                    } else {
                        row("You", &clip(said, 260))
                    }
                })
                .collect();
            json!({"title": "Chat", "link": "chat", "sections": [section("", list)]})
        }
        "profile" | "vision" | "preferences" => {
            let body = text(&data["text"]);
            let empty =
                if tool == "vision" { "No Vision written yet." } else { "Nothing written yet." };
            json!({"title": match tool { "vision" => "Vision", "profile" => "Profile", _ => "Inbox preferences" },
                "link": "profile",
                "sections": [{"text": if body.trim().is_empty() { empty.into() } else { clip(body, 1200) }}]})
        }
        _ => return None,
    })
}

/// Up to three things worth asking next, from what is true right now.
pub fn chips(brief: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let waiting = rows(brief, "waiting_on_captain").count();
    if waiting > 0 {
        out.push("What’s waiting on me?".to_owned());
    }
    if let Some(failed) = rows(brief, "recently_finished").find(|i| i["state"] == "failed") {
        out.push(format!("Why did item {} fail?", failed["item"]));
    }
    if brief["orchestrator_last_message"].is_object() {
        out.push("What did the orchestrator say?".to_owned());
    }
    if brief["counts"]["running"].as_u64().unwrap_or(0) > 0 {
        out.push("What are the agents doing?".to_owned());
    }
    out.push("How much usage is left?".to_owned());
    out.truncate(3);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Parts {
        Parts {
            status: json!({"items":{"running":1,"queued":1,"failed":1,"blocked":0},"calm":false,"max_agents":3}),
            cards: json!({"cards":[{"id":2,"kind":"direction","repo":"web","title":"Sign out after 8 hours?",
                "blocks":[5],"suggest":"After 30 quiet minutes","item_id":5,"canvas":["x".repeat(9000)]}]}),
            agents: json!({"agents":[{"kind":"orchestrator","model":"opus","effort":"high","state":"idle","cost_usd":0.338},
                {"kind":"worker","item_id":3,"title":"Passkey sign-in","repo":"web","state":"running",
                 "activity":"Bash: npm test","model":"sonnet","effort":"high","elapsed_secs":95,"quiet_secs":20,"cost_usd":0.2044}]}),
            items: json!({"items":[
                {"id":1,"repo":"api","state":"succeeded","title":"Audit log export","cost_usd":0.2,"finished_at":now()-600,
                 "result":"Recorded 6e9d on `aeon/1`.\n\n### Worker report\n\nAdded the export.","brief":"b".repeat(5000)},
                {"id":2,"repo":"web","state":"failed","title":"Icons","cost_usd":0.23,"finished_at":now()-300,"error":"the build failed"},
                {"id":3,"repo":"web","state":"running","title":"Passkey sign-in","cost_usd":0.2,"activity":"Bash: npm test"},
                {"id":5,"repo":"web","state":"queued","title":"Banner","waiting":"waiting for #3","depends_on":[3]}]}),
            chat: json!({"messages":[{"id":5,"role":"event","text":"#8 blocked"},
                {"id":6,"role":"orchestrator","at":now()-120,"text":"Noted. #2 failed."}]}),
            directives: json!({"directives":[{"id":1,"text":"Ask first"}]}),
            last_talked: Some(now() - 3600),
        }
    }

    #[test]
    fn what_is_around_is_short_and_reads_the_same_a_minute_later() {
        let vision = json!({"version": 3, "text": "Ferries first. ".repeat(80)});
        let repos = vec![("harbor".to_owned(), Some(vision)), ("tides".to_owned(), None)];
        let items = json!({"items": [
            {"id": 7, "repo": "harbor", "state": "running", "title": "Berth map", "activity": "cargo test", "started_at": 1},
            {"id": 6, "repo": "tides", "state": "succeeded", "title": "Old table"},
        ]});
        let mut chat: Vec<_> = (1..=9)
            .map(|id| json!({"id": id, "role": "operator", "text": format!("Note {id}"), "at": id}))
            .collect();
        chat.push(json!({"id": 10, "role": "event", "text": "item 7 started", "at": 10}));
        chat.push(
            json!({"id": 11, "role": "event", "text": "From Talk. Plan the berth map.", "at": 11}),
        );
        chat.push(json!({"id": 12, "role": "orchestrator", "text": "Queued.", "at": 12}));
        let view = around(repos, &items, &json!({"messages": chat}));
        assert_eq!(view["repositories"][1], json!({"name": "tides"}));
        let start = view["repositories"][0]["vision_starts"].as_str().unwrap();
        assert!(start.starts_with("Ferries first.") && start.chars().count() < 560);
        assert_eq!(
            view["open_work"],
            json!([{"item": 7, "repo": "harbor", "state": "running", "title": "Berth map"}])
        );
        let said: Vec<_> = view["latest_chat"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (&m["id"], &m["from"]))
            .collect();
        assert_eq!(said.len(), 6);
        assert_eq!(
            said[3..],
            [
                (&json!(9), &json!("captain")),
                (&json!(11), &json!("captain")),
                (&json!(12), &json!("orchestrator"))
            ]
        );
        assert!(!view.to_string().contains("\"at\""));
        assert_eq!(around(Vec::new(), &Value::Null, &Value::Null), json!({}));
    }

    #[test]
    fn one_brief_answers_catch_up_cost_and_who_is_waiting_without_the_bulk() {
        let brief = brief(sample());
        assert_eq!(
            brief["waiting_on_captain"][0],
            json!({"card":2,"kind":"direction","repo":"web",
            "title":"Sign out after 8 hours?","blocks_items":[5],"suggest":"After 30 quiet minutes","item":5})
        );
        assert_eq!(brief["open_work"][1]["waiting"], "waiting for #3");
        // Newest first, with the worker's own words and no harness line.
        assert_eq!(brief["recently_finished"][0]["item"], 2);
        assert_eq!(brief["recently_finished"][1]["report"], "Added the export.");
        assert_eq!(
            brief["reported_usd"],
            json!({"open_and_last_50_finished":0.63,"orchestrator_since_start":0.34})
        );
        assert_eq!(brief["orchestrator_last_message"]["minutes_ago"], 2);
        assert_eq!(brief["captain_last_talked_minutes_ago"], 60);
        assert!(brief.get("usage").is_none());
        assert!(brief.to_string().len() < 1600, "{}", brief.to_string().len());
    }

    #[test]
    fn the_screen_draws_only_what_the_model_read() {
        let brief = brief(sample());
        let view = view("brief", &brief).unwrap();
        assert_eq!(
            view["sections"][0]["stats"][0],
            json!({"label":"Waiting on you","value":1,"tone":"warn"})
        );
        let waiting = &view["sections"][1]["rows"][0];
        assert_eq!(waiting["card"], 2);
        assert_eq!(waiting["detail"], "Holds up #5 · Suggests After 30 quiet minutes");
        assert_eq!(view["sections"][3]["rows"][0]["ask"], "Why did item 2 fail?");
        assert_eq!(view["sections"][5]["title"], "Reported cost");
        assert_eq!(
            chips(&brief),
            ["What’s waiting on me?", "Why did item 2 fail?", "What did the orchestrator say?"]
        );
        let working = agents(&sample().agents);
        assert_eq!(
            working["agents"][1],
            json!({"who":"item 3","title":"Passkey sign-in","repo":"web",
            "state":"running","activity":"Bash: npm test","model":"sonnet high","minutes":2,"cost_usd":0.2})
        );
        let shown = super::view("agents", &working).unwrap();
        assert_eq!(shown["sections"][0]["rows"][1]["meta"], "sonnet high · 2 min · $0.20");
        assert!(super::view("recall", &json!([])).is_some());
    }

    #[test]
    fn an_item_names_its_changed_files_and_latest_steps() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more\ndiff --git a/docs/b.md b/docs/b.md\nnew file mode 100644\n--- /dev/null\n+++ b/docs/b.md\n@@ -0,0 +1 @@\n+text\n";
        let changed = changes(Some(json!({"diff":diff,"truncated":false})));
        assert_eq!(
            changed["files"],
            json!([{"file":"src/a.rs","added":2,"removed":1},{"file":"docs/b.md","added":1,"removed":0}])
        );
        assert_eq!(changed["partial_diff"], false);
        // A clipped excerpt still lists every file. Only a list with gaps is partial.
        let heading = |diff: &str, truncated: bool| {
            let changes = changes(Some(json!({"diff":diff,"truncated":truncated})));
            assert_eq!(changes["partial_diff"], true);
            let item = json!({"item":{"id":3,"state":"succeeded"},"changes":changes});
            view("item", &item).unwrap()["sections"][1]["title"].clone()
        };
        let long = format!("{diff}{}", "+more\n".repeat(900));
        assert_eq!(heading(&long, false), "Files changed");
        assert_eq!(heading(&long, true), "Files changed · partial");
        assert_eq!(heading(&diff.repeat(21), false), "Files changed · partial");
        assert!(changes(Some(json!({"diff":""})))["error"].is_string());
        assert!(changes(None)["error"].is_string());
        let log =
            steps(Some(json!({"log":[{"kind":"tool","text":"Bash: npm test","at":now()-120}]})));
        assert_eq!(log, json!([{"kind":"tool","minutes_ago":2,"text":"Bash: npm test"}]));
        let shown = view(
            "item",
            &json!({"item":{"id":3,"title":"Passkeys","state":"running","repo":"web","cost_usd":0.2,
            "activity":"Bash: npm test"},"changes":changed,"latest_steps":log}),
        )
        .unwrap();
        assert_eq!(
            shown["sections"][2]["rows"][0],
            json!({"lead":"+2 −1","title":"src/a.rs","added":2,"removed":1})
        );
        assert_eq!(shown["sections"][3]["rows"][0]["meta"], "2 min ago");
    }

    #[test]
    fn sources_keep_versions_and_images_out_of_the_model_text() {
        let image = json!({"shelves":[{"item_id":8,"assets":[{"path":"sample.png",
            "kind":"image","src":"8/sample.png?v=22","caption":"The route"}]}]});
        let data = assets(&image, Some(8));
        let snapshot = source(&json!({"tool":"assets","id":8}), &data, "Files");
        assert_eq!(snapshot["sections"][0]["rows"][0]["image"]["src"], "8/sample.png?v=22");
        let model = crate::reads::observation(data);
        assert!(model.contains("The route") && !model.contains("?v="));
        let vision = source(
            &json!({"tool":"vision","repo":"garden"}),
            &json!({"version":3,"text":"Grow herbs."}),
            "Approved",
        );
        assert_eq!(vision["revision"], 3);
        assert_eq!(vision["id"], "garden");
        let provider = usage(&json!({"providers":[{"provider":"claude","windows":[
            {"label":"weekly","used":0.0},{"label":"missing"}
        ]}]}));
        let bars = meters(&provider["providers"]);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0]["used"], 0.0);
    }

    #[test]
    fn reports_lose_their_markdown_and_keep_their_words() {
        for (written, shown) in [
            (
                "> **I recommend 30 quiet minutes.** It helps.",
                "I recommend 30 quiet minutes. It helps.",
            ),
            (
                "Added `GET /audit/**/*.csv` and *one* test.",
                "Added GET /audit/**/*.csv and one test.",
            ),
            (
                "## Result\n\n- **Fast**: `a_b`\n  * [PR #4](https://x.test/pull/4)",
                "Result\n\n• Fast: a_b\n  • PR #4",
            ),
            (
                "| Build | Time |\n| --- | ---: |\n| old | **41 s** |\n\n---\nDone",
                "Build · Time\nold · 41 s\n\nDone",
            ),
            ("```sh\n# **kept**\n```", "# **kept**"),
            ("![After](8/after.png) **`x`**", "After x"),
            // Not Markdown: every character counts.
            (
                "2 ** 3, src/**/*.rs, *.rs and *.js, a[0](b), #4, __init__",
                "2 ** 3, src/**/*.rs, *.rs and *.js, a[0](b), #4, __init__",
            ),
            ("A lone ` or ** stays", "A lone ` or ** stays"),
            ("Ran `npm te… [truncated]", "Ran npm te… [truncated]"),
            ("Say **no… [truncated]", "Say no… [truncated]"),
        ] {
            assert_eq!(prose(written, 500), shown);
        }
        // Only the start of a long text is read, whatever it holds.
        for mark in ["[", "[a](", "**a", "`", "> ", "* ", "é"] {
            assert!(prose(&mark.repeat(1_000_000), 100).chars().count() <= 113, "{mark}");
        }
    }

    #[test]
    fn only_descriptions_lose_marks_and_never_what_is_approved() {
        let exact = "> **Keep** `x`";
        let card = json!({"id":2,"kind":"vision","item_id":5,"title":exact,"question":exact,
            "options":[{"label":exact,"detail":exact}],"suggest":exact});
        let canvas = json!([{"kind":"text","text":exact},{"kind":"quote","text":exact},
            {"kind":"measure","label":exact,"after":1,"quote":exact}]);
        let parts = evidence(&card, &canvas);
        assert_eq!(parts[0]["text"], "Keep x");
        assert_eq!((&parts[1]["text"], &parts[2]["text"]), (&json!(exact), &json!(exact)));
        let inbox = crate::inbox::view(&card, &canvas);
        for key in ["title", "question", "options", "suggest"] {
            assert_eq!(inbox[key], card[key]);
        }
        let shown = view(
            "card",
            &json!({"card":card,"change":exact,"messages":[
            {"role":"agent","text":exact},{"role":"operator","text":exact}]}),
        )
        .unwrap();
        let texts: Vec<_> = rows(&shown, "sections").map(|p| text(&p["text"])).collect();
        assert_eq!(texts, [exact, exact, "Keep x", exact]);
        for tool in ["profile", "vision", "preferences"] {
            let shown = view(tool, &json!({"text":exact})).unwrap();
            assert_eq!(shown["sections"][0]["text"], exact);
        }
        for tool in ["memory", "directives"] {
            let shown = view(tool, &json!({tool:[{"id":1,"text":exact}]})).unwrap();
            assert_eq!(shown["sections"][0]["rows"][0]["title"], exact);
        }
    }

    #[test]
    fn notes_files_and_settings_keep_their_numbers_and_names() {
        let memory =
            notes(&json!({"memories":[{"id":3,"text":"Node 22","created_at":1}]}), "memories");
        assert_eq!(memory, json!({"total":1,"memories":[{"id":3,"text":"Node 22"}]}));
        let shelves = json!({"shelves":[{"item_id":2,"repo":"web","title":"Icons","assets":[
            {"path":"after.webp","kind":"image","title":null,"size":9}]},{"item_id":5,"assets":[]}]});
        let files = assets(&shelves, Some(2));
        assert_eq!(
            files["shelves"],
            json!([{"item":2,"repo":"web","title":"Icons","count":1,
            "files":[{"name":"after.webp","kind":"image"}]}])
        );
        assert_eq!(assets(&shelves, None)["shelves"].as_array().unwrap().len(), 2);
        let set = settings(
            &json!({"settings":[{"key":"max_agents","value":"3"},{"key":"allow_origin","value":""}],
            "orchestrator":{"busy":false,"turns":2,"max_turns":40}}),
            &json!({"repos":[{"name":"api","base":"main","delivery":"local","path":"/x"}]}),
        );
        assert_eq!(set["settings"], json!({"max_agents":"3"}));
        assert_eq!(set["repositories"], json!([{"name":"api","base":"main","delivery":"local"}]));
    }
}
