//! Only directories created by Aeon for Cargo intermediates are disposable.

use std::ffi::CString;
use std::fs::{self, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::daemon::Ctx;
use crate::items;
use crate::model::Item;
use crate::store::{Store, now};

const GRACE: i64 = 24 * 60 * 60;
const OWNER: &str = "owner";
const OUTPUT: &str = "output";

fn root(home: &Path) -> Result<PathBuf> {
    Ok(home.canonicalize()?.join("cargo-intermediates"))
}

fn directory(path: &Path) -> Result<Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && path.canonicalize()? == path,
        "unexpected cache directory {}",
        path.display()
    );
    Ok(metadata)
}

fn identity(id: i64, area: &Metadata, output: &Metadata) -> String {
    format!("{id} {}:{} {}:{}\n", area.dev(), area.ino(), output.dev(), output.ino())
}

fn owned_at(area: &Path, area_meta: &Metadata, id: i64) -> Result<()> {
    let marker = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(area.join(OWNER))?;
    let metadata = marker.metadata()?;
    ensure!(metadata.is_file() && metadata.len() < 100, "invalid cache ownership marker");
    let output = fs::symlink_metadata(area.join(OUTPUT))?;
    ensure!(output.is_dir(), "cache output is not a directory");
    let mut text = String::new();
    marker.take(100).read_to_string(&mut text)?;
    ensure!(text == identity(id, area_meta, &output), "cache directory identity changed");
    Ok(())
}

fn owned(area: &Path, id: i64) -> Result<()> {
    let metadata = fs::symlink_metadata(area)?;
    ensure!(metadata.is_dir(), "cache area is not a directory");
    owned_at(area, &metadata, id)
}

pub(crate) fn prepare(home: &Path, id: i64) -> Result<PathBuf> {
    let root = root(home)?;
    match fs::create_dir(&root) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    directory(&root)?;
    let area = root.join(id.to_string());
    match fs::create_dir(&area) {
        Ok(()) => {
            fs::create_dir(area.join(OUTPUT))?;
            OpenOptions::new().write(true).create_new(true).open(area.join(OWNER))?.write_all(
                identity(id, &directory(&area)?, &directory(&area.join(OUTPUT))?).as_bytes(),
            )?;
        }
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            directory(&area)?;
            owned(&area, id)?;
        }
        Err(err) => return Err(err.into()),
    }
    Ok(area.join(OUTPUT))
}

fn eligible(item: &Item) -> bool {
    !item.state.is_open() && item.finished_at.is_some_and(|at| at <= now() - GRACE)
}

fn uses(other: &Item, item: &Item) -> bool {
    other.depends_on.contains(&item.id)
        || (other.repo == item.repo
            && (other.stack_on == Some(item.id)
                || item.branch.as_ref().is_some_and(|branch| {
                    other.onto.as_ref() == Some(branch) || other.branch.as_ref() == Some(branch)
                })
                || item.pr_url.as_ref().is_some_and(|url| {
                    other.onto_pr.as_ref().is_some_and(|pr| &pr.url == url)
                        || other.pr_url.as_ref() == Some(url)
                })
                || item
                    .commit_sha
                    .as_ref()
                    .is_some_and(|sha| other.onto_commit.as_ref() == Some(sha))))
}

/// Atomically retire the cache while the store excludes a concurrent retry/queue transaction.
/// The potentially slow deletion happens after the transaction and never touches a worktree.
fn retire(store: &Store, area: &Path, id: i64) -> Result<Option<PathBuf>> {
    store.write(|tx| {
        let Some(item) = items::load(tx, id)? else { return Ok(None) };
        let follow_up = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM worker_follow_ups WHERE item_id = ?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if !eligible(&item) || follow_up {
            return Ok(None);
        }
        let mut query = tx.prepare(
            "SELECT id FROM items WHERE state IN ('queued', 'blocked', 'running', 'shipping')",
        )?;
        let ids = query.query_map([], |row| row.get::<_, i64>(0))?;
        for other in ids {
            if items::load(tx, other?)?.is_some_and(|other| uses(&other, &item)) {
                return Ok(None);
            }
        }
        owned(area, id)?;
        let retired = area.with_file_name(format!("retired-{id}-{}", item.attempt));
        let from = CString::new(area.as_os_str().as_bytes())?;
        let to = CString::new(retired.as_os_str().as_bytes())?;
        // SAFETY: these are valid NUL-terminated paths, and renameat2 never replaces the destination.
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error()).context("retiring Cargo cache");
        }
        // A swap between inspection and rename must keep the replacement intact.
        owned(&retired, id).with_context(|| {
            format!(
                "kept retired cache {}",
                retired.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
        Ok(Some(retired))
    })
}

fn remove_retired(area: &Path, id: i64) -> Result<()> {
    // Pin the retired directory. A replacement of its pathname with a symlink cannot redirect deletion.
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(area)?;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    owned_at(&pinned, &handle.metadata()?, id)?;
    fs::remove_dir_all(pinned.join(OUTPUT))?;
    fs::remove_file(pinned.join(OWNER))?;
    // Only remove the now empty area; a replacement directory containing data is retained.
    fs::remove_dir(area)?;
    Ok(())
}

fn report(ctx: &Ctx, path: &Path, err: anyhow::Error) {
    let note = format!("Kept Cargo cache {}: {err:#}", path.display());
    eprintln!("aeon: {note}");
    if let Err(err) = ctx.store.post_chat("event", &note, false) {
        eprintln!("aeon: could not report cache retention: {err:#}");
    }
}

pub(crate) fn sweep(ctx: &Ctx, busy: Vec<i64>) -> Result<()> {
    let root = root(&ctx.home)?;
    match fs::symlink_metadata(&root) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    }
    directory(&root)?;
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&root)?;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    let entries = fs::read_dir(&pinned)?.collect::<std::io::Result<Vec<_>>>()?;
    for entry in entries {
        if *ctx.stopped.borrow() {
            break;
        }
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let result = if let Some((id, attempt)) =
            name.strip_prefix("retired-").and_then(|name| name.split_once('-'))
        {
            let (Ok(id), Ok(_)) = (id.parse::<i64>(), attempt.parse::<i64>()) else { continue };
            remove_retired(&path, id)
        } else if let Ok(id) = name.parse::<i64>() {
            if busy.contains(&id) {
                continue;
            }
            retire(&ctx.store, &path, id).and_then(|retired| {
                if let Some(retired) = retired {
                    remove_retired(&retired, id).with_context(|| {
                        format!(
                            "retired cache {}",
                            retired.file_name().unwrap_or_default().to_string_lossy()
                        )
                    })?;
                }
                Ok(())
            })
        } else {
            continue;
        };
        if let Err(err) = result {
            report(ctx, &root.join(name), err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Outcome;
    use crate::model::{Delivery, ItemState, NewItem, Repo};
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Result<Self> {
            let path = std::env::temp_dir().join(format!(
                "aeon-cargo-cache-{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            ));
            fs::create_dir(&path)?;
            Ok(Self(path.canonicalize()?))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(err) = fs::remove_dir_all(&self.0) {
                eprintln!("could not remove cache test fixture: {err}");
            }
        }
    }

    fn item() -> NewItem {
        NewItem {
            repo: "demo".into(),
            title: "build".into(),
            brief: "build".into(),
            engine: "codex".into(),
            model: "test".into(),
            effort: "low".into(),
            ..NewItem::default()
        }
    }

    fn aged(store: &Store, id: i64) -> Result<()> {
        store.finish_item(id, ItemState::Failed, &Outcome::default())?;
        store.write(|tx| {
            tx.execute("UPDATE items SET finished_at = ?2 WHERE id = ?1", (id, now() - GRACE - 1))?;
            Ok(())
        })
    }

    #[test]
    fn old_caches_retire_only_without_open_users_and_retry_gets_its_own_directory() -> Result<()> {
        let fixture = Fixture::new()?;
        let store = Store::open(Path::new(":memory:"))?;
        store.add_repo(&Repo {
            name: "demo".into(),
            path: fixture.0.to_string_lossy().into(),
            base: "main".into(),
            delivery: Delivery::Local,
        })?;
        let id = store.queue_item(&item())?.0.id;
        assert!(store.start_item(id)?);
        store.set_workspace(id, "feature", "main", "abcdef0", fixture.0.to_str().unwrap())?;
        let output = prepare(&fixture.0, id)?;
        fs::write(output.join("artifact"), "old")?;
        let area = output.parent().unwrap();
        assert!(retire(&store, area, id)?.is_none());
        aged(&store, id)?;
        let dependent = store.queue_item(&NewItem { depends_on: vec![id], ..item() })?.0.id;
        let stacked = store.queue_item(&NewItem { stack_on: Some(id), ..item() })?.0.id;
        let onto = store.queue_item(&NewItem { onto: Some("feature".into()), ..item() })?.0.id;
        for user in [dependent, stacked, onto] {
            assert!(retire(&store, area, id)?.is_none());
            store.cancel_item(user)?;
        }
        store.retry_item(id, false)?;
        assert!(retire(&store, area, id)?.is_none());
        assert!(store.start_item(id)?);
        assert_eq!(prepare(&fixture.0, id)?, output);
        assert_eq!(fs::read_to_string(output.join("artifact"))?, "old");
        aged(&store, id)?;
        let retired = retire(&store, area, id)?.context("cache was not retired")?;
        store.retry_item(id, false)?;
        assert!(store.start_item(id)?);
        let new = prepare(&fixture.0, id)?;
        fs::write(new.join("artifact"), "new")?;
        remove_retired(&retired, id)?;
        assert!(!retired.exists());
        assert_eq!(fs::read_to_string(new.join("artifact"))?, "new");
        Ok(())
    }

    #[test]
    fn independent_caches_do_not_reuse_a_stale_binary_from_another_worktree() -> Result<()> {
        let fixture = Fixture::new()?;
        let mut binaries = Vec::new();
        for (id, value) in [(1, "first"), (2, "second")] {
            let project = fixture.0.join(value);
            fs::create_dir_all(project.join("src"))?;
            fs::write(
                project.join("Cargo.toml"),
                "[package]\nname = 'cache_probe'\nversion = '0.1.0'\nedition = '2021'\n",
            )?;
            let source = project.join("src/main.rs");
            fs::write(&source, format!("fn main() {{ println!(\"{value}\"); }}"))?;
            // Cargo's mtime-based fingerprints can otherwise accept the other branch's old binary.
            fs::File::open(&source)?
                .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800))?;
            let status = std::process::Command::new("cargo")
                .args(["build", "--offline", "--quiet"])
                .current_dir(&project)
                .env("CARGO_BUILD_BUILD_DIR", prepare(&fixture.0, id)?)
                .env("CARGO_TARGET_DIR", project.join("target"))
                .status()?;
            assert!(status.success());
            binaries.push((project.join("target/debug/cache_probe"), value));
        }
        for (binary, value) in binaries {
            let result = std::process::Command::new(binary).output()?;
            assert!(result.status.success());
            assert_eq!(String::from_utf8(result.stdout)?.trim(), value);
        }
        Ok(())
    }

    #[test]
    fn replaced_cache_output_is_kept() -> Result<()> {
        let fixture = Fixture::new()?;
        let output = prepare(&fixture.0, 1)?;
        let area = output.parent().unwrap();
        let saved = fixture.0.join("saved");
        fs::rename(&output, &saved)?;
        fs::write(saved.join("asset"), "keep")?;
        symlink(&saved, &output)?;
        assert!(prepare(&fixture.0, 1).is_err());
        assert!(remove_retired(area, 1).is_err());
        assert_eq!(fs::read_to_string(saved.join("asset"))?, "keep");
        assert!(fs::symlink_metadata(output)?.is_symlink());
        Ok(())
    }
}
