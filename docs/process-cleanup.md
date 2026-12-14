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

Before: Agora `7f87c70` with `tests/process_lifetime.rs` and `tests/fake/claude` from
this change, and the operator's Pneuma (no `--cleanup`). After: this change with Pneuma
main `5e77713`, the merge of Pneuma PR #4. Both runs used real Pneuma servers in isolated
test homes with scripted Claude Code and Codex CLIs. Each probe started two 30-second sleeps.
One stayed in the original group. The other started a new session, cleared its environment
and ignored TERM. The test checked each PID while the daemon was still running.

| Finished run | Surviving PIDs before | Survivors after |
| --- | --- | ---: |
| Detached Codex helper | 1124984, 1124985 | 0 |
| Claude orchestrator turn | 1125084, 1125085 | 0 |
| Successful Claude item | 1125126, 1125127 | 0 |
| Failed Claude item | 1124990, 1124991 | 0 |
| Cancelled parent | 1124948 | 0 |
| Spend stop | 1125042 | 0 |

Before, both tests failed with `surviving descendants` listing these 10 PIDs. After, both
passed. The running parent's two descendants (1117781, 1117783) stayed alive while the
helper, orchestrator turn and sibling item finished, and were gone after its cancellation.
The fixed tests also passed 15 consecutive times, and 10 more with every CPU oversubscribed
twice. The original worker run of this change against the pre-merge Pneuma `6199f8a` gave
the same before and after counts.

## Reproduce

Run from an ordinary shell outside an agent session. Point the variable at an
absolute path to a Pneuma built from main `5e77713` or later. The fixtures call no models.

```sh
AGORA_TEST_PNEUMA=/path/to/pneuma cargo test --locked --test process_lifetime -- --ignored --nocapture
```

For the original failure, copy `tests/process_lifetime.rs` and `tests/fake/claude`
into a disposable checkout of Agora `7f87c70` and run the same command with a Pneuma
older than `5e77713`. The two tests fail and print surviving PIDs. In the paired
Pneuma checkout, `cargo test --locked --test bus tree_cleanup` also checks login
children, forced termination and abrupt bus death.
