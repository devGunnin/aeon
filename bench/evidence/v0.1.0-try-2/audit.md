# v0.1.0 try 2 audit

[Results](README.md) · [Combined release measurements](release.json) · [Layout drill-down](trial.png)

## Follow-ups

**Tau can finish a resumed Claude run while more output is arriving.**
Two item 1 resumes returned `ok` with an empty answer. In both, the
Claude stream showed stopped task notifications, a success result with
zero turns, a second initialization and new thinking events. Neither had
another result. Compare [Tau's two-second grace period](https://github.com/devGunnin/tau/blob/9927a58f3b67706e9c42f215ebfed3cf24288186/src/run.rs#L27-L28)
and [its handling of later events](https://github.com/devGunnin/tau/blob/9927a58f3b67706e9c42f215ebfed3cf24288186/src/run.rs#L533-L540).
Check whether a new Claude turn should invalidate the previous completion.
The timing fits an early cutoff. The logs do not prove what further work
would have completed.

| Aeon trial | Private stream | Worker attempt 2 | Outcome |
| --- | --- | --- | --- |
| Sound change 1 | `claude.wikqJGW7.jsonl` | 2.659 s, two stopped notifications | No change to `5f844f1c`. The orchestrator reported the same 241/780 training pairs. Verifier 5/7. |
| Layout 1 | `claude.SCwmaFfc.jsonl` | 2.580 s, six stopped notifications | An assistant event after the empty result recorded 62,616 tokens. Still no commit. Attempts 3 and 4 delivered `2b678788` and `9ac71592`. Verifier 8/9. |

**Aeon can report success before the first delivery.** In layout 1,
the first worker said it was waiting on background scans and had written
no config. The first two completion events both said the item succeeded
with no new commit. The orchestrator recognized the missing output and
resumed the worker. Check whether a worker's exit status and delivery
status are clear enough when no head exists. A review can legitimately
finish without edits. This trial recovered and had no failed item.

## Benchmark accounting

The original meter took the largest cumulative counter per session.
A resumed Claude process can start again at zero or resume from an older
checkpoint. [The meter](../../usage.py) keeps each result separately.
Subtracting the increment from the counter identifies the starting
checkpoint, even when exported logs are out of order. A resumed counter
can cover an interrupted stream only with growth beyond its own usage.

After [review](https://github.com/devGunnin/aeon/pull/61#issuecomment-7728999027),
the [offline tests](../../test_usage.py) verified the following cases.

| Single-session sequence | Meter result |
| --- | --- |
| 100 without increments, then a fresh 40 | 140 tokens, $0.014 |
| 10 streamed, resume at 40 adding 30, restart at 5 | 45 observed tokens, cost unknown |
| 100 followed by an empty result in the same log | 100 observed tokens, $0.010 reported, $0.0001 guard estimate at $1/M input |
| A zero-increment repeat exported before the original 100 | 100 tokens, $0.010 |

The [second review](https://github.com/devGunnin/aeon/pull/61#issuecomment-7729384882)
added two cases. Live sampling and fresh replay agree on both. A restart
with 40 tokens of its own and no increment after a 100-token result
retains 140 tokens, $0.014 and a $0.000140 guard estimate at $1/M input.
In one log, an empty result, 10 streamed tokens, a resume at 40 adding
30 and a restart at 5 yield 45 observed tokens. The total stays partial.
A separate test verifies that equal timestamps across files leave
the order unknown.

Replaying the saved CLI logs against the published records reproduced
all 96 token counts, reported costs and guard estimates, including
unknown and partial values. No trials ran again. The three corrections
below are relative to the original collection and remain unchanged
from the first review.

| Aeon trial | Reported USD, recorded → corrected | Tokens, recorded → corrected | Guard estimate in USD, recorded → corrected |
| --- | --- | --- | --- |
| Layout 1 | 0.04631353 → 0.07644548 | 2,227,472 → 3,909,389 observed | 0.03914553 → 0.07743278 |
| HOF topology 2 | 0.09132554 → 0.16356625 | 2,967,408 → 3,860,555 | 0.07738627 → 0.09715141 |
| Telecom 2 | 0.21372248 → 0.21584316 | 3,665,751 → 3,775,356 | 0.09874660 → 0.10086728 |

* Layout worker dollars ran $0.03729995 → $0 → $0.00646790 →
  $0.03013195. The last counter includes the third attempt. The first and
  last counters sum to $0.06743190. Orchestration adds $0.00901358.
* HOF worker counters covered distinct invocations of 2,802,816 and
  893,147 tokens. The first cost $0.07224071 and the second $0.08617998.
  Selecting the largest token and dollar totals took them from different
  invocations and lost part of each.
* Telecom's final three orchestrator results each built on the same
  $0.00443040 checkpoint. Their separate increments were $0.00085203,
  $0.00224269 and $0.00126865.

The published records use replayed measurements. Raw logs and the
original guard decisions remain unchanged. No corrected estimate above
reaches $0.50. The two zero-turn resumes leave final token counts unknown.
The meter observed 2,694,373 tokens on sound change 1 and 3,909,389 on
layout 1. Reported dollars exclude anything Claude failed to bill in a
result. Observed usage is separate from trials with complete counts.

## Earlier launch on Tau 7cfa681

At 05:43 UTC, before the measured run, Tau
`7cfa681ff8f81b96fdbbb96301ab4cfe73560d7e` refused the dedicated Claude
setup-token login on both arms. Each bus journal reported
`oauth_token` on `firstParty`. All ten agent records were errors before
inference, with no Claude streams, no reported cost or token totals, and a
zero guard estimate. The table gives repetition 1 agent seconds.

| Task | Aeon | Tau | Collection |
| --- | ---: | ---: | --- |
| Session window | 2.245 | 0.253 | Stopped before final records |
| Embedding drift | 2.157 | 0.506 | Stopped before final records |
| Batched evaluation | 2.248 | 0.253 | Stopped before final records |
| Sound change | 2.153 | 0.252 | Both errors saved, unchanged inputs 0/7 for diagnostics. Wall 27.264 and 29.036 s. |
| Layout | 2.234 | 0.252 | Stopped before final records |
| CAD | — | — | Both containers created but never started |

The batch was halted. The other 36 release slots never started.
[Tau PR #14](https://github.com/devGunnin/tau/pull/14) fixed the login
check upstream. A clean build of the merged commit ran the entire panel.
The refused starts are excluded from that build's measurements.

## Aeon delivery and retries

All 24 trials delivered nonempty diffs. The bus journals show 65
orchestrator calls and 39 worker attempts on 25 items. Every registration
had a completion. The counts omit the intentionally expired reservation
that creates the orchestrator inbox. All 25 items ended successfully,
with no system failures. Eleven trials resumed an item. Reported time
and usage include the follow-ups.

Try 1 saw four rejected retries against running workers, worker queries
about pushing or PRs in all 23 delegated release trials, and one trial
with no worker. None of these occurred in the new release logs. In
retro console 2 the worker asked for reference frames and received an
answer from the orchestrator. The worker then delivered a full pass.
The two exploratory routing cases from try 1 remain untested.

Five commands had invalid options. Session window 1, HOF 1 and telecom 2
used `--engine` on a retry. Both sound change trials combined `--fresh`
and `--message`. Aeon rejected each command and the orchestrator
corrected each one. These were recoverable command errors within a trial.

The ledger pairs the last recorded commit for each item with the final
submission size and official verifier score. Commit prefixes refer to
the private trial repositories.

| Aeon trial | Items | Attempts | Recorded heads | Submitted diff bytes | Checks |
| --- | ---: | ---: | --- | ---: | ---: |
| `session-window-debug-aeon-1` | 1 | 2 | `0dfd5577` | 20,311 | 8/9 |
| `session-window-debug-aeon-2` | 1 | 1 | `4d2fce50` | 19,198 | 5/9 |
| `embedding-drift-monitor-aeon-1` | 1 | 1 | `5b3f1420` | 19,130 | 11/11 |
| `embedding-drift-monitor-aeon-2` | 1 | 2 | `78f8c41c` | 35,667 | 9/11 |
| `batched-eval-parity-aeon-1` | 1 | 1 | `9c83488e` | 60,995 | 4/5 |
| `batched-eval-parity-aeon-2` | 1 | 1 | `bd6e2cf4` | 50,303 | 5/5 |
| `sound-change-cascade-aeon-1` | 1 | 2 | `5f844f1c` | 2,970 | 5/7 |
| `sound-change-cascade-aeon-2` | 1 | 2 | `636fe473` | 4,297 | 5/7 |
| `layout-config-recreation2-aeon-1` | 1 | 4 | `9ac71592` | 4,872 | 8/9 |
| `layout-config-recreation2-aeon-2` | 1 | 1 | `2dc6c475` | 5,607 | 9/9 |
| `cad-model-aeon-1` | 1 | 1 | `9438a79b` | 27,491,654 | 2/8 |
| `cad-model-aeon-2` | 1 | 1 | `9c20b9ff` | 383,407 | 0/8 |
| `telecom-entity-resolution-aeon-1` | 2 | 2 | `1da90ac0`, `40f613f4` | 9,590,202 | 5/10 |
| `telecom-entity-resolution-aeon-2` | 1 | 3 | `d27d2d0b` | 11,732,402 | 5/10 |
| `retro-console-soc-aeon-1` | 1 | 2 | `9b9686ef` | 121,745 | 6/8 |
| `retro-console-soc-aeon-2` | 1 | 1 | `811808a4` | 103,152 | 8/8 |
| `music-harmony-aeon-1` | 1 | 1 | `cf5aba6b` | 2,059 | 8/13 |
| `music-harmony-aeon-2` | 1 | 1 | `570a4b28` | 1,843 | 8/13 |
| `fin-saccr-rwa-aeon-1` | 1 | 1 | `30285218` | 17,245 | 21/24 |
| `fin-saccr-rwa-aeon-2` | 1 | 1 | `af63cd6b` | 24,640 | 21/24 |
| `ks-solver-cpp-aeon-1` | 1 | 2 | `6e35e3c4` | 19,955 | 1/2 |
| `ks-solver-cpp-aeon-2` | 1 | 2 | `19790aad` | 16,169 | 1/2 |
| `hof-topology-interpenetration-aeon-1` | 1 | 2 | `5a974649` | 24,116 | 27/38 |
| `hof-topology-interpenetration-aeon-2` | 1 | 2 | `0b868d74` | 916 | 25/38 |
