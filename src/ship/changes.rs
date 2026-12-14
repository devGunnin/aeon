use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::shell::Shell;

// Generic directories like build, target and dist can hold source. Extensions
// like .obj and .pdb also describe assets. Leave those decisions to Git ignores.
const CACHE_DIRS: &[&str] = &[
    ".cache",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".venv",
    ".tox",
    "node_modules",
    ".next",
    ".nuxt",
    ".turbo",
    ".parcel-cache",
    ".gradle",
    ".zig-cache",
    ".dart_tool",
    "CMakeFiles",
];
const OUTPUT_SUFFIXES: &[&str] = &["pyc", "pyo", "class", "beam", "rlib", "o", "tsbuildinfo"];
pub(crate) fn compiler_output(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| OUTPUT_SUFFIXES.contains(&ext))
}

fn generated(path: &Path) -> bool {
    compiler_output(path)
        || path.parent().is_some_and(|parent| {
            parent.iter().filter_map(OsStr::to_str).any(|dir| CACHE_DIRS.contains(&dir))
        })
}

#[derive(Debug, Default)]
pub(super) struct Changes {
    pub files: usize,
    pub outputs: usize,
    paths: Vec<u8>,
}

impl Changes {
    pub fn needs_commit(&self) -> bool {
        self.files > self.outputs
    }

    pub async fn stage(&self, shell: &Shell, dir: &Path) -> Result<()> {
        assert!(self.needs_commit());
        assert_eq!(self.paths.last(), Some(&0));
        // One index transaction, with literal paths from the same Git snapshot.
        let args = ["update-index", "--add", "--remove", "--replace", "-z", "--stdin"];
        shell.git_bytes(dir, &args, Some(&self.paths)).await?;
        Ok(())
    }

    fn include(&mut self, path: &Path) {
        self.paths.extend_from_slice(path.as_os_str().as_bytes());
        self.paths.push(0);
    }
}

pub(super) async fn inspect(shell: &Shell, dir: &Path) -> Result<Changes> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        "--untracked-files=all",
    ];
    let status = shell.git_bytes(dir, &args, None).await?;
    parse(&status)
}

fn parse(status: &[u8]) -> Result<Changes> {
    let mut changes = Changes::default();
    if status.is_empty() {
        return Ok(changes);
    }
    let status = status.strip_suffix(&[0]).context("incomplete Git status")?;
    let mut selected = Vec::new();
    let mut has_deletions = false;
    let mut added = HashSet::new();
    for entry in status.split(|&byte| byte == 0) {
        ensure!(entry.len() > 3 && entry[2] == b' ', "invalid Git status entry");
        let name = &entry[3..];
        let path = Path::new(OsStr::from_bytes(name.strip_suffix(b"/").unwrap_or(name)));
        ensure!(path.is_relative() && path.file_name().is_some(), "invalid Git status path");
        changes.files += 1;
        let untracked = entry.starts_with(b"?? ");
        if untracked && generated(path) {
            changes.outputs += 1;
            continue;
        }
        let deleted = entry.starts_with(b" D ");
        has_deletions |= deleted;
        if has_deletions && untracked {
            added.insert(path);
        }
        selected.push((path, deleted));
    }
    // --replace removes tracked descendants of a replacement file or symlink.
    // Passing them separately would try to follow the new symlink.
    for (path, deleted) in selected {
        if deleted && path.ancestors().skip(1).any(|parent| added.contains(parent)) {
            continue;
        }
        changes.include(path);
    }
    Ok(changes)
}
