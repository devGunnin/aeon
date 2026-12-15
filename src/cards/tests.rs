use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::draft::{Body, Draft, MAX_OPTIONS, Offer, Rules};
use super::facets::{Basis, Evidence, measure};
use super::patch::Patch;
use super::proof::{Proof, Shown, Source, Sources, holds};
use super::{Answer, Card, Effect, Kind, MergeVerdict, Referent, State};
use crate::chat_images::tests::png;
use crate::items::Outcome;
use crate::model::{Delivery, Item, ItemState, NewItem, Repo};
use crate::store::Store;

const PATCH: &str = "\
diff --git a/src/api.rs b/src/api.rs
--- a/src/api.rs
+++ b/src/api.rs
@@ -1 +1,2 @@
 fn router() {
+    .route(\"/api/cards\", get(card_list))
diff --git a/docs/guide.md b/docs/guide.md
--- a/docs/guide.md
+++ b/docs/guide.md
@@ -1 +1 @@
-See http://old.test
+See https://new.test
diff --git a/logo.png b/logo.png
new file mode 100644
Binary files /dev/null and b/logo.png differ
";

fn check_as(kind: Kind, card: Value, patch: Option<&Patch>) -> Result<Body, Vec<String>> {
    let fixed: Vec<&str> = kind.fixed().iter().map(|(label, ..)| *label).collect();
    let (min_options, max_options) = kind.offers();
    let shelf = Shelf::new();
    let sources = Sources {
        shelf: &|path| shelf.open(path),
        said: &|quote| Ok(holds(REPORT, quote).then_some(Source::Report)),
    };
    let rules = Rules { fixed: &fixed, min_options, max_options, patch, sources };
    serde_json::from_value::<Draft>(card).unwrap().check(&rules)
}

const REPORT: &str = "First paint fell from 1,240 ms\nto 90 ms.\n\ntest result: ok. 128 passed";

/// Two pictures, a recording, an error page saved as a picture, and a page.
struct Shelf(std::path::PathBuf);

impl Shelf {
    fn new() -> Shelf {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let name =
            format!("aeon-proof-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        for (name, content) in [
            ("before-login.png", png(1440, 900)),
            ("after-login.png", png(1440, 960)),
            ("login.webm", b"frames".to_vec()),
            ("lost.png", b"<!DOCTYPE html>Not Found".to_vec()),
            ("page.html", b"<script>".to_vec()),
        ] {
            fs::write(dir.join(name), content).unwrap();
        }
        Shelf(dir)
    }

    fn open(&self, path: &str) -> std::io::Result<Option<fs::File>> {
        crate::assets::open_below(&self.0, path)
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove the proof fixture: {err}");
        }
    }
}

fn prove(proof: Value) -> Result<Vec<Proof>, String> {
    let card = json!({ "title": "Ship it?", "proof": proof });
    check_as(Kind::Merge, card, None).map(|body| body.proof).map_err(|errors| errors.join("\n"))
}

#[test]
fn evidence_is_files_that_are_there_and_words_that_say_where_they_are_from() {
    let proof = prove(json!([
        { "before": "before-login.png", "after": "after-login.png", "caption": "The inbox, 1440 px." },
        { "file": "login.webm" },
        { "measure": "First paint", "before": 1240, "after": 90, "unit": "ms",
          "quote": "from 1,240 ms to 90 ms" },
        { "quote": "test result: ok. 129 passed\n" },
    ]))
    .unwrap();
    let shown = |path: &str, size: Option<(usize, usize)>| Shown {
        path: path.into(),
        width: size.map(|size| size.0),
        height: size.map(|size| size.1),
        moves: false,
    };
    let expected = [
        Proof::Pair {
            before: shown("before-login.png", Some((1440, 900))),
            after: shown("after-login.png", Some((1440, 960))),
            caption: Some("The inbox, 1440 px".into()),
        },
        Proof::File { file: shown("login.webm", None), caption: None },
        Proof::Measure {
            label: "First paint".into(),
            before: Some(1240.0),
            after: 90.0,
            unit: "ms".into(),
            quote: Some("from 1,240 ms to 90 ms".into()),
            source: Some(Source::Report),
        },
        // One digit off: accepted, but not as the worker's words.
        Proof::Quote { text: "test result: ok. 129 passed".into(), caption: None, source: None },
    ];
    assert_eq!(proof, expected);
    assert_eq!(prove(json!([])).unwrap(), [], "a card without evidence is still a card");
}

#[test]
fn evidence_that_cannot_be_shown_is_sent_back_with_the_reason() {
    for (piece, part) in [
        (json!({ "file": "gone.png" }), "`gone.png` is not on the asset shelf"),
        (json!({ "file": "../cards/1/evidence.patch" }), "is not on the asset shelf"),
        (json!({ "file": "/etc/passwd" }), "is not on the asset shelf"),
        (json!({ "file": "lost.png" }), "`lost.png` is no picture"),
        (json!({ "before": "before-login.png", "after": "before-login.png" }), "are the same file"),
        (
            json!({ "before": "before-login.png", "after": "login.webm" }),
            "two pictures or two recordings",
        ),
        (json!({ "before": "before-login.png" }), "give `before` and `after` files"),
        (json!({ "file": "login.webm", "quote": "ok" }), "give `before` and `after` files"),
        (json!({ "measure": "Speed", "before": 2 }), "with the number `after`"),
        (json!({ "measure": "Speed", "after": 1e300 }), "no measurement is that large"),
        (
            json!({ "measure": "Paint", "before": 1240, "after": 9, "quote": "from 1,240 ms to 90 ms" }),
            ".quote: does not say 9; copy the words that do",
        ),
        (json!({ "quote": "\n".repeat(3) }), ".quote is empty"),
        (json!({ "quote": "x\n".repeat(9) }), ".quote has 9 lines, at most 8"),
        (json!({ "quote": "\u{1b}[31mfailed" }), ".quote must be plain text"),
        (json!({ "quote": "ok \u{202e}deliaf" }), ".quote must be plain text"),
        (json!({ "file": "login.webm", "caption": "c".repeat(81) }), ".caption has 81 characters"),
    ] {
        let told = prove(json!([piece])).unwrap_err();
        assert!(told.starts_with("proof[0]") && told.contains(part), "`{part}` is not in: {told}");
    }
    let many = prove(json!([{ "quote": "a" }, { "quote": "b" }, { "quote": "c" },
        { "quote": "d" }, { "quote": "e" }]));
    assert!(many.unwrap_err().contains("at most 4 pieces"));
}

#[test]
fn reasons_stand_on_the_card_or_on_each_way_to_go() {
    let card = json!({
        "title": "Per key, or per plan?",
        "about": " What a client may send in a minute. ",
        "options": [
            { "label": "Per key", "pros": ["Ships today."], "cons": ["Big plans hit it first"] },
            { "label": "Per plan", "detail": "a day more" },
        ],
    });
    let body = check_as(Kind::Decision, card, None).unwrap();
    assert_eq!(body.about.as_deref(), Some("What a client may send in a minute."));
    let per_key = Offer {
        label: "Per key".into(),
        detail: String::new(),
        pros: vec!["Ships today".into()],
        cons: vec!["Big plans hit it first".into()],
    };
    assert_eq!(body.options[0], per_key);
    assert!(body.pros.is_empty() && body.cons.is_empty() && body.proof.is_empty());
}

/// The facets of a merge card that claims `facets` about [`PATCH`].
fn read(facets: Value, complete: bool) -> Result<Body, Vec<String>> {
    let patch = Patch::parse(PATCH, complete);
    check_as(Kind::Merge, json!({ "title": "Ship it?", "facets": facets }), Some(&patch))
}

fn refusal(result: Result<Body, Vec<String>>) -> String {
    result.expect_err("the card must be refused").join("\n")
}

#[test]
fn a_refused_card_is_told_everything_that_is_wrong_with_it_at_once() {
    let card = json!({
        "title": "t".repeat(90),
        "about": "a".repeat(161),
        "pros": ["fine.", "two\nlines", "", "\u{202e}gnp.exe"],
        "options": [{ "label": "You decide", "cons": ["c".repeat(81)] },
                    { "label": "Wait", "detail": "d".repeat(81) }],
        "suggest": "Nothing",
        "proof": [{ "file": "gone.webp" }],
    });
    let told = refusal(check_as(Kind::Decision, card, None));
    for part in [
        "title has 90 characters, at most 72",
        "about has 161 characters, at most 160",
        "pros[1] must be one line of plain text",
        "pros[2] is empty",
        "pros[3] must be one line of plain text",
        "pros: at most 3",
        "options[0].cons[0] has 81 characters, at most 80",
        "options[1].detail has 81 characters, at most 80",
        "options: `You decide` is there already",
        "suggest: `Nothing` is not the label of an option",
        "proof[0]: `gone.webp` is not on the asset shelf",
    ] {
        assert!(told.contains(part), "missing `{part}` in:\n{told}");
    }
}

#[test]
fn every_kind_takes_only_the_answers_it_has_room_for() {
    let offers = |count: usize| -> Value {
        let offers: Vec<_> = (0..count).map(|n| json!({ "label": format!("Way {n}") })).collect();
        json!({ "title": "Which way?", "options": offers })
    };
    let takes = |kind, count| check_as(kind, offers(count), None).is_ok();
    let counts = |kind| (0..=MAX_OPTIONS + 1).filter(|n| takes(kind, *n)).collect::<Vec<_>>();
    assert_eq!(counts(Kind::Decision), [2, 3, 4]);
    assert_eq!(counts(Kind::Question), [2, 3, 4]);
    assert_eq!(counts(Kind::Merge), [0, 1, 2], "Merge and Not yet are always there");
    assert_eq!(counts(Kind::Profile), [0]);
}

#[test]
fn a_facet_is_shown_only_with_a_line_the_diff_has() {
    let quote = ".route(\"/api/cards\", get(card_list))";
    let claim = |file: &str, quote: &str| {
        json!({ "api": { "level": 1, "value": "1 route added",
                         "evidence": [{ "file": file, "quote": quote }] } })
    };
    let body = read(claim("src/api.rs", quote), true).unwrap();
    let api = &body.facets["api"];
    assert_eq!((api.level, api.basis), (1, Basis::Cited));
    assert_eq!(api.evidence, [Evidence { file: "src/api.rs".into(), at: 6 }]);
    assert_eq!(PATCH.lines().nth(6 - 1).unwrap().trim_start_matches('+').trim(), quote);
    // A leading diff sign is how an agent copies a line; a binary file has none to copy.
    assert!(read(claim("src/api.rs", &format!("+    {quote}")), true).is_ok());
    assert!(read(claim("logo.png", ""), true).is_ok());

    let told = |file, quote| refusal(read(claim(file, quote), true));
    assert!(told("src/api.rs", "fn router").contains("no changed line of src/api.rs contains"));
    assert!(told("src/gone.rs", quote).contains("`src/gone.rs` is not a file in the diff"));
    assert!(told("src/api.rs", ")").contains("quote 4 to 200 characters"));
    let bare = json!({ "api": { "level": 2, "value": "1 route added" } });
    assert!(refusal(read(bare, true)).contains("needs evidence"));
    let unknown = json!({ "vibes": { "level": 1, "value": "good" } });
    assert!(refusal(read(unknown, true)).contains("facets.vibes: not a facet"));
    let measured = json!({ "reach": { "level": 1, "value": "tiny" } });
    assert!(refusal(read(measured, true)).contains("facets.reach: not a facet"));
}

#[test]
fn nothing_seen_is_a_judgement_that_accounts_for_every_sign() {
    let none = |key: &str| json!({ key: { "level": 0 } });
    let data = read(none("data"), true).unwrap().facets["data"].clone();
    assert_eq!((data.level, data.value.as_str()), (0, "none seen"));
    assert_eq!(data.basis, Basis::Inferred, "no search proves an absence");
    // A host named in prose is no call out.
    assert!(read(none("network"), true).is_ok());

    let told = refusal(read(none("api"), true));
    assert!(told.contains("level 0, but there are signs in src/api.rs (`.route("), "{told}");
    let explained = json!({ "api": { "level": 0,
        "evidence": [{ "file": "src/api.rs", "quote": "get(card_list)" }] } });
    assert_eq!(read(explained, true).unwrap().facets["api"].value, "none seen");

    assert!(read(none("data"), false).unwrap().facets.is_empty(), "a cut diff proves no absence");
}

/// A diff that adds each line to a file of its own.
fn adds(files: &[(&str, &str)]) -> String {
    let section = |(path, line): &(&str, &str)| {
        format!(
            "diff --git a/{path} b/{path}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+{line}\n"
        )
    };
    files.iter().map(section).collect()
}

fn claim(patch: &str, key: &str, claim: Value) -> Result<super::facets::Reading, String> {
    let card = json!({ "title": "Ship it?", "facets": { key: claim } });
    let body = check_as(Kind::Merge, card, Some(&Patch::parse(patch, true)));
    body.map(|body| body.facets[key].clone()).map_err(|errors| errors.join("\n"))
}

#[test]
fn a_sign_the_agent_left_out_is_named_to_it_or_to_the_operator() {
    let patch = adds(&[
        ("a.py", "requests.post(url)"),
        ("b.js", "axios.get(url)"),
        ("index.html", "<script src=\"https://cdn.test/x.js\"></script>"),
    ]);
    let cite = |file: &str, quote: &str| json!({ "file": file, "quote": quote });
    let one = json!([cite("a.py", "requests.post(url)")]);
    let told = claim(&patch, "network", json!({ "level": 0, "evidence": one })).unwrap_err();
    assert!(told.contains("b.js (`axios.get(url)`), index.html") && !told.contains("a.py"));

    let low = json!({ "level": 1, "value": "1 call", "evidence": one });
    let low = claim(&patch, "network", low).unwrap();
    assert_eq!((low.basis, low.missed.files), (Basis::Cited, 2));
    let places: Vec<_> = low.missed.places.iter().map(|at| (at.file.as_str(), at.at)).collect();
    assert_eq!(places, [("b.js", 10), ("index.html", 15)]);

    let told = claim(&patch, "deps", json!({ "level": 0 })).unwrap_err();
    assert!(told.contains("index.html"), "a script from a CDN is a dependency: {told}");
    for path in ["app/build.gradle.kts", "Pipfile", "pom.xml", "setup.py"] {
        let patch = adds(&[(path, "anything")]);
        assert!(claim(&patch, "deps", json!({ "level": 0 })).is_err(), "{path}");
    }
}

#[test]
fn a_line_that_throws_data_away_cannot_pass_for_a_small_change() {
    let drop = "DROP TABLE users;";
    let patch = adds(&[("db/1.sql", "CREATE INDEX a ON b (c);"), ("db/2.sql", drop)]);
    let says = |level: u8, file: &str, quote: &str, inferred: bool| {
        let evidence = json!([{ "file": file, "quote": quote }]);
        let (value, key) = ("adds 1 index", "data");
        let said = json!({ "level": level, "value": value, "inferred": inferred,
            "evidence": evidence });
        claim(&patch, key, said)
    };
    let hidden = says(3, "db/1.sql", "CREATE INDEX", false).unwrap_err();
    assert!(hidden.contains("cite the line that throws data away: db/2.sql"), "{hidden}");
    let small = says(1, "db/2.sql", drop, false).unwrap_err();
    assert!(small.contains("throws data away: level 3, or \"inferred\""), "{small}");
    assert!(says(0, "db/2.sql", drop, false).is_err());
    assert_eq!(says(1, "db/2.sql", drop, true).unwrap().basis, Basis::Inferred);
    assert_eq!(says(3, "db/2.sql", drop, false).unwrap().missed.files, 1);

    let removed =
        adds(&[("db/2.sql", drop)]).replace("+DROP", "-DROP").replace("-0,0 +1", "-1 +0,0");
    let gone = json!({ "level": 1, "value": "1 script gone",
        "evidence": [{ "file": "db/2.sql", "quote": drop }] });
    assert!(claim(&removed, "data", gone).is_ok(), "a removed line throws nothing away");
}

#[test]
fn a_judgement_is_marked_as_one() {
    let claim = json!({ "access": { "level": 2, "value": "wider reads", "inferred": true,
        "evidence": [{ "file": "src/api.rs", "quote": "get(card_list)" }] } });
    assert_eq!(read(claim, true).unwrap().facets["access"].basis, Basis::Inferred);
}

#[test]
fn reach_is_counted_and_says_when_the_diff_was_cut() {
    let whole = measure(&Patch::parse(PATCH, true));
    assert_eq!((whole.level, whole.value.as_str()), (1, "3 files, 3 lines"));
    assert_eq!(whole.basis, Basis::Measured);
    assert_eq!(measure(&Patch::parse(PATCH, false)).value, "3+ files, 3+ lines");
}

struct Desk {
    store: Store,
}

impl Desk {
    fn new() -> Desk {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let repo = Repo {
            name: "demo".into(),
            path: "/work/demo".into(),
            base: "main".into(),
            delivery: Delivery::Local,
        };
        store.add_repo(&repo).unwrap();
        Desk { store }
    }

    fn queue(&self, after: &[i64]) -> i64 {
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

    fn succeed(&self, id: i64, commit: &str) -> Item {
        assert!(self.store.start_item(id).unwrap());
        let outcome = Outcome { commit_sha: Some(commit.into()), ..Outcome::default() };
        self.store.finish_item(id, ItemState::Succeeded, &outcome).unwrap()
    }

    fn ask(&self, question: &str, change: impl FnOnce(&mut Referent)) -> anyhow::Result<Card> {
        let mut asked = Referent { question: question.into(), ..Referent::default() };
        change(&mut asked);
        self.store.raise_card(&asked).map(|(card, _)| card)
    }

    fn merge_card(&self, item: i64) -> Card {
        self.ask("Merge it?", |asked| (asked.item, asked.merge) = (Some(item), true)).unwrap()
    }

    fn choose(&self, card: &Card, label: &str) -> anyhow::Result<Card> {
        let answer = Answer::Choice { label: label.into(), revision: card.revision };
        self.store.resolve_card(card.id, &answer)
    }

    /// What the orchestrator still has to hear.
    fn events(&self) -> Vec<String> {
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
    let text = json!({ "title": "Left or right?", "options": [{ "label": "Left" },
        { "label": "Right" }] });
    let written = desk.store.write_card(card.id, Path::new("/none"), &text.to_string()).unwrap();
    assert_eq!((written.title.as_deref(), written.revision), (Some("Left or right?"), 1));
    let labels: Vec<_> = written.options.iter().map(|choice| choice.label.as_str()).collect();
    assert_eq!(labels, ["Left", "Right", "You decide"]);

    let stale = desk.choose(&card, "You decide").unwrap_err();
    assert!(stale.to_string().contains("changed while you were reading"), "{stale}");
    assert!(desk.choose(&written, "Up").unwrap_err().to_string().contains("no option `Up`"));
    let settled = desk.choose(&written, "Right").unwrap();
    assert_eq!(settled.state, State::Resolved);
    let late = desk.store.write_card(card.id, Path::new("/none"), &text.to_string()).unwrap_err();
    assert_eq!(late.to_string(), "card c1 is already resolved");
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
    assert_eq!((named.kind, named.blocks), (Kind::Decision, vec![other]));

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
    let mut card: Value = serde_json::from_str(example).unwrap();
    card.as_object_mut().unwrap().remove("facets");
    card["options"].as_array_mut().unwrap().push(json!({ "label": "Keep it" }));
    check_as(Kind::Decision, card, None).unwrap();
}
