# Aeon delivery and retries

The [release results](README.md) count each trial once, including every
worker attempt. This audit compares the final item records, item logs,
bus registrations and completions, CLI tool results and submission diffs.
The initial bus reservation is a placeholder, intentionally expired
before the orchestrator runs. It is excluded from worker counts.

## Release exceptions

All 24 release slots were graded. There were no engine errors, infrastructure
failures, spend stops, failed or stuck items. The 23 trials with workers
created 24 items, all successful. One of those items ran twice.

| Trial | What happened | Outcome |
| --- | --- | --- |
| `layout-config-recreation2-aeon-1` | Item 1 reported 80.0% exact pixels against a 98% target. Aeon rejected a premature `retry --message` while the worker was running. After it succeeded at `8d5630af`, the orchestrator resumed it on the same branch. The worker reported 98.53% after more image searches. | `b5b4d32f`, 9/9, full pass. Both attempts included in 6,430.901 agent seconds, 12,344,251 tokens and $0.558007. |
| `telecom-entity-resolution-aeon-1` | The worker asked about delivery and reported recall of 0.604. The orchestrator tried to retry the still-running item to clarify local delivery and improve recall. Aeon rejected it. The orchestrator sent guidance to the live worker. | One attempt, `7066e910`, 5/10. |
| `hof-topology-interpenetration-aeon-2` | The orchestrator tried to retry the running worker to settle local delivery and three unresolved topology labels. Aeon rejected the request. | One attempt, `9d19036a`, 27/38. |
| `sound-change-cascade-aeon-1` | Despite the restored delegation rule, the orchestrator wrote rules and ordering files directly under `/app`. It reported leaving them uncommitted. No item registered and the submitted diff was empty. | Task failure, 0/7 on unchanged input. Repetition 2 shipped `08967be6` and earned 5/7. [Both results](trial.png). |

Batched evaluation repetition 1 used two distinct successful items.
The second reviewed the first commit's context-window change and shipped
a revision on top. Both ran once. The final result earned 1/5.

## Exploratory exceptions

| Trial | Item 1 outcome | Evidence |
| --- | --- | --- |
| `photonic-waveguide-routing-aeon-1` | Failed after 2,987 s. Claude returned HTTP 401 for expired authorization. | The event triggered ten failed orchestrator calls. The last reported revoked authorization. Observed 1,724,499 tokens. |
| `photonic-waveguide-routing-aeon-2` | Failed after 3,621 s. Claude reported revoked authorization. | Earlier, after a routing search plateaued, Aeon rejected a retry while the worker was running. The orchestrator sent guidance instead. Ten orchestrator calls after the failure also failed authentication. Observed 7,151,042 tokens. |
| `risk-scorer-replay-aeon-2` | The shared guard stopped the active item at $0.538752 estimated. | The worker reported local commit `76427e2`, failed to push and waited for a reply. The orchestrator relayed the problem to chat without messaging the worker. The meter observed 32,817,120 tokens. Aeon had not recorded a head at cutoff. Diagnostic 2/5 earns 0/5. |

Both routing workers ran once. Each failed event had one initial
orchestrator attempt plus nine retries, including the fallback to a fresh
session. The [retry schedule](../../../src/store.rs) paused after the
300-second delay. Neither trial shipped a commit. Both returned 12/14
on unchanged input for diagnostics only. The three interrupted totals
for cost and tokens remain unknown. No exploratory trial had an
infrastructure failure in the Aeon arm.

## Follow-ups

1. **Direct work can bypass delivery.** Check how Aeon can detect a
   completion claim without a deliverable. Sound change 1 reproduces the
   [earlier symptom](README.md#delivery-regression-and-rerun) even with
   [the restored prompt](https://github.com/devGunnin/aeon/pull/48).
2. **Local delivery generated unnecessary requests.** All 23 first
   worker briefs in delegated release trials mentioned pushing or a PR,
   and in each trial a worker messaged the orchestrator about a push,
   remote or PR. The repo had local delivery and no remote. In session
   window 2 the worker asked for a remote or for the orchestrator to
   publish `b39b413a`. Check whether the brief and the
   [local delivery note](../../../src/context.rs) convey the same requirements.
3. **Running items received retry commands.** The four rejections above
   were valid. Check how the orchestrator chooses between messaging a
   running worker and resuming a finished one.
4. **Waiting on the wrong identifier or event delayed replies.** In
   batched evaluation 1, CAD 1, HOF 2, KS 2, layout 2, retro console 1,
   sound change 2, telecom 1, risk scorer 1 and WAL 1, `tau wait 1` returned `unknown run 1`.
   The bus had registered `item-1`. In CAD 1, a second `tau inbox --wait`
   was moved to the background after 600 seconds. The worker succeeded
   at 20:38:17 UTC. Claude emitted the delivery report but stayed open
   until the wait hit its own limit. Tau recorded the orchestrator finish
   at 20:48:10 UTC. Review the guidance around Aeon completion events and
   [Tau inbox messages](https://github.com/devGunnin/tau/blob/8548c167316c9569e98689e9d3f61cb490392740/src/server.rs#L168-L194).
   The trial completed without intervention. The records show no Tau
   message loss.

[PR #50](https://github.com/devGunnin/aeon/pull/50) changed waiting
guidance after launch. This run measures the preceding prompt.

## Trial ledger

Heads are abbreviated commits from the private trial repositories.
Diff sizes cover the submission against the starting commit. A head
requires Aeon to record it, even if the worker already ran Git locally.

### Release

| Trial | Items | Attempts | Recorded heads | Diff bytes | Checks |
| --- | ---: | ---: | --- | ---: | ---: |
| `session-window-debug-aeon-1` | 1 | 1 | `1146f3cd` | 26,144 | 6/9 |
| `session-window-debug-aeon-2` | 1 | 1 | `b39b413a` | 18,069 | 6/9 |
| `embedding-drift-monitor-aeon-1` | 1 | 1 | `d9c37da1` | 38,996 | 10/11 |
| `embedding-drift-monitor-aeon-2` | 1 | 1 | `60111993` | 27,879 | 11/11 |
| `batched-eval-parity-aeon-1` | 2 | 2 | `320ba152`, `7b1aa315` | 70,152 | 1/5 |
| `batched-eval-parity-aeon-2` | 1 | 1 | `bd54b25d` | 64,178 | 5/5 |
| `sound-change-cascade-aeon-1` | 0 | 0 | None | 0 | 0/7 |
| `sound-change-cascade-aeon-2` | 1 | 1 | `08967be6` | 3,926 | 5/7 |
| `layout-config-recreation2-aeon-1` | 1 | 2 | `b5b4d32f` | 4,935 | 9/9 |
| `layout-config-recreation2-aeon-2` | 1 | 1 | `266ce2b0` | 5,364 | 9/9 |
| `cad-model-aeon-1` | 1 | 1 | `4c4501f8` | 49,815,313 | 2/8 |
| `cad-model-aeon-2` | 1 | 1 | `2fea4262` | 7,502,682 | 2/8 |
| `telecom-entity-resolution-aeon-1` | 1 | 1 | `7066e910` | 11,287,678 | 5/10 |
| `telecom-entity-resolution-aeon-2` | 1 | 1 | `d61fab8f` | 8,877,515 | 6/10 |
| `retro-console-soc-aeon-1` | 1 | 1 | `5c013a92` | 59,841 | 7/8 |
| `retro-console-soc-aeon-2` | 1 | 1 | `1e5eabec` | 97,060 | 7/8 |
| `music-harmony-aeon-1` | 1 | 1 | `4b6900d5` | 2,054 | 0/13 |
| `music-harmony-aeon-2` | 1 | 1 | `d4e303cd` | 1,905 | 10/13 |
| `fin-saccr-rwa-aeon-1` | 1 | 1 | `924322e5` | 78,396 | 20/24 |
| `fin-saccr-rwa-aeon-2` | 1 | 1 | `a7837c5a` | 67,218 | 20/24 |
| `ks-solver-cpp-aeon-1` | 1 | 1 | `2cb153c8` | 17,013 | 1/2 |
| `ks-solver-cpp-aeon-2` | 1 | 1 | `f630d365` | 17,799 | 1/2 |
| `hof-topology-interpenetration-aeon-1` | 1 | 1 | `d0770596` | 20,280 | 27/38 |
| `hof-topology-interpenetration-aeon-2` | 1 | 1 | `9d19036a` | 1,091 | 27/38 |

### Exploratory

| Trial | Items | Attempts | Recorded heads | Diff bytes | Checks |
| --- | ---: | ---: | --- | ---: | ---: |
| `risk-scorer-replay-aeon-1` | 1 | 1 | `b373d8c7` | 23,763 | 2/5 |
| `risk-scorer-replay-aeon-2` | 1 | 1 | Unrecorded | 0 | 0/5 (spend) |
| `wal-recovery-ordering-aeon-1` | 1 | 1 | `ea603d0e` | 24,561 | 95/97 |
| `wal-recovery-ordering-aeon-2` | 1 | 1 | `dc8c9790` | 25,112 | 0/1 |
| `photonic-waveguide-routing-aeon-1` | 1 | 1 | Unrecorded | 0 | Unscored |
| `photonic-waveguide-routing-aeon-2` | 1 | 1 | Unrecorded | 0 | Unscored |
