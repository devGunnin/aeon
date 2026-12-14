//! Runs `git` and `gh`. Agora passes no credentials: both use their own login.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, Command};

use crate::redact::Redactor;

const STDERR_BYTES: usize = 16 * 1024;

/// The variables that make the Claude Code, Codex and agy CLIs bill an API account. No child
/// gets them: agents work on the operator's subscription login only.
const PROVIDER_KEYS: [&str; 7] = [
    "AGY_ADC_AUTH",
    "ANTHROPIC_API_KEY",
    "CODEX_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "OPENAI_API_KEY",
];

pub fn without_provider_keys(command: &mut Command) {
    for name in PROVIDER_KEYS {
        command.env_remove(name);
    }
}

/// What a command printed, read only up to a limit.
#[derive(Debug)]
pub struct Capped {
    pub stdout: Vec<u8>,
    /// It printed more than the limit and was stopped: `stdout` ends mid-way, `code` is unset.
    pub cut: bool,
    pub code: Option<i32>,
    pub stderr: String,
}

/// How child processes are started: `path` replaces their `PATH` when set.
#[derive(Clone, Default)]
pub struct Shell {
    pub path: Option<OsString>,
    pub(crate) redactor: Redactor,
    git_lock: Option<Arc<File>>,
    git_context: Option<(PathBuf, PathBuf)>,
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
        Ok(Shell { path: Some(path), ..Shell::default() })
    }

    /// A lock that remains held by Git if the daemon exits while Git is writing.
    pub(crate) async fn with_git_lock(&self, path: PathBuf) -> Result<Shell> {
        let lock = tokio::task::spawn_blocking(move || -> Result<File> {
            let file = OpenOptions::new().write(true).create(true).truncate(false).open(&path)?;
            file.lock().with_context(|| format!("could not lock {}", path.display()))?;
            Ok(file)
        })
        .await??;
        Ok(Shell { git_lock: Some(Arc::new(lock)), ..self.clone() })
    }

    pub(crate) fn with_git_context(&self, git_dir: PathBuf, index: PathBuf) -> Shell {
        assert!(git_dir.is_absolute() && index.is_absolute(), "Git paths must be absolute");
        Shell { git_context: Some((git_dir, index)), ..self.clone() }
    }

    fn command(&self, program: &str, dir: &Path, args: &[&str]) -> Result<Command> {
        ensure!(dir.is_dir(), "{} is not a directory", dir.display());
        let mut command = Command::new(program);
        command.args(args).current_dir(dir).stdin(Stdio::null());
        // Never wait for a password prompt: a missing login must fail, not hang.
        command.env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1");
        without_provider_keys(&mut command);
        if let Some(path) = &self.path {
            command.env("PATH", path);
        }
        if let Some((git_dir, index)) = &self.git_context {
            command.env("GIT_DIR", git_dir).env("GIT_INDEX_FILE", index).env("GIT_WORK_TREE", dir);
        }
        if let Some(lock) = &self.git_lock {
            let fd = lock.as_raw_fd();
            // SAFETY: fcntl clears close-on-exec on the child's copy of an open descriptor.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        Ok(command)
    }

    async fn output(
        &self,
        program: &str,
        dir: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<(bool, Vec<u8>)> {
        let mut command = self.command(program, dir, args)?;
        let output = if let Some(input) = input {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("could not start `{program}`"))?;
            let mut stdin = child.stdin.take().expect("stdin is piped");
            let send = async move { stdin.write_all(input).await };
            let (sent, output) = tokio::join!(send, child.wait_with_output());
            let output = output.with_context(|| format!("could not wait for `{program}`"))?;
            if output.status.success() {
                sent.with_context(|| format!("could not send input to `{program}`"))?;
            }
            output
        } else {
            command.output().await.with_context(|| format!("could not run `{program}`"))?
        };
        if output.status.success() {
            return Ok((true, output.stdout));
        }
        Ok((false, output.stderr))
    }

    /// Runs `git`, keeping at most `max_bytes` of what it prints: past that it is stopped,
    /// so a huge answer never sits in the daemon's memory. The caller judges the exit code.
    pub async fn git_capped(&self, dir: &Path, args: &[&str], max_bytes: usize) -> Result<Capped> {
        let mut command = self.command("git", dir, args)?;
        command.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = command.spawn().context("could not run `git`")?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let mut printed = Vec::new();
        let read_stdout = async {
            (&mut stdout).take(max_bytes as u64 + 1).read_to_end(&mut printed).await?;
            let cut = printed.len() > max_bytes;
            if cut {
                child.start_kill()?;
            }
            std::io::Result::Ok(cut)
        };
        let (cut, stderr) = tokio::join!(read_stdout, read_stderr(stderr, &self.redactor));
        let cut = cut.context("could not read from `git`")?;
        let stderr = stderr.context("could not read the errors of `git`")?;
        let status = child.wait().await.context("could not wait for `git`")?;
        printed.truncate(max_bytes);
        assert!(printed.len() <= max_bytes, "the limit holds whatever `git` printed");
        Ok(Capped { stdout: printed, cut, code: status.code(), stderr })
    }

    /// The command's trimmed stdout; a non-zero exit is an error carrying its stderr.
    pub async fn run(&self, program: &str, dir: &Path, args: &[&str]) -> Result<String> {
        Ok(self.run_untrimmed(program, dir, args).await?.trim().to_string())
    }

    /// `run` for output whose outer whitespace means something, such as a diff.
    pub async fn run_untrimmed(&self, program: &str, dir: &Path, args: &[&str]) -> Result<String> {
        let bytes = self.run_with_input(program, dir, args, None).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The command's untrimmed stdout after it read `input`, when given, on its stdin.
    async fn run_with_input(
        &self,
        program: &str,
        dir: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let (ok, text) = self.output(program, dir, args, input).await?;
        if !ok {
            let error = String::from_utf8_lossy(&text);
            let text = error.trim();
            let shown = args.iter().take(3).copied().collect::<Vec<_>>().join(" ");
            bail!("{}", self.redactor.redact(&format!("`{program} {shown}` failed: {text}")));
        }
        Ok(text)
    }

    /// Like `run` for a command whose failure is an answer: `None` on a non-zero exit.
    pub async fn ask(&self, program: &str, dir: &Path, args: &[&str]) -> Result<Option<String>> {
        let (ok, text) = self.output(program, dir, args, None).await?;
        Ok(ok.then(|| String::from_utf8_lossy(&text).trim().to_string()))
    }

    pub async fn git(&self, dir: &Path, args: &[&str]) -> Result<String> {
        self.run("git", dir, args).await
    }

    pub(crate) async fn git_with_input(
        &self,
        dir: &Path,
        args: &[&str],
        input: &str,
    ) -> Result<String> {
        let bytes = self.git_bytes(dir, args, Some(input.as_bytes())).await?;
        Ok(String::from_utf8_lossy(&bytes).trim().to_string())
    }

    /// NUL-delimited Git paths need to round-trip even when they are not UTF-8.
    pub(crate) async fn git_bytes(
        &self,
        dir: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        self.run_with_input("git", dir, args, input).await
    }
}

/// What a child wrote to its standard error, redacted: at most `STDERR_BYTES` of it, and
/// the rest read and dropped, so the child is never stopped by a closed pipe.
async fn read_stderr(mut stderr: ChildStderr, redactor: &Redactor) -> std::io::Result<String> {
    let mut text = Vec::new();
    (&mut stderr).take(STDERR_BYTES as u64 + 1).read_to_end(&mut text).await?;
    if text.len() > STDERR_BYTES {
        tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await?;
    }
    let kept = whole_lines(&text, STDERR_BYTES);
    assert!(kept.len() <= STDERR_BYTES, "the limit holds whatever the child wrote");
    Ok(redactor.redact(String::from_utf8_lossy(kept).trim()))
}

/// `text` when it fits in `max` bytes, else its lines that fit whole: the rest of a line
/// cut in two could be the half of a secret that redaction no longer knows.
fn whole_lines(text: &[u8], max: usize) -> &[u8] {
    if text.len() <= max {
        return text;
    }
    let end = text[..max].iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
    assert!(end <= max, "a cut never keeps more than the limit");
    &text[..end]
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs::OpenOptions;
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Duration;

    use super::{PROVIDER_KEYS, STDERR_BYTES, Shell, whole_lines};

    #[test]
    fn no_child_is_given_a_provider_key() {
        let command = Shell::default().command("git", Path::new("."), &["version"]).unwrap();
        let removed: Vec<&OsStr> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name)
            .collect();
        assert_eq!(removed, PROVIDER_KEYS.map(OsStr::new));
    }

    #[tokio::test]
    async fn a_live_git_process_keeps_the_lock_when_its_parent_drops_it() {
        let dir = std::env::temp_dir();
        let lock = dir.join(format!("agora-git-inherited-{}.lock", std::process::id()));
        OpenOptions::new().write(true).create_new(true).open(&lock).unwrap();
        let shell = Shell::default().with_git_lock(lock.clone()).await.unwrap();
        let mut child = shell
            .command("sh", &dir, &["-c", "read -r line"])
            .unwrap()
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        drop(shell);
        let competing = OpenOptions::new().write(true).open(&lock).unwrap();
        assert!(matches!(competing.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        drop(child.stdin.take());
        let status =
            tokio::time::timeout(Duration::from_secs(2), child.wait()).await.unwrap().unwrap();
        assert_eq!(status.code(), Some(1), "the child exited after stdin closed");
        competing.try_lock().unwrap();
        std::fs::remove_file(lock).unwrap();
    }

    #[tokio::test]
    async fn a_long_answer_is_cut_and_a_short_one_is_whole() {
        let shell = Shell::default();
        let whole = shell.git_capped(Path::new("."), &["version"], 4096).await.unwrap();
        assert!(!whole.cut && whole.code == Some(0) && whole.stdout.starts_with(b"git version"));
        let cut = shell.git_capped(Path::new("."), &["help", "-a"], 64).await.unwrap();
        assert!(cut.cut && cut.stdout.len() == 64);
    }

    #[tokio::test]
    async fn input_reaches_git_and_only_an_untrimmed_run_keeps_the_line_end() {
        let (shell, dir) = (Shell::default(), Path::new("."));
        let args = ["hash-object", "--stdin"];
        let fed = shell.git_with_input(dir, &args, "hello\n").await.unwrap();
        assert_eq!(fed, "ce013625030ba8dba906f756967f9e9ca394464a");
        let empty = shell.run_untrimmed("git", dir, &args).await.unwrap();
        assert_eq!(empty, "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391\n");
    }

    #[test]
    fn errors_past_the_limit_keep_only_whole_lines() {
        assert_eq!(whole_lines(b"fatal: no\npart", 64), b"fatal: no\npart");
        assert_eq!(whole_lines(b"fatal: no\ntoken ghp_abc", 16), b"fatal: no\n");
        assert_eq!(whole_lines(b"one long line without an end", 8), b"");
    }

    #[tokio::test]
    async fn many_errors_neither_stop_git_nor_pass_the_limit() {
        let noisy = "alias.noisy=!yes warning | head -c 100000 >&2 && echo done";
        let args = ["-c", noisy, "noisy"];
        let read = Shell::default().git_capped(Path::new("."), &args, 4096).await.unwrap();
        assert_eq!((read.code, read.stdout.as_slice(), read.cut), (Some(0), &b"done\n"[..], false));
        assert!(read.stderr.starts_with("warning\n") && read.stderr.len() <= STDERR_BYTES);
    }
}
