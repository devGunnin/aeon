# Post-sweep release benchmark

The builds came from clean checkouts of the remote main branches at the start
of the run. Agora advanced to `1a90660` during measurement. We kept the builds
fixed across all 216 trials.

| Project | [Pre-fix](../../baseline.json) | [Post-sweep](../../release.json) |
| --- | --- | --- |
| Agora | `29f44914b1c0e8b24ba853b565d024c2f29d8d34` | `22028aadee5bc271805d0ab7d07dcd6c7ee5d21b` |
| Pneuma | `d53b46b447f8d3f5de1c7aa768bfcba20def6d76` | `36f4a27d321f3b3068e69cde942e9310a53f90a5` |

Both 96-trial series used the default [release panel](../../tasks.md),
two repetitions, ten jobs and a $0.05 estimated stop per trial. Agora,
Pneuma and native Claude used `claude-haiku-5-5`. Native Codex used
`gpt-6-luna`. All ran at low effort without a harness agent deadline.
The JSON records include the binary hashes, prompt hashes and every result.
The self-contained HTML reports and raw logs stay private.

## Release panel

**The stored baseline is incomplete.** The full run took 3,587.02 s.
Both the run and `--plan --baseline bench/release.json` exited 2. The gate
cannot use it for a release decision. Three verifiers timed out. In addition,
only Codex met the eight-task minimum for detecting a total loss of credit.
No gate rules were changed.

[HTML overview](overview.png) · [Agora trial with verifier detail and agent totals](trial.png)

| Arm | Checks before → after | Passes before → after | Known USD (unknown) before → after | Agent s before → after | Wall s before → after |
| --- | --- | --- | --- | ---: | ---: |
| Agora | 121/288 (42.0%) → 35/277 (12.6%) | 2/24 (8.3%) → 0/23 (0%) | $0.251750 (5) → $0.235969 (17) | 2,529 → 7,760 | 3,305 → 8,477 |
| Pneuma | 142/288 (49.3%) → 55/280 (19.6%) | 1/24 (4.2%) → 2/23 (8.7%) | $0.287707 (0) → $0.286123 (13) | 1,368 → 8,291 | 2,223 → 9,406 |
| Claude | 149/288 (51.7%) → 29/277 (10.5%) | 1/24 (4.2%) → 0/23 (0%) | $0.259889 (0) → $0.257783 (15) | 1,290 → 7,919 | 2,155 → 8,733 |
| Codex | 112/288 (38.9%) → 114/288 (39.6%) | 0/24 (0%) → 0/24 (0%) | Unknown (24) → Unknown (24) | 2,892 → 5,027 | 4,394 → 5,887 |

| Arm | Pass | Task fail | Spend | Agent timeout | Error | Infra | Tasks with credit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Agora | 0 | 6 | 17 | 0 | 0 | 1 | 3 |
| Pneuma | 2 | 8 | 13 | 0 | 0 | 1 | 5 |
| Claude | 0 | 8 | 15 | 0 | 0 | 1 | 5 |
| Codex | 0 | 23 | 1 | 0 | 0 | 0 | 9 |

Both passes were Pneuma's `embedding-drift-monitor` trials, each 11/11.
The first Agora and native Claude trials on that task exceeded the pinned
300 s verifier timeout. The first Pneuma `cad-model` verifier exceeded
240 s. All three agents had finished. Their costs and durations are included.
The 93 graded trials earned 233/1,122 checks and 2/93 passes.
Reported costs sum to $0.779875 for 27 trials. The other 69 are unknown.

The comparison uses the same 12 tasks from the original 15. The old run had
a 240-second deadline, different prompts, different delivery rules and known
accounting errors. Its recorded costs are unchanged. These figures describe
the two runs and cannot isolate the effects of the software changes.
The original 15-task run took 1,810.96 s. On the 12 shared tasks it recorded
five Agora and three Codex timeouts, 84 graded failures and four passes.
Two earlier Agora infrastructure attempts remain separate in `prior_attempts`.

Spend stops and timeouts receive zero credit even if the diagnostic verifier
passed checks. Engine errors and infrastructure failures have no score.
Dollar amounts sum only CLI-reported costs, with the count of unknown trials
in parentheses. Wall seconds sum full trials including setup and verification.
Agent seconds exclude both. Parallel durations overlap.

## Interrupted release series

The [first series](interrupted.json) took 3,431.71 s and exited 2.
It ran all 96 slots. No results were substituted into the subsequent series.
An earlier staging attempt exhausted the temporary filesystem quota before
launching any trial. All three runs used a private disk-backed temporary directory.

| Arm | Checks | Passes | Fail | Spend | Error | Infra | Known USD (unknown) | Agent s | Wall s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Agora | 61/229 | 0/17 | 6 | 11 | 7 | 0 | $0.232268 (18) | 8,327 | 9,080 |
| Pneuma | 35/199 | 0/17 | 8 | 9 | 6 | 1 | $0.259919 (15) | 7,766 | 8,838 |
| Claude | 22/201 | 0/17 | 4 | 13 | 7 | 0 | $0.104657 (20) | 7,302 | 8,160 |
| Codex | 103/288 | 0/24 | 24 | 0 | 0 | 0 | Unknown (24) | 3,471 | 5,208 |

* All 20 engine errors had Claude authentication failures in the CLI output.
  Nineteen reported an expired token and one reported revocation. After a
  host CLI refresh, we started a separate full series with the same plan.
* `embedding-drift-monitor-pneuma-1` finished the agent run in 639.055 s
  ($0.028596 reported). The separate verifier exceeded its pinned 300 s
  timeout without a grade. This was the only infrastructure failure.
  No agent timed out.

## Exploratory panel

The [other three pinned tasks](exploratory.json) ran separately in 1,911.27 s.
All 24 trials returned verifier results. Twelve stopped on spend, eleven
failed and one passed. There were no engine errors, infrastructure failures
or agent timeouts. The runner exited 2 because the WAL verifier changed
denominators. Agora saw 0/1 then 94/97 and Codex saw 1/2 then 97/97.
The table gives raw credited counts for context. The release comparison
excludes these tasks.

| Arm | Checks before → after | Passes before → after | Fail | Spend | Known USD (unknown) | Wall s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Agora | 204/232 → 94/136 | 0/6 → 0/6 | 2 | 4 | $0.061703 (4) | 1,725 |
| Pneuma | 216/232 → 188/232 | 0/6 → 0/6 | 2 | 4 | $0.043332 (4) | 3,295 |
| Claude | 217/232 → 188/232 | 0/6 → 0/6 | 2 | 4 | $0.051224 (4) | 1,676 |
| Codex | 209/232 → 126/137 | 0/6 → 1/6 | 5 | 0 | Unknown (6) | 1,303 |

## Product follow-ups

The examples below come from the interrupted series unless marked otherwise.
No product or harness code changed.

1. **Reconcile Claude session totals on resume.** In
   `layout-config-recreation2-agora-1`, item 1's first run used 1,690,954
   tokens and $0.03546514. The follow-up used another 313,597 tokens.
   Pneuma's second `done` carried the cumulative 2,004,551 tokens and
   $0.04138490. Agora's `items.json` reported 3,695,505 and $0.07685004.
   [Pneuma's parser](https://github.com/devGunnin/pneuma/blob/36f4a27d321f3b3068e69cde942e9310a53f90a5/src/claude.rs#L103-L141)
   prefers cumulative model usage. [Worker accounting](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/worker.rs#L279-L296)
   and [orchestrator accounting](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/orchestrator.rs#L94-L105)
   remove prior tokens only for Codex. A successful resume in
   `session-window-debug-agora-1` also emitted 95,100 tokens for a
   50,396-token turn after 44,704 earlier tokens. The benchmark's separate
   meter counts cumulative usage once. In the fresh series, eight successful
   orchestrator resumes repeated 463,987 prior tokens and $0.02207515 in
   the bus records.
2. **Make failed event handling recoverable.** In
   `batched-eval-parity-agora-2`, `embedding-drift-monitor-agora-2` and
   `layout-config-recreation2-agora-1`, both the resumed orchestrator and
   its fresh fallback failed authentication. The final chat pairs were
   event/system (IDs 3/4, 3/4 and 5/6). The [failure response](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/orchestrator.rs#L157-L176)
   asks the operator to resend a message even though the pending input was
   an item event. [Saving it](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/store.rs#L307-L318) marks
   the event delivered. A resend could duplicate work.
3. **Distinguish worker notes from delivery state.** Both
   `session-window-debug-agora` trials shipped exactly once. The detached
   checkouts matched `0118f7b` and `24feb01` (5/9 and 6/9). Chat message 4
   in each relayed the worker's pre-shipping claim of uncommitted changes
   alongside the commit. The second told the operator to check the branch.
   [The saved report](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/worker.rs#L410-L418) keeps the original
   wording after auto-commit. Neither trial repeated the [earlier incident](../README.md#delivery-and-the-native-arms)
   of queuing replacement work. In the fresh series, all 24 Agora trials
   queued one item each. Both session trials shipped once (`af0c4e1` and
   `72e109f`) and earned 8/9 each.
4. **Review what automatic commits include.** The delivered diffs for
   `sound-change-cascade-agora-1` (`89b727a`) and
   `layout-config-recreation2-agora-1` (`7cec56d`) added
   `engine/__pycache__/apply.cpython-312.pyc` and
   `__pycache__/render.cpython-311.pyc` respectively. Both were new binary
   files. The exploratory `wal-recovery-ordering-agora-1` commit
   `50ad0f8` included 16 bytecode files. With no staged changes,
   [automatic shipping](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/src/ship/commit.rs#L44-L48)
   stages all non-ignored changes. This is a delivery hygiene concern.

## Benchmark follow-up

In the fresh `cad-model-agora-1`, item 1 shipped `3653e99` and began a
follow-up to refine the geometry. The spend stop caught it in `running`
state with the previous SHA still present. [Delivery collection](https://github.com/devGunnin/agora/blob/22028aadee5bc271805d0ab7d07dcd6c7ee5d21b/bench/agent.py#L229-L243)
selects only succeeded items. It reported “No shipped commit” and graded
the input `1f54267` with an empty diff. Preserve that distinction in
diagnostics. The spend stop still earns zero.
