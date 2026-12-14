# Why item #89 waited 3.5 hours

Item #89 was a Codex worker (`gpt-6.3-astra`) running the TB4 release benchmark on Agora
`6687510` and Pneuma `c8fb20f`. Times are UTC. Sources: the worker's Codex session
`01a27408-936f-7a41-ab17-606835d39d65`, the operator bus journal, the run directory
`6687510-c8fb20f-oR75zX`, and `docker top` on the trial container.

## What the idle `python3` was

PID 1856787 (`python3 -u - …/tmp/tmp8md9t4ls/tools`) was the worker's own script.
At 15:03, the bench controller `run.py` (run by `measure.sh` in exec session 1256)
had exited with 143 (SIGTERM) during the exploratory panel. The sender is not in the
session, the bus journal or the system journal. Its ten trial containers kept running.
The worker restarted `bench/egress.py`'s provider proxy on the old `tools/https.sock`:

```python
with provider_proxy(directory):
    print('Restored', os.getpid())
    signal.pause()
```

The proxy is meant to live until it is killed, because running trials use it to reach the
model APIs. The worker then wrote `resume.py` (exec session 72019). It reattached the ten
containers and ran the remaining slots.

## What the worker was waiting for

The worker's `more(seconds)` loop polled session 72019, which ran `resume.py`. It checked
`ps -p 1856787` only to confirm the proxy was still up. `resume.py` printed 23 of 24
results by 17:44. The 24th trial, `photonic-waveguide-routing-pneuma-1` (Tau arm,
Haiku, container `d07e66ee1237`), started at 15:04 and never finished:

```
PID      COMMAND     ELAPSED   %CPU   (docker top, 17:53)
1880811  claude      02:48:59  0.0
1880817  claude.bin  02:48:59  0.2
3515764  python3     41:06     66.3   <- the agent's PathFinder router, three runs
3880375  sleep       04:22     0.0    <- its "Poll PathFinder convergence" loop
```

That agent was still working. It made 98 model turns and restarted its router with new
heuristics. Its usage stream came to about $0.07 at the bench's rates, far below the $0.50 guard,
and the bench sets no agent deadline. The worker said so at 17:53: "The last Pneuma
trial is still running its routing search." Then it waited another 90 minutes for it.
That wait was the worker's choice under the bench's no-deadline rule, not a hang in
Agora, Tau or the bench tooling. Nothing needs to exit sooner.

## Why the orchestrator could not stop the wait

Bus journal sends to `item-89`:

| Sent | Text |
| --- | --- |
| 10:53 | "Operator worry: early Agora numbers look worse than before…" |
| 17:58 | "…stop it, record that trial as unfinished (say why), and deliver your report…" |

Neither text appears in the worker's session. Tau gives Claude Code runs a PostToolUse
hook (`tau inbox --hook`) but gave Codex runs none. A Codex worker saw a message only if
it ran `tau inbox` itself, and #89 never did. That affects every Codex worker, short or
long. Claude workers were not affected.

Fix: [devGunnin/tau#11](https://github.com/devGunnin/tau/pull/11) gives Codex bus runs
the same hook. The PR shows a real Codex run on a real bus reporting `NONE` before the
fix and the sent text after it. Messages still arrive when the worker's current tool call
returns. With the fix, #89 would have seen the first message within minutes. It would
have seen the second when its 90-minute wait ended, or earlier if the trial finished.
Choosing shorter waits stays the worker's call.

## Left as found

`resume.py` was cancelled with the item, so the trial container is orphaned and its
proxy is gone. `d07e66ee1237` was still up at 22:47 local time. The result can no
longer be collected, so remove it with `docker rm -f d07e66ee1237` when convenient.
