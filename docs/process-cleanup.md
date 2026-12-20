# Process cleanup regression

Aeon runs a foreground Tau client for each worker or orchestrator turn. The
shared Tau server launches the engines, including helpers. The old runner left
background processes running after normal exits and engine failures. Cancellation
signalled the engine's process group, which missed children that started new sessions.

Aeon now requests `tau serve --cleanup tree`. Each login check and engine runs
under a separate Linux child subreaper. After the leader exits, the supervisor
kills and waits for its adopted children until none remain. It does this before
Tau publishes completion. Aeon also clears the client process group before
reaping its leader. Neither component scans the host or signals the service cgroup.

## Jobs left running at the end of a turn

Cleanup also stops jobs a worker still needs, such as a benchmark it started in
the background before ending its turn. Tau's stop hook ([Tau PR #26](https://github.com/devGunnin/tau/pull/26))
lists the processes still running outside the CLI's session once, and asks the
agent to wait for any that are its own and whose results it needs. Tau does not
guess which processes the agent's commands started, so a hook or MCP server
outside that session can cost the agent one short turn. When cleanup stops such
processes, Tau names them in `done.warning` and says whether the run was stopped
and whether the agent had been asked. Aeon keeps the item's work and puts a way
forward first in the warning: `aeon retry ID --message TEXT` can have the worker
rerun them and wait.
`a_job_the_worker_left_running_keeps_the_work_and_tells_the_orchestrator`
checks both the asked and unasked cases with the command below. The capped chat
warning includes a stopped PID and whether the agent was asked, and the item's
log retains the full warning. It fails with Tau v0.1.1, which reports no warning.

## Evidence from 2026-12-14

Before: Aeon `7f87c70` with `tests/process_lifetime.rs` and `tests/fake/claude` from
this change, and the operator's Tau (no `--cleanup`). After: this change with Tau
main `5e77713`, the merge of Tau PR #4. Both runs used real Tau servers in isolated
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
twice. The original worker run of this change against the pre-merge Tau `6199f8a` gave
the same before and after counts.

## Reproduce

Run from an ordinary shell outside an agent session. Point the variable at an
absolute path to Tau `2cdefcd` or later. The fixtures call no models.

```sh
AEON_TEST_TAU=/path/to/tau cargo test --locked --test process_lifetime -- --ignored --nocapture
```

For the original failure, copy `tests/process_lifetime.rs` and `tests/fake/claude`
from Aeon `f6ac0a0` into a disposable checkout of `7f87c70`. Use the command
from the process cleanup guide at `f6ac0a0` with a runner older than `5e77713`.
The two tests fail and print surviving PIDs. In the paired
Tau checkout, `cargo test --locked --test bus tree_cleanup` also checks login
children, forced termination and abrupt bus death.
