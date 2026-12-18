//! What a later run of the card agent changed on a card that was there to read already, so that
//! nobody finds another card under their eyes without being told.

use serde::{Deserialize, Serialize};

use super::canvas::Block;
use super::draft::Body;
use crate::store::now;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Revised {
    pub at: i64,
    #[serde(flatten)]
    pub changed: Changed,
}

/// Where two states of a card differ.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    pub title: bool,
    /// The options, or which of them is suggested.
    pub answers: bool,
    pub facets: bool,
    /// Where on the canvas something new or different stands.
    pub blocks: Vec<usize>,
    /// How many parts of the canvas are gone without another in their place.
    pub removed: usize,
    /// The parts that stayed stand in another order.
    pub moved: bool,
}

/// The change one run made, however often it saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Rewrite {
    /// How many runs had ended before that one.
    run: i64,
    pub revised: Revised,
    /// The card before that run.
    was: Box<Body>,
}

impl Body {
    /// Whether the operator reads the same on both.
    pub(super) fn shows_the_same(&self, other: &Body) -> bool {
        Changed::between(other, self) == Changed::default()
    }
}

impl Rewrite {
    /// `shown` is the card so far and `next` what it becomes, in the run after `run` others.
    /// The run that wrote the card first only improves it: nobody has read it yet.
    pub(super) fn of(shown: &Body, next: &Body, run: i64) -> Option<Rewrite> {
        if run == 0 {
            return None;
        }
        let this_run = shown.rewrite.as_ref().filter(|rewrite| rewrite.run == run);
        let was = this_run.map_or(shown, |rewrite| &rewrite.was);
        let changed = Changed::between(was, next);
        // A change taken back leaves the card as it was, marked by an earlier run or by none.
        if changed == Changed::default() {
            return was.rewrite.clone();
        }
        let mut was = Box::new(was.clone());
        // That marker's own card before is never compared with again; it would only pile up.
        if let Some(earlier) = &mut was.rewrite {
            earlier.was.rewrite = None;
        }
        Some(Rewrite { run, revised: Revised { at: now(), changed }, was })
    }

    /// What the run after `run` others changed, if this is its work.
    pub(super) fn by(&self, run: i64) -> Option<&Changed> {
        (self.run == run).then_some(&self.revised.changed)
    }
}

impl Changed {
    fn between(old: &Body, new: &Body) -> Changed {
        let facets = old.facets != new.facets;
        // Each part of the old canvas accounts for one like it, so a repeated one counts.
        let mut left: Vec<Option<&Block>> = old.canvas.iter().map(Some).collect();
        let (mut blocks, mut kept) = (Vec::new(), Vec::new());
        for (at, block) in new.canvas.iter().enumerate() {
            match left.iter().position(|old| *old == Some(block)) {
                Some(was) => {
                    left[was] = None;
                    kept.push(was);
                    if facets && *block == Block::Facets {
                        blocks.push(at);
                    }
                }
                None => blocks.push(at),
            }
        }
        let gone = left.iter().flatten().count();
        let added = new.canvas.len() - kept.len();
        Changed {
            title: old.title != new.title,
            answers: old.options != new.options || old.suggest != new.suggest,
            facets,
            blocks,
            removed: gone.saturating_sub(added),
            moved: !kept.is_sorted(),
        }
    }

    /// As the operator reads it under the card.
    pub(super) fn words(&self) -> String {
        let parts = |count: usize| match count {
            1 => "1 part".to_string(),
            count => format!("{count} parts"),
        };
        let mut said = Vec::new();
        if self.title {
            said.push("title".to_string());
        }
        if self.answers {
            said.push("answers".into());
        }
        if !self.blocks.is_empty() {
            said.push(format!("{} of the canvas", parts(self.blocks.len())));
        } else if self.facets {
            said.push("facets".into());
        }
        if self.removed > 0 {
            said.push(format!("{} taken away", parts(self.removed)));
        }
        if self.moved {
            said.push("order".into());
        }
        assert!(!said.is_empty(), "a revision changed something");
        format!("Revised: {}", said.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(title: &str, canvas: &[&str]) -> Body {
        let text = |text: &&str| Block::Text { text: text.to_string() };
        Body {
            title: Some(title.into()),
            canvas: canvas.iter().map(text).collect(),
            ..Body::default()
        }
    }

    fn changed(old: &Body, new: &Body) -> Changed {
        Changed::between(old, new)
    }

    #[test]
    fn a_change_names_the_parts_that_are_new_or_different() {
        let old = body("Drop it?", &["why", "proof", "risk"]);
        assert_eq!(changed(&old, &old), Changed::default());

        let more = changed(&old, &body("Drop it?", &["why", "a table", "proof", "risk"]));
        assert_eq!((more.blocks.as_slice(), more.removed, more.moved), (&[1][..], 0, false));
        assert_eq!(more.words(), "Revised: 1 part of the canvas");

        let other = changed(&old, &body("Drop it now?", &["why", "a table", "a chart", "risk"]));
        assert_eq!((other.blocks.as_slice(), other.removed), (&[1, 2][..], 0));
        assert_eq!(other.words(), "Revised: title, 2 parts of the canvas");

        let less = changed(&old, &body("Drop it?", &["risk"]));
        assert_eq!((less.blocks.len(), less.removed), (0, 2));
        assert_eq!(less.words(), "Revised: 2 parts taken away");

        let turned = changed(&old, &body("Drop it?", &["risk", "why", "proof"]));
        assert_eq!(turned.words(), "Revised: order");
    }

    #[test]
    fn a_part_shown_twice_counts_twice() {
        let once = body("Same?", &["same"]);
        let twice = body("Same?", &["same", "same"]);
        assert_eq!(changed(&once, &twice).blocks, [1]);
        assert_eq!(changed(&twice, &once).removed, 1);
        assert_eq!(changed(&body("Same?", &[]), &body("Same?", &[])), Changed::default());
    }

    #[test]
    fn the_run_that_wrote_the_card_revises_nothing() {
        let (first, better) = (body("One", &["a"]), body("Two", &["b"]));
        assert_eq!(Rewrite::of(&first, &better, 0), None);
    }

    #[test]
    fn a_run_that_saves_twice_is_one_revision() {
        let first = body("One", &["a"]);
        let mut second = body("One", &["a", "b"]);
        second.rewrite = Rewrite::of(&first, &second, 1);
        let mut third = body("Two", &["a", "b"]);
        third.rewrite = Rewrite::of(&second, &third, 1);
        let all = third.rewrite.as_ref().unwrap().by(1).unwrap();
        assert_eq!(all.words(), "Revised: title, 1 part of the canvas");
        assert_eq!(Rewrite::of(&third, &first, 1), None, "it took its change back");

        // The next run is compared with what the operator has read by then.
        let fourth = body("Two", &["a", "b", "c"]);
        let next = Rewrite::of(&third, &fourth, 2).unwrap();
        assert_eq!(next.by(2).unwrap().words(), "Revised: 1 part of the canvas");
        assert_eq!(next.by(1), None);
        assert_eq!(next.was.rewrite, third.rewrite, "kept in case run 2 takes its change back");
        assert_eq!(Rewrite::of(&third, &third, 2), third.rewrite, "saved again as it was");
    }

    #[test]
    fn a_change_taken_back_keeps_the_earlier_runs_marker() {
        let first = body("One", &["a"]);
        let mut second = body("Two", &["a"]);
        second.rewrite = Rewrite::of(&first, &second, 1);
        let mut third = body("Three", &["a"]);
        third.rewrite = Rewrite::of(&second, &third, 2);
        assert!(third.rewrite.as_ref().unwrap().by(2).is_some());
        let undone = Rewrite::of(&third, &second, 2);
        assert_eq!(undone, second.rewrite, "run 2 took its change back; run 1's mark stays");
        assert_eq!(undone.unwrap().by(1).unwrap().words(), "Revised: title");

        // Markers do not nest deeper than one earlier run, however many runs revise the card.
        let mut card = third;
        for run in 3..10 {
            let next = body(&format!("Title {run}"), &["a"]);
            let rewrite = Rewrite::of(&card, &next, run).unwrap();
            card = Body { rewrite: Some(rewrite), ..next };
        }
        let earlier = card.rewrite.unwrap().was.rewrite.unwrap();
        assert_eq!(earlier.was.rewrite, None);
    }
}
