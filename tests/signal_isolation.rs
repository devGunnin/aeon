//! Test the installed CLI path through a short-lived substitute for tau serve.
mod common;

use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "requires working bwrap or sandbox-exec"]
fn isolated_tau_can_signal_its_child_but_not_the_operator() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("signal isolation");
    std::fs::create_dir_all(&root).unwrap();
    let tau = root.join("tau probe");
    // SIGCONT is harmless even without isolation. Test permission against
    // this live runner, then exit before opening a bus or starting a worker.
    common::script(
        &tau,
        r#"#!/bin/sh
set -eu
[ "$1" = serve ]
sleep 10 &
child=$!
kill -CONT "$child"
kill -TERM "$child"
wait "$child" || :
if kill -CONT "$OUTSIDE_PID"; then exit 1; fi
echo "signal probe passed" >&2
"#,
    );
    let output = Command::new(common::aeon_bin())
        .arg("--home")
        .arg(&root)
        .args(["serve", "--isolate-signals", "--port", "0", "--tau"])
        .arg(&tau)
        .env("OUTSIDE_PID", std::process::id().to_string())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("signal probe passed"), "{output:?}");
    assert!(stderr.contains("tau serve exited without a URL"), "{output:?}");
    assert!(!output.status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn missing_launcher_fails_before_opening_home() {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("missing-launcher-home");
    let output = Command::new(common::aeon_bin())
        .args(["serve", "--isolate-signals", "--home"])
        .arg(&home)
        .env("PATH", home.join("no-bin"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bwrap"), "{output:?}");
    assert!(!home.exists());
}
