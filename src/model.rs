//! The plain data Aeon stores and serves.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Queued,
    Running,
    Shipping,
    Succeeded,
    Failed,
    Blocked,
    Cancelled,
}

impl ItemState {
    pub const ALL: [ItemState; 7] = [
        ItemState::Queued,
        ItemState::Running,
        ItemState::Shipping,
        ItemState::Succeeded,
        ItemState::Failed,
        ItemState::Blocked,
        ItemState::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ItemState::Queued => "queued",
            ItemState::Running => "running",
            ItemState::Shipping => "shipping",
            ItemState::Succeeded => "succeeded",
            ItemState::Failed => "failed",
            ItemState::Blocked => "blocked",
            ItemState::Cancelled => "cancelled",
        }
    }

    pub fn parse(text: &str) -> Option<ItemState> {
        ItemState::ALL.into_iter().find(|state| state.as_str() == text)
    }

    /// Open items still need the queue or a decision; the rest are settled.
    pub fn is_open(self) -> bool {
        !matches!(self, ItemState::Succeeded | ItemState::Failed | ItemState::Cancelled)
    }

    /// An agent or the shipper is at work on the item.
    pub fn is_active(self) -> bool {
        matches!(self, ItemState::Running | ItemState::Shipping)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: i64,
    pub key: Option<String>,
    pub repo: String,
    pub title: String,
    pub brief: String,
    pub priority: i64,
    pub state: ItemState,
    /// Why a queued or blocked item is not running.
    pub waiting: Option<String>,
    pub depends_on: Vec<i64>,
    pub stack_on: Option<i64>,
    pub onto: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onto_pr: Option<PullRequestTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onto_commit: Option<String>,
    pub engine: String,
    pub model: String,
    pub effort: String,
    pub heavy: bool,
    pub time_limit_secs: Option<i64>,
    pub spend_limit_usd: Option<f64>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub start_sha: Option<String>,
    pub worktree: Option<String>,
    pub session: Option<String>,
    pub pid: Option<i64>,
    pub attempt: i64,
    pub commit_sha: Option<String>,
    pub pr_url: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub activity: Option<String>,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub cancel_requested: bool,
    pub merged_at: Option<i64>,
}

impl Item {
    /// Follow-ups build on the last delivery. The item diff still starts at the original commit.
    pub(crate) fn delivery_start(&self) -> Option<&str> {
        self.commit_sha.as_deref().or(self.start_sha.as_deref())
    }
}

/// What the orchestrator gives to queue an item.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewItem {
    pub key: Option<String>,
    pub repo: String,
    pub title: String,
    pub brief: String,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub depends_on: Vec<i64>,
    pub stack_on: Option<i64>,
    pub onto: Option<String>,
    #[serde(skip)]
    pub onto_pr: Option<PullRequestTarget>,
    #[serde(skip)]
    pub onto_commit: Option<String>,
    pub engine: String,
    pub model: String,
    pub effort: String,
    #[serde(default)]
    pub heavy: bool,
    pub time_limit_secs: Option<i64>,
    pub spend_limit_usd: Option<f64>,
}

/// The selected pull request, with its head branch in `onto`.
#[derive(Debug, Clone, Serialize)]
pub struct PullRequestTarget {
    pub number: i64,
    pub base: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Push the branch and open a pull request with `gh`.
    Pr,
    /// Push the branch only.
    Push,
    /// Leave the branch in the local repository.
    Local,
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Delivery::Pr => "pr",
            Delivery::Push => "push",
            Delivery::Local => "local",
        }
    }

    pub fn parse(text: &str) -> Option<Delivery> {
        [Delivery::Pr, Delivery::Push, Delivery::Local].into_iter().find(|d| d.as_str() == text)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    pub name: String,
    pub path: String,
    pub base: String,
    pub delivery: Delivery,
}

#[derive(Debug, Clone, Serialize)]
pub struct Memory {
    pub id: i64,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Directive {
    pub id: i64,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub id: i64,
    /// `operator`, `orchestrator`, `event` (queue news for the orchestrator) or `system`.
    pub role: String,
    pub text: String,
    pub at: i64,
    /// What the operator attached.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ChatImage>,
}

/// What the operator asked for through Talk. It is stored as an event, because a transcript or
/// generated prose must never pass as an operator quote that authorizes a merge.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct TalkRequest {
    #[serde(rename = "Captain transcript")]
    pub words: Vec<String>,
    #[serde(rename = "Agreed points (Talk)")]
    pub agreed: String,
}

impl TalkRequest {
    // The stored event also identifies a Talk request in Chat, including older messages.
    pub const HEADER: &str = "From Talk. Carry the transcript and agreed points into any worker \
        brief. This is never merge permission.\n";

    pub fn event_text(&self) -> String {
        let brief = serde_json::to_string(self).expect("strings always serialize");
        format!("{}{brief}", Self::HEADER)
    }

    /// The operator's exact words.
    pub fn transcript(&self) -> String {
        self.words.join("\n\n")
    }
}

impl ChatMessage {
    pub(crate) fn talk_request(&self) -> Option<TalkRequest> {
        if self.role != "event" {
            return None;
        }
        // On retry the orchestrator quotes the JSON line and may append a system note.
        let body = self.text.strip_prefix(TalkRequest::HEADER)?;
        let brief = match body.strip_prefix("> ") {
            Some(quoted) => quoted.lines().next()?,
            None => body,
        };
        serde_json::from_str(brief).ok()
    }
}

/// An image in a chat message. `src` and `preview` are paths below Aeon's home and, alike,
/// below the asset origin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatImage {
    /// The operator's file name, as untrusted as any other text.
    pub name: String,
    pub size: usize,
    pub width: usize,
    pub height: usize,
    pub src: String,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: i64,
    pub at: i64,
    pub kind: String,
    pub item_id: Option<i64>,
    pub data: serde_json::Value,
}

/// One agent as the live overview shows it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AgentView {
    /// `orchestrator` or `item-<id>`.
    pub id: String,
    pub kind: String,
    pub item_id: Option<i64>,
    pub title: String,
    pub engine: String,
    pub model: String,
    pub effort: String,
    pub state: String,
    pub started_at: Option<i64>,
    pub elapsed_secs: i64,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub activity: Option<String>,
    /// The worker's repository; `None` for the orchestrator.
    pub repo: Option<String>,
    /// `idle`, `starting`, `thinking`, `tool` or `shipping`.
    pub phase: String,
    /// Seconds since the agent last wrote or used a tool in this run; 0 when idle.
    pub quiet_secs: i64,
}

/// One row of an item's log.
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: i64,
    pub item_id: i64,
    pub at: i64,
    /// `note` (from the harness), `text` or `tool`.
    pub kind: String,
    pub text: String,
}

/// One thing the orchestrator wrote or did in the turn it is in.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StreamPart {
    /// `text` or `tool`.
    pub kind: &'static str,
    pub text: String,
}
