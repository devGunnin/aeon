use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::context::estimate_tokens;
use crate::store::Store;

impl Store {
    pub(super) fn profile_path(&self, repo: Option<&str>) -> PathBuf {
        self.profile_dir.join(relative_path(repo))
    }

    pub(crate) fn profiled_repos(&self) -> Result<Vec<String>> {
        let path = self.profile_dir.join("repos");
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(err).with_context(|| format!("could not list {}", path.display()));
            }
        };
        let registered: BTreeSet<_> = self.repos()?.into_iter().map(|repo| repo.name).collect();
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry?;
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|file| file.strip_suffix(".md")) else {
                continue;
            };
            if registered.contains(name) && entry.file_type()?.is_file() {
                names.push(name.to_string());
            }
        }
        names.sort_unstable();
        Ok(names)
    }

    pub(super) fn read_profile_file(&self, repo: Option<&str>) -> Result<String> {
        self.read_markdown(&self.profile_path(repo))
    }

    pub(super) fn write_profile_file(&self, repo: Option<&str>, text: &str) -> Result<()> {
        write_markdown(&self.profile_path(repo), text)
    }

    /// A document of the operator, without secrets. One that is not there is empty.
    pub(crate) fn read_markdown(&self, path: &Path) -> Result<String> {
        let load = || -> Result<String> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path);
            let mut file = match file {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
                Err(err) => return Err(err.into()),
            };
            ensure!(file.metadata()?.is_file(), "expected a Markdown file");
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Ok(self.redactor.redact(&text))
        };
        load().with_context(|| format!("could not read {}", path.display()))
    }
}

/// Replaces a document as a whole: a reader finds the old text or the new one.
pub(crate) fn write_markdown(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().expect("a document always has a directory");
    let file = path.file_name().expect("a document always has a filename");
    let temp = parent.join(format!(".{}.tmp", file.to_string_lossy()));
    let write = || -> io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        fs::File::open(parent)?.sync_all()
    };
    write().with_context(|| format!("could not save {}", path.display()))
}

/// Removes a document. One that is not there is removed already.
pub(super) fn remove_markdown(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("could not remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

pub(crate) fn budget_note(repo: Option<&str>, text: &str) -> Option<String> {
    let target = if repo.is_some() { 1000 } else { 1500 };
    let size = estimate_tokens(text);
    (size > target).then(|| format!("Profile is about {size} tokens; condense it toward {target}."))
}

fn relative_path(repo: Option<&str>) -> String {
    match repo {
        Some(repo) => {
            assert!(!repo.is_empty() && !repo.starts_with('.'), "registered repo name");
            assert!(repo.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)));
            format!("repos/{repo}.md")
        }
        None => "global.md".into(),
    }
}

pub(super) fn diff(repo: Option<&str>, base: &str, text: &str) -> String {
    markdown_diff(&format!("profile/{}", relative_path(repo)), base, text)
}

pub(crate) fn markdown_diff(path: &str, base: &str, text: &str) -> String {
    assert_ne!(base, text, "a diff needs a change");
    let old: Vec<_> = base.split_inclusive('\n').collect();
    let new: Vec<_> = text.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(l, r)| l == r).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(l, r)| l == r)
        .count();
    let old = &old[prefix..old.len() - suffix];
    let new = &new[prefix..new.len() - suffix];
    assert_ne!(old, new, "different documents leave a changed hunk");
    let mut diff = format!(
        "--- {path}\n+++ {path}\n@@ -{},{} +{},{} @@\n",
        prefix + usize::from(!old.is_empty()),
        old.len(),
        prefix + usize::from(!new.is_empty()),
        new.len()
    );
    for (mark, lines) in [('-', old), ('+', new)] {
        for line in lines {
            diff.push(mark);
            diff.push_str(line);
            if !line.ends_with('\n') {
                diff.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    diff
}
