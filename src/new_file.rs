//! A file an agent created and has not added, as the patch `git diff` prints for a new
//! file. Agora reads it itself, so that no link can lead the read out of the worktree.

use std::ffi::{CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path};

/// Git's own test for a binary file: a NUL among its first bytes.
const BINARY_PROBE: usize = 8000;

/// A new file's patch as far as it fits.
#[derive(Debug, PartialEq)]
pub struct NewFile {
    pub patch: Vec<u8>,
    /// The file is larger than the room given: `patch` stops mid-way.
    pub cut: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum DiffKind {
    Auto,
    Text,
    Binary,
}

/// Pins the directory entry under the daemon's worktrees directory before any reads.
pub fn open_worktree(path: &Path) -> io::Result<Option<File>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid item worktree path");
    let parent = path.parent().ok_or_else(invalid)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let opened = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(parent);
    match opened.and_then(|parent| open_at(&parent, name, libc::O_DIRECTORY)) {
        Ok(dir) => Ok(Some(dir)),
        Err(err)
            if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// The patch for the regular file `name` below `root`, at most `room` bytes of it. An error
/// for what cannot be shown: a link anywhere on the way, a directory, a file that is gone.
pub fn new_file(root: &File, name: &str, room: usize, kind: DiffKind) -> io::Result<NewFile> {
    assert!((1..usize::MAX).contains(&room), "a patch needs room and one lookahead byte");
    if name.chars().any(char::is_control) {
        // A line break in the name would pass for a line of the patch.
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a control character in a name"));
    }
    let file = open_beneath(root, Path::new(name))?;
    let found = file.metadata()?;
    if !found.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let (content, binary) = read_content(file, room, kind)?;
    let executable = found.permissions().mode() & 0o100 != 0;
    let mut patch = patch_text(name, &content[..content.len().min(room + 1)], executable, binary);
    let cut = (!binary && content.len() > room) || patch.len() > room;
    patch.truncate(room);
    assert!(patch.len() <= room, "the patch stays inside its room");
    Ok(NewFile { patch, cut })
}

fn read_content(mut file: impl Read, room: usize, kind: DiffKind) -> io::Result<(Vec<u8>, bool)> {
    assert!((1..usize::MAX).contains(&room), "a patch needs room and one lookahead byte");
    let mut content = Vec::new();
    if matches!(kind, DiffKind::Binary) {
        return Ok((content, true));
    }
    if matches!(kind, DiffKind::Auto) {
        file.by_ref().take(BINARY_PROBE as u64).read_to_end(&mut content)?;
        assert!(content.len() <= BINARY_PROBE, "the binary probe is bounded");
        let binary = content.contains(&0);
        if binary || content.len() < BINARY_PROBE {
            return Ok((content, binary));
        }
    }
    let remaining = (room + 1).saturating_sub(content.len());
    file.take(remaining as u64).read_to_end(&mut content)?;
    assert!(content.len() <= (room + 1).max(BINARY_PROBE), "the read is bounded");
    Ok((content, false))
}

/// Opens `name` below `root` one component at a time, following no link: a directory
/// swapped for a link meanwhile makes the open fail, and never leads out of `root`.
fn open_beneath(root: &File, name: &Path) -> io::Result<File> {
    let outside = || io::Error::new(io::ErrorKind::InvalidInput, "not a path below the root");
    let mut parts = name.components().peekable();
    if parts.peek().is_none() {
        return Err(outside());
    }
    let mut at = None;
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else { return Err(outside()) };
        // Not blocking: opening a pipe someone left there must not wait for its writer.
        let kind = if parts.peek().is_some() { libc::O_DIRECTORY } else { libc::O_NONBLOCK };
        at = Some(open_at(at.as_ref().unwrap_or(root), part, kind)?);
    }
    Ok(at.expect("a nonempty path opens at least one component"))
}

fn open_at(dir: &File, name: &OsStr, kind: libc::c_int) -> io::Result<File> {
    assert!(!name.is_empty() && name != "." && name != "..", "one normal component");
    assert!(!name.as_bytes().contains(&b'/'), "one path component at a time");
    let name = CString::new(name.as_bytes())?;
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind;
    // SAFETY: `dir` is an open descriptor, `name` a NUL-terminated string; both outlive the call.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` has just returned this descriptor, and nothing else owns it.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn patch_text(name: &str, content: &[u8], executable: bool, binary: bool) -> Vec<u8> {
    let mode = if executable { "100755" } else { "100644" };
    let mut patch = format!("diff --git a/{name} b/{name}\nnew file mode {mode}\n").into_bytes();
    if binary {
        patch.extend(format!("Binary files /dev/null and b/{name} differ\n").bytes());
        return patch;
    }
    if content.is_empty() {
        return patch;
    }
    let lines = content.split_inclusive(|byte| *byte == b'\n');
    let range = match lines.clone().count() {
        1 => "+1".to_string(),
        count => format!("+1,{count}"),
    };
    patch.extend(format!("--- /dev/null\n+++ b/{name}\n@@ -0,0 {range} @@\n").bytes());
    for line in lines {
        patch.push(b'+');
        patch.extend_from_slice(line);
    }
    if !content.ends_with(b"\n") {
        patch.extend_from_slice(b"\n\\ No newline at end of file\n");
    }
    patch
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{BINARY_PROBE, DiffKind, patch_text, read_content};

    fn text(name: &str, content: &[u8]) -> String {
        String::from_utf8(patch_text(name, content, false, false)).unwrap()
    }

    #[test]
    fn a_new_file_reads_as_git_would_print_it() {
        let head = "diff --git a/a.txt b/a.txt\nnew file mode 100644\n";
        assert_eq!(text("a.txt", b""), head);
        let one = format!("{head}--- /dev/null\n+++ b/a.txt\n@@ -0,0 +1 @@\n+one\n");
        assert_eq!(text("a.txt", b"one\n"), one);
        let open = "--- /dev/null\n+++ b/a.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n\\ No newline at end of file\n";
        assert_eq!(text("a.txt", b"one\ntwo"), format!("{head}{open}"));
        let binary = patch_text("a.txt", b"", false, true);
        assert!(binary.ends_with(b"Binary files /dev/null and b/a.txt differ\n"));
        let script = patch_text("run", b"#!/bin/sh\n", true, false);
        assert!(script.starts_with(b"diff --git a/run b/run\nnew file mode 100755\n"));
    }

    #[test]
    fn a_binary_file_stops_at_the_probe_limit() {
        let room = 512 * 1024;
        let mut bytes = vec![b'x'; room + 2];
        bytes[BINARY_PROBE - 1] = 0;
        let mut file = Cursor::new(&bytes);
        let (content, binary) = read_content(&mut file, room, DiffKind::Auto).unwrap();
        assert!(binary);
        assert_eq!(content.len(), BINARY_PROBE);
        assert_eq!(file.position(), BINARY_PROBE as u64);

        file.set_position(0);
        let (content, binary) = read_content(&mut file, room, DiffKind::Text).unwrap();
        assert!(!binary);
        assert_eq!(content.len(), room + 1);
        assert_eq!(file.position(), (room + 1) as u64);
    }
}
