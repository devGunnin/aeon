use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::chat_images::tests::png;

const REPORT: &str = "First paint fell from 1,240 ms\nto 90 ms.\n\ntest result: ok. 128 passed";

/// A shelf with two pictures, two recordings, an error page saved as a picture, and two pages.
struct Desk(PathBuf);

impl Desk {
    fn new() -> Desk {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aeon-canvas-{}-{made}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, content) in [
            ("before-login.png", png(1440, 900)),
            ("after-login.png", png(1440, 960)),
            ("login.webm", b"frames".to_vec()),
            ("lost.png", b"<!DOCTYPE html>Not Found".to_vec()),
            ("still.html", b"<h1>Costs</h1>".to_vec()),
            ("runs.html", b"<SCRIPT>go()</SCRIPT>".to_vec()),
        ] {
            fs::write(dir.join(name), content).unwrap();
        }
        Desk(dir)
    }

    fn read(&self, text: &str) -> Canvas {
        let sources = Sources {
            shelf: &|path| crate::assets::open_below(&self.0, path),
            said: &|quote| Ok(proof::holds(REPORT, quote).then_some(Source::Report)),
        };
        read(&plain(text), "card-7", &sources)
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove the canvas fixture: {err}");
        }
    }
}

fn read_one(text: &str) -> Block {
    let canvas = Desk::new().read(text);
    let [block] = canvas.blocks.try_into().expect("one block");
    block
}

fn words(text: &str) -> Block {
    Block::Text { text: text.into() }
}

fn picture(path: &str, size: (usize, usize)) -> Shown {
    Shown { width: Some(size.0), height: Some(size.1), ..Shown::plain(path) }
}

#[test]
fn a_canvas_is_what_the_agent_wrote_in_the_order_it_wrote_it() {
    let canvas = Desk::new().read(
        "\
Sign-ins moved to **cookies**.

| Plan | Cost |
| --- | --- |
| One | 3 |

```compare Login, 1440 px.
before-login.png -> after-login.png
```
![The spinner](login.webm)
More words.
```sides Drop it
+ One table less
  to back up
- No way back.
```
```measure
First paint: 1,240 -> 90 ms
> from 1,240 ms to 90 ms
Requests: 3
```
```quote The test run
test result: ok. 128 passed
```
```diff The line that decides it
- keep
+ drop
```
```rust
fn plain() {}
```
",
    );
    assert_eq!(canvas.notes, [""; 0]);
    let expected = [
        words("Sign-ins moved to **cookies**.\n\n| Plan | Cost |\n| --- | --- |\n| One | 3 |"),
        Block::Pair {
            before: picture("before-login.png", (1440, 900)),
            after: picture("after-login.png", (1440, 960)),
            caption: Some("Login, 1440 px".into()),
        },
        Block::File {
            file: Shown::plain("login.webm"),
            caption: Some("The spinner".into()),
            height: None,
            scripted: false,
        },
        words("More words."),
        Block::Sides {
            title: Some("Drop it".into()),
            pros: vec!["One table less to back up".into()],
            cons: vec!["No way back".into()],
        },
        Block::Measure {
            label: "First paint".into(),
            before: Some(1240.0),
            after: 90.0,
            unit: "ms".into(),
            quote: Some("from 1,240 ms to 90 ms".into()),
            source: Some(Source::Report),
        },
        Block::Measure {
            label: "Requests".into(),
            before: None,
            after: 3.0,
            unit: String::new(),
            quote: None,
            source: None,
        },
        Block::Quote {
            text: "test result: ok. 128 passed".into(),
            caption: Some("The test run".into()),
            source: Some(Source::Report),
        },
        Block::Diff {
            text: "- keep\n+ drop".into(),
            caption: Some("The line that decides it".into()),
        },
        words("```rust\nfn plain() {}\n```"),
    ];
    assert_eq!(canvas.blocks, expected);
}

#[test]
fn nothing_at_all_is_a_canvas_too() {
    for text in ["", "\n  \n", "\u{200b}\u{202e}"] {
        let canvas = Desk::new().read(text);
        assert!(canvas.blocks.is_empty() && canvas.notes.is_empty() && canvas.claims.is_none());
    }
}

#[test]
fn what_cannot_be_shown_stays_on_the_card_with_the_reason() {
    for (text, reason) in [
        ("![](gone.png)", "`gone.png` is not on the asset shelf"),
        ("![](../cards/1/evidence.patch)", "is not on the asset shelf"),
        ("![](/etc/passwd)", "is not on the asset shelf"),
        ("![](lost.png)", "`lost.png` is no picture"),
        ("```compare\nlogin.webm -> login.webm\n```", "are the same file"),
        ("```compare\nbefore-login.png -> login.webm\n```", "two pictures or two recordings"),
        ("```compare\nbefore-login.png\n```", "name two files"),
        ("```compare\n```", "it is empty"),
        ("```measure\nfaster\n```", "write it as"),
        ("```measure\nPaint: 3 s -> 90 ms\n```", "one number is in `s` and the other in `ms`"),
        ("```sides\nGood idea\n```", "start each line with +"),
        ("```facets\n{\"facet\": \"data\"}\n```", "not a JSON list"),
        ("```svg\nno drawing\n```", "no <svg> element"),
        ("```html\n \n```", "it is empty"),
    ] {
        let canvas = Desk::new().read(text);
        let [Block::Broken { why, .. }] = canvas.blocks.as_slice() else {
            panic!("{text} became {:?}", canvas.blocks)
        };
        assert!(why.contains(reason), "`{reason}` is not in: {why}");
        assert!(canvas.notes[0].contains(reason), "the agent hears it too: {:?}", canvas.notes);
        assert!(canvas.pages.is_empty());
    }
}

#[test]
fn one_broken_part_takes_nothing_else_with_it() {
    let canvas = Desk::new().read("Before.\n```measure\nA: 1 ms\nnonsense\nB: 2 ms\n```\nAfter.");
    let broken = canvas.blocks.iter().position(|block| matches!(block, Block::Broken { .. }));
    assert_eq!((canvas.blocks.len(), broken), (5, Some(2)));
}

#[test]
fn words_that_the_worker_never_said_are_not_shown_as_its() {
    let one_off = "```quote\ntest result: ok. 129 passed\n```";
    assert!(matches!(read_one(one_off), Block::Quote { source: None, .. }));

    let canvas = Desk::new().read("```measure\nPaint: 1240 -> 9 ms\n> from 1,240 ms to 90 ms\n```");
    let [Block::Measure { after: 9.0, quote: None, source: None, .. }] = canvas.blocks.as_slice()
    else {
        panic!("{:?}", canvas.blocks)
    };
    assert!(canvas.notes[0].contains("the quote does not say 9"), "{:?}", canvas.notes);
}

#[test]
fn fences_open_and_close_as_they_do_in_markdown() {
    // Longer fences and tildes hold shorter ones, as a page about Markdown needs.
    let Block::Quote { text, .. } = read_one("~~~~QUOTE\n~~~\n```\nin\n~~~~") else { panic!() };
    assert_eq!(text, "~~~\n```\nin");
    let Block::Quote { text, .. } = read_one("  ```quote\nnever closed") else { panic!() };
    assert_eq!(text, "never closed");
    for text in ["````md\n```compare\na -> b\n```\n````", "``` a ` b", "    ```quote\n    x"] {
        assert_eq!(read_one(text), words(text), "code and nothing else");
    }
}

#[test]
fn a_picture_on_a_line_of_its_own_is_shown_and_any_other_is_text() {
    let shown = Block::File {
        file: picture("before-login.png", (1440, 900)),
        caption: None,
        height: None,
        scripted: false,
    };
    for text in ["![](before-login.png)", "  ![ ](.aeon/assets/before-login.png)  "] {
        assert_eq!(read_one(text), shown);
    }
    for text in [
        "See ![it](before-login.png) here",
        "![out](https://example.com/a.png)",
        "![in](data:image/png;base64,AAAA)",
        "![a](a.png) ![b](b.png)",
    ] {
        assert_eq!(read_one(text), words(text));
    }
}

#[test]
fn a_page_is_a_file_of_the_card_with_the_height_it_asks_for() {
    let canvas = Desk::new().read(
        "```html 420 Where the time goes\n<b>90 ms</b>\n```\n```svg\n<svg></svg>\n```\n\
         ```HTML 9000px\n<script>go()</script>\n```\n![](still.html 200)\n![](runs.html)",
    );
    let shown: Vec<_> = canvas
        .blocks
        .iter()
        .map(|block| match block {
            Block::File { file, caption, height, scripted } => {
                assert!(block.page() == Some(&file.path));
                (caption.as_deref(), height.unwrap(), *scripted)
            }
            other => panic!("{other:?}"),
        })
        .collect();
    let expected = [
        (Some("Where the time goes"), 420, false),
        (None, 360, false),
        (None, 1600, true),
        (None, 200, false),
        (None, 360, true),
    ];
    assert_eq!(shown, expected);
    let paths: Vec<&str> = canvas.pages.iter().map(|page| page.path.as_str()).collect();
    assert_eq!(paths.len(), 3, "the other two are on the shelf already");
    assert!(paths.iter().all(|path| path.starts_with("card-7/canvas-") && path.ends_with(".html")));

    let again = Desk::new().read("```html 90 Another height\n<b>90 ms</b>\n```");
    assert_eq!(again.pages[0].path, paths[0], "the same page is the same file");
}

#[test]
fn facets_stand_where_they_are_asked_for_once() {
    let canvas = Desk::new()
        .read("```facets\n```\nWords.\n```facets\n[{\"facet\": \"Cost\", \"level\": 1}]\n```");
    assert_eq!(canvas.blocks, [Block::Facets, words("Words.")]);
    assert_eq!(canvas.claims.unwrap().len(), 1);
}

#[test]
fn a_canvas_without_end_is_cut_and_says_so() {
    let pages = Desk::new().read(&"```html\nx\n```\n".repeat(MAX_PAGES + 1));
    assert_eq!(pages.pages.len(), MAX_PAGES);
    assert!(matches!(pages.blocks.last(), Some(Block::Broken { .. })));

    let blocks = Desk::new().read(&"```diff\n+x\n```\n".repeat(MAX_BLOCKS + 50));
    assert_eq!((blocks.blocks.len(), blocks.notes.len()), (MAX_BLOCKS, 1));
    assert!(matches!(blocks.blocks.last(), Some(Block::Broken { what, .. }) if what == "the rest"));

    let large = format!("```html\n{}\n```", "x".repeat(crate::cards::page::PAGE_BYTES + 1));
    assert!(matches!(read_one(&large), Block::Broken { why, .. } if why == "a page holds 1024 KB"));
}

#[test]
fn characters_that_hide_or_turn_text_around_are_taken_out() {
    let canvas =
        Desk::new().read("ok \u{202e}deliaf\u{200b}\u{1b}[31m\n```quote a\u{202e}b\nx\u{7}\n```");
    let expected = [
        words("ok deliaf[31m"),
        Block::Quote { text: "x".into(), caption: Some("ab".into()), source: None },
    ];
    assert_eq!(canvas.blocks, expected);
}
