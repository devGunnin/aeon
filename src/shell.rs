//! Runs `git` and `gh`. Agora passes no credentials: both use their own login.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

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

    async fn output(&self, program: &str, dir: &Path, args: &[&str]) -> Result<(bool, String)> {
        ensure!(dir.is_dir(), "{} is not a directory", dir.display());
        let mut command = Command::new(program);
        command.args(args).current_dir(dir).stdin(Stdio::null());
        // Never wait for a password prompt: a missing login must fail, not hang.
        command.env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1");
        if let Some(path) = &self.path {
            command.env("PATH", path);
        }
        let output =
            command.output().await.with_context(|| format!("could not run `{program}`"))?;
        if output.status.success() {
            return Ok((true, String::from_utf8_lossy(&output.stdout).trim().to_string()));
        }
        Ok((false, String::from_utf8_lossy(&output.stderr).trim().to_string()))
    }

    /// The command's trimmed stdout; a non-zero exit is an error carrying its stderr.
    pub async fn run(&self, program: &str, dir: &Path, args: &[&str]) -> Result<String> {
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
        Ok(ok.then_some(text))
    }

    pub async fn git(&self, dir: &Path, args: &[&str]) -> Result<String> {
        self.run("git", dir, args).await
    }
}
