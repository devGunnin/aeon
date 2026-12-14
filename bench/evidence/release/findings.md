# Follow-ups from the release trials

The trial IDs refer to [the recorded run](../../release.json). The observations
below come from the private CLI streams, bus journals, item histories and
grader logs. No product or benchmark code changed. Code links point to the
measured Agora `7f87c70` and Pneuma `36f4a27`.

[#26](https://github.com/devGunnin/agora/pull/26) and
[#27](https://github.com/devGunnin/agora/pull/27) merged after this run.
#26 targets worker subprocess cleanup (follow-up 3). It needs Pneuma `5e77713`, so
this run does not measure it. #27 changes worktree release for follow-ups.

## Agora and Pneuma

1. **Pneuma lost the delivery report when Claude sent a second result.**
   In `cad-model-agora-2`, item 2's first top-level success had 2,879
   characters. It described how the worker created and checked `out.step`
   at `318a30b` and explained the limitations of the faceted solid. A second
   success in the same process contained a 215-character “Autonomous check:
   nothing actionable” note. [The parser](https://github.com/devGunnin/pneuma/blob/36f4a27d321f3b3068e69cde942e9310a53f90a5/src/claude.rs#L103-L114)
   replaces its verdict every time. The bus final text matched the second
   result exactly. Only that note appeared in Agora's item report. Chat 7
   explicitly cited missing verification details when requesting another
   worker. Check how to retain substantive reports across multiple results.
2. **Agora accepted an unusable follow-up target.** In the same trial the
   orchestrator passed the full SHA of `318a30b` to `--onto`. The CLI
   [documents branches and PRs](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/src/cli.rs#L137-L139).
   Item 3 entered the queue, then [failed during preparation](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/src/worker.rs#L745-L770)
   because no branch had that name. Item 4 used the branch, started at
   `318a30b` and verified the file without another commit. This was an
   agent argument error. Consider surfacing the invalid target earlier.
3. **Worker subprocesses survived a timeout.** In
   `layout-config-recreation2-agora-1` the orchestrator chose
   `--time-limit 3600` for item 1. The bus recorded a timeout after
   3,600.16 s. During the retries, three Docker process snapshots at
   container ages 3,715, 3,731 and 3,739 s showed the same 45 Bash
   processes reparented to container PID 1. Each had its own session and
   process group and a live sleep child. At the first snapshot they were
   205–347 s old, so all predated the timeout. All 45 still had
   `/trial/agora/worktrees/task/1` as their working directory at the last
   snapshot. [Pneuma signals a process group](https://github.com/devGunnin/pneuma/blob/36f4a27d321f3b3068e69cde942e9310a53f90a5/src/process.rs#L86-L100).
   Check cleanup of descendants that start new sessions. The trial
   container was removed at the end.
4. **Agora double-counted 597,744 worker tokens after the timeout.**
   The three bus records below share a Claude session. The two successful
   attempts have per-turn usage that adds up exactly to the last
   `modelUsage` in all four token categories. That snapshot excludes the
   interrupted attempt. [Agora's subtraction](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/src/usage.rs#L74-L94)
   compares it with a checkpoint that includes the interruption. The item
   showed 32,735,900 tokens, the sum of all three bus records. The observed
   worker total counting the second attempt once was 32,138,156. Exact
   usage and cost of the interrupted work remain unknown.
5. **Pneuma stopped streaming usage after the first result.** In the last
   layout attempt, four distinct assistant messages between two results
   reported 882,047 tokens. [The Claude parser](https://github.com/devGunnin/pneuma/blob/36f4a27d321f3b3068e69cde942e9310a53f90a5/src/claude.rs#L82-L100)
   returns early once a verdict exists. The final result updated usage,
   but live totals can lag or be lost on interruption. The same pattern
   affected 267,993 tokens in the CAD worker.
6. **Agora gave inconsistent cleanup information.** Both
   `retro-console-soc-agora` trials reported “No uncommitted files remain”
   after shipping (`f682d34`, `f327c93`). The next event said local files
   or changes prevented worktree removal. The [delivery summary](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/src/ship.rs#L27-L28)
   counts non-ignored changes, while [cleanup](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/src/worker.rs#L479-L482)
   also checks ignored files. Both commits added ignore rules. Clarify
   why a worktree was kept without deleting local files. Both delivered
   commits were graded.

| Layout item 1 | Per-attempt tokens observed | Pneuma final tokens | Delivery |
| --- | ---: | ---: | --- |
| Original | 26,303,338 from 217 assistant message IDs | 26,303,338 | Timed out |
| Retry | 597,744 | 597,744 | `3116067` |
| Follow-up | 5,237,074 | 5,834,818 | `b17e1a8` |

In the [exploratory panel](exploratory.json), both photonic routing trials
on Agora resumed successfully without interruption. The item totals
matched the last worker snapshot in each case. In repetition 2 the three
snapshots were 4,772,662, 5,761,617 and 5,979,559 tokens. The item recorded
5,979,559 and the verifier used the original shipped commit `c5ee593`
after both follow-ups produced no new commit.

## Benchmark metering

In that layout trial the [meter](https://github.com/devGunnin/agora/blob/7f87c70893e4ad829c9cebed8029505d1c7a0a1f/bench/usage.py#L108-L130) skipped the
interrupted stream because a newer result existed. The result covered
only the two successful attempts. The benchmark recorded 6,125,001
observed tokens, comprising 5,834,818 worker and 290,183 orchestrator
tokens. Including the interrupted messages gives **32,428,339 observed**.
The final guard estimate of $0.078366 therefore omits at least $0.298878
in reported token categories. A later snapshot can lower the guard's
running total. This trial was already an error. Its recorded numbers have
been preserved, and the diagnostic grade earns no credit.
