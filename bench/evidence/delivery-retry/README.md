# Local delivery and premature retries

Evidence for the two Aeon problems in the [v0.1.0 item audit](../v0.1.0/items.md):
workers in local-delivery repos tried to push, and the orchestrator ran
`aeon retry --message` on items that were still running.

## Causes

**Delivery.** The orchestrator prompt said "Workers commit, push and open pull
requests themselves per repo settings". All 23 first briefs echoed it ("Commit
and open a PR per repo settings"). The local delivery note only said
"commit your work to `BRANCH`", so nothing contradicted the brief. Workers
pushed, found no remote, and messaged the orchestrator. In
`risk-scorer-replay-aeon-2`, a worker then waited for a reply until the spend stop.

**Retries.** Each rejected retry followed one of those messages while the item
was running. A worker message reached the orchestrator as `[event] item-1: TEXT`.
Item outcomes use the same `[event]` tag, and their gap notes say "send fixes with
`aeon retry ID --message TEXT`". The messages also read like final reports
("committed as 9d19036 … Push failed"), and the prompt said "Fix failures with
`retry --message`". The orchestrator saw `#1 running` in Open items or
`aeon show` and retried anyway.

## Fix

- Delivery note: local says "this repo delivers locally. Commit your work to
  `BRANCH`; do not push or open a pull request". Push adds "do not open a pull
  request". PR is unchanged.
- Orchestrator prompt: Aeon adds each repo's delivery steps, so briefs leave
  delivery out. Answer a running worker with `tau send item-ID TEXT`.
  `retry --message` needs a failed or succeeded item. "Fix failures" became
  "Fix failed items".
- A worker's own message arrives as
  ``[event] item-1 says (reply with `tau send item-1 TEXT` while it runs): TEXT``.
  Finished helper reports keep `[event] helper: helper finished (ok): TEXT`.

A prompt-only version still retried the running HOF item in its first replay
sample. Adding the hint to the event line removed retries in the replay below.

## Bench trials (Aeon arm, Haiku low)

The two tasks where v0.1.0 retried running items, one repetition each on
`2367cf0` (delivery and prompt changes, before the event-line change), Tau
`8548c16`. Counts come from [`audit.py`](audit.py) over the trial records.

| | Before: v0.1.0, HOF 1–2 and telecom 1–2 | After: HOF 1 and telecom 1 |
| --- | ---: | ---: |
| Briefs mentioning push or PR | 4/4 | 0/2 |
| Worker `git push` calls | 6 | 0 |
| Worker messages about push, remote or PR | 3 | 0 |
| `aeon retry --message` on a running item | 2 | 0 |

- HOF 1 after: the worker asked mid-run whether to accept three unassigned
  topology names. The orchestrator answered with `tau send item-1`. The worker
  shipped `9ac5f27b` (27/38 checks, the same as v0.1.0 HOF 1 and 2).
- Telecom 1 after: no worker messages. The worker reported "I did not push or
  open a PR" and Aeon recorded `4542d01e`. The adapter then needed SIGKILL to
  stop `aeon serve` within its 6-second limit, with host load near 28 on 12
  CPUs, so the trial is marked infra and ungraded. The orchestrator's last
  turn had already finished.

## Replay of the retry turns

[`replay.py`](replay.py) replays two recorded v0.1.0 conversations with
`claude-haiku-5-5` at low effort. Turn 1 is the operator's task. Turn 2
resumes that session with the recorded worker message while item 1 runs.
Fake [`aeon` and `tau`](fake/) report item 1 as running and reject
`retry --message` the way Aeon does. "Before" is the `main` prompt (`f72d212`)
and the old event line. "After" is this branch. Four samples for each arm and
trial ran under `bwrap` with a read-only filesystem.

| Arm | Briefs mentioning push/PR | `retry --message` on the running item |
| --- | ---: | ---: |
| Before | 5/6 | 4/6 |
| After | 0/5 | 0/5 |

Both columns count runs whose turn 1 queued item 1. One more "after" run
reached turn 2 without queueing and also answered with `tau send`.
Turn 1 skipped queueing in two "before" runs and one "after" run, and two
"after" layout runs hit the 900-second limit in turn 1. That is the
`sound-change-cascade-aeon-1` symptom. The operator text in these tasks says
"implement the solution and verify it", and the rate is similar in both arms,
so this change does not address it. Per-run results are in [table.md](table.md).

```sh
python3 bench/evidence/delivery-retry/replay.py f72d212 WORKTREE 4
python3 bench/evidence/delivery-retry/analyze.py
```
