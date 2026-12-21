//! Linux can inspect ignored files through pinned /proc descriptors.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::new_file::open_beneath;

const OUTPUT_SUFFIXES: &[&str] = &["pyc", "pyo", "class", "beam", "rlib", "o", "tsbuildinfo"];
const CACHE_TAG_NAME: &str = "CACHEDIR.TAG";

fn compiler_output(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| OUTPUT_SUFFIXES.contains(&ext))
}

pub(super) fn status_retention_reason(dir: &Path, status: &[u8]) -> Result<Option<&'static str>> {
    let status = status.strip_suffix(&[0]).context("incomplete Git status")?;
    let root = open_directory(dir).with_context(|| format!("could not open {}", dir.display()))?;
    for entry in status.split(|&byte| byte == 0) {
        ensure!(entry.len() > 3 && entry[2] == b' ', "invalid Git status entry");
        let Some(name) = entry.strip_prefix(b"!! ") else {
            return Ok(Some("contains local files or changes"));
        };
        let directory = name.strip_suffix(b"/");
        let path = Path::new(OsStr::from_bytes(directory.unwrap_or(name)));
        ensure!(
            path.file_name().is_some()
                && path.components().all(|part| matches!(part, Component::Normal(_))),
            "invalid Git status path"
        );
        if !disposable_ignored(&root, path, directory.is_some())
            .with_context(|| format!("could not classify ignored path {}", path.display()))?
        {
            return Ok(Some("contains ignored files that Aeon preserves"));
        }
    }
    Ok(None)
}

fn disposable_ignored(root: &File, path: &Path, directory: bool) -> io::Result<bool> {
    if directory {
        let dir = open_beneath(root, path, libc::O_DIRECTORY)?;
        if path.file_name() == Some(OsStr::new("target")) {
            let manifest = path.with_file_name("Cargo.toml");
            if open_beneath(root, &manifest, libc::O_PATH)
                .is_ok_and(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
            {
                return cargo_target(dir);
            }
        }
        disposable_directory(dir)
    } else {
        Ok(compiler_output(path) && open_beneath(root, path, libc::O_PATH)?.metadata()?.is_file())
    }
}

fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)
}

fn descriptor_path(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

// Cargo's tag alone is not permission to remove arbitrary data. Accept only the
// familiar debug/release layout and recognized build artifacts; anything else
// (including user files placed under target) keeps the entire worktree.
fn cargo_target(dir: File) -> io::Result<bool> {
    let pinned = descriptor_path(&dir);
    let tag = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(pinned.join(CACHE_TAG_NAME))
    {
        Ok(tag) if tag.metadata()?.is_file() => tag,
        Ok(_) => return Ok(false),
        Err(err)
            if matches!(err.kind(), io::ErrorKind::NotFound)
                || err.raw_os_error() == Some(libc::ELOOP) =>
        {
            return Ok(false);
        }
        Err(err) => return Err(err),
    };
    let mut signature = [0; 44];
    if tag.take(44).read_exact(&mut signature).is_err()
        || &signature != b"Signature: 8a477f597d28d172789f06886806bc55\n"
    {
        return Ok(false);
    }
    for entry in fs::read_dir(pinned)? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_file() && matches!(name.to_str(), Some(CACHE_TAG_NAME | ".rustc_info.json")) {
            continue;
        }
        if !kind.is_dir() || !matches!(name.to_str(), Some("debug" | "release" | "tmp")) {
            return Ok(false);
        }
        let profile = open_directory(&entry.path())?;
        if name == "tmp" {
            if fs::read_dir(descriptor_path(&profile))?.next().is_some() {
                return Ok(false);
            }
        } else if !cargo_profile(profile, "")? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn cargo_profile(dir: File, section: &str) -> io::Result<bool> {
    for entry in fs::read_dir(descriptor_path(&dir))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { return Ok(false) };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let allowed = match section {
                "" => {
                    matches!(name, "deps" | "examples" | "build" | "incremental" | ".fingerprint")
                }
                "build" | "incremental" | ".fingerprint" => {
                    (section == "build" && name == "out")
                        || name.rsplit_once('-').is_some_and(|(_, hash)| {
                            hash.len() >= 8 && hash.bytes().all(|byte| byte.is_ascii_alphanumeric())
                        })
                }
                _ => false,
            };
            if !allowed
                || !cargo_profile(
                    open_directory(&entry.path())?,
                    if section.is_empty() { name } else { section },
                )?
            {
                return Ok(false);
            }
        } else if !kind.is_file() || !cargo_artifact(&entry.path(), name, section)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn cargo_artifact(path: &Path, name: &str, section: &str) -> io::Result<bool> {
    if compiler_output(path)
        || matches!(path.extension().and_then(OsStr::to_str), Some("d" | "rmeta" | "so" | "a"))
        || (section.is_empty()
            && matches!(name, ".cargo-lock" | ".cargo-build-lock" | ".cargo-artifact-lock"))
        || (section == "build"
            && matches!(name, "invoked.timestamp" | "output" | "stderr" | "root-output"))
        || (section == "incremental"
            && (matches!(name, "work-products.bin" | "query-cache.bin" | "dep-graph.bin")
                || name.ends_with(".lock")))
        || (section == ".fingerprint"
            && (name == "invoked.timestamp"
                || ["bin-", "lib-", "test-", "dep-", "build-script-", "run-build-script-"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))))
    {
        return Ok(true);
    }
    // Executables are Cargo output only with corresponding dep-info.
    if !path.with_extension("d").is_file() {
        return Ok(false);
    }
    let mut magic = [0; 4];
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    Ok(file.read_exact(&mut magic).is_ok() && magic == *b"\x7fELF")
}

fn disposable_directory(dir: File) -> io::Result<bool> {
    let pinned = descriptor_path(&dir);
    // A tag describes the intended use of a directory, not every file inside it.
    match fs::symlink_metadata(pinned.join(CACHE_TAG_NAME)) {
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    // Keep each descriptor open while its entries use it as their parent path.
    let mut dirs = vec![(fs::read_dir(pinned)?, dir)];
    while let Some((entries, _)) = dirs.last_mut() {
        let Some(entry) = entries.next().transpose()? else {
            dirs.pop();
            continue;
        };
        let name = entry.file_name();
        if name == ".git" || name == CACHE_TAG_NAME {
            return Ok(false);
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let child = open_directory(&entry.path())?;
            dirs.push((fs::read_dir(descriptor_path(&child))?, child));
        } else if !kind.is_file() || !compiler_output(Path::new(&name)) {
            return Ok(false);
        }
    }
    Ok(true)
}
