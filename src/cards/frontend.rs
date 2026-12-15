//! Which files of a change the operator would see the effect of. A merge that has some and
//! shows no before and after says so.

use serde::{Deserialize, Serialize};

/// What a merge changes of an interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frontend {
    pub files: usize,
    /// The first of them, as an example.
    pub first: String,
}

/// These are looks and pages wherever they lie.
const VIEWS: &[&str] =
    &["css", "scss", "sass", "less", "styl", "html", "htm", "vue", "svelte", "astro", "jsx", "tsx"];
/// These may be anything, and count below one of `FOLDERS` only.
const PARTS: &[&str] = &["js", "mjs", "ts", "svg"];
const FOLDERS: &[&str] = &[
    "web",
    "www",
    "frontend",
    "client",
    "ui",
    "app",
    "public",
    "static",
    "components",
    "views",
    "pages",
    "styles",
];
const TESTS: &[&str] = &["test", "tests", "__tests__", "spec", "e2e", "fixtures"];

impl Frontend {
    /// Goes by names alone, so it can miss an interface or name a page nobody opens.
    pub(super) fn among<'a>(paths: impl Iterator<Item = &'a str>) -> Option<Frontend> {
        let mut found = paths.filter(|path| is_frontend(path));
        let first = found.next()?.to_string();
        Some(Frontend { files: 1 + found.count(), first })
    }
}

fn is_frontend(path: &str) -> bool {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let below = |known: &[&str]| folders.split('/').any(|folder| known.contains(&folder));
    let is_test = name.contains(".test.") || name.contains(".spec.") || below(TESTS);
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    !is_test && (VIEWS.contains(&ending) || (PARTS.contains(&ending) && below(FOLDERS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_an_operator_could_see_is_frontend() {
        for path in ["web/card.css", "web/card.js", "App.tsx", "src/UI/Button.ts", "site/a.HTML"] {
            assert!(is_frontend(path), "{path}");
        }
        let not = ["src/api.rs", "scripts/build.mjs", "tests/web-ui.html", "web/card.test.js"];
        for path in [&not[..], &["README.md", "css", "web/README"]].concat() {
            assert!(!is_frontend(path), "{path}");
        }
        let found = Frontend::among(["src/a.rs", "web/a.css", "web/b.js"].into_iter());
        assert_eq!(found, Some(Frontend { files: 2, first: "web/a.css".into() }));
        assert_eq!(Frontend::among(["src/a.rs"].into_iter()), None);
    }
}
