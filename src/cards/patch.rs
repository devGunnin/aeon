//! A unified diff, read just far enough to check a citation against it.

/// One changed line: where it stands in the patch text, counted from 1, and what it says.
pub(crate) struct Change<'a> {
    pub at: usize,
    pub added: bool,
    pub text: &'a str,
}

impl Change<'_> {
    /// Whether the line holds one of `parts`, which are in lower case.
    pub fn holds(&self, parts: &[&str]) -> bool {
        let text = self.text.to_lowercase();
        parts.iter().any(|part| text.contains(part))
    }
}

#[derive(Default)]
pub(crate) struct PatchFile<'a> {
    pub path: String,
    /// Where the file's own section starts in the patch text.
    pub at: usize,
    pub changes: Vec<Change<'a>>,
}

pub(crate) struct Patch<'a> {
    pub files: Vec<PatchFile<'a>>,
    /// False when the diff was cut short: what it does not show is then unknown.
    pub complete: bool,
}

/// Lines a hunk still holds on each side. Counting them keeps a changed line that looks like
/// a header (`--- a/x` is a removed `-- a/x`) from starting another file.
#[derive(Default)]
struct Hunk {
    old: usize,
    new: usize,
}

impl Hunk {
    fn parse(header: &str) -> Option<Hunk> {
        let mut sides = header.strip_prefix("@@ -")?.split(' ');
        let old = length(sides.next()?)?;
        let new = length(sides.next()?.strip_prefix('+')?)?;
        Some(Hunk { old, new })
    }

    fn is_open(&self) -> bool {
        self.old > 0 || self.new > 0
    }

    /// Takes one line, and whether it is a changed one.
    fn take(&mut self, line: &str) -> bool {
        match line.as_bytes().first() {
            Some(b'+') => self.new = self.new.saturating_sub(1),
            Some(b'-') => self.old = self.old.saturating_sub(1),
            // Not a line of the file: it says there is no newline at its end.
            Some(b'\\') => return false,
            _ => {
                self.old = self.old.saturating_sub(1);
                self.new = self.new.saturating_sub(1);
                return false;
            }
        }
        true
    }
}

/// The length in `12,5`; a bare `12` is one line.
fn length(range: &str) -> Option<usize> {
    range.split_once(',').map_or(Some(1), |(_, count)| count.parse().ok())
}

impl<'a> Patch<'a> {
    pub fn parse(text: &'a str, complete: bool) -> Patch<'a> {
        let mut files: Vec<PatchFile> = Vec::new();
        let mut hunk = Hunk::default();
        for (index, line) in text.lines().enumerate() {
            let at = index + 1;
            if hunk.is_open() {
                if hunk.take(line)
                    && let Some(file) = files.last_mut()
                {
                    file.changes.push(Change {
                        at,
                        added: line.starts_with('+'),
                        text: &line[1..],
                    });
                }
            } else if let Some(names) = line.strip_prefix("diff --git ") {
                let path = header_path(names).unwrap_or(names).to_string();
                files.push(PatchFile { path, at, changes: Vec::new() });
            } else if let Some(opened) = Hunk::parse(line) {
                hunk = opened;
            } else if let Some(path) = line.strip_prefix("+++ b/").or(line.strip_prefix("--- a/"))
                && let Some(file) = files.last_mut()
            {
                // Git ends a name that holds a space with a tab.
                file.path = path.trim_end_matches('\t').to_string();
            }
        }
        Patch { files, complete }
    }

    pub fn file(&self, path: &str) -> Option<&PatchFile<'a>> {
        self.files.iter().find(|file| file.path == path)
    }

    pub fn changed_lines(&self) -> usize {
        self.files.iter().map(|file| file.changes.len()).sum()
    }
}

/// The path in `a/x b/x`, for a section without `+++`: a binary file, a mode change, an empty
/// one. Both halves are the same path, so its middle is known even when the name holds ` b/`.
fn header_path(names: &str) -> Option<&str> {
    let names = names.strip_prefix("a/")?;
    let half = names.len().checked_sub(" b/".len())? / 2;
    let (old, new) = (names.get(..half)?, names.get(half..)?.strip_prefix(" b/")?);
    (old == new).then_some(old)
}

#[cfg(test)]
mod tests {
    use super::Patch;

    const PATCH: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,3 @@
 fn a() {
--- a/decoy.rs
+++ b/decoy.rs
 }
@@ -9 +9,2 @@
-old
+new
+diff --git a/fake b/fake
diff --git a/pic b/x.png b/pic b/x.png
new file mode 100644
Binary files /dev/null and b/pic b/x.png differ
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
\\ No newline at end of file
";

    #[test]
    fn a_changed_line_that_looks_like_a_header_stays_a_changed_line() {
        let patch = Patch::parse(PATCH, true);
        let paths: Vec<_> = patch.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["src/a.rs", "pic b/x.png", "gone.txt"]);
        let lines: Vec<_> = patch.files[0].changes.iter().map(|c| (c.at, c.text)).collect();
        let expected = [
            (7, "-- a/decoy.rs"),
            (8, "++ b/decoy.rs"),
            (11, "old"),
            (12, "new"),
            (13, "diff --git a/fake b/fake"),
        ];
        assert_eq!(lines, expected);
        assert_eq!(patch.changed_lines(), 6);
        assert!(patch.file("decoy.rs").is_none() && patch.file("gone.txt").is_some());
    }

    #[test]
    fn a_broken_patch_is_read_without_a_panic() {
        for text in ["", "@@", "@@ -1", "diff --git ", "@@ -1,9 +1,9 @@\n+é\n", "+++ b/x\n-\n"] {
            Patch::parse(text, false);
        }
    }
}
