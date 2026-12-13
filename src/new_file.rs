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

/// The patch for the regular file `name` below `root`, at most `room` bytes of it. An error
/// for what cannot be shown: a link anywhere on the way, a directory, a file that is gone.
pub fn new_file(root: &Path, name: &str, room: usize) -> io::Result<NewFile> {
    assert!(room > 0, "a patch needs room");
    if name.chars().any(char::is_control) {
        // A line break in the name would pass for a line of the patch.
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a control character in a name"));
    }
    let file = open_beneath(root, Path::new(name))?;
    let found = file.metadata()?;
    if !found.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut content = Vec::new();
    file.take(room as u64 + 1).read_to_end(&mut content)?;
    let executable = found.permissions().mode() & 0o111 != 0;
    let mut patch = patch_text(name, &content, executable);
    let cut = content.len() > room || patch.len() > room;
    patch.truncate(room);
    assert!(patch.len() <= room, "the patch stays inside its room");
    Ok(NewFile { patch, cut })
}

/// Opens `name` below `root` one component at a time, following no link: a directory
/// swapped for a link meanwhile makes the open fail, and never leads out of `root`.
fn open_beneath(root: &Path, name: &Path) -> io::Result<File> {
    let outside = || io::Error::new(io::ErrorKind::InvalidInput, "not a path below the root");
    let mut parts = name.components().peekable();
    if parts.peek().is_none() {
        return Err(outside());
    }
    let mut at = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(root)?;
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else { return Err(outside()) };
        // Not blocking: opening a pipe someone left there must not wait for its writer.
        let kind = if parts.peek().is_some() { libc::O_DIRECTORY } else { libc::O_NONBLOCK };
        at = open_at(&at, part, kind)?;
    }
    Ok(at)
}

fn open_at(dir: &File, name: &OsStr, kind: libc::c_int) -> io::Result<File> {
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

fn patch_text(name: &str, content: &[u8], executable: bool) -> Vec<u8> {
    let mode = if executable { "100755" } else { "100644" };
    let mut patch = format!("diff --git a/{name} b/{name}\nnew file mode {mode}\n").into_bytes();
    if content.is_empty() {
        return patch;
    }
    if content[..content.len().min(BINARY_PROBE)].contains(&0) {
        patch.extend(format!("Binary files /dev/null and b/{name} differ\n").bytes());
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
    use super::patch_text;

    fn text(name: &str, content: &[u8]) -> String {
        String::from_utf8(patch_text(name, content, false)).unwrap()
    }

    #[test]
    fn a_new_file_reads_as_git_would_print_it() {
        let head = "diff --git a/a.txt b/a.txt\nnew file mode 100644\n";
        assert_eq!(text("a.txt", b""), head);
        let one = format!("{head}--- /dev/null\n+++ b/a.txt\n@@ -0,0 +1 @@\n+one\n");
        assert_eq!(text("a.txt", b"one\n"), one);
        let open = "--- /dev/null\n+++ b/a.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n\\ No newline at end of file\n";
        assert_eq!(text("a.txt", b"one\ntwo"), format!("{head}{open}"));
        assert!(
            text("a.txt", b"\x7fELF\0").ends_with("Binary files /dev/null and b/a.txt differ\n")
        );
        let script = patch_text("run", b"#!/bin/sh\n", true);
        assert!(script.starts_with(b"diff --git a/run b/run\nnew file mode 100755\n"));
    }
}
