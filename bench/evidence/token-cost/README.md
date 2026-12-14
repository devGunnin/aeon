# Where the extra tokens went

The saved Agora results show 5 of 24 passes in #28 and 4 of 24 in #89.
The 21 trials with complete meters on both sides grew **50.14M → 84.02M**
($3.92 → $6.08). Workers account for 33.59M of the 33.88M increase.
They took more steps, often
with a large history. The records show both useful work and redundant waits.
They don't establish that any one merge caused workers to choose longer solutions.

[Agora sessions](agora.csv) and [direct Pneuma sessions](pneuma.csv) give the
breakdown for every trial and repetition. Each row represents one Claude
session, including its resumes. Sum `session_tokens` or take `trial_tokens`
once per trial. The latter includes observed usage on errors. Dollars are
Claude's reported list costs. The interrupted session has no exact cost.

## Reconcile the totals first

| Selection | #28 | #89 |
|---|---:|---:|
| Sum of non-null trial totals | 54,517,716 (22, $4.18) | 97,016,187 (23, $6.72) |
| Also include recorded partial counts | 67,141,387 | 101,797,777 |
| All 24 replayed with the newer meter | ≥93,444,725 | 101,797,777 |
| Same 21 complete pairs | 50,144,091 | 84,020,945 |
| Same 19 complete pairs never limited | 48,772,653 | 79,981,115 |
| Four formerly limited trials, replayed | ≥40,298,447 | 17,035,072 |
| All 20 never limited, replayed | 53,146,278 | 84,762,705 |

I ran the two versions of [Meter](../../usage.py) on each saved set of
`claude.*.jsonl` files, grouping by session and using the largest cumulative
`modelUsage` and cost once. The meters agreed on 47/48 Agora trials and all
48 direct trials. The [adapter](../../agent.py) moves tokens to
`observed_tokens` and clears cost on agent errors. That dropped CAD 2
(6.50M, rejected follow-up target) and layout 1 (6.13M recorded, timeout)
from #28, and telecom 2 (4.78M, commit identity mismatch) from #89.
CAD and telecom have complete CLI counters despite delivery errors.

Only **layout 1 in #28** changed under #30. Its stopped worker streamed
26,303,338 tokens. The two successful resumes together account for the
entire final 5,834,818-token snapshot. The old meter assumed the snapshot
included the stopped run. The new one restores that missing floor, giving
32,138,156 worker tokens plus 290,183 orchestrator tokens. The bus confirms
the order and the stopped count independently of exported file timestamps.
The [old item display](../release/findings.md) also double-counted 597,744
tokens separately. Neither issue enters the headline comparison.
The all-trial gap is **at most 8,353,052 tokens**. The first run reported
at least $4.62 across sessions with known costs, versus $7.04 in #89.
The interrupted worker's output and cost remain incomplete.

Direct Pneuma's 24 saved totals sum to 69.86M → 59.09M, including trials
with verifier errors. I couldn't reproduce 52M → 45M from those directories.
Its worker calls went 739 → 697 and Monitor calls 34 → 0.

## Resumed and interrupted sessions

### Resumed sessions

| Arm and role | #28 resumed sessions (resume launches) | #28 token share (whole session / resumed launches) | #89 resumed sessions (resume launches) | #89 token share (whole session / resumed launches) |
|---|---:|---:|---:|---:|
| Agora workers | 1/26 (2) | 32,138,156 (34.4%) / 5,834,818 (6.2%) | 1/25 (3) | 11,864,800 (11.7%) / ≥6,408,521 (6.3%) |
| Agora orchestrator | 24/24 (29) | 2,823,404 (3.0%) / ≥1,513,781 (1.6%) | 24/24 (28) | 2,920,181 (2.9%) / ≥1,618,439 (1.6%) |
| Direct Pneuma | 0/24 (0) | 0 (0%) | 0/24 (0) | 0 (0%) |

* **Workers:** Only one worker session resumed in either run — `layout-config-recreation2-1`
  `item-1` (0 resumed workers across the 21 complete pairs). Multi-item trials
  (`cad-model-2` in #28, `hof-topology-interpenetration-1` in #89) queued separate
  worker sessions instead of resuming.
  * In #28 (`item-1`, 3 launches): **1 timeout resume** (plain `retry`, launch 2:
    597,744 tokens) and **1 `retry --message` follow-up** (launch 3: 5,237,074 tokens);
    0 crash/restart recoveries. The whole session was 34.4% of #28's 93.44M total
    (35.5% of worker tokens), while the 2 resumed launches alone were 6.2% (6.4% of
    worker tokens).
  * In #89 (`item-1`, 4 launches): **3 `retry --message` follow-ups** (launches 2–4,
    requesting improvements on a below-target result); 0 timeout resumes and 0
    crash/restart recoveries. The whole session was 11.7% of #89's 101.80M total
    (12.0% of worker tokens). The 3 resumed launches carried 6,408,521 input context
    tokens (54.4% of the session's 11,773,730 input tokens, 6.3% of #89 total;
    `agora.csv` does not split the session's 91,070 output tokens across launches).
* **Orchestrator:** Every trial resumes the orchestrator session for follow-up turns
  (29 resume launches across 53 total launches in #28; 28 across 52 in #89). Resumed
  orchestrator launches carried 1,513,781 input context tokens in #28 and 1,618,439
  in #89 (excluding per-launch output).

### Interrupted sessions

Across all 48 Agora trials (99 sessions, 161 launches) and all 48 direct Pneuma
trials, there was **only one interrupted session**:

* **#28 `layout-config-recreation2-1`, `item-1`, launch 1** — **26,303,338** streamed
  tokens missed by the old meter (217 turns, 107 `Monitor` calls; final output and
  cost incomplete). Interrupted by an orchestrator-chosen worker time limit
  (`--time-limit 3600`, stopped at 3,600.16 s), not a cancel, spend guard, crash, or
  daemon restart.
* No other session in #28 or #89 was interrupted. The other error trials (`cad-model-2`
  in #28, `telecom-entity-resolution-2` in #89) finished their worker sessions with
  complete CLI counters and failed during preparation or delivery.
* On current `main`, PR #32 removed `--time-limit` from `ORCHESTRATOR_PROMPT` (0/25
  workers had a time limit in #89 vs 6/26 across 4 trials in #28, and 0 timed out),
  and PR #30 fixed interrupted-session metering in both Aeon and `bench/usage.py`.

## Same 21 complete pairs

| Run and role | Uncached input | Cache reads | Cache writes | Output | Model calls | Mean context | USD |
|---|---:|---:|---:|---:|---:|---:|---:|
| #28 orchestrator | 172 | 1,756,178 | 257,595 | 43,663 | 86 | 23,418 | 0.091 |
| #89 orchestrator | 192 | 2,019,068 | 278,838 | 49,548 | 96 | 23,939 | 0.101 |
| #28 workers | 1,038 | 44,508,099 | 1,986,840 | 1,590,506 | 519 | 89,588 | 3.834 |
| #89 workers | 15,717 | 77,192,583 | 2,441,470 | 2,023,529 | 821 | 96,998 | 5.983 |

A turn here is a distinct assistant message ID with usage, counting
multiple content blocks once. Context is uncached input plus both cache
categories. The CSV lists every context in order, with a slash between
launches. Prompt lengths use characters. Multiple result events can occur
in one launch. Summing just the last result's `num_turns` misses earlier
work. I couldn't reproduce 269 → 400 as full worker call counts. One web
search in finance 1 adds 14,047 input tokens outside the visible contexts.

At the earlier mean context the 302 extra calls explain 27.06M input tokens.
The change in mean adds 6.08M. Worker calls above 100k input went from 195
to 356, processing 27.81M → 52.08M. Pricing these 21 pairs at the bench's
flat stop rates gives $1.73 → $2.37. The gap to CLI cost grew from $2.20
to $3.71 and is concentrated in sessions crossing 100k. Cache reads explain
most of the token increase, but tokens alone don't predict dollars.

### What changed inside workers

* **HOF +11.89M** across both repetitions. In rep 1 the orchestrator
  requested a separate 3.65M review of unknown topologies and implausible
  results. In rep 2 the worker made 25 Monitor calls, many watching the
  same ring analysis. Those calls carried 3.38M input. Nine expired
  monitor notifications after the report added 1,431,337 tokens
  ($0.078, including output) in the same process.
* **Sound change +5.77M.** Rep 2 went from 22 to 64 calls, including
  ordering searches and repeated Bash progress checks. Calls 56–61
  alone processed 747,339 input tokens checking the annealing run.
* **Batched eval +5.40M.** Rep 1 made 12 Monitor and seven ScheduleWakeup
  calls, including the stop, with 2.37M input. Acknowledging a duplicate
  result and stopping the timer after the report cost 423,009 tokens.
  The gap from the duplicate report to the wakeup was 1,147 seconds.
  Waiting itself used no tokens.
* **Retro console +3.87M.** Rep 1 took fewer calls (60 → 51) but ended
  at 237k context instead of 178k. **KS +2.67M.** Rep 1 went 6 → 41
  calls debugging derivatives and mock solution accuracy. Rep 2 went
  the other way, 13 → 6. Both earlier workers finished well inside their
  hour (150 and 373 seconds).

Across these 21 pairs, Bash calls rose 423 → 622, Read 30 → 49, Edit
28 → 52, Write 32 → 63. Monitor and ScheduleWakeup together rose 4 → 45
and carried 0.36M → 6.01M input. Some of those waits were useful.
In HOF 2 and batched eval 1, Claude Code rejected long shell sleeps
and suggested Monitor. Each call returned immediately with a new watch ID.
While earlier watches remained active, the worker started more.
The older interrupted layout run alone used 107 monitors. That behavior
already existed and was largely invisible in the headline.

### Revision checks

* #28 used Agora `7f87c70` and Pneuma `36f4a27`. #89 used `6687510` and
  `c8fb20f`. Both used the same Claude Code 2.1.346 binary, Haiku 5.5
  low, identical first orchestrator user prompts and unchanged Claude
  runner arguments and preamble. Workers got their briefs with no extra
  system text. Across the 21 pairs the first briefs totaled 41,327 →
  40,469 characters and mean initial worker input was 20,807 → 20,765.
  HOF 2's brief shrank 2,417 → 1,226 characters and still requested
  verification. KS 1 grew 1,539 → 2,478 with more oracle details.
* Agora #29 added SHA targets, #32 removed the time-limit hint and
  preserved timed-out work, and #34 removed delivery advice. Only layout
  1 hit a limit. It was also the only resumed worker in either run,
  with two resumes in #28 and three in #89. The latter were requests
  to improve a below-target result. Across all trials there were 28
  worker launches in each run and 53 → 52 orchestrator launches.
* #30 is covered by the replay. #31, #33 and #35–37 changed chat display,
  rebase checks, subscription reporting, engine support and error handling.
  No corresponding retry or prompt expansion appears. #38 postdates #89.
  Pneuma #5 retained multiple reports and live usage within a process.
  It didn't initiate additional model calls. #6–9 cover cleanup, another
  engine, the model list and journal locking. The benchmark reads raw
  Claude streams independently of the bus and item counters.

## Small reproduction on Aeon

The change gives Claude workers a short system note on waiting, duplicate
watches, cleanup and contacting the orchestrator. The brief stays verbatim.
It sets no deadlines, blocks no tools and leaves the meter alone.

I used the [bench adapter](../../agent.py) in separate containers, Aeon
`4c85a13` before and with the patch, Tau `7cb8019`, Claude Code 2.1.346,
Haiku 5.5 low. [Reproduction sessions](repro.csv) include the first draft
as well as the final wording. These are single observations, with different
model decisions and cache reuse. They can't predict a panel-wide saving.

### Same worker brief, monitor left running

In the session-window image, start a Monitor for a build warning file,
run a 12-second foreground smoke check and record its result and any
warning in `check.txt`. Both workers chose ten-minute watches. Both
delivered the correct result. The only change to the input was the system
note. The benchmark clock includes queueing and delivery.

| Build | Agent seconds | Post-report model calls | Worker tokens | Trial tokens | Trial USD |
|---|---:|---:|---:|---:|---:|
| Stock | 619.0 | 1 | 120,289 | 233,715 | 0.00884 |
| Final | 37.8 | 0 | 147,335 | 257,900 | 0.00754 |

Stock reported success, waited 586 seconds, then spent 25,466 tokens
acknowledging expiry. The patched worker used TaskStop before reporting
and exited a second later. Tool discovery and cleanup took extra calls.
This short case saved wall time and removed the stale reply, but used
24,185 more total tokens. In a separate 60-second background command
check, both workers received completion and recorded the output correctly
(224,507 → 197,745 trial tokens, five worker calls each).

### Terminal-Bench 4.1, Aeon arm only

I ran the locked tasks through `bench/run.py`'s staging and scheduling
functions with one repetition per build and the standard spend setting.
The two matched prompts have identical hashes across builds.

| Task | Stock tokens | Final tokens | Worker calls | Checks passed |
|---|---:|---:|---:|---:|
| session-window-debug | 1,646,470 | 599,927 | 25 → 11 | 5/9 → 5/9 |
| embedding-drift-monitor | 1,089,463 | 916,140 | 20 → 16 | 9/11 → 11/11 |
| Total | 2,735,933 | 1,516,067 | 45 → 27 | |

Combined CLI cost went from $0.1001 to $0.0695. One of two tasks passed
after the change, up from zero. Neither pair exercised Monitor. The
workers used different approaches, including more Bash commands and fewer
individual Write and Edit calls. These totals describe the sample and
don't isolate the effect of the note.

I also ran sound-change-cascade on stock and an initial draft that
mentioned cleanup without explaining that watches stay active. The draft
used 3.64M vs 3.80M tokens but took 2,270 vs 408 seconds. Both passed
5/7 checks. A partial solution prompted a second worker. Together they
started 17 monitors. This led to the clarification about duplicate
notifications. I didn't rerun that task on the final wording. The focused
test verifies cleanup in one case. Whether the note reliably reduces
duplicate watches on long searches remains open.
