//! What a card is for: how it resolves and is listed, never what the agent puts on it. A new kind
//! is a variant here, an arm in each method, and one in `Store::carry_out`, where answers act.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Which way to go. The answer reaches the items that wait for it.
    Direction,
    /// What a running worker needs to know. The answer reaches that worker.
    Question,
    /// Approving it authorizes `aeon merge` for the commit it was raised at.
    Merge,
    /// Approving it applies a suggested profile.
    Profile,
    Vision,
}

/// What an answer does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Says what to do; it gives no other right.
    Answer,
    /// Leaves it to the orchestrator.
    Defer,
    Merge,
    Approve,
    Reject,
}

/// An answer every card of a kind has.
pub(super) struct Fixed {
    pub label: &'static str,
    pub detail: &'static str,
    pub effect: Effect,
}

const fn fixed(label: &'static str, detail: &'static str, effect: Effect) -> Fixed {
    Fixed { label, detail, effect }
}

const GOES_ELSEWHERE: &[Fixed] =
    &[fixed("You decide", "leave it to the orchestrator", Effect::Defer)];
pub(super) const MERGE: Fixed = fixed("Merge", "authorizes this commit, no other", Effect::Merge);
pub(super) const NOT_YET: Fixed = fixed("Not yet", "nothing is merged", Effect::Answer);
const MERGES: &[Fixed] = &[MERGE, NOT_YET];
const APPLIES: &[Fixed] = &[
    fixed("Approve", "agents follow it from now on", Effect::Approve),
    fixed("Reject", "the profile stays as it is", Effect::Reject),
];

const VISION: &[Fixed] = &[
    fixed("Approve", "adopt this exact revision for this repository", Effect::Approve),
    fixed("Reject", "keep the current Vision", Effect::Reject),
];

impl Kind {
    const ALL: [Kind; 5] =
        [Kind::Direction, Kind::Question, Kind::Merge, Kind::Profile, Kind::Vision];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Direction => "direction",
            Kind::Question => "question",
            Kind::Merge => "merge",
            Kind::Profile => "profile",
            Kind::Vision => "vision",
        }
    }

    pub(super) fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|known| known.as_str() == name)
    }

    pub(super) fn fixed(self) -> &'static [Fixed] {
        match self {
            Kind::Direction | Kind::Question => GOES_ELSEWHERE,
            Kind::Merge => MERGES,
            Kind::Profile => APPLIES,
            Kind::Vision => VISION,
        }
    }

    /// How many answers the card agent can add, including variants of Merge.
    pub(super) fn own_options(self) -> usize {
        match self {
            Kind::Direction | Kind::Question => 6,
            Kind::Merge => 4,
            Kind::Profile | Kind::Vision => 0,
        }
    }

    /// Whether the card agent's answers stand before the fixed ones.
    pub(super) fn own_first(self) -> bool {
        match self {
            Kind::Direction | Kind::Question => true,
            Kind::Merge | Kind::Profile | Kind::Vision => false,
        }
    }

    /// What the operator's own words do. They never merge or approve: only the option that
    /// says so does.
    pub(super) fn words(self) -> Effect {
        match self {
            Kind::Direction | Kind::Question | Kind::Merge => Effect::Answer,
            Kind::Profile | Kind::Vision => Effect::Reject,
        }
    }

    /// Whether the item the card is about stays in the queue until the answer. A worker that is
    /// running already asks and waits by itself.
    pub(super) fn holds_item(self) -> bool {
        match self {
            Kind::Direction => true,
            Kind::Question | Kind::Merge | Kind::Profile | Kind::Vision => false,
        }
    }

    /// Whether that item is told the answer, as those named with `--blocks` always are.
    pub(super) fn tells_item(self) -> bool {
        match self {
            Kind::Direction | Kind::Question => true,
            Kind::Merge | Kind::Profile | Kind::Vision => false,
        }
    }
}
