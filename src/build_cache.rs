//! Only directories created by Aeon for Cargo intermediates are disposable.

use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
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

fn directory(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)?.is_dir() && path.canonicalize()? == path,
        "unexpected cache directory {}",
        path.display()
    );
    Ok(())
}

fn owned(area: &Path, id: i64) -> Result<()> {
    directory(area)?;
    directory(&area.join(OUTPUT))?;
    let marker = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(area.join(OWNER))?;
    ensure!(marker.metadata()?.is_file(), "invalid cache ownership marker");
    let mut text = String::new();
    marker.take(100).read_to_string(&mut text)?;
    ensure!(text == format!("{id}\n"), "cache ownership marker changed");
    Ok(())
}

/// Cargo config lookup is hierarchical. If any config exists, let Cargo keep its defaults.
/// Also skip nested configs, since a worker may invoke Cargo from a subdirectory.
pub(crate) async fn should_prepare(shell: &crate::shell::Shell, cwd: &Path) -> Result<bool> {
    if std::env::var_os("CARGO_BUILD_BUILD_DIR").is_some() {
        return Ok(false);
    }
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(|path| cwd.join(path))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")));
    for dir in cwd.ancestors().map(|dir| dir.join(".cargo")).chain(cargo_home) {
        for name in ["config", "config.toml"] {
            match fs::symlink_metadata(dir.join(name)) {
                Ok(_) => return Ok(false),
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
    checkout_has_unconfigured_cargo(shell, cwd).await
}

async fn checkout_has_unconfigured_cargo(shell: &crate::shell::Shell, cwd: &Path) -> Result<bool> {
    // Git's pathspec scan cannot see inside embedded repositories or submodules.
    // Walk into embedded worktrees, pruning only their Git metadata. A nested
    // repository without Cargo configuration does not prevent cache reuse.
    let args = [
        ".",
        "-name",
        ".git",
        "-prune",
        "-o",
        "-name",
        ".cargo",
        "-printf",
        "%f\n",
        "-quit",
        "-o",
        "-name",
        "Cargo.toml",
        "-printf",
        "%f\n",
    ];
    let paths =
        tokio::time::timeout(std::time::Duration::from_secs(5), shell.run("find", cwd, &args))
            .await??;
    Ok(!paths.is_empty() && paths.lines().all(|name| name == "Cargo.toml"))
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
    match fs::symlink_metadata(&area) {
        Ok(_) => owned(&area, id)?,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // Publish the numeric cache only after its ownership marker is complete.
            // Failed setup stays outside the sweep namespace and is reported by the worker.
            let staged = private_trash(&root)?;
            (|| -> Result<()> {
                fs::create_dir(staged.join(OUTPUT))?;
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(staged.join(OWNER))?
                    .write_all(format!("{id}\n").as_bytes())?;
                fs::rename(&staged, &area)?;
                Ok(())
            })()
            .with_context(|| format!("preparing private Cargo cache {}", staged.display()))?;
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
        let trash = private_trash(area.parent().context("cache has no parent")?)?;
        let retired = trash.join("cache");
        fs::rename(area, &retired)
            .with_context(|| format!("retiring cache into {}", trash.display()))?;
        // If the source was replaced before the rename, keep it in the private trash.
        owned(&retired, id).with_context(|| format!("kept retired cache {}", trash.display()))?;
        Ok(Some(trash))
    })
}

fn private_trash(root: &Path) -> Result<PathBuf> {
    let mut template =
        CString::new(root.join("trash-XXXXXX").as_os_str().as_bytes())?.into_bytes_with_nul();
    // SAFETY: mkdtemp modifies the writable NUL-terminated template and creates a mode-0700 directory.
    let result = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    if result.is_null() {
        return Err(std::io::Error::last_os_error()).context("creating private cache trash");
    }
    template.pop();
    Ok(PathBuf::from(std::ffi::OsString::from_vec(template)))
}

fn remove_retired(trash: &Path) -> Result<()> {
    // Only the freshly created private trash path is removed, never the reusable item path.
    fs::remove_dir_all(trash)?;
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
    let entries = fs::read_dir(&root)?.collect::<std::io::Result<Vec<_>>>()?;
    for entry in entries {
        if *ctx.stopped.borrow() {
            break;
        }
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let result = if let Ok(id) = name.parse::<i64>() {
            if busy.contains(&id) {
                continue;
            }
            retire(&ctx.store, &path, id).and_then(|retired| {
                if let Some(retired) = retired {
                    remove_retired(&retired)
                        .with_context(|| format!("retired cache {}", retired.display()))?;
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

    #[tokio::test]
    async fn embedded_repositories_and_submodules_keep_their_cargo_configuration() -> Result<()> {
        let fixture = Fixture::new()?;
        let shell = crate::shell::Shell::default();
        let checkout = fixture.0.join("checkout");
        fs::create_dir(&checkout)?;
        shell.git(&checkout, &["init", "-q"]).await?;
        fs::write(checkout.join("Cargo.toml"), "[workspace]\nmembers = []\n")?;
        // Exercise discovery even when the test runner inherits Aeon's cache environment.
        // Ancestor configuration can legitimately disable injection, so test the checkout walk directly.
        assert!(checkout_has_unconfigured_cargo(&shell, &checkout).await?);
        let nested = checkout.join("dependencies/embedded");
        fs::create_dir_all(&nested)?;
        shell.git(&nested, &["init", "-q"]).await?;
        assert!(checkout_has_unconfigured_cargo(&shell, &checkout).await?);
        fs::create_dir(nested.join(".cargo"))?;
        fs::write(nested.join(".cargo/config.toml"), "[build]\nbuild-dir = 'custom'\n")?;
        assert!(!checkout_has_unconfigured_cargo(&shell, &checkout).await?);

        // Register the same repository as a real submodule. Its config is invisible
        // to the parent's ls-files scan, even though Cargo can read it.
        let origin = fixture.0.join("origin");
        fs::rename(&nested, &origin)?;
        shell.git(&origin, &["add", ".cargo/config.toml"]).await?;
        shell
            .git(
                &origin,
                &[
                    "-c",
                    "user.name=Aeon Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "-qm",
                    "Cargo config",
                ],
            )
            .await?;
        shell
            .git(
                &checkout,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    origin.to_str().unwrap(),
                    "dependencies/submodule",
                ],
            )
            .await?;
        assert!(checkout.join("dependencies/submodule/.cargo/config.toml").is_file());
        assert!(!checkout_has_unconfigured_cargo(&shell, &checkout).await?);
        Ok(())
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
        remove_retired(&retired)?;
        assert!(!retired.exists());
        assert_eq!(fs::read_to_string(new.join("artifact"))?, "new");
        Ok(())
    }

    #[test]
    fn one_item_does_not_reuse_a_stale_binary_from_another_worktree() -> Result<()> {
        let fixture = Fixture::new()?;
        let mut binaries = Vec::new();
        for value in ["first", "second"] {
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
                .env("CARGO_BUILD_BUILD_DIR", prepare(&fixture.0, 1)?.join("{workspace-path-hash}"))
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
        assert!(owned(area, 1).is_err());
        assert_eq!(fs::read_to_string(saved.join("asset"))?, "keep");
        assert!(fs::symlink_metadata(output)?.is_symlink());
        Ok(())
    }
}
