# v0.1.0 release benchmark

**Aeon missed the release bar.** It passed 197/288 checks (68.4%) against
201/278 (72.3%) in item #89. Both runs solved four trials. Every new
release trial was scored. Reported cost rose 17.6% and tokens rose 13.7%.
The combined comparison has five unscored release slots in the reused arms,
so it cannot clear the statistical gate.

[Release records](release.json) · [Exploratory records](exploratory.json) ·
[Aeon item audit and follow-ups](items.md) · [HTML overview](overview.png) ·
[Sound-change drill-down](trial.png)

## Release panel

Each row compares [PR #28](../release/README.md) → v0.1.0 for 12 tasks
run twice. Parentheses beside cost or tokens count unknown totals.
Wall seconds sum overlapping trials including setup and grading. The HTML
matrix shows agent seconds. The fresh Aeon panel elapsed in 6,449.21 s.
There is no common elapsed time for the combined runs.

| Arm | Checks | Full passes | Reported USD | Tokens | Wall s |
| --- | --- | --- | --- | --- | --- |
| Aeon | 200/271 → 197/288 | 5/22 → 4/24 | 4.175935 (2) → 7.902238 | 54,517,716 (2) → 110,321,009 | 21,575 → 28,543 |
| Tau | 201/288 → 181/256 | 1/24 → 3/21 | 4.695577 → 4.099772 | 69,862,245 → 59,089,331 | 13,480 → 29,500 |
| Claude | 174/277 → 180/268 | 1/23 → 2/22 | 2.375421 (1) → 3.752378 (2) | 42,931,486 (1) → 42,512,371 (2) | 16,602 → 32,102 |
| Codex | 124/272 → 116/288 | 0/22 → 0/24 | Unknown in both | 11,098,024 → 8,914,265 | 5,870 → 5,387 |

| Arm | Checks | Pass | Task fail | Spend stop | Error | Infra |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Aeon | 68.4% | 4 | 20 | 0 | 0 | 0 |
| Tau | 70.7% | 3 | 18 | 0 | 0 | 3 |
| Claude | 67.2% | 2 | 19 | 1 | 1 | 1 |
| Codex | 40.3% | 0 | 24 | 0 | 0 | 0 |
| Total | 674/1,100 | 9 | 81 | 1 | 1 | 4 |

There were no agent timeouts. Errors and infrastructure failures are
unscored. Spend stops earn zero credit. Usage and time include available
measurements from all slots. Reported dollars can exceed the guard
estimate. For example, retro console repetition 1 on Aeon reported
$1.370814 against a guard estimate of $0.374520.

### How much changed against item #89?

The [item #89 measurements](../token-cost/README.md) omit final cost and
tokens for the identity refusal in telecom repetition 2. That slot now
earns 6/10 and adds $0.510504 and 6,796,264 tokens to the known totals.

| Aeon release sample | Checks | Passes | Reported USD | Tokens | Wall s |
| --- | ---: | ---: | ---: | ---: | ---: |
| Item #89, 23 scored, one error | 201/278 | 4/23 | 6.721537 | 97,016,187 | 25,444 |
| Rerun, same 23 scored slots | 191/278 | 4/23 | 7.391734 | 103,524,745 | 27,566 |
| Rerun, all 24 | 197/288 | 4/24 | 7.902238 | 110,321,009 | 28,543 |

On the same 23 slots, cost rose 10.0% and tokens rose 6.7%. The largest
cost increases were retro console 1 (+$0.452), telecom 1 (+$0.392)
and layout 2 (+$0.347). Music lost six checks, sound change lost five
and batched evaluation lost two. Embedding, layout and telecom gained one
each. The matched comparison excludes the prior error and its time from
both sides. Its item #89 wall total is 24,505 s.

## Exploratory panel

The six new trials took 4,371.94 s. The [24 slots](exploratory.json)
include four passes, 16 task failures, one spend stop, two engine errors
and one unfinished slot. All four passes came from risk scorer. The 12
release tasks above determine the release comparison.

| Arm | Checks, raw totals | Full passes | Task failures | Reported USD | Tokens | Wall s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Aeon | 97/108 | 0/4 | 3 | 2.000701 (3) | 27,289,533 (3) | 12,663 |
| Tau | 210/218 | 2/5 | 3 | 2.895508 (1) | 37,152,964 (1) | 4,962 (1) |
| Claude | 223/232 | 2/6 | 4 | 3.827211 | 48,540,285 | 7,391 |
| Codex | 30/42 | 0/6 | 6 | Unknown | 8,619,384 | 2,337 |

The WAL verifier ran 97 checks for Aeon repetition 1 and only one for
repetition 2, where the structural gate rejected the submission. Codex
reached two checks each time. These denominators make the raw totals
unsuitable for ranking. The runner marked Aeon partial credit unknown
and exited 2 on this panel. See [Aeon exceptions](items.md#exploratory-exceptions)
for both routing errors and the risk scorer spend stop.

### All 15 tasks for historical comparison

These sums include both panels, with the WAL caveat above. Each row
reads PR #28 → v0.1.0. Parentheses count missing trial totals.

| Arm | Checks | Full passes | Reported USD | Tokens | Wall s |
| --- | --- | --- | --- | --- | --- |
| Aeon | 423/503 → 294/396 | 7/28 → 4/28 | 8.630 (2) → 9.903 (3) | 107,554,065 (2) → 137,610,542 (3) | 37,257 → 41,207 |
| Tau | 413/506 → 391/474 | 3/29 → 5/26 | 7.635 (1) → 6.995 (1) | 104,133,216 (1) → 96,242,295 (1) | 35,741 → 34,462 (1) |
| Claude | 395/509 → 403/500 | 2/29 → 4/28 | 6.620 (1) → 7.580 (2) | 99,810,471 (1) → 91,052,656 (2) | 24,165 → 39,493 |
| Codex | 336/504 → 146/330 | 0/28 → 0/30 | Unknown in both | 16,864,615 → 17,533,649 | 7,702 → 7,724 |

## What ran

| Arm | [PR #28](../release/README.md) | v0.1.0 |
| --- | --- | --- |
| Aeon | Aeon `7f87c70893e4ad829c9cebed8029505d1c7a0a1f` with Tau `36f4a27d321f3b3068e69cde942e9310a53f90a5` | Aeon `98d54eb4cab75b8d8ff13034265642f8171bf926` with Tau `8548c167316c9569e98689e9d3f61cb490392740` |
| Direct Tau | `36f4a27d321f3b3068e69cde942e9310a53f90a5` | `c8fb20fc2d96f3d9c88a1a39d6e671ec49bed48f` from item #89 |
| Native Claude | Claude Code 2.1.346 | Same binary from item #89 |
| Native Codex | codex-cli 0.177.4 | Same binary from item #89 |

The native CLIs ran directly. Their build identifiers are SHA-256 hashes
in the records. The runner revision was the Aeon commit in each run,
including `668751032be01fa48852bddb46b48b3b52a15f2d` for all three reused
arms. The old trial IDs retain the original names. [Tau #11](https://github.com/devGunnin/tau/pull/11)
changed delivery to Codex workers. The direct Tau arm used Claude and
native Codex ran without Tau.

We used locked release builds, [15 pinned Terminal-Bench 4.1.0 tasks](../../tasks.md),
two repetitions, ten concurrent slots and low effort. Aeon, Tau and Claude
used `claude-haiku-5-5`. Codex used `gpt-6-luna`. The $0.50 guard used the
shared token rates. There was no harness agent deadline. Verifiers kept
their own timeouts. Only the Aeon arm ran again. The two panels ran
separately with `run.ARMS = ("Aeon",)` set in memory before `run.main()`
in reference mode. No trial was replaced.

The pinned task manifest, operator prompt hashes, model settings, Git
and native CLI hashes match all three runs. The runs differed in time,
concurrent workloads and Aeon behavior. [PR #43](https://github.com/devGunnin/aeon/pull/43)
lets Aeon recover before scoring, and [PR #44](https://github.com/devGunnin/aeon/pull/44)
added the unattended directive. These comparisons are descriptive.
The [PR #28 records](../../release.json) remain in place. No new gate
reference was installed.

We checked the planned slots, prompt hashes, trial records, verifier
counts and rewards. The screenshots use the existing HTML renderer with
PR #28 as the comparison and only sanitized measurements as attachments.
The JSON shortens diagnostic text to omit Docker commands and repeated
authentication errors. Raw transcripts and standalone reports stay private.

## Delivery regression and rerun

[PR #41](https://github.com/devGunnin/aeon/pull/41) changed mandatory
delegation to a preference. On `9bf5fd0706cbd5b481151fc8a206a590fc98d856`
with the same Tau build as the rerun, **zero of 12** started trials had
registered workers when we stopped. Three agents finished with no items
and zero-byte submission diffs. They described edits in `/app`. The
[delivery adapter](../../agent.py) grades a detached copy of the starting
commit when there is no item commit. The remaining nine agents were
cancelled. The second repetitions and exploratory panel never started.
None of that run enters the release totals.

[PR #48](https://github.com/devGunnin/aeon/pull/48) restored the delegation
rule. The three comparable first repetitions all shipped commits.

| First repetition | Item #89 checks | Aborted run | Rerun | Rerun commit | Diff bytes |
| --- | ---: | ---: | ---: | --- | ---: |
| Session window | 6/9 | 4/9 | 6/9 | `1146f3cd` | 26,144 |
| Embedding drift | 9/11 | 3/11 | 10/11 | `d9c37da1` | 38,996 |
| Music harmony | 9/13 | 0/13 | 0/13 | `4b6900d5` | 2,054 |

The aborted embedding grade came from the recovered verifier output
after the controller stopped. Music's score stayed at zero on the rerun.
The verifier received `harmony.mxl` and found a two-beat note where it
expected one beat in measure four.

The three finished agents in the aborted run reported $0.066763 and
1,325,651 tokens. The nine interrupted streams showed another 3,537,777
tokens with unknown final totals and cost.

## Exceptions in the reused arms

| Panel | Trial | Outcome and evidence |
| --- | --- | --- |
| Release | `embedding-drift-monitor-pneuma-2`, `embedding-drift-monitor-claude-1` | Verifiers timed out at 300 seconds each. |
| Release | `retro-console-soc-pneuma-1` | Verifier timed out at 1,200 seconds. |
| Release | `music-harmony-pneuma-1` | Verifier timed out at 60 seconds. |
| Release | `layout-config-recreation2-claude-1` | Spend stop at $0.510893 estimated. The diagnostic 9/9 earns 0/9 and a nonpass. Observed 37,103,796 tokens. |
| Release | `layout-config-recreation2-claude-2` | Claude reported revoked authorization and exited 1. Diagnostic 1/9, unscored. Observed 21,021,225 tokens. |
| Exploratory | `photonic-waveguide-routing-pneuma-1` | Unfinished. Item #89 was cancelled while the search was active. No result or final usage survived. |

The [item #89 investigation](../../../docs/item-89-stall.md) explains the
last row. The recovery log contains 23 exploratory results, including
17 for the reused arms. The missing slot retains the plan's `infra` status
with an explicit cancellation note. It contributes no grade, cost, tokens
or time. It was neither a verifier timeout nor a measured Tau failure.
