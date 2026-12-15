//! What a card is for. The kind says how the card resolves and how the inbox lists it, and
//! nothing about what the card agent puts on it. A new kind is a variant here, an arm in each
//! of these methods, and one in `Store::carry_out`, where its answer takes effect.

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
const MERGES: &[Fixed] = &[
    fixed("Merge", "authorizes this commit, no other", Effect::Merge),
    fixed("Not yet", "nothing is merged", Effect::Answer),
];
const APPLIES: &[Fixed] = &[
    fixed("Approve", "agents follow it from now on", Effect::Approve),
    fixed("Reject", "the profile stays as it is", Effect::Reject),
];

impl Kind {
    const ALL: [Kind; 4] = [Kind::Direction, Kind::Question, Kind::Merge, Kind::Profile];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Direction => "direction",
            Kind::Question => "question",
            Kind::Merge => "merge",
            Kind::Profile => "profile",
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
        }
    }

    /// How many answers the card agent can add. They only ever answer: see [`Effect::Answer`].
    pub(super) fn own_options(self) -> usize {
        match self {
            Kind::Direction | Kind::Question => 6,
            Kind::Merge => 4,
            Kind::Profile => 0,
        }
    }

    /// Whether the card agent's answers stand before the fixed ones.
    pub(super) fn own_first(self) -> bool {
        match self {
            Kind::Direction | Kind::Question => true,
            Kind::Merge | Kind::Profile => false,
        }
    }

    /// What the operator's own words do. They never merge or approve: only the option that
    /// says so does.
    pub(super) fn words(self) -> Effect {
        match self {
            Kind::Direction | Kind::Question | Kind::Merge => Effect::Answer,
            Kind::Profile => Effect::Reject,
        }
    }

    /// Whether the item the card is about stays in the queue until the answer. A worker that is
    /// running already asks and waits by itself.
    pub(super) fn holds_item(self) -> bool {
        match self {
            Kind::Direction => true,
            Kind::Question | Kind::Merge | Kind::Profile => false,
        }
    }

    /// Whether that item is told the answer, as those named with `--blocks` always are.
    pub(super) fn tells_item(self) -> bool {
        match self {
            Kind::Direction | Kind::Question => true,
            Kind::Merge | Kind::Profile => false,
        }
    }
}
