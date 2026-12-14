# Release benchmark review

## Shared spend guard and interrupted delivery

The [post-sweep series](https://github.com/devGunnin/agora/pull/21) stopped
17 Agora, 13 Pneuma, 15 Claude and one Codex trial at $0.05. Codex already
used token estimates. Its missing dollar field did not exempt it. The old
meter substituted reported Claude dollars where available and used different
cache-write rates for the two engines.

* Replaying the retained CLI logs reproduced all 95 available estimates.
  The largest was $0.059217. None of these snapshots reaches the new $0.50
  threshold. The stopped Codex trial's live rollout was unavailable for
  replay. Its recorded estimate was $0.050740. Interrupted logs cannot tell
  us how much work remained.
* All 24 Agora estimates reproduced independently of Agora's own counters.
  In 16 of the 17 stops no Claude session repeated. In `cad-model-agora-1`
  the latest orchestrator total ($0.00509323), shipped worker total
  ($0.03637089) and new worker usage ($0.01111380) sum to the recorded
  $0.05257792. Agora's resume overcount did not inflate the guard.
* Replaying that trial's `items.json` through the adapter used to select
  `1f54267` and report “No shipped commit”. It now selects `3653e99` while
  attempt 2 is running. A temporary Git repository confirmed the detached
  copy contains the shipped file and excludes the unfinished edit. Spend
  stops still earn zero.
* With no reported cost, simulated CLI streams for every arm used 120,000
  output tokens ($0.06), then 1,000,000 cumulative ($0.50). Previously
  all stopped on the first sample. Now all stop on the second.
* In the mixed-token fixture, Claude reports $0.001 and Codex reports no
  cost. Both reach $0.50 with 1M uncached input, 600k output, 2M cache
  reads and 400k cache writes. A simulated slow Agora status request no
  longer delays a stop already due. The monitor samples again at completion
  to catch usage flushed during the last poll.

Run `python3 -m unittest discover -s bench` for the offline regressions in
[the adapter](../test_bench.py) and [the meter](../test_usage.py).

One `session-window-debug` smoke (`--reference --reps 1 --jobs 4`, Agora
`1a90660`, Pneuma `36f4a27`) had **zero spend stops**. Pneuma, Claude and
Codex each passed 6/9 checks. Codex reported no cost and the guard estimated
$0.003737. Agora continued past the old cutoff. Its first item shipped
`77f41b7`, its second failed because the branch was still checked out, and
its third shipped `05066db` from the same input. The adapter refused to
choose between independent tips, so Agora was ungraded and the run exited 2.
Replaying its retained CLI logs gave $0.085720. No trial was retried.

The smoke exposed an Agora follow-up problem. Item 1 left ten uncommitted
files, blocking a retry. Item 2 tried to reuse its checked-out branch.
Item 3 started over from `01c0662`. The final chat named item 3, but neither
delivered commit contained the other. Choosing by chat text or arrival order
would guess which work to discard. The adapter now records this as an Agora
error and skips the verifier. Replaying the saved items and CLI logs with
the recorded independent tips reproduced both SHAs, the failed item and
1,951,811 observed tokens. Previously an adapter exception lost those details
from the trial result. The comparison still exits 2.

## Original release review

The [original measurements](../baseline.json) at Agora `29f4491` and Pneuma
`d53b46b` are unchanged. We replayed retained logs, graded untouched inputs
and ran one four-arm smoke test. We did not repeat the baseline.

| Historical report | Before | After |
| --- | --- | --- |
| Overview | [Pass count](overview.png) | [Checks and passes by arm and task](overview-after.png) |
| Same failed trial | [Original](trial.png) | [Selection totals and verifier detail](trial-after.png) |

Both versions display the historical usage as recorded. The corrections
below apply to future runs. Chromium opened the local file at desktop and
390 px widths, expanded a trial and decoded its embedded `agent.json`.
All 1,697 compressed artifacts matched the originals byte for byte.

## Why 22 Agora queues were empty

We checked the 30 scored Agora directories against `results.json`, excluding
the two discarded infrastructure attempts. For all 22 empty `items.json`
files the bus registered only the orchestrator. Its Claude tool calls
referenced the repository, with no queue command. Of these, 17 replied with
a diff, four replied without edits and one timed out writing a solver.

* `session-window-debug-agora-1` wrote `/app/app/sessions.py` and edited
  `/app/app/gc.py`. The chat said “I fixed three of the processor's bugs”.
* `batched-eval-parity-agora-2` cited the 240-second budget when declining
  to edit after 13.146 seconds. `photonic-waveguide-routing-agora-2` timed
  out after 240.160 seconds.

Matched runs without the deadline used the same four tasks, model, effort,
Pneuma and operator text. The retained audit found **0/4** workers on
`29f4491`, **4/4** with only the opening paragraph from [PR #16](https://github.com/devGunnin/agora/pull/16)
and **4/4** on main `1da0b83`. The old orchestrator took on the coding.
PR #16 addresses delegation. No product code changes are included here.

## Delivery and the native arms

The old benchmark told workers to use `/app` even in a worktree. In the
matched main run, the session worker wrote “You asked for the final working
copy in `/app`, so I'll make the edits there”. Its successful item had
`commit_sha: null`. The fallback graded those unshipped edits at 8/9.
An empty delivery now submits the starting commit in a detached worktree.

The focused `session-window-debug` smoke used main `1da0b83`, Pneuma
`d53b46b`, low effort and one repetition. All four prompt SHA-256 values
were `14ae795e82ceb49c3a3c447ce34dcfe276646ee9158f7b815c62387eef1ff2dc`.
Each received worktree-relative paths, no deadline and explicit instructions
to finish without clarification. Native Claude and Codex retained their
normal tools and permission bypass inside the isolated trial.

| Arm | Agent seconds | Observed checks | Result | Measured tokens | Reported USD |
| --- | ---: | ---: | --- | ---: | ---: |
| Agora | 343.472 | 5/9 | Spend stop, 0/9 credited | Unknown | Unknown |
| Pneuma | 67.341 | 6/9 | Fail | 362,627 | 0.01590791 |
| Claude | 92.626 | 6/9 | Fail | 486,403 | 0.02088093 |
| Codex | 114.937 | 6/9 | Fail | 216,465 | Unknown |

**Agora follow-up.** Item 1 shipped `0536a8d`. The adapter log confirmed
`Preparing worktree (detached HEAD 0536a8d)`. The orchestrator mistook eight
untracked cache files for evidence that the branch had no commit. Item 2
failed because the branch was already checked out. The orchestrator started
item 3 from main and hit the spend stop. The harness never resubmitted the
trial. Agora should check the recorded commit before queuing replacement
work. This is separate from the earlier delegation problem.

The smoke exposed two more issues. The result originally showed only the
spend stop. Replaying its chat and items with the final adapter also reports
`item 2 failed` and the worktree error. While item 3 was thinking, reported
usage lagged its streamed estimates. The final meter uses those estimates
only for the spend stop. Replaying the final snapshot raised estimated spend
from $0.05154 to $0.06412. The 674,574 observed tokens and unknown totals
did not change. The smoke timings predate that adjustment.

## Regression controls

All 15 untouched agent images lacked `/tests` and `/solution`. All 15
separate verifiers returned zero binary reward. Two tasks scored the same
partial credit on untouched inputs and all eight historical submissions.
A third stopped at a different preliminary suite. The [12-task release
panel](../tasks.md) drops those three by default, reducing 120 trials to 96
and the forecast from $2.56 to $2.05. Actual wall time remains unbounded.

We replaced each historical submission’s grade with its untouched grade,
leaving timings fixed. The pass-only test caught **zero** arms. Partial
credit missed Agora with repetition 1 alone and Codex with repetition 2
alone. With both, the gate returned exit 1 for **all four**. This sensitivity
check uses the old data and does not predict a future pass rate.

| Arm | Tasks losing checks | Tasks improving | Adjusted p |
| --- | ---: | ---: | ---: |
| Agora | 8 | 0 | 0.046875 |
| Pneuma | 10 | 0 | 0.011719 |
| Claude | 12 | 0 | 0.002930 |
| Codex | 9 | 0 | 0.023438 |

[Gate tests](../test_gate.py) reproduce this comparison, the seven-vs-eight
loss boundary, tied tasks, slowdowns and repeated trials. A reference with
only seven positive tasks in any arm could previously clear a comparison
even after losing all credit. Preflight now refuses it. Missing pairs,
changed prompts, native binaries or models, malformed times and contradictory
rewards also fail validation before a release can clear the gate.

## Meter and lifecycle checks

| Before | After |
| --- | --- |
| Claude resume counted prior output again on `ks-solver-cpp-agora-1` at 369,584 tokens and $0.03307445 | 301,264 and $0.02967251 |
| `wal-recovery-ordering-agora-2` reported 652,948 and $0.02769525 | 485,024 and $0.02143753 |
| Codex usage could only be recovered from live rollouts | All 27 completed Codex totals reproduced from retained CLI output. A resumed thread plus a separate worker matched the 444,541-token live counter. Dollars remain unknown. |
| A completed parent could mask missing helper usage | A 20-token parent and unmetered child report 20 observed and unknown totals |
| Pneuma foreground exit could race detached work | The adapter keeps metering until the bus settles. The fixture hits the spend stop while its helper is active. |
| A status timeout was polled again. A skipped check looked like a failed check. | One failed poll or incomplete verifier record makes the result inconclusive. The failure and traceback are retained. |
| Mixed Git versions rejected `git maintenance run --detach` on telecom in all four arms | With the staged Git first throughout, all 15 clean controls ran maintenance successfully using Git 2.55.0 |
| No workflow started the benchmark, but direct invocation had no event guard | Pull request, target, merge queue and push fixtures all stop before task loading |

[Adapter tests](../test_bench.py) and [usage tests](../test_usage.py) run
offline. The private source directories under `~/.local/share/agora-bench/`
are `29f4491-d53b46b/`, `check-25/` and `review18-WRf691/`. Raw transcripts,
logins and offline reports stay out of Git.
