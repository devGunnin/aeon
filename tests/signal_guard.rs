#![cfg(target_os = "linux")]
//! What the real daemon lets the Tau it starts signal, asked through a substitute `tau serve`.
mod common;

use aeon::model::Delivery;
use common::{World, script};

#[test]
fn agents_can_signal_a_group_but_not_everyone_unless_the_guard_is_off() {
    let world = World::new("signal-guard", Delivery::Local);
    let tau = world.bin.join("tau");
    // Keep it at signal 0: that only asks for permission, and is never delivered.
    script(
        &tau,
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
    let serve = || world.aeon(&["serve", "--port", "0", "--tau", tau.to_str().unwrap()]).1;

    let guarded = serve();
    assert!(guarded.contains("group=yes everyone=no"), "{guarded}");

    let (ok, text) = world.aeon(&["config", "signal_guard", "off"]);
    assert!(ok, "{text}");
    // A suite that itself runs under a guard cannot get rid of it.
    // SAFETY: signal 0 is never delivered.
    let outside = if unsafe { libc::kill(-1, 0) } == 0 { "yes" } else { "no" };
    let open = serve();
    assert!(open.contains(&format!("group=yes everyone={outside}")), "{open}");
}
