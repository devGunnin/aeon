//! Decide whether Git may remove a finished worktree.

use std::path::Path;

use anyhow::{Context, Result, ensure};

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
    ensure!(status.ends_with(&[0]), "incomplete Git status");
    // Ignored content may be worker or operator data. Only Aeon's private
    // intermediate cache has an automatic disposal policy.
    Ok(Some("contains ignored or other local files that Aeon preserves"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::retention_reason;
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

    #[tokio::test]
    async fn any_local_output_keeps_the_worktree() -> Result<()> {
        let shell = Shell::default();
        let fixture = Fixture::new(&shell, "/target/\n*.o\n").await?;
        let dir = &fixture.0;
        assert!(retention_reason(&shell, dir).await?.is_none());
        for name in ["output.o", "draft.txt"] {
            let file = dir.join(name);
            fs::write(&file, "worker data")?;
            assert!(retention_reason(&shell, dir).await?.is_some(), "{name}");
            fs::remove_file(file)?;
        }
        fs::create_dir_all(dir.join("target/debug"))?;
        fs::write(
            dir.join("target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )?;
        for name in [".rustc_info.json", "debug/probe", "debug/probe.d", "debug/trace.o"] {
            fs::write(dir.join("target").join(name), "worker data")?;
        }
        assert!(retention_reason(&shell, dir).await?.is_some());
        fs::remove_dir_all(dir.join("target"))?;
        symlink("/outside", dir.join("output.o"))?;
        assert!(retention_reason(&shell, dir).await?.is_some());
        Ok(())
    }
}
