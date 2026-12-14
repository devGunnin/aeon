//! Decide whether Git may remove a finished worktree.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::new_file::open_beneath;
use crate::shell::Shell;

const OUTPUT_SUFFIXES: &[&str] = &["pyc", "pyo", "class", "beam", "rlib", "o", "tsbuildinfo"];
const CACHE_TAG_NAME: &str = "CACHEDIR.TAG";
const CACHE_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

fn compiler_output(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| OUTPUT_SUFFIXES.contains(&ext))
}

/// Remove a disposable tree or return the reason it must stay.
pub(crate) async fn remove_if_disposable(
    shell: &Shell,
    checkout: &Path,
    dir: &Path,
) -> Result<Option<&'static str>> {
    if let Some(why) = retention_reason(shell, dir).await? {
        return Ok(Some(why));
    }
    remove(shell, checkout, dir).await?;
    Ok(None)
}

pub(crate) async fn remove(shell: &Shell, checkout: &Path, dir: &Path) -> Result<()> {
    let git_dir = shell.git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    check_operation(Path::new(&git_dir))?;
    // Status and worktree remove both trust assume-unchanged and skip-worktree entries.
    let entries = shell.git_bytes(dir, &["ls-files", "-v", "-z"], None).await?;
    ensure!(
        entries.split(|&b| b == 0).filter(|e| !e.is_empty()).all(|e| e.starts_with(b"H ")),
        "the index contains entries that may hide local changes"
    );
    let dir = dir.to_str().context("the worktree path is not UTF-8")?;
    // Git's final check must see untracked files created after the earlier status check.
    let remove = ["-c", "status.showUntrackedFiles=normal", "worktree", "remove", dir];
    shell.git(checkout, &remove).await?;
    Ok(())
}

fn check_operation(git_dir: &Path) -> Result<()> {
    ensure!(git_dir.is_absolute(), "Git returned a relative metadata path");
    for operation in [
        "BISECT_START",
        "MERGE_AUTOSTASH",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        ensure!(!git_dir.join(operation).try_exists()?, "Git operation in progress ({operation})");
    }
    Ok(())
}

async fn retention_reason(shell: &Shell, dir: &Path) -> Result<Option<&'static str>> {
    // Matching mode summarizes ignored trees without hiding matches under an unignored parent.
    let args = [
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        "--untracked-files=normal",
        "--ignored=matching",
    ];
    let status = shell.git_bytes(dir, &args, None).await?;
    if status.is_empty() {
        return Ok(None);
    }
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || status_retention_reason(&dir, &status))
        .await
        .context("checking ignored worktree output stopped")?
}

fn status_retention_reason(dir: &Path, status: &[u8]) -> Result<Option<&'static str>> {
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

fn has_cache_tag(path: &Path) -> io::Result<bool> {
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

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{retention_reason, status_retention_reason};
    use crate::shell::Shell;
    use anyhow::Result;

    struct Fixture(PathBuf);

    impl Fixture {
        async fn new(shell: &Shell, excludes: &str) -> Result<Self> {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let dir =
                std::env::temp_dir().join(format!("aeon-status-{}-{stamp}", std::process::id()));
            fs::create_dir(&dir)?;
            let fixture = Self(dir);
            shell.git(&fixture.0, &["init", "-q", "--template="]).await?;
            fs::create_dir_all(fixture.0.join(".git/info"))?;
            fs::write(fixture.0.join(".git/info/exclude"), excludes)?;
            Ok(fixture)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(err) = fs::remove_dir_all(&self.0) {
                eprintln!("could not remove Git status fixture: {err}");
            }
        }
    }

    #[test]
    fn status_retention_reason_requires_recognized_ignored_paths() {
        let dir = Path::new(".");
        for status in [
            b"?? target/\0".as_slice(),
            b"?? output.o\0",
            b" M target/tracked.o\0",
            b"A  output.o\0",
            b"!! target\0",
            b"!! pkg/local.conf\0",
            b"!! pkg/.env\0",
            b"!! node_modules/.env\0",
        ] {
            assert!(status_retention_reason(dir, status).unwrap().is_some(), "{status:?}");
        }
        assert!(status_retention_reason(dir, b"!! target/").is_err());
        assert!(status_retention_reason(dir, b"!! ../target/\0").is_err());
    }

    #[tokio::test]
    async fn ignored_cache_tags_apply_to_any_directory_name() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/target/\n/compiler-cache/\n").await?;
        let dir = &fixture.0;
        assert!(retention_reason(&shell, dir).await?.is_none());

        for name in ["target", "compiler-cache"] {
            let cache = dir.join(name);
            fs::create_dir_all(cache.join("debug"))?;
            fs::write(cache.join("CACHEDIR.TAG"), CACHE_TAG)?;
            fs::write(cache.join("debug/linker-map"), "arbitrary output")?;
            fs::write(cache.join(".rustc_info.json"), "{}")?;
            assert!(retention_reason(&shell, dir).await?.is_none(), "{name}");
        }

        let untracked = dir.join("untracked-cache");
        fs::create_dir(&untracked)?;
        fs::write(untracked.join("CACHEDIR.TAG"), CACHE_TAG)?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        Ok(())
    }

    const CACHE_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# Cache directory\n";

    #[tokio::test]
    async fn untagged_ignored_directories_preserve_private_files() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/build/\nobject-output/\n.env\n*.o\n").await?;
        let dir = &fixture.0;
        let build = dir.join("build");
        fs::create_dir_all(build.join("debug"))?;
        fs::write(build.join("debug/output.o"), "object output")?;
        assert!(retention_reason(&shell, dir).await?.is_none());

        let unusual = dir.join(OsStr::from_bytes(b"pkg\n\xff"));
        fs::create_dir_all(unusual.join("object-output"))?;
        fs::write(unusual.join("object-output/other.o"), "object output")?;
        assert!(retention_reason(&shell, dir).await?.is_none());

        let private = build.join(".env");
        fs::write(&private, "PRIVATE=local\n")?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        assert_eq!(fs::read_to_string(&private)?, "PRIVATE=local\n");
        assert_eq!(fs::read_to_string(build.join("debug/output.o"))?, "object output");
        fs::remove_file(&private)?;

        let source = build.join("source.rs");
        fs::write(&source, "fn main() {}\n")?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        fs::remove_file(&source)?;

        fs::create_dir(dir.join("nested"))?;
        fs::write(dir.join("nested/output.o"), "")?;
        assert!(retention_reason(&shell, dir).await?.is_none());
        let private = dir.join("nested/.env");
        fs::write(&private, "")?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        fs::remove_file(&private)?;

        shell.git(dir, &["add", "-f", "nested/output.o"]).await?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn invalid_and_symlinked_cache_tags_leave_ignored_directories_intact() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/target/\n/build/\n").await?;
        let dir = &fixture.0;
        let tag = dir.join("build/CACHEDIR.TAG");
        let private = dir.join("build/.env");
        fs::create_dir(dir.join("build"))?;
        fs::write(&private, "PRIVATE=local\n")?;
        fs::write(&tag, format!("# Wrong offset\n{CACHE_TAG}"))?;
        assert!(retention_reason(&shell, dir).await?.is_some());

        fs::remove_file(&tag)?;
        fs::create_dir(dir.join("target"))?;
        fs::write(dir.join("target/CACHEDIR.TAG"), CACHE_TAG)?;
        symlink("../target/CACHEDIR.TAG", &tag)?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        assert!(fs::symlink_metadata(&tag)?.is_symlink());
        assert_eq!(fs::read_to_string(&private)?, "PRIVATE=local\n");
        Ok(())
    }

    #[tokio::test]
    async fn untagged_outputs_reject_symlinks_and_nested_repositories() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/build/\n*.o\n").await?;
        let dir = &fixture.0;
        let build = dir.join("build");
        fs::create_dir_all(build.join("nested"))?;
        fs::write(build.join("nested/output.o"), "")?;
        assert!(retention_reason(&shell, dir).await?.is_none());

        for (link, target) in [
            (dir.join("output.o"), "build/nested/output.o"),
            (build.join("copy.o"), "nested/output.o"),
            (build.join("linked-dir"), "nested"),
        ] {
            symlink(target, &link)?;
            assert!(retention_reason(&shell, dir).await?.is_some(), "{}", link.display());
            assert_eq!(fs::read_link(&link)?, PathBuf::from(target));
            fs::remove_file(&link)?;
        }

        let nested = build.join("nested");
        shell.git(&nested, &["init", "-q", "--template="]).await?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        assert!(nested.join(".git/HEAD").is_file());
        Ok(())
    }
}
