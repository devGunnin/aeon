//! Decide whether Git may remove a finished worktree.

use std::path::Path;

use anyhow::{Context, Result, ensure};

#[cfg(target_os = "linux")]
use super::ignored::status_retention_reason;
use crate::shell::Shell;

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

// Without O_PATH and procfs, keep worktrees with any local output.
#[cfg(not(target_os = "linux"))]
fn status_retention_reason(_dir: &Path, status: &[u8]) -> Result<Option<&'static str>> {
    ensure!(status.ends_with(&[0]), "incomplete Git status");
    Ok(Some("contains local files or changes"))
}

#[cfg(all(test, target_os = "linux"))]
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
    async fn ignored_cache_tags_do_not_authorize_deletion() -> Result<()> {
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
            fs::create_dir_all(cache.join("nested/assets"))?;
            fs::write(cache.join("nested/assets/report.o"), "user asset")?;
            fs::create_dir(cache.join("bare.git"))?;
            shell.git(&cache.join("bare.git"), &["init", "--bare", "-q", "--template="]).await?;
            assert!(retention_reason(&shell, dir).await?.is_some(), "{name}");
            assert_eq!(fs::read_to_string(cache.join("nested/assets/report.o"))?, "user asset");
            assert!(cache.join("bare.git/HEAD").is_file());
            fs::remove_dir_all(&cache)?;
        }

        let untracked = dir.join("untracked-cache");
        fs::create_dir(&untracked)?;
        fs::write(untracked.join("CACHEDIR.TAG"), CACHE_TAG)?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn cargo_target_cleanup_keeps_unrecognized_files_and_nested_repositories() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/target/\n").await?;
        let dir = &fixture.0;
        let intermediates = Fixture::new(&shell, "").await?;
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n",
        )?;
        fs::create_dir(dir.join("src"))?;
        fs::write(dir.join("src/main.rs"), "fn main() {}")?;
        fs::write(dir.join("src/lib.rs"), "pub fn hello() {}")?;
        fs::create_dir(dir.join("examples"))?;
        fs::write(dir.join("examples/sample.rs"), "fn main() {}")?;
        shell.git(dir, &["add", "Cargo.toml", "src", "examples"]).await?;
        shell
            .git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "-qm",
                    "project",
                ],
            )
            .await?;
        let status = std::process::Command::new("cargo")
            .args(["build", "--offline", "--quiet", "--examples", "--lib", "--bins"])
            .current_dir(dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .env("CARGO_BUILD_BUILD_DIR", intermediates.0.join("{workspace-path-hash}"))
            .status()?;
        assert!(status.success());
        shell.git(dir, &["add", "Cargo.lock"]).await?;
        shell
            .git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "-qm",
                    "lock",
                ],
            )
            .await?;
        assert!(retention_reason(&shell, dir).await?.is_none());
        let target = dir.join("target/debug");
        for name in ["notes.txt", "notes.d", "evidence.a", "run.so", "trace.o"] {
            let file = target.join(name);
            fs::write(&file, "deliberate work")?;
            assert!(retention_reason(&shell, dir).await?.is_some(), "{name}");
            // A partial ignored target status must not fall back to suffix-only cleanup.
            let partial = format!("!! target/debug/{name}\0");
            assert!(status_retention_reason(dir, partial.as_bytes())?.is_some());
            fs::remove_file(file)?;
        }
        // An actual executable accompanied by another binary's dep-info is still unknown.
        fs::copy(target.join("demo"), target.join("saved"))?;
        fs::copy(target.join("demo.d"), target.join("saved.d"))?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        fs::remove_file(target.join("saved"))?;
        fs::remove_file(target.join("saved.d"))?;
        for name in ["assets", "bare.git"] {
            let nested = target.join("examples").join(name);
            fs::create_dir_all(&nested)?;
            if name == "assets" {
                fs::write(nested.join("report.o"), "asset")?;
            } else {
                shell.git(&nested, &["init", "--bare", "-q"]).await?;
            }
            assert!(retention_reason(&shell, dir).await?.is_some(), "{name}");
            fs::remove_dir_all(nested)?;
        }
        assert!(retention_reason(&shell, dir).await?.is_none());
        // An ordinary target layout contains Cargo intermediates. Keep it rather
        // than guessing which of Cargo's version-dependent files are disposable.
        fs::remove_dir_all(dir.join("target"))?;
        let status = std::process::Command::new("cargo")
            .args(["build", "--offline", "--quiet"])
            .current_dir(dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .env("CARGO_BUILD_BUILD_DIR", dir.join("target"))
            .status()?;
        assert!(status.success());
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
