//! Limit the reach of accidental signals from Tau, engines and their subprocesses.
//! This intentionally leaves the operator's files and network available.

use std::os::unix::process::CommandExt;
use std::process::Command;

use anyhow::{Context, Result};

#[cfg(target_os = "linux")]
fn launcher() -> Result<Command> {
    // Keep the caller's mounts (including devices), but give Tau a procfs whose
    // PIDs agree with waitid and kill. No network namespace: keep Serve routes.
    let mut cmd = Command::new("bwrap");
    cmd.args([
        "--die-with-parent",
        "--unshare-pid",
        "--dev-bind",
        "/",
        "/",
        "--proc",
        "/proc",
        "--",
    ]);
    Ok(cmd)
}

#[cfg(target_os = "macos")]
fn launcher() -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args(["-p", "(version 1)(allow default)(deny signal)(allow signal (target same-sandbox))"]);
    Ok(cmd)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn launcher() -> Result<Command> {
    anyhow::bail!("--isolate-signals requires Linux or macOS")
}

pub(super) fn enter() -> Result<()> {
    let mut cmd = launcher()?;
    let exe = std::env::current_exe().context("could not locate aeon")?;
    // Clap has validated the standalone switch. Preserve non-UTF8 paths and
    // global options on either side of the subcommand.
    cmd.arg(exe).args(std::env::args_os().skip(1).filter(|arg| arg != "--isolate-signals"));
    #[cfg(target_os = "linux")]
    {
        // Ctrl-C goes to the whole foreground group. Keep bwrap alive while
        // the inner daemon installs its own handler and drains the queue.
        // SAFETY: single-threaded startup, no Rust signal handler.
        if unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) } == libc::SIG_ERR {
            return Err(std::io::Error::last_os_error()).context("could not configure Ctrl-C");
        }
    }
    let err = cmd.exec();
    Err(err)
        .with_context(|| format!("could not start signal isolation with {:?}", cmd.get_program()))
}
