use serde_json::{Value, json};

use super::*;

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

/// What a list of claims draws, and what its agent is told.
fn draw_claims(claims: Value, patch: Option<&Patch>) -> (Drawn, Vec<String>) {
    let claims: Vec<Claim> = serde_json::from_value(claims).unwrap();
    let mut notes = Vec::new();
    let drawn = draw(&claims, patch, &mut notes);
    (drawn, notes)
}

/// The reading one claim about a known facet gets, or why it gets none.
fn read(patch: &str, complete: bool, claim: Value) -> Result<Option<Reading>, String> {
    let patch = Patch::parse(patch, complete);
    let key = claim["facet"].as_str().unwrap().to_string();
    let (mut drawn, notes) = draw_claims(json!([claim]), Some(&patch));
    assert!(drawn.of_change && drawn.own.is_empty());
    match notes.into_iter().next() {
        Some(note) => {
            assert!(drawn.known.is_empty(), "what is refused does not show");
            Err(note)
        }
        None => Ok(drawn.known.remove(&key)),
    }
}

fn reading(patch: &str, claim: Value) -> Reading {
    read(patch, true, claim).unwrap().unwrap()
}

fn cite(file: &str, quote: &str) -> Value {
    json!({ "file": file, "quote": quote })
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

#[test]
fn a_facet_is_shown_only_with_a_line_the_diff_has() {
    let quote = ".route(\"/api/cards\", get(card_list))";
    let claim = |file: &str, quote: &str| {
        json!({ "facet": "api", "level": 1, "value": "1 route added",
                "evidence": [cite(file, quote)] })
    };
    let api = reading(PATCH, claim("src/api.rs", quote));
    assert_eq!((api.level, api.basis), (1, Basis::Cited));
    assert_eq!(api.evidence, [Evidence { file: "src/api.rs".into(), at: 6 }]);
    assert_eq!(PATCH.lines().nth(6 - 1).unwrap().trim_start_matches('+').trim(), quote);
    // A leading diff sign is how an agent copies a line; a binary file has none to copy.
    assert!(read(PATCH, true, claim("src/api.rs", &format!("+    {quote}"))).is_ok());
    assert!(read(PATCH, true, claim("logo.png", "")).is_ok());

    let told = |file, quote| read(PATCH, true, claim(file, quote)).unwrap_err();
    assert!(told("src/api.rs", "fn router").contains("no changed line of src/api.rs contains"));
    assert!(told("src/gone.rs", quote).contains("`src/gone.rs` is not a file in the diff"));
    assert!(told("src/api.rs", ")").contains("quote 4 to 200 characters"));
    let bare = json!({ "facet": "api", "level": 2, "value": "1 route added" });
    assert!(read(PATCH, true, bare).unwrap_err().contains("needs evidence"));
    let far = json!({ "facet": "api", "level": 4, "value": "all of it" });
    assert!(read(PATCH, true, far).unwrap_err().contains("level is 0 to 3"));
    let measured = json!({ "facet": "Reach", "level": 1, "value": "tiny" });
    assert!(read(PATCH, true, measured).unwrap_err().contains("Aeon counts it itself"));
}

#[test]
fn nothing_seen_is_a_judgement_that_accounts_for_every_sign() {
    let none = |key: &str| json!({ "facet": key, "level": 0 });
    let data = reading(PATCH, none("data"));
    assert_eq!((data.level, data.value.as_str()), (0, "none seen"));
    assert_eq!(data.basis, Basis::Inferred, "no search proves an absence");
    // A host named in prose is no call out.
    assert!(read(PATCH, true, none("network")).is_ok());

    let told = read(PATCH, true, none("api")).unwrap_err();
    assert!(told.contains("level 0, but there are signs in src/api.rs (`.route("), "{told}");
    let explained = json!({ "facet": "api", "level": 0,
        "evidence": [cite("src/api.rs", "get(card_list)")] });
    assert_eq!(reading(PATCH, explained).value, "none seen");

    assert_eq!(read(PATCH, false, none("data")), Ok(None), "a cut diff proves no absence");
}

#[test]
fn a_sign_the_agent_left_out_is_named_to_it_or_to_the_operator() {
    let patch = adds(&[
        ("a.py", "requests.post(url)"),
        ("b.js", "axios.get(url)"),
        ("index.html", "<script src=\"https://cdn.test/x.js\"></script>"),
    ]);
    let one = json!([cite("a.py", "requests.post(url)")]);
    let none = json!({ "facet": "network", "level": 0, "evidence": one });
    let told = read(&patch, true, none).unwrap_err();
    assert!(told.contains("b.js (`axios.get(url)`), index.html") && !told.contains("a.py"));

    let low = json!({ "facet": "network", "level": 1, "value": "1 call", "evidence": one });
    let low = reading(&patch, low);
    assert_eq!((low.basis, low.missed.files), (Basis::Cited, 2));
    let places: Vec<_> = low.missed.places.iter().map(|at| (at.file.as_str(), at.at)).collect();
    assert_eq!(places, [("b.js", 10), ("index.html", 15)]);

    let no_packages = || json!({ "facet": "deps", "level": 0 });
    let told = read(&patch, true, no_packages()).unwrap_err();
    assert!(told.contains("index.html"), "a script from a CDN is a dependency: {told}");
    for path in ["app/build.gradle.kts", "Pipfile", "pom.xml", "setup.py"] {
        let patch = adds(&[(path, "anything")]);
        assert!(read(&patch, true, no_packages()).is_err(), "{path}");
    }
}

#[test]
fn a_line_that_throws_data_away_cannot_pass_for_a_small_change() {
    let drop = "DROP TABLE users;";
    let patch = adds(&[("db/1.sql", "CREATE INDEX a ON b (c);"), ("db/2.sql", drop)]);
    let says = |level: u8, file: &str, quote: &str, inferred: bool| {
        let said = json!({ "facet": "data", "level": level, "value": "adds 1 index",
            "inferred": inferred, "evidence": [cite(file, quote)] });
        read(&patch, true, said).map(Option::unwrap)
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
    let gone = json!({ "facet": "data", "level": 1, "value": "1 script gone",
        "evidence": [cite("db/2.sql", drop)] });
    assert!(read(&removed, true, gone).is_ok(), "a removed line throws nothing away");
}

#[test]
fn a_judgement_is_marked_as_one() {
    let claim = json!({ "facet": "access", "level": 2, "value": "wider reads", "inferred": true,
        "evidence": [cite("src/api.rs", "get(card_list)")] });
    assert_eq!(reading(PATCH, claim).basis, Basis::Inferred);
}

#[test]
fn a_facet_of_the_agents_own_is_its_judgement_until_it_cites_the_diff() {
    let patch = Patch::parse(PATCH, true);
    let claims = json!([
        { "facet": "Cost", "level": 2, "value": "about 40 euros a month" },
        { "facet": "Reads", "level": 1, "evidence": [cite("src/api.rs", "get(card_list)")] },
        { "facet": "Cost", "level": 1 },
        { "facet": "Lock-in", "level": 1, "evidence": [cite("src/api.rs", "not there")] },
    ]);
    let (drawn, notes) = draw_claims(claims, Some(&patch));
    let own: Vec<_> = drawn
        .own
        .iter()
        .map(|own| (own.label.as_str(), own.reading.value.as_str(), own.reading.basis))
        .collect();
    assert_eq!(
        own,
        [("Cost", "about 40 euros a month", Basis::Inferred), ("Reads", "little", Basis::Cited)]
    );
    assert!(!drawn.of_change, "the change's own facets were not asked for");
    assert!(notes[0].contains("is there already") && notes[1].contains("no changed line"));

    let many: Vec<_> = (0..9).map(|n| json!({ "facet": format!("F{n}"), "level": 1 })).collect();
    let (drawn, notes) = draw_claims(json!(many), None);
    assert_eq!((drawn.own.len(), notes.len()), (8, 1));
}

#[test]
fn without_a_diff_a_known_facet_is_one_more_judgement() {
    let claims = json!([{ "facet": "data", "level": 3, "value": "every export moves" }]);
    let (mut drawn, notes) = draw_claims(claims, None);
    assert_eq!((drawn.own[0].label.as_str(), notes.len()), ("Data", 0));
    assert_eq!(drawn.own[0].reading.basis, Basis::Inferred);
    assert!(!drawn.reads_lines());
    drawn.forget_lines();
    assert_eq!(drawn.own.len(), 1, "another diff says nothing about it");

    let cited = json!([{ "facet": "data", "level": 1, "evidence": [cite("a", "bcde")] }]);
    assert!(draw_claims(cited, None).1[0].contains("there is no diff to cite"));
}

#[test]
fn an_empty_list_asks_for_the_facets_of_the_change() {
    let patch = Patch::parse(PATCH, true);
    assert!(draw_claims(json!([]), Some(&patch)).0.of_change);
    assert_eq!(draw_claims(json!([]), None).0, Drawn::default());
}

#[test]
fn reach_is_counted_and_says_when_the_diff_was_cut() {
    let whole = measure(&Patch::parse(PATCH, true));
    assert_eq!((whole.level, whole.value.as_str()), (1, "3 files, 3 lines"));
    assert_eq!(whole.basis, Basis::Measured);
    assert_eq!(measure(&Patch::parse(PATCH, false)).value, "3+ files, 3+ lines");
}
