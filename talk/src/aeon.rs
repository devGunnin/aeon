//! The only connection to Aeon is a loopback client of the frontend API.
//! Paths and answer types are built here, never supplied by the model.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

use crate::{memory::Memory, reads, show};

pub struct Aeon {
    base: Url,
    client: Client,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
pub enum Tool {
    Status,
    Brief,
    Agents,
    Usage,
    Memory,
    Directives,
    Assets { id: Option<u64> },
    Settings,
    Items { offset: Option<usize>, all: Option<bool> },
    Item { id: u64, changes: Option<bool>, log: Option<bool> },
    Inbox { offset: Option<usize> },
    Card { id: u64, evidence: Option<bool>, aloud: Option<bool>, summary: Option<bool> },
    Profile { repo: Option<String> },
    Preferences,
    Vision { repo: String },
    Chat { after: Option<u64> },
    Recall { query: String },
    Ask { id: u64, question: String },
    Answer { id: u64, revision: Option<u64>, label: Option<String>, turn: Option<i64> },
    EditProfile { repo: Option<String>, old: String, new: String },
    EditVision { repo: String, old: String, new: String, rationale: String, tradeoffs: String },
    Send { turns: Vec<i64>, agreed: String },
    Directive { text: Option<String>, clear: Option<u64> },
    Forget { id: u64 },
    Setting { key: String, value: String },
}

pub enum Outcome {
    Read(String, Value),
    Immediate(Change),
    Review(Review),
    Tap(String, String),
    Unavailable(String, String),
}

pub struct Review {
    pub text: String,
    pub change: Change,
}

// No serialization or deserialization. Only Aeon::prepare builds these requests.
pub enum Change {
    Handoff(Value),
    Ask(u64, String),
    Answer(u64, Value),
    Document(u64, Value),
    MergeCard(Box<crate::merge::Decision>),
    Profile(Option<String>, Value),
    Vision(String, Value),
    Directive(String),
    ClearDirective(u64),
    Forget(u64),
    Setting(Value),
}

impl Aeon {
    pub fn new(port: u16) -> Result<Self> {
        Ok(Self {
            base: format!("http://127.0.0.1:{port}/api/").parse()?,
            client: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(8))
                .build()?,
        })
    }

    fn url(&self, path: &str) -> Url {
        self.base.join(path).expect("static Aeon route")
    }

    fn profile(&self, repo: &Option<String>) -> Url {
        let mut url = self.url("profile/document");
        if let Some(repo) = repo {
            url.query_pairs_mut().append_pair("repo", repo);
        }
        url
    }

    fn vision(&self, repo: &str) -> Result<Url> {
        ensure!(!matches!(repo, "" | "." | ".."), "Choose a repository from Profile.");
        let mut url = self.url("vision");
        url.path_segments_mut().unwrap().push(repo);
        Ok(url)
    }

    async fn request(&self, method: Method, url: Url, body: Option<Value>) -> Result<Value> {
        let mut req = self.client.request(method, url);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let response =
            req.send().await.context("Cannot reach Aeon. Check aeon serve and its port")?;
        let status = response.status();
        let data: Value = response.json().await.context("Check the Aeon port and version")?;
        if !status.is_success() {
            bail!("{}", data["error"].as_str().unwrap_or("Check that Aeon supports this action."));
        }
        Ok(data)
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.request(Method::GET, self.url(path), None).await
    }

    pub(crate) async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::POST, self.url(path), Some(body)).await
    }

    /// The words of one numbered note, read at the moment it is about to change.
    async fn note(&self, path: &str, key: &str, id: u64) -> Result<String> {
        let list = self.get(path).await?;
        list[key]
            .as_array()
            .into_iter()
            .flatten()
            .find(|n| n["id"] == id)
            .and_then(|n| n["text"].as_str())
            .map(str::to_owned)
            .with_context(|| format!("There is no number {id}. Read the list again."))
    }

    // The paired browser can read only a listed image. Neither the model
    // nor the browser supplies the host, route or content type.
    pub async fn preview(
        &self,
        item: Option<u64>,
        path: &str,
        version: Option<&str>,
    ) -> Result<(&'static str, axum::body::Bytes)> {
        let route = item.map_or_else(|| "assets".into(), |id| format!("assets?item={id}"));
        let data = self.get(&route).await?;
        let file = data["shelves"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["item_id"] == json!(item))
            .flat_map(|s| s["assets"].as_array().into_iter().flatten())
            .find(|f| f["path"] == path && f["kind"] == "image")
            .context("No image preview")?;
        let src = file["src"].as_str().context("Image not ready")?;
        ensure!(version.is_none_or(|v| v == src), "Image changed");
        let base = Url::parse(data["origin"].as_str().context("No asset origin")?)?;
        let url = base.join(src)?;
        ensure!(
            base.scheme() == "http"
                && base.host_str() == Some("127.0.0.1")
                && url.origin() == base.origin(),
            "No local preview"
        );
        let image = self.client.get(url).send().await?.error_for_status()?;
        let mime = match image.headers().get("content-type").and_then(|v| v.to_str().ok()) {
            Some("image/png") => "image/png",
            Some("image/jpeg") => "image/jpeg",
            Some("image/webp") => "image/webp",
            Some("image/gif") => "image/gif",
            Some("image/avif") => "image/avif",
            _ => bail!("Open this file in Aeon"),
        };
        ensure!(
            image.content_length().is_some_and(|n| n <= 8 * 1024 * 1024),
            "Open the full image in Aeon"
        );
        ensure!(
            image.headers().get("cache-control").is_none_or(|v| v != "no-cache"),
            "Image changed"
        );
        Ok((mime, image.bytes().await?))
    }

    pub async fn brief(&self, last_talked: Option<i64>) -> Result<Value> {
        let (status, cards, agents, items, chat, directives) = tokio::join!(
            self.get("status"),
            self.get("cards"),
            self.get("agents"),
            self.get("items?recent=50"),
            self.get("chat?limit=30"),
            self.get("directives"),
        );
        Ok(show::brief(show::Parts {
            status: status?,
            cards: cards?,
            agents: agents?,
            items: items?,
            chat: chat?,
            directives: directives?,
            last_talked,
        }))
    }

    pub async fn prepare(&self, tool: Tool, memory: &Memory, dialogue: i64) -> Result<Outcome> {
        use Outcome::{Immediate, Read, Tap};
        use Tool::*;
        let words = |id| memory.words(dialogue, id);
        Ok(match tool {
            Status => {
                let mut status = self.get("status").await?;
                if let Some(text) = status["text"].as_str() {
                    // Only the leading #number is an item. Titles may contain PRs.
                    status["text"] = text
                        .replace("\n#", "\nitem ")
                        .replace(
                            "waiting for the operator: card c",
                            "waiting for the operator: card ",
                        )
                        .into();
                }
                Read(short(&status["text"]), status)
            }
            Brief => {
                let brief = self.brief(memory.last_talked(dialogue)?).await?;
                Read("Overview".into(), brief)
            }
            Agents => {
                let data = show::agents(&self.get("agents").await?);
                Read(format!("{} agents", data["agents"].as_array().map_or(0, Vec::len)), data)
            }
            Usage => Read("Subscription limits".into(), show::usage(&self.get("usage").await?)),
            Memory => {
                let data = show::notes(&self.get("memory").await?, "memories");
                Read(
                    format!("{} memories", data["total"]),
                    json!({"total":data["total"],"memory":data["memories"]}),
                )
            }
            Directives => {
                let data = show::notes(&self.get("directives").await?, "directives");
                Read(format!("{} directives", data["total"]), data)
            }
            Assets { id } => {
                let path = id.map_or_else(|| "assets".to_owned(), |id| format!("assets?item={id}"));
                let data = show::assets(&self.get(&path).await?, id);
                Read("Files from the work".into(), data)
            }
            Settings => {
                let (settings, repos) = tokio::try_join!(self.get("settings"), self.get("repos"))?;
                Read("Settings".into(), show::settings(&settings, &repos))
            }
            Items { offset, all: Some(true) } => {
                let (_, data) = reads::list(
                    "items",
                    self.get("items?all=true").await?,
                    offset.unwrap_or_default(),
                )?;
                Read(format!("{} items, finished ones included", data["total"]), data)
            }
            Items { offset, .. } | Inbox { offset } => {
                let list = if matches!(tool, Inbox { .. }) { "cards" } else { "items" };
                let (receipt, data) =
                    reads::list(list, self.get(list).await?, offset.unwrap_or_default())?;
                Read(receipt, data)
            }
            Item { id, changes, log } => {
                let mut data = self.get(&format!("items/{id}")).await?;
                if changes == Some(true) {
                    data["changes"] =
                        show::changes(self.get(&format!("items/{id}/diff")).await.ok());
                }
                if log == Some(true) {
                    data["latest_steps"] =
                        show::steps(self.get(&format!("items/{id}/log?limit=12")).await.ok());
                }
                Read(short(&data["item"]["title"]), data)
            }
            Card { id, evidence, .. } => {
                let mut data = self.get(&format!("cards/{id}")).await?;
                if matches!(data["card"]["kind"].as_str(), Some("profile" | "vision")) {
                    data["change"] =
                        self.get(&format!("cards/{id}/evidence")).await?["diff"].take();
                } else if evidence == Some(true) && data["card"]["kind"] == "merge" {
                    let pinned = self.get(&format!("cards/{id}/evidence")).await.ok();
                    data["evidence"] = reads::evidence(&data["card"], pinned);
                }
                // Keep the decision and latest discussion ahead of large canvas
                // data when the observation has to be clipped for the model.
                if let Some(card) = data["card"].as_object_mut() {
                    let canvas = card.remove("canvas").unwrap_or_default();
                    data["visuals"] = canvas;
                }
                if let Some(messages) = data["messages"].as_array_mut() {
                    messages.reverse();
                }
                Read(short(&data["card"]["question"]), data)
            }
            Chat { after } => {
                let path = after.map_or_else(
                    || "chat?limit=30".into(),
                    |id| format!("chat?after={id}&limit=30"),
                );
                let mut data = self.get(&path).await?;
                if after.is_none()
                    && data["messages"].as_array().is_some_and(|rows| {
                        rows.len() == 30 && !rows.iter().any(|m| m["role"] == "orchestrator")
                    })
                    && let Ok(more) = self.get("chat?limit=100").await
                {
                    data = more;
                }
                let (receipt, data) = reads::chat(data, after.is_none())?;
                Read(receipt, data)
            }
            Preferences => Read("Inbox preferences".into(), self.get("profile/cards").await?),
            Profile { repo } => {
                let index = self.get("profile").await?;
                let document = self.request(Method::GET, self.profile(&repo), None).await?;
                Read(
                    "Working preferences".into(),
                    json!({"repos":index["repos"], "mode": index["mode"], "text":document["text"]}),
                )
            }
            Vision { repo } => {
                let mut data = self.request(Method::GET, self.vision(&repo)?, None).await?;
                data.as_object_mut().context("Missing Vision")?.remove("history");
                Read(format!("Approved version {}", data["version"]), data)
            }
            Recall { query } => {
                let matches = memory.recall(dialogue, &query)?;
                Read(format!("{} matches for {query}", matches.len()), json!(matches))
            }
            Ask { id, question } => Immediate(Change::Ask(id, question)),
            Answer { id, revision, label, turn } => {
                let data = self.get(&format!("cards/{id}")).await?;
                let card = &data["card"];
                if revision.is_some_and(|rev| card["revision"] != rev) {
                    let current = match reads::options(card) {
                        Some(options) => format!("{options} Please choose again."),
                        None => format!("Check card {id} in Inbox."),
                    };
                    return Ok(Outcome::Unavailable(
                        format!("The card changed. Nothing recorded. {current}"),
                        format!("inbox/{id}"),
                    ));
                }
                let change = match card["kind"].as_str() {
                    Some("merge") if card.get("state").is_some() => {
                        let reason = card["withheld"]
                            .as_str()
                            .or_else(|| card["stale"].as_str())
                            .unwrap_or("")
                            .to_owned();
                        let result = crate::merge::Decision::prepare(
                            self,
                            data,
                            id,
                            label,
                            turn.map(words).transpose()?,
                        )
                        .await;
                        return Ok(result.unwrap_or_else(|_| Outcome::Unavailable(
                            format!("I couldn’t verify that choice on card {id}. {reason} Nothing recorded. Ask me to read card {id} for the current choices."),
                            format!("inbox/{id}"),
                        )));
                    }
                    // Older or incomplete card API. Never prepare a voice decision.
                    Some("merge") => {
                        return Ok(Tap(
                            format!(
                                "Card {id} is a merge for {}, item {}, into {}. Open Inbox and tap your choice.",
                                short(&card["repo"]),
                                card["item_id"],
                                short(&card["lands"]["into"])
                            ),
                            format!("inbox/{id}"),
                        ));
                    }
                    Some("profile") if !card["grants"].is_null() => {
                        return Ok(Tap(
                            "Standing merge permission needs your tap in Inbox.".into(),
                            format!("inbox/{id}"),
                        ));
                    }
                    Some("vision") => Some(self.get(&format!("cards/{id}/vision")).await?),
                    Some("profile") => Some(self.get(&format!("cards/{id}/evidence")).await?),
                    _ => None,
                };
                answer(card, id, label, turn.map(words).transpose()?, change)?
            }
            Send { turns, agreed } => {
                let excerpts = turns.into_iter().map(words).collect::<Result<Vec<_>>>()?;
                ensure!(
                    !excerpts.is_empty(),
                    "Choose the Captain's original request by turn number."
                );
                Immediate(Change::Handoff(json!({"words": excerpts, "agreed": agreed})))
            }
            EditProfile { repo, old, new } => {
                let base = self.request(Method::GET, self.profile(&repo), None).await?;
                let base = base["text"].as_str().context("Missing profile")?;
                let (text, delta) = edit(base, &old, &new)?;
                if repo.is_some() && touches_authority(base, &text) {
                    return Ok(Tap(
                        "This edit could change standing merge permission. Review it in Profile by tap.".into(),
                        "profile".into()
                    ));
                }
                let scope = repo.as_deref().unwrap_or("global");
                review(
                    format!("Change the {scope} profile. {delta}"),
                    Change::Profile(repo, json!({"base":base,"text":text})),
                )
            }
            EditVision { repo, old, new, rationale, tradeoffs } => {
                let doc = self.request(Method::GET, self.vision(&repo)?, None).await?;
                let (text, delta) =
                    edit(doc["text"].as_str().context("Missing Vision")?, &old, &new)?;
                let body = json!({"text":text, "path":doc["path"],"base":doc["version"], "rationale":rationale, "tradeoffs":tradeoffs});
                review(
                    format!(
                        "Change {repo} Vision, version {}. {delta} Reason. {rationale} Tradeoffs. {tradeoffs}",
                        doc["version"]
                    ),
                    Change::Vision(repo, body),
                )
            }
            Directive { text: Some(text), clear: None } => {
                let text = text.trim().to_owned();
                ensure!(
                    !text.is_empty() && text.chars().count() <= 600,
                    "Give the directive in a sentence or two."
                );
                review(
                    format!("Set a directive that holds until you clear it. {text}"),
                    Change::Directive(text),
                )
            }
            Directive { text: None, clear: Some(id) } => {
                let text = self.note("directives", "directives", id).await?;
                review(format!("Clear directive {id}. {text}"), Change::ClearDirective(id))
            }
            Directive { .. } => bail!("Give the directive's words, or the number of one to clear."),
            Forget { id } => {
                let text = self.note("memory", "memories", id).await?;
                review(format!("Forget memory {id}. {text}"), Change::Forget(id))
            }
            Setting { key, value } => {
                let allowed = match key.as_str() {
                    "max_agents" => value.parse::<u8>().is_ok_and(|n| (1..=16).contains(&n)),
                    "calm" => matches!(value.as_str(), "on" | "off"),
                    _ => {
                        return Ok(Tap(
                            "That setting changes on the Agents page in Aeon, or ask the orchestrator.".into(),
                            "agents".into(),
                        ));
                    }
                };
                ensure!(
                    allowed,
                    "Use a number from 1 to 16 for max_agents, or on or off for calm."
                );
                let settings = self.get("settings").await?;
                let old = settings["settings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|s| s["key"] == key.as_str())
                    .and_then(|s| s["value"].as_str())
                    .context("Aeon does not list that setting")?;
                ensure!(old != value, "It is already {value}.");
                let name = if key == "calm" { "calm mode" } else { "the number of agents at once" };
                review(
                    format!("Change {name} from {old} to {value}."),
                    Change::Setting(json!({"set":{key.as_str():value},"base":{key.as_str():old}})),
                )
            }
        })
    }

    pub async fn apply(&self, change: Change) -> Result<(String, Option<u64>)> {
        let receipt = match change {
            Change::Handoff(body) => {
                let sent = self.post("talk/handoff", body).await?;
                let id =
                    sent["message"]["id"].as_u64().context("Aeon did not confirm the message")?;
                return Ok((format!("Queued for the orchestrator as message {id}."), Some(id)));
            }
            Change::Ask(id, text) => {
                self.post(
                    &format!("cards/{id}/messages"),
                    json!({"text":format!("Question via Talk: {text}")}),
                )
                .await?;
                Ok(format!("Asked the agent on card {id}."))
            }
            Change::MergeCard(decision) => decision.apply(self).await,
            Change::Answer(id, answer) | Change::Document(id, answer) => {
                self.post(&format!("cards/{id}/resolve"), answer).await?;
                Ok(format!("Answered card {id}."))
            }
            Change::Profile(repo, body) => {
                self.request(Method::PUT, self.profile(&repo), Some(body)).await?;
                Ok("Updated the profile.".into())
            }
            Change::Vision(repo, body) => {
                let created =
                    self.request(Method::POST, self.vision(&repo)?, Some(body.clone())).await?;
                let card = &created["card"];
                let id = card["id"].as_u64().context("Check the new Vision card in Inbox")?;
                let result = async {
                    let draft = self.get(&format!("cards/{id}/vision")).await?;
                    for field in ["path","base","text","rationale","tradeoffs"] {
                        ensure!(draft[field] == body[field], "Aeon changed the draft.");
                    }
                    ensure!(draft["repo"]==repo && card["kind"]=="vision", "The repository changed.");
                    let choice = json!({"vision":{"repo":repo,"base":draft["base"],"revision":card["revision"],"label":"Approve"}});
                    self.post(&format!("cards/{id}/resolve"),choice).await
                }.await;
                result
                    .with_context(|| format!("Check Vision card {id} in Inbox before retrying"))?;
                Ok(format!("Adopted the {repo} Vision on card {id}."))
            }
            Change::Directive(text) => {
                let made = self.post("directives", json!({"text":text})).await?;
                let id = made["directive"]["id"]
                    .as_u64()
                    .context("Aeon did not confirm the directive")?;
                Ok(format!("Directive {id} is set."))
            }
            Change::ClearDirective(id) => {
                self.request(Method::DELETE, self.url(&format!("directives/{id}")), None).await?;
                Ok(format!("Cleared directive {id}."))
            }
            Change::Forget(id) => {
                self.request(Method::DELETE, self.url(&format!("memory/{id}")), None).await?;
                Ok(format!("Forgot memory {id}."))
            }
            Change::Setting(body) => {
                self.request(Method::PUT, self.url("settings"), Some(body)).await?;
                Ok("Setting changed.".into())
            }
        }?;
        Ok((receipt, None))
    }
}

fn short(value: &Value) -> String {
    value.as_str().unwrap_or("unavailable").chars().take(140).collect()
}

fn review(text: String, change: Change) -> Outcome {
    let text = text.trim_end();
    let stop = if text.ends_with(['.', '?', '!']) { "" } else { "." };
    Outcome::Review(Review { text: format!("{text}{stop} Say approve to confirm."), change })
}

pub(crate) fn answer(
    card: &Value,
    id: u64,
    label: Option<String>,
    turn: Option<String>,
    change: Option<Value>,
) -> Result<Outcome> {
    ensure!(card["state"] == "open", "Card {id} has closed. Read it again.");
    let revision = card["revision"].as_u64().context("Read this card again")?;
    let kind = card["kind"].as_str().context("Missing card kind")?;
    let (description, body) = match (kind, label, turn) {
        ("question" | "direction", None, Some(text)) => {
            (text.clone(), json!({"said":{"revision":revision,"text":text}}))
        }
        ("question" | "direction", Some(label), None) => {
            let option = card["options"]
                .as_array()
                .context("No options")?
                .iter()
                .find(|o| {
                    o["label"] == label && matches!(o["effect"].as_str(), Some("answer" | "defer"))
                })
                .context("Choose one of the current options")?;
            (
                match option["detail"].as_str().filter(|d| !d.trim().is_empty()) {
                    Some(detail) => format!("{label}, {detail}"),
                    None => label.clone(),
                },
                json!({"choice":{"label":label,"revision":revision}}),
            )
        }
        ("profile" | "vision", Some(label), None)
            if matches!(label.as_str(), "Approve" | "Reject") && card["grants"].is_null() =>
        {
            let change = change.context("Read this proposal in Inbox")?;
            let body = if kind == "vision" {
                json!({"vision":{"label":label,"revision":revision,"repo":change["repo"],"base":change["base"]}})
            } else {
                json!({"choice":{"label":label,"revision":revision}})
            };
            let diff = change["diff"].as_str().context("Reopen this proposal in Inbox")?;
            let mut lines = Vec::new();
            for line in diff.lines().skip(3) {
                match line.as_bytes().first() {
                    Some(b'-') => lines.push(format!("Remove. {}", &line[1..])),
                    Some(b'+') => lines.push(format!("Add. {}", &line[1..])),
                    Some(b'@') => lines.push("Further down.".into()),
                    Some(b'\\') => lines.push("That line ends without a newline.".into()),
                    _ => lines.push(line.into()),
                }
            }
            ensure!(!lines.is_empty(), "Reopen this proposal in Inbox");
            (format!("{label} this {kind} proposal. {}", lines.join("\n")), body)
        }
        _ => bail!("Choose an option or an original answer for an ordinary card."),
    };
    Ok(review(
        format!(
            "Close card {id}. {} Your answer is {description}",
            card["question"].as_str().unwrap_or("")
        ),
        if matches!(kind, "question" | "direction") {
            Change::Answer(id, body)
        } else {
            Change::Document(id, body)
        },
    ))
}

// Keep a standing grant and everything below it byte-for-byte. Also keep
// fences and comments above it, since removing one could unhide a grant.
fn touches_authority(base: &str, text: &str) -> bool {
    fn protected(text: &str) -> Option<(&str, Vec<&str>)> {
        let at = text.to_ascii_lowercase().find("standing merge authority")?;
        let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
        let markup = text[..start]
            .lines()
            .filter(|line| {
                line.trim_start().starts_with("```")
                    || line.trim_start().starts_with("~~~")
                    || line.contains("<!--")
                    || line.contains("-->")
            })
            .collect();
        Some((&text[start..], markup))
    }
    protected(base) != protected(text)
}

// Operate on complete lines so the spoken delta includes the entire affected rule.
fn edit(base: &str, old: &str, new: &str) -> Result<(String, String)> {
    if old.is_empty() {
        ensure!(!new.trim().is_empty(), "Give the wording to append.");
        let separator = if base.is_empty() || base.ends_with('\n') { "" } else { "\n" };
        return Ok((format!("{base}{separator}{new}"), format!("Append. {new}")));
    }
    let mut starts = base.match_indices(old).filter_map(|(i, _)| {
        let end = i + old.len();
        ((i == 0 || base[..i].ends_with('\n'))
            && (end == base.len() || base[end..].starts_with('\n')))
        .then_some(i)
    });
    let at =
        starts.next().context("Read the document again and name the exact lines to replace.")?;
    ensure!(starts.next().is_none() && old != new, "Choose a unique passage and its replacement.");
    let mut text = base.to_string();
    let mut end = at + old.len();
    let delta = if new.is_empty() {
        if end < base.len() {
            end += 1;
        }
        format!("Remove. {old}")
    } else {
        format!("Replace. {old}\nWith. {new}")
    };
    text.replace_range(at..end, new);
    Ok((text, delta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_answer_quotes_an_option_or_an_original_turn_with_revision() {
        let mut card = json!({"kind":"direction","revision":9,"state":"open",
            "options":[{"label":"Now","detail":"Ship the demo","effect":"answer"}]});
        let choose = |card: &Value| answer(card, 42, Some("Now".into()), None, None);
        let Outcome::Review(review) = choose(&card).unwrap() else { panic!() };
        assert!(review.text.contains("Ship the demo"));
        let Change::Answer(42, choice) = review.change else { panic!() };
        assert_eq!(choice, json!({"choice":{"revision":9,"label":"Now"}}));
        let Outcome::Review(review) =
            answer(&card, 42, None, Some("Next week".into()), None).unwrap()
        else {
            panic!()
        };
        let Change::Answer(42, free) = review.change else { panic!() };
        assert_eq!(free, json!({"said":{"revision":9,"text":"Next week"}}));
        card["options"][0]["effect"] = "merge".into();
        assert!(choose(&card).is_err());
        card["kind"] = "merge".into();
        assert!(answer(&card, 42, Some("Merge".into()), None, None).is_err());
        assert!(answer(&card, 42, None, Some("Merge".into()), None).is_err());
    }

    #[test]
    fn document_cards_read_the_change_and_only_vision_has_a_scoped_choice() {
        let mut card = json!({"kind":"vision","revision":1,"state":"open"});
        let change = json!({"diff":"--- old\n+++ new\n@@ -1 +1 @@\n-Red\n+Blue\n@@ -9 +9 @@\n-Old\n\\ No newline at end of file\n+New\n","base":4,"repo":"garden"});
        let approve =
            |card: &Value| answer(card, 3, Some("Approve".into()), None, Some(change.clone()));
        let Outcome::Review(review) = approve(&card).unwrap() else { panic!() };
        assert!(
            review.text.contains("Remove. Red\nAdd. Blue\nFurther down.\nRemove. Old\nThat line ends without a newline.\nAdd. New")
        );
        let Change::Document(3, body) = review.change else { panic!() };
        assert_eq!(
            body,
            json!({"vision":{"label":"Approve","repo":"garden","revision":1,"base":4}})
        );
        card["kind"] = "profile".into();
        assert!(approve(&card).is_ok());
        card["grants"] = "Merge without asking: yes".into();
        assert!(approve(&card).is_err());
    }

    #[test]
    fn exact_edits_and_no_activation_of_standing_authority() {
        assert_eq!(edit("a\nb\nc", "b", "B").unwrap().0, "a\nB\nc");
        assert_eq!(edit("a\nb\nc", "b", "").unwrap().0, "a\nc");
        assert_eq!(edit("a\n", "", "b").unwrap().0, "a\nb");
        assert!(edit("a\na", "a", "B").is_err());
        assert!(edit("a word", "word", "no").is_err());
        assert!(touches_authority("", "# Standing Merge Authority\nMerge without asking: yes"));
        assert!(touches_authority("## STANDING MERGE AUTHORITY", ""));
        let grant = "## Standing merge authority\nMerge without asking: yes";
        assert!(touches_authority(&format!("```\n{grant}"), grant));
        assert!(!touches_authority(&format!("Red\n{grant}"), &format!("Blue\n{grant}")));
    }
}
