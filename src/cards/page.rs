//! Pages the card agent builds itself. Each is a file on the asset shelf, so the operator sees
//! it through the shelf's sandbox and there is no second way to show what an agent made.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

use anyhow::{Context, Result};

use crate::assets::{self, Owner};

pub(super) const PAGE_BYTES: usize = 1024 * 1024;
/// Tells the pages Aeon wrote for a card from the files its agent put beside them.
const PREFIX: &str = "canvas-";
const ENDING: &str = ".html";

/// Goes before every page, so that a bare fragment already looks like a part of the card. The
/// colours are those of web/base.css, and follow the app's theme like the page itself.
const HEAD: &str = "<!doctype html>
<meta charset=\"utf-8\">
<meta name=\"color-scheme\" content=\"light dark\">
<style>
:root {
  --paper: light-dark(#fff, #181918); --soft: light-dark(#f4f4f2, #232422);
  --line: light-dark(#e7e7e4, #30312f); --edge: light-dark(#d8d9d5, #434441);
  --ink: light-dark(#1c1d1b, #f3f3ef); --muted: light-dark(#676963, #a8aaa3);
  --accent: light-dark(#e95112, #ff7338); --tint: light-dark(#fff2e9, #39261d);
}
* { box-sizing: border-box; }
body { margin: 0; color: var(--ink); font: 14px/1.5 Inter, system-ui, sans-serif; }
svg, img, video { display: block; max-width: 100%; height: auto; }
</style>
";

/// A drawing fits the height it was given, however wide the card is.
const DRAWING: &str = "<style>body > svg { width: 100%; height: 100vh; }</style>\n";

pub(super) struct Page {
    /// On the shelf. Named after the content: a page that did not change keeps its file.
    pub path: String,
    html: String,
    title: Option<String>,
}

impl Page {
    pub fn new(dir: &str, word: &str, text: &str, title: Option<String>) -> Result<Page, String> {
        if text.len() > PAGE_BYTES {
            return Err(format!("a page holds {} KB", PAGE_BYTES / 1024));
        }
        let drawing = word == "svg";
        if drawing && !text.contains("<svg") {
            return Err("there is no <svg> element in it".into());
        }
        let html = format!("{HEAD}{}{text}\n", if drawing { DRAWING } else { "" });
        let mut hash = DefaultHasher::new();
        html.hash(&mut hash);
        let path = format!("{dir}/{PREFIX}{:016x}{ENDING}", hash.finish());
        Ok(Page { path, html, title })
    }

    pub fn publish(&self, home: &Path, owner: Owner) -> Result<()> {
        assets::publish(home, owner, &self.path, self.html.as_bytes(), self.title.as_deref())
            .with_context(|| format!("could not put {} on the asset shelf", self.path))
    }
}

/// Whether a page does something once it may. In place it never may.
pub(super) fn has_script(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<script")
}

/// Removes the pages in `dir` that the card no longer shows.
pub(super) fn sweep(home: &Path, owner: Owner, dir: &str, shown: &[&str]) -> Result<()> {
    let old = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or_default();
        name.starts_with(PREFIX) && name.ends_with(ENDING) && !shown.contains(&path)
    };
    assets::unpublish(home, owner, dir, old)
        .with_context(|| format!("could not clear old pages from {dir} on the asset shelf"))
}

#[cfg(test)]
mod tests {
    use super::HEAD;

    #[test]
    fn pages_have_the_colours_of_the_app() {
        let css = include_str!("../../web/base.css");
        let (light, dark) = css.split_once(":root[data-theme=\"dark\"]").unwrap();
        let of = |theme: &str, name: &str| {
            let (_, rest) = theme.split_once(&format!("{name}: ")).unwrap();
            rest.split(';').next().unwrap().to_string()
        };
        for name in ["paper", "soft", "line", "edge", "ink", "muted", "accent", "tint"] {
            let name = format!("--{name}");
            let both = format!("{name}: light-dark({}, {});", of(light, &name), of(dark, &name));
            assert!(HEAD.contains(&both), "{both}");
        }
    }
}
