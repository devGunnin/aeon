//! Runs `git` and `gh`. Agora passes no credentials: both use their own login.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use anyhow::{Context, Result, bail, ensure};
use tokio::process::Command;

use crate::redact::redact;

/// How child processes are started: `path` replaces their `PATH` when set.
#[derive(Debug, Clone, Default)]
pub struct Shell {
    pub path: Option<OsString>,
}

impl Shell {
    /// A shell whose `PATH` has `dirs` in front of the daemon's own.
    pub fn with_path_prefix(dirs: &[PathBuf]) -> Result<Shell> {
        if dirs.is_empty() {
            return Ok(Shell::default());
        }
        let current = std::env::var_os("PATH").unwrap_or_default();
        let all = dirs.iter().cloned().chain(std::env::split_paths(&current));
        let path = std::env::join_paths(all).context("a PATH entry contains a separator")?;
        Ok(Shell { path: Some(path) })
    }

    async fn spawn(&self, program: &str, dir: &Path, args: &[&str]) -> Result<Output> {
        ensure!(dir.is_dir(), "{} is not a directory", dir.display());
        let mut command = Command::new(program);
        command.args(args).current_dir(dir).stdin(Stdio::null());
        // Never wait for a password prompt: a missing login must fail, not hang.
        command.env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1");
        if let Some(path) = &self.path {
            command.env("PATH", path);
        }
        command.output().await.with_context(|| format!("could not run `{program}`"))
    }

    async fn output(&self, program: &str, dir: &Path, args: &[&str]) -> Result<(bool, String)> {
        let output = self.spawn(program, dir, args).await?;
        if output.status.success() {
            return Ok((true, String::from_utf8_lossy(&output.stdout).into_owned()));
        }
        Ok((false, String::from_utf8_lossy(&output.stderr).trim().to_string()))
    }

    /// Stdout of `git diff --no-index`, which exits with 1 when the two sides differ.
    pub async fn diff_no_index(&self, dir: &Path, args: &[&str]) -> Result<String> {
        assert!(args.contains(&"--no-index"), "only `--no-index` makes exit status 1 an answer");
        let output = self.spawn("git", dir, args).await?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            let error = String::from_utf8_lossy(&output.stderr);
            bail!("`git diff --no-index` failed: {}", redact(error.trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The command's trimmed stdout; a non-zero exit is an error carrying its stderr.
    pub async fn run(&self, program: &str, dir: &Path, args: &[&str]) -> Result<String> {
        Ok(self.run_untrimmed(program, dir, args).await?.trim().to_string())
    }

    /// `run` for output whose outer whitespace means something, such as a diff.
    pub async fn run_untrimmed(&self, program: &str, dir: &Path, args: &[&str]) -> Result<String> {
        let (ok, text) = self.output(program, dir, args).await?;
        if !ok {
            let shown = args.iter().take(3).copied().collect::<Vec<_>>().join(" ");
            bail!("`{program} {shown}` failed: {}", redact(&text));
        }
        Ok(text)
    }

    /// Like `run` for a command whose failure is an answer: `None` on a non-zero exit.
    pub async fn ask(&self, program: &str, dir: &Path, args: &[&str]) -> Result<Option<String>> {
        let (ok, text) = self.output(program, dir, args).await?;
        Ok(ok.then(|| text.trim().to_string()))
    }

    pub async fn git(&self, dir: &Path, args: &[&str]) -> Result<String> {
        self.run("git", dir, args).await
    }
}
