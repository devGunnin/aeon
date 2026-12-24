#![cfg(target_os = "linux")]
//! What the real daemon lets the Tau it starts signal, asked through a substitute `tau serve`.
mod common;

use std::os::unix::process::CommandExt;
use std::process::Command;

use aeon::model::Delivery;
use common::{World, aeon_bin, script};

/// A world whose Tau says what it may signal and exits. Keep it at signal 0: that only asks
/// for permission, and is never delivered.
fn world(name: &str) -> World {
    let mut world = World::new(name, Delivery::Local);
    world.tau = world.bin.join("tau");
    script(
        &world.tau,
        r#"#!/usr/bin/env python3
import os, subprocess, sys

def may_signal(pid):
    try:
        os.kill(pid, 0)
    except PermissionError:
        return "no"
    return "yes"

group = subprocess.Popen(["sleep", "10"], start_new_session=True)
print(f"group={may_signal(-group.pid)} everyone={may_signal(-1)}", file=sys.stderr)
group.kill()
"#,
    );
    world
}

/// What Tau reports without a guard of its own: a suite under a guard cannot get rid of it.
fn unguarded() -> &'static str {
    // SAFETY: signal 0 is never delivered.
    let refused = unsafe { libc::kill(-1, 0) } != 0
        // Not ESRCH, which only says that nothing else runs in this PID namespace.
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if refused { "group=yes everyone=no" } else { "group=yes everyone=yes" }
}

#[test]
fn agents_cannot_signal_everyone_once_the_guard_is_on() {
    let world = world("signal-guard");
    let serve = || world.aeon(&["serve", "--port", "0", "--tau", world.tau.to_str().unwrap()]).1;
    let open = serve();
    assert!(open.contains(unguarded()), "{open}");

    world.store().set_setting("signal_guard", "on").unwrap();
    let guarded = serve();
    assert!(guarded.contains("group=yes everyone=no"), "{guarded}");
}

#[test]
fn a_guard_that_cannot_be_installed_never_stops_tau_from_starting() {
    let world = world("signal-guard-forbidden");
    let serve = |action: u32| {
        let mut serve = Command::new(aeon_bin());
        serve.arg("--home").arg(&world.home).args(["serve", "--port", "0", "--tau"]);
        serve.arg(&world.tau).env_remove("AEON_AGENT");
        // SAFETY: only async-signal-safe system calls between fork and exec.
        unsafe {
            serve.pre_exec(move || {
                let mut filter = [
                    libc::BPF_STMT(0x20, 0), // load the call's number
                    libc::BPF_JUMP(0x15, libc::SYS_seccomp as u32, 0, 1),
                    libc::BPF_STMT(0x06, action),
                    libc::BPF_STMT(0x06, libc::SECCOMP_RET_ALLOW),
                ];
                let program = libc::sock_fprog { len: 4, filter: filter.as_mut_ptr() };
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                    || libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        String::from_utf8(serve.output().unwrap().stderr).unwrap()
    };
    // As under systemd's `SystemCallFilter=~seccomp`, without and with SystemCallErrorNumber=.
    let kill = libc::SECCOMP_RET_KILL_PROCESS;
    let refuse = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    let default = serve(kill);
    assert!(!default.contains("signal_guard"), "off, nothing is tried: {default}");
    assert!(default.contains(unguarded()), "{default}");

    world.store().set_setting("signal_guard", "on").unwrap();
    for (action, why) in [(kill, "SIGSYS"), (refuse, "Operation not permitted")] {
        let output = serve(action);
        assert!(output.contains("signal_guard on (") && output.contains(why), "{output}");
        assert!(output.contains(unguarded()), "{output}");
    }
}
