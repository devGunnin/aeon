# Process cleanup regression

Agora runs a foreground Pneuma client for each worker or orchestrator turn. The
shared Pneuma server launches the engines, including helpers. The old runner left
background processes running after normal exits and engine failures. Cancellation
signalled the engine's process group, which missed children that started new sessions.

Agora now requests `pneuma serve --cleanup tree`. Each login check and engine runs
under a separate Linux child subreaper. After the leader exits, the supervisor
kills and waits for its adopted children until none remain. It does this before
Pneuma publishes completion. Agora also clears the client process group before
reaping its leader. Neither component scans the host or signals the service cgroup.

## Evidence from 2026-12-14

The first run used Agora `7f87c70` and the installed operator Pneuma. The second
used this change and Pneuma `6199f8a`. Both used real Pneuma servers in isolated
test homes and scripted Claude Code and Codex CLIs. Each probe started two
30-second sleeps. One stayed in the original group. The other started a new
session, cleared its environment and ignored TERM.
The test checked each PID while the daemon was still running.

| Finished run | Surviving PIDs before | Survivors after |
| --- | --- | ---: |
| Detached Codex helper | 555892, 555893 | 0 |
| Claude orchestrator turn | 556006, 556008 | 0 |
| Successful Claude item | 556104, 556105 | 0 |
| Failed Claude item | 555913, 555914 | 0 |
| Cancelled parent | 555871 | 0 |
| Spend stop | 555974 | 0 |

In the fixed run the parent's two children (561625 and 561626) were alive after
the helper, orchestrator and concurrent item finished. Both disappeared on parent
cancellation. The initial ten survivors were also visible in `ps` after the old
daemons exited. All original probes subsequently expired.

A separate stress check ran four jobs concurrently on one server, reusing each
name six times. None of the 48 descendants survived completion. The server
inherited blocked SIGCHLD and SIGUSR1 during this check.

## Reproduce

Run from an ordinary shell outside an agent session. Point the variable at an
absolute path to the built Pneuma with tree cleanup. The fixtures call no models.

```sh
AGORA_TEST_PNEUMA=/path/to/pneuma cargo test --locked --test process_lifetime -- --ignored --nocapture
```

For the original failure, copy `tests/process_lifetime.rs` and `tests/fake/claude`
into a disposable checkout of Agora `7f87c70` and run the same command with the
old operator Pneuma. The two tests fail and print surviving PIDs. In the paired
Pneuma checkout, `cargo test --locked --test bus tree_cleanup` also checks login
children, forced termination and abrupt bus death.
