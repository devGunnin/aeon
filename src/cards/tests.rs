use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::canvas::{Block, read};
use super::draft::{Body, Offer, split};
use super::evidence::Kept;
use super::proof::Sources;
use super::record::Pinned;
use super::{
    Answer, Card, Effect, Frontend, Kind, Lands, MergeVerdict, Raised, Referent, Shown, State,
    WRITTEN, card_dir,
};
use crate::chat_images::tests::png;
use crate::items::Outcome;
use crate::model::{Delivery, Item, ItemState, NewItem, Repo};
use crate::redact::Redactor;
use crate::store::Store;

/// The ask that `text` begins with, and what its agent is told about it.
fn asks(kind: Kind, text: &str) -> Result<(Body, Vec<String>), Vec<String>> {
    let (ask, _) = split(text).map_err(|why| vec![why])?;
    let mut notes = Vec::new();
    ask.check(kind, &Redactor::default(), &mut notes).map(|body| (body, notes))
}

#[test]
fn the_ask_is_the_object_at_the_start_and_the_rest_is_the_canvas() {
    let (_, canvas) =
        split("\u{feff}\n {\"title\": \"Ship {it}?\"}\n\n{\"not\": \"the ask\"}").unwrap();
    assert_eq!(canvas.trim(), "{\"not\": \"the ask\"}");
    let (_, canvas) = split("Only words, {with} braces").unwrap();
    assert_eq!(canvas, "Only words, {with} braces");
    let wrong = split("{\"title\": \"Ship it?\", }\nWords").err().unwrap();
    assert!(wrong.starts_with("the JSON object at the start:"), "{wrong}");
}

#[test]
fn a_card_that_asks_little_is_still_saved() {
    let (body, notes) = asks(Kind::Direction, "Just a picture.").unwrap();
    assert_eq!(body, Body::default());
    assert_eq!(notes, ["title: none, so the card shows the bare question"]);

    let text = json!({ "title": "t".repeat(90), "mood": "good", "options": [
        { "label": " Left. ", "detail": "d".repeat(300), "pros": ["short"] }, { "label": "Right" } ] });
    let (body, notes) = asks(Kind::Direction, &text.to_string()).unwrap();
    assert_eq!(body.title.unwrap().len(), 90);
    let right = Offer { label: "Right".into(), detail: String::new(), merge: false };
    assert_eq!((body.options[0].label.as_str(), &body.options[1]), ("Left", &right));
    assert!(body.options[0].detail.chars().count() <= 200);
    assert_eq!(notes[0], "title: 90 characters, the list shows 72");
    assert!(notes[1].starts_with("mood, pros: not shown; whatever you want to say"), "{notes:?}");
}

#[test]
fn an_answer_that_could_be_mistaken_is_sent_back_with_everything_wrong_at_once() {
    let text = json!({ "title": "Which way?", "suggest": "Nothing", "options": [
        { "label": "you decide" }, { "label": "" }, { "label": "two\nlines" },
        { "label": "\u{202e}gnp.exe" }, { "label": "l".repeat(61) },
        { "label": "Left" }, { "label": "left" } ] });
    let told = asks(Kind::Direction, &text.to_string()).unwrap_err().join("\n");
    for part in [
        "options: `you decide` is there already",
        "options[1].label is empty",
        "options[2].label must be one line of plain text",
        "options[3].label must be one line of plain text",
        "options[4].label has 61 characters, at most 60",
        "options: `left` is there already",
        "suggest: `Nothing` is not the label of an option",
    ] {
        assert!(told.contains(part), "missing `{part}` in:\n{told}");
    }
}

#[test]
fn every_kind_takes_only_the_answers_it_has_room_for() {
    let most = |kind| {
        let takes = |count: &usize| {
            let offers = (0..*count).map(|n| json!({ "label": format!("Way {n}") }));
            let offers: Vec<_> = offers.collect();
            asks(kind, &json!({ "options": offers }).to_string()).is_ok()
        };
        (0..10).take_while(takes).last().unwrap()
    };
    assert_eq!((most(Kind::Direction), most(Kind::Question)), (6, 6));
    assert_eq!((most(Kind::Merge), most(Kind::Profile)), (4, 0));
}

/// A store with one repository, and a home with shelves and card directories.
pub(super) struct Desk {
    pub store: Store,
    pub home: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.home) {
            eprintln!("could not remove the cards fixture: {err}");
        }
    }
}

impl Desk {
    pub fn new() -> Desk {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("aeon-cards-{}-{made}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(Path::new(":memory:")).unwrap();
        let repo = Repo {
            name: "demo".into(),
            path: "/work/demo".into(),
            base: "main".into(),
            delivery: Delivery::Local,
        };
        store.add_repo(&repo).unwrap();
        Desk { store, home }
    }

    pub fn queue(&self, after: &[i64]) -> i64 {
        let new = NewItem {
            repo: "demo".into(),
            title: "work".into(),
            brief: "do it".into(),
            engine: "claude-code".into(),
            model: "opus".into(),
            effort: "high".into(),
            depends_on: after.to_vec(),
            ..NewItem::default()
        };
        self.store.queue_item(&new).unwrap().0.id
    }

    pub fn succeed(&self, id: i64, commit: &str) -> Item {
        assert!(self.store.start_item(id).unwrap());
        let outcome = Outcome { commit_sha: Some(commit.into()), ..Outcome::default() };
        self.store.finish_item(id, ItemState::Succeeded, &outcome).unwrap()
    }

    pub fn ask(&self, question: &str, change: impl FnOnce(&mut Referent)) -> anyhow::Result<Card> {
        let mut asked = Referent { question: question.into(), ..Referent::default() };
        change(&mut asked);
        self.store.raise_card(&asked).map(|(card, _)| card)
    }

    /// A merge card whose change Aeon has read.
    pub fn merge_card(&self, item: i64) -> Card {
        let card = self.bare_merge_card(item);
        self.pin(&card, "main", "+one\n", |_| {})
    }

    pub fn bare_merge_card(&self, item: i64) -> Card {
        self.ask("Merge it?", |asked| (asked.item, asked.merge) = (Some(item), true)).unwrap()
    }

    /// Keeps a change beside a merge card, the way Aeon does when its agent starts.
    pub fn pin(
        &self,
        card: &Card,
        into: &str,
        diff: &str,
        change: impl FnOnce(&mut Pinned),
    ) -> Card {
        let mut pinned = Pinned {
            from: Some("base".into()),
            to: card.commit_sha.clone(),
            truncated: false,
            empty: diff.is_empty(),
            lands: Some(Lands { into: into.into(), commits: 1, earlier: 0, with: Vec::new() }),
            frontend: None,
        };
        change(&mut pinned);
        let kept = Kept { pinned: &pinned, reach: None, diff };
        self.store.keep_evidence(&self.home, card.id, Some(kept)).unwrap();
        self.store.card(card.id).unwrap()
    }

    pub fn choose(&self, card: &Card, label: &str) -> anyhow::Result<Card> {
        let answer = Answer::Choice { label: label.into(), revision: card.revision };
        self.store.resolve_card(card.id, &answer)
    }

    /// Saves `text` as the card, the way its agent does.
    pub fn write(&self, card: &Card, text: &str) -> anyhow::Result<(Card, Vec<String>)> {
        self.store.write_card(card.id, &self.home, text)
    }

    /// Puts a file on the orchestrator's shelf, or on an item's.
    fn shelve(&self, owner: &str, path: &str, content: &[u8]) {
        let file = self.home.join("assets").join(owner).join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    /// What the orchestrator still has to hear.
    pub fn events(&self) -> Vec<String> {
        let chat = self.store.undelivered_chat().unwrap();
        chat.into_iter().filter(|line| line.role == "event").map(|line| line.text).collect()
    }
}

#[test]
fn only_the_answer_reaches_the_orchestrator() {
    let desk = Desk::new();
    let card = desk.ask("Which way?", |_| {}).unwrap();
    desk.store.say_to_card(card.id, "What does it cost?").unwrap();
    desk.store.recheck_card(card.id).unwrap();
    let moot = desk.ask("Something else?", |_| {}).unwrap();
    desk.store.withdraw_card(moot.id, Some("moot")).unwrap();
    assert!(desk.events().is_empty(), "raising, talking and withdrawing cost it no turn");

    desk.store.resolve_card(card.id, &Answer::Words("the cheap one".into())).unwrap();
    let [line] = desk.events().try_into().expect("one line for one answer");
    assert_eq!(
        line,
        "Card c1 answered in the operator's words: \"the cheap one\". It asked: Which way? \
         (talked over: aeon card show 1)"
    );
    let again = desk.store.resolve_card(card.id, &Answer::Words("no".into())).unwrap_err();
    assert_eq!(again.to_string(), "card c1 is already resolved");
}

#[test]
fn the_same_open_question_is_one_card() {
    let desk = Desk::new();
    let first = desk.ask("Which way?", |_| {}).unwrap();
    assert_eq!(desk.ask(" Which way? ", |_| {}).unwrap().id, first.id);
    assert_ne!(desk.ask("Which other way?", |_| {}).unwrap().id, first.id);
    desk.store.resolve_card(first.id, &Answer::Words("left".into())).unwrap();
    assert_ne!(desk.ask("Which way?", |_| {}).unwrap().id, first.id, "asked again after that");

    let item = desk.queue(&[]);
    desk.succeed(item, "abc1234def");
    let merge = desk.merge_card(item);
    let reworded = desk.ask("Ship #1 now?", |r| (r.item, r.merge) = (Some(item), true)).unwrap();
    assert_eq!(reworded.id, merge.id, "one commit has one merge card, however it is worded");
}

#[test]
fn merge_authority_is_the_merge_answer_for_that_commit_and_nothing_else() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let early = desk.ask("Merge?", |r| (r.item, r.merge) = (Some(item), true)).unwrap_err();
    assert_eq!(early.to_string(), "item #1 is queued");
    let shipped = desk.succeed(item, "abc1234def");
    let granted = |item: &Item| match desk.store.merge_verdict(item).unwrap() {
        Some(MergeVerdict::Granted { card, .. }) => Some(card),
        _ => None,
    };

    let card = desk.merge_card(item);
    assert_eq!(granted(&shipped), None, "asking grants nothing");
    desk.store.resolve_card(card.id, &Answer::Words("Merge".into())).unwrap();
    assert_eq!(granted(&shipped), None, "words do not merge, whatever they say");
    assert!(desk.events()[1].contains("This is no authority to merge."), "{:?}", desk.events());
    let card = desk.merge_card(item);
    desk.choose(&card, "Not yet").unwrap();
    assert_eq!(granted(&shipped), None);

    let card = desk.merge_card(item);
    let done = desk.choose(&card, "Merge").unwrap();
    assert_eq!(done.resolution.unwrap().effect, Effect::Merge);
    assert_eq!(granted(&shipped), Some(card.id));
    let newer = Item { commit_sha: Some("fff".into()), ..shipped.clone() };
    assert_eq!(granted(&newer), None, "a later commit was never shown to the operator");
    let line = desk.events().pop().unwrap();
    assert!(
        line.starts_with("#1 card c3 answered: Merge. The operator authorized merging abc1234")
    );
    assert!(line.contains("run `aeon merge 1`"), "{line}");
}

#[test]
fn only_an_explicit_merge_option_on_a_merge_card_can_grant_permission() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let shipped = desk.succeed(item, "abc1234def");
    let label = "Merge, add to the release";
    let draft = r#"{"options":[{"label":"Merge","also":"add to the release","merge_now":true},
        {"label":"Merge if green","effect":"merge"},
        {"label":"Don't merge","also":"wait","merge_now":true},
        {"label":"Ship it","detail":"Merge, add to the release"}]}"#;
    let ordinary = desk.ask("What next?", |_| {}).unwrap();
    let (ordinary, _) = desk.write(&ordinary, draft).unwrap();
    assert!(ordinary.options.iter().all(|o| o.effect != Effect::Merge));

    let bare = desk.bare_merge_card(item);
    let (bare, _) = desk.write(&bare, draft).unwrap();
    assert!(bare.options.iter().all(|o| o.effect != Effect::Merge));
    assert!(desk.choose(&bare, label).unwrap_err().to_string().contains("cannot authorize"));
    let shown = desk.pin(&bare, "main", "+one\n", |_| {});
    assert!(shown.options[3..].iter().all(|o| o.effect == Effect::Answer));
    assert!(desk.choose(&shown, "Merge, publish").is_err());
    let words = Answer::Said { text: label.into(), revision: shown.revision };
    let done = desk.store.resolve_card(shown.id, &words).unwrap();
    assert_eq!(done.resolution.unwrap().effect, Effect::Answer);

    // An old label that looks identical has no effect. Changing the action changes the revision.
    let card = desk.merge_card(item);
    let plain = r#"{"options":[{"label":"Merge, add to the release"}]}"#;
    let (old, notes) = desk.write(&card, plain).unwrap();
    assert!(notes.iter().any(|note| note.contains("also")));
    assert_eq!(old.options[2].detail, "nothing is merged");
    let (new, _) = desk
        .write(
            &old,
            r#"{"options":[{"label":"Merge","also":"add to the release","merge_now":true}]}"#,
        )
        .unwrap();
    assert!(desk.choose(&old, label).unwrap_err().to_string().contains("changed while"));
    desk.choose(&new, label).unwrap();
    let changed = Item { commit_sha: Some("fff".into()), ..shipped.clone() };
    assert!(desk.store.merge_verdict(&changed).unwrap().is_none());
    desk.choose(&desk.merge_card(item), "Not yet").unwrap();
    assert!(matches!(desk.store.merge_verdict(&shipped).unwrap(), Some(MergeVerdict::Refused(_))));
    assert!(desk.store.card(new.id).unwrap().taken_back_by.is_some());
}

#[test]
fn combined_choices_need_an_explicit_merge_now_declaration() {
    let answered = |also: &str, detail: &str, merge_now: Option<bool>| {
        let desk = Desk::new();
        let item = desk.queue(&[]);
        let shipped = desk.succeed(item, "abc1234def");
        let mut offer = json!({ "label": "Merge", "also": also, "detail": detail });
        if let Some(now) = merge_now {
            offer["merge_now"] = json!(now);
        }
        let draft = json!({ "options": [offer] }).to_string();
        let (card, _) = desk.write(&desk.merge_card(item), &draft).unwrap();
        let shown = card.options[2].clone();
        assert_eq!(shown.label, format!("Merge, {also}"));
        desk.choose(&card, &shown.label).unwrap();
        let verdict = desk.store.merge_verdict(&shipped).unwrap();
        let granted = matches!(verdict, Some(MergeVerdict::Granted { .. }));
        let consequence =
            if granted { "authorizes this commit, no other" } else { "nothing is merged" };
        assert!(shown.detail.starts_with(consequence), "{shown:?}");
        let told = desk.events().pop().unwrap();
        if !detail.is_empty() {
            assert!(told.contains(detail), "{told}");
        }
        (granted, told)
    };
    for also in [
        "later",
        "not yet",
        "If CI is green",
        "tonight",
        "hold off until reviewed",
        "add to the release",
    ] {
        for declaration in [None, Some(false)] {
            let (granted, told) = answered(also, "", declaration);
            assert!(!granted && told.contains("no authority to merge"), "{also}: {told}");
        }
    }
    let (granted, told) = answered("add to the release", "Merge only after review", None);
    assert!(!granted && told.contains("no authority to merge"), "{told}");
    for also in ["then tag it once CI is green", "don't release yet", "not in the release notes"] {
        let (granted, told) = answered(also, "", Some(true));
        assert!(granted && told.contains("ask for fresh approval when ready"), "{also}: {told}");
    }
}

#[test]
fn the_last_answer_about_a_commit_is_the_one_that_counts() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let shipped = desk.succeed(item, "abc1234def");
    let verdict = |item: &Item| desk.store.merge_verdict(item).unwrap();
    assert!(verdict(&shipped).is_none());
    desk.choose(&desk.merge_card(item), "Merge").unwrap();
    assert!(matches!(verdict(&shipped), Some(MergeVerdict::Granted { card: 1, .. })));

    desk.choose(&desk.merge_card(item), "Not yet").unwrap();
    let Some(MergeVerdict::Refused(no)) = verdict(&shipped) else { panic!("it was refused") };
    assert_eq!((no.card, no.said.as_str(), no.this_commit), (2, "Not yet", true));
    let newer = Item { commit_sha: Some("fff".into()), ..shipped.clone() };
    let Some(MergeVerdict::Refused(no)) = verdict(&newer) else { panic!("words before it count?") };
    assert!(!no.this_commit, "a refusal is about the commit it was shown");
    let review = Item { id: 9, ..shipped.clone() };
    assert!(matches!(verdict(&review), Some(MergeVerdict::Refused(_))), "nor by another item");

    let taken_back = |id| desk.store.card(id).unwrap().taken_back_by;
    assert_eq!((taken_back(1), taken_back(2)), (Some(2), None), "the first card says so");

    desk.choose(&desk.merge_card(item), "Merge").unwrap();
    assert!(matches!(verdict(&shipped), Some(MergeVerdict::Granted { card: 3, .. })));
    assert_eq!((taken_back(1), taken_back(3)), (Some(2), None), "a new permission is another one");
    assert!(verdict(&review).is_none(), "authority is for the item the card named");
}

#[test]
fn an_answer_to_a_card_that_changed_meanwhile_is_refused() {
    let desk = Desk::new();
    let card = desk.ask("Which way?", |_| {}).unwrap();
    let text = "{\"title\": \"Left or right?\",
        \"options\": [{\"label\": \"Left\"}, {\"label\": \"Right\"}]}";
    let (written, _) = desk.write(&card, text).unwrap();
    assert_eq!((written.title.as_deref(), written.revision), (Some("Left or right?"), 1));
    let labels: Vec<_> = written.options.iter().map(|choice| choice.label.as_str()).collect();
    assert_eq!(labels, ["Left", "Right", "You decide"]);

    let stale = desk.choose(&card, "You decide").unwrap_err();
    assert!(stale.to_string().contains("changed while you were reading"), "{stale}");
    assert!(desk.choose(&written, "Up").unwrap_err().to_string().contains("no option `Up`"));
    let settled = desk.choose(&written, "Right").unwrap();
    assert_eq!(settled.state, State::Resolved);
    let late = desk.write(&card, text).unwrap_err();
    assert_eq!(late.to_string(), "card c1 is already resolved");
}

#[test]
fn a_card_is_saved_however_thin_and_its_agent_hears_what_it_lacks() {
    let desk = Desk::new();
    let card = desk.ask("Which way?", |_| {}).unwrap();
    let (thin, notes) = desk.write(&card, "{\"title\": \"Left or right?\"}").unwrap();
    assert!(thin.canvas.is_empty() && !thin.backed);
    assert!(notes[0].starts_with("the canvas is empty") && notes.len() == 2, "{notes:?}");

    desk.shelve("orchestrator", "shots/before-home.png", &png(390, 844));
    desk.shelve("orchestrator", "shots/after-home.png", &png(390, 844));
    let (_, notes) = desk.write(&card, "{\"title\": \"Left or right?\"}\nOne is nearer.").unwrap();
    let unused = "not used: `shots/before-home.png` and `shots/after-home.png` on the shelf";
    assert!(notes.iter().any(|note| note == unused), "{notes:?}");

    let canvas = "```compare\nshots/before-home.png -> shots/after-home.png\n```";
    let (shown, notes) = desk.write(&card, canvas).unwrap();
    assert!(shown.backed && shown.title.is_none());
    assert_eq!(notes, ["title: none, so the card shows the bare question"]);

    let long = "word ".repeat(8 * 1024);
    let refused = desk.write(&card, &long).unwrap_err().to_string();
    assert!(refused.contains("the canvas has 41 KB of text, at most 32"), "{refused}");
    assert_eq!(desk.store.card(card.id).unwrap().revision, 3, "and the card stays as it was");
}

#[test]
fn the_pages_of_a_card_are_files_on_its_shelf_for_as_long_as_it_shows_them() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let card = desk.ask("Which way?", |asked| asked.item = Some(item)).unwrap();
    let dir = desk.home.join(format!("assets/{item}/card-{}", card.id));
    let files = || {
        let found = fs::read_dir(&dir).unwrap().map(|file| file.unwrap().file_name());
        let mut names: Vec<_> = found.map(|name| name.into_string().unwrap()).collect();
        names.sort();
        names
    };
    let (first, _) =
        desk.write(&card, "```html 90 Costs\n<b>one</b>\n```\n```svg\n<svg/>\n```").unwrap();
    let paths: Vec<_> = first.canvas.iter().map(|block| block.page().unwrap()).collect();
    assert_eq!(files().len(), 3, "two pages, and the title of one");
    let html = fs::read_to_string(desk.home.join(format!("assets/{item}/{}", paths[0]))).unwrap();
    assert!(html.starts_with("<!doctype html>") && html.contains("<b>one</b>"), "{html}");

    // What the agent itself put there is not Aeon's to clear away.
    fs::write(dir.join("notes.html"), "mine").unwrap();
    desk.write(&card, "```svg\n<svg/>\n```").unwrap();
    let kept = paths[1].rsplit('/').next().unwrap();
    assert_eq!(files(), [kept, "notes.html"]);
    desk.write(&card, "No page at all.").unwrap();
    assert_eq!(files(), ["notes.html"]);
}

#[test]
fn a_save_counts_only_if_the_card_shows_something_else() {
    let desk = Desk::new();
    let card = desk.ask("Which way?", |_| {}).unwrap();
    let text = "```html\n<b>one</b>\n```";
    let (first, _) = desk.write(&card, text).unwrap();
    let (again, _) = desk.write(&card, text).unwrap();
    assert_eq!((first.revision, again.revision), (1, 1));
    let written = card_dir(&desk.home, card.id).join(WRITTEN);
    assert_eq!(fs::read_to_string(&written).unwrap(), text);

    // Its text cannot be kept, so nothing of the new card stays.
    fs::remove_file(&written).unwrap();
    fs::create_dir(&written).unwrap();
    desk.write(&card, "```html\n<b>two</b>\n```").unwrap_err();
    assert_eq!(desk.store.card(card.id).unwrap().canvas, again.canvas);
    let pages = desk.home.join("assets/orchestrator/card-1");
    let left: Vec<_> = fs::read_dir(pages).unwrap().map(|file| file.unwrap().path()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].ends_with(again.canvas[0].page().unwrap()), "{left:?}");
}

#[test]
fn a_page_is_never_written_through_a_link_its_agent_made() {
    let desk = Desk::new();
    let card = desk.ask("Which way?", |_| {}).unwrap();
    let (shelf, outside) = (desk.home.join("assets/orchestrator"), desk.home.join("outside"));
    fs::create_dir_all(&shelf).unwrap();
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, shelf.join("card-1")).unwrap();
    let refused = desk.write(&card, "```html\n<b>one</b>\n```").unwrap_err();
    assert!(format!("{refused:#}").contains("card-1 is not a directory"), "{refused:#}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(desk.store.card(card.id).unwrap().revision, 0);
}

#[test]
fn a_card_says_what_waits_for_it_and_when_its_item_moved_on() {
    let desk = Desk::new();
    let (item, other) = (desk.queue(&[]), desk.queue(&[]));
    let dependent = desk.queue(&[item]);
    let last = desk.queue(&[dependent]);
    assert!(desk.store.start_item(item).unwrap());
    let card = desk.ask("Keep the old name?", |asked| asked.item = Some(item)).unwrap();
    assert_eq!(card.kind, Kind::Question, "its worker is running and asked");
    assert_eq!(card.blocks, [item, dependent, last]);
    let named = desk.ask("Which host?", |asked| asked.blocks = vec![other]).unwrap();
    assert_eq!((named.kind, named.blocks), (Kind::Direction, vec![other]));

    assert_eq!(desk.store.card(card.id).unwrap().stale, None);
    desk.store.finish_item(item, ItemState::Failed, &Outcome::default()).unwrap();
    let moved = desk.store.card(card.id).unwrap();
    assert_eq!(moved.stale.as_deref(), Some("#1 was running, now failed"));
    desk.store.overtake_cards().unwrap();
    assert_eq!(desk.store.card(card.id).unwrap().state, State::Open, "still worth an answer");

    desk.store.retry_item(item, false).unwrap();
    desk.store.cancel_item(item).unwrap();
    desk.store.overtake_cards().unwrap();
    let gone = desk.store.card(card.id).unwrap();
    assert_eq!(
        (gone.state, gone.settled_why.as_deref()),
        (State::Overtaken, Some("#1 was cancelled"))
    );
    assert!(gone.blocks.is_empty());
    assert!(desk.events().iter().all(|line| !line.contains("card")), "{:?}", desk.events());
}

#[test]
fn a_merge_is_authorized_only_by_an_answer_to_the_change_on_the_card() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let shipped = desk.succeed(item, "abc1234def");
    let labels = |card: &Card| {
        card.options.iter().map(|choice| choice.label.clone()).collect::<Vec<_>>().join(", ")
    };
    let refused = |card: &Card| desk.choose(card, "Merge").unwrap_err().to_string();

    let bare = desk.bare_merge_card(item);
    assert_eq!((labels(&bare).as_str(), bare.revision), ("Not yet", 0));
    assert_eq!(bare.withheld.as_deref(), Some("Aeon is still reading what this merge brings."));
    assert!(refused(&bare).contains("cannot authorize a merge now: Aeon is still reading"));
    // What its agent writes is no change to look at.
    let (written, _) = desk.write(&bare, "{\"title\": \"Ship it?\"}\nAll is well.").unwrap();
    assert!(refused(&written).contains("cannot authorize a merge now"), "{written:?}");

    let shown = desk.pin(&written, "main", "+one\n", |_| {});
    assert_eq!((labels(&shown).as_str(), &shown.withheld), ("Merge, Not yet", &None));
    assert!(refused(&written).contains("changed while you were reading it"));

    // The same card again, with more work, into another branch, or with another diff only.
    let stacked = desk.pin(&shown, "main", "+one\n", |now| {
        now.lands.as_mut().unwrap().with = vec![item];
    });
    let elsewhere = desk.pin(&stacked, "production", "+one\n", |_| {});
    let longer = desk.pin(&elsewhere, "production", "+one\n+two\n", |_| {});
    for earlier in [&shown, &stacked, &elsewhere] {
        assert!(refused(earlier).contains("changed while you were reading it"), "{earlier:?}");
    }
    desk.choose(&longer, "Merge").unwrap();
    let shown = Shown { into: "production".into(), from: "base".into() };
    let verdict = desk.store.merge_verdict(&shipped).unwrap();
    assert_eq!(verdict, Some(MergeVerdict::Granted { card: 1, label: "Merge".into(), shown }));
}

#[test]
fn a_merge_without_a_changed_line_can_still_be_answered() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    desk.succeed(item, "abc1234def");
    let card = desk.pin(&desk.bare_merge_card(item), "main", "", |_| {});
    assert!(!card.has_diff && card.lands.is_some());
    desk.choose(&card, "Merge").unwrap();
}

#[test]
fn a_merge_that_changes_the_interface_says_when_no_before_and_after_shows_it() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    desk.succeed(item, "abc1234def");
    let frontend = Frontend { files: 2, first: "web/card.css".into() };
    let ui = |pinned: &mut Pinned| pinned.frontend = Some(frontend.clone());
    let card = desk.pin(&desk.bare_merge_card(item), "main", "+one\n", ui);
    assert_eq!(card.unpictured, Some(frontend.clone()), "also before its agent wrote anything");

    let owner = item.to_string();
    for name in ["before-home.png", "after-home.png", "idea.png"] {
        desk.shelve(&owner, name, &png(390, 844));
    }
    let (card, notes) = desk.write(&card, "{\"title\": \"Ship?\"}\n![](after-home.png)").unwrap();
    assert_eq!(card.unpictured, Some(frontend), "one side is no comparison");
    assert!(notes.iter().any(|note| note.contains("(`web/card.css`)")), "{notes:?}");
    for canvas in [
        "```compare\nbefore-home.png -> after-home.png\n```",
        "![](before-home.png)\n\n![](after-home.png)",
    ] {
        let (card, _) = desk.write(&card, canvas).unwrap();
        assert_eq!(card.unpictured, None, "{canvas}");
    }
}

#[test]
fn a_cancelled_item_takes_no_answer_from_those_that_wait_beside_it() {
    let desk = Desk::new();
    let (item, other) = (desk.queue(&[]), desk.queue(&[]));
    let about = |asked: &mut Referent| (asked.item, asked.blocks) = (Some(item), vec![other]);
    let card = desk.ask("Which host?", about).unwrap();
    desk.store.cancel_item(item).unwrap();
    let told = || {
        desk.store.overtake_cards().unwrap();
        desk.events().into_iter().filter(|line| line.contains("card c1")).collect::<Vec<_>>()
    };
    let [line] = told().try_into().expect("the orchestrator hears of it");
    assert!(line.contains("no longer fits: #1 was cancelled. It stays open"), "{line}");
    assert!(line.contains("because #2 still waits for its answer"), "{line}");
    assert_eq!(told().len(), 1, "once");
    let open = desk.store.card(card.id).unwrap();
    assert_eq!((open.state, open.blocks), (State::Open, vec![other]));

    let answered =
        desk.store.resolve_card(card.id, &Answer::Words("the small one".into())).unwrap();
    let items: Vec<i64> = answered.told.iter().map(|told| told.item).collect();
    assert_eq!(items, [other], "and who still waits has the answer");

    // With nobody left to wait, there is nothing left to ask.
    let later = desk.queue(&[]);
    let (gone, last) = (later, desk.queue(&[]));
    let about = |asked: &mut Referent| (asked.item, asked.blocks) = (Some(gone), vec![last]);
    let card = desk.ask("Which port?", about).unwrap();
    for id in [gone, last] {
        desk.store.cancel_item(id).unwrap();
        desk.store.overtake_cards().unwrap();
    }
    assert_eq!(desk.store.card(card.id).unwrap().state, State::Overtaken);
}

#[test]
fn newer_work_leaves_a_merge_card_open_for_those_that_wait_but_merges_nothing() {
    let desk = Desk::new();
    let (item, other) = (desk.queue(&[]), desk.queue(&[]));
    let shipped = Item { session: Some("s".into()), ..desk.succeed(item, "abc1234def") };
    let asked = |asked: &mut Referent| {
        (asked.item, asked.merge, asked.blocks) = (Some(item), true, vec![other]);
    };
    let card = desk.ask("Merge it?", asked).unwrap();
    let card = desk.pin(&card, "main", "+one\n", |_| {});
    desk.store.queue_follow_up(&shipped, Some("one more thing")).unwrap();
    desk.store.overtake_cards().unwrap();
    let held = desk.store.card(card.id).unwrap();
    assert_eq!(held.withheld.as_deref(), Some("#1 has newer work than this card."));
    let late = desk.choose(&held, "Merge").unwrap_err().to_string();
    assert!(late.contains("cannot authorize a merge now: #1 has newer work"), "{late}");
    desk.choose(&held, "Not yet").unwrap();
}

#[test]
fn asking_again_adds_what_the_open_card_lacks() {
    let desk = Desk::new();
    let (one, two, three) = (desk.queue(&[]), desk.queue(&[]), desk.queue(&[]));
    let ask = |note: &str, blocks: &[i64]| {
        desk.store.raise_card(&Referent {
            question: "Which host?".into(),
            item: Some(one),
            note: (!note.is_empty()).then(|| note.into()),
            blocks: blocks.to_vec(),
            ..Referent::default()
        })
    };
    let (first, raised) = ask("The lease ends in May.", &[two]).unwrap();
    assert_eq!(raised, Raised::New);
    desk.write(&first, "{\"title\": \"Which host?\"}").unwrap();
    let before = desk.store.card(first.id).unwrap();

    let (card, raised) = ask("", &[two, three, three]).unwrap();
    assert_eq!(raised, Raised::Added { blocks: vec![three], note: false });
    assert_eq!((card.id, &card.blocks), (first.id, &vec![one, two, three]));
    assert!(card.revision > before.revision, "the answer now goes to one more");
    assert!(desk.choose(&before, "You decide").is_err());

    let (card, raised) = ask("Its price went up.", &[three]).unwrap();
    assert_eq!(raised, Raised::Added { blocks: vec![], note: true });
    assert_eq!(card.work, Some("composing"), "its agent has to read the note");
    let note = desk.store.read(|conn| super::Record::open(conn, card.id)).unwrap().note;
    assert_eq!(note.as_deref(), Some("The lease ends in May.\nIts price went up."));
    assert_eq!(ask("Its price went up.", &[two]).unwrap().1, Raised::Same);

    let refused = ask(&"n".repeat(1490), &[]).unwrap_err().to_string();
    assert!(refused.starts_with("nothing was added: card c1 asks this already"), "{refused}");
    assert_eq!(desk.store.card(first.id).unwrap().revision, card.revision);
    assert_eq!(desk.store.cards(true).unwrap().len(), 1);
}

#[test]
fn the_same_words_about_another_repository_are_another_question() {
    let desk = Desk::new();
    let about = |name: &str| desk.ask("Which way?", |asked| asked.repo = Some(name.into()));
    let (one, other) = (about("demo").unwrap(), about("other").unwrap());
    assert_ne!(one.id, other.id);
    assert_eq!(about("demo").unwrap().id, one.id);
}

#[test]
fn newer_work_overtakes_a_merge_card_even_before_the_daemon_looks() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let shipped = Item { session: Some("s".into()), ..desk.succeed(item, "abc1234def") };
    let card = desk.merge_card(item);
    desk.store.queue_follow_up(&shipped, Some("one more thing")).unwrap();
    let late = desk.choose(&card, "Merge").unwrap_err();
    assert_eq!(late.to_string(), "card c1 no longer fits: #1 has newer work than this card");
    desk.store.overtake_cards().unwrap();
    assert_eq!(desk.store.card(card.id).unwrap().state, State::Overtaken);
}

#[test]
fn a_card_for_work_that_nothing_could_merge_is_not_raised() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    desk.succeed(item, "abc1234def");
    let repo = Repo { delivery: Delivery::Pr, ..desk.store.repo("demo").unwrap() };
    desk.store.add_repo(&repo).unwrap();
    let told = desk.ask("Merge it?", |r| (r.item, r.merge) = (Some(item), true)).unwrap_err();
    assert!(told.to_string().contains("has no open pull request on record"), "{told}");
}

#[test]
fn cancelling_what_came_after_a_delivery_leaves_its_merge_card_as_it_was() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let shipped = Item { session: Some("s".into()), ..desk.succeed(item, "abc1234def") };
    let card = desk.merge_card(item);
    assert!(desk.store.cancel_item(item).is_err(), "what succeeded cannot be cancelled");
    desk.store.queue_follow_up(&shipped, Some("one more thing")).unwrap();
    assert!(desk.choose(&card, "Merge").is_err(), "the commit may be replaced");

    desk.store.cancel_item(item).unwrap();
    desk.store.overtake_cards().unwrap();
    let back = desk.store.card(card.id).unwrap();
    assert_eq!((back.state, back.settled_why), (State::Open, None));
    desk.choose(&card, "Merge").unwrap();
    let item = desk.store.item(item).unwrap();
    assert_eq!((item.state, &item.commit_sha), (ItemState::Succeeded, &shipped.commit_sha));
    let verdict = desk.store.merge_verdict(&item).unwrap();
    assert!(matches!(verdict, Some(MergeVerdict::Granted { .. })));
}

#[test]
fn a_referent_must_be_thin_and_about_something_that_exists() {
    let desk = Desk::new();
    let told = |question: &str, change: fn(&mut Referent)| {
        desk.ask(question, change).unwrap_err().to_string()
    };
    assert!(told("", |_| {}).contains("the question is empty"));
    assert!(told(&"q".repeat(301), |_| {}).contains("the card agent reads the item, diff and PR"));
    assert!(told("Why?", |r| r.note = Some("n".repeat(1501))).contains("what only you know"));
    assert_eq!(told("Why?", |r| r.item = Some(9)), "no item #9");
    assert_eq!(told("Why?", |r| r.blocks = vec![9]), "no item #9");
    assert!(desk.store.cards(true).unwrap().is_empty());
}

#[test]
fn the_example_in_the_prompt_is_a_card_that_passes() {
    let prompt = super::agent::system_prompt(Path::new("/opt/it's here/aeon"));
    assert!(prompt.contains(r"'/opt/it'\''s here/aeon' card write <<'CARD'"), "{prompt}");
    let example = prompt.split("<<'CARD'\n").nth(1).unwrap().split("\nCARD").next().unwrap();
    let desk = Desk::new();
    for name in ["before-login.png", "after-login.png"] {
        desk.shelve("orchestrator", name, &png(390, 844));
    }
    let card = desk.ask("Drop it?", |_| {}).unwrap();
    let (card, notes) = desk.write(&card, example).unwrap();
    assert_eq!(notes, [""; 0]);
    assert_eq!((card.canvas.len(), card.options.len()), (5, 3));
    let listed = prompt.split("[{\"facet\"").nth(1).unwrap().split("]}]").next().unwrap();
    let facets = format!("```facets\n[{{\"facet\"{listed}]}}]\n```");
    let shelf = |_: &str| Ok(None);
    let canvas = read(&facets, "card-1", &Sources { shelf: &shelf, said: &|_| Ok(None) });
    assert_eq!(canvas.blocks, [Block::Facets], "{:?}", canvas.notes);
}
