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
const CACHE_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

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

fn disposable_directory(dir: File) -> io::Result<bool> {
    let pinned = descriptor_path(&dir);
    if has_cache_tag(&pinned.join(CACHE_TAG_NAME))? {
        return Ok(true);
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

pub(super) fn has_cache_tag(path: &Path) -> io::Result<bool> {
    // Inspect the inode without opening it for reading, including for links and special files.
    let tag = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(tag) => tag,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    let metadata = tag.metadata()?;
    if !metadata.is_file() || metadata.len() < CACHE_TAG_SIGNATURE.len() as u64 {
        return Ok(false);
    }
    let mut signature = [0; CACHE_TAG_SIGNATURE.len()];
    match File::open(descriptor_path(&tag))?.read_exact(&mut signature) {
        Ok(()) => Ok(signature == CACHE_TAG_SIGNATURE),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(err) => Err(err),
    }
}
