# Task selection

The original panel uses [Terminal-Bench 4.1.0](https://github.com/harbor-framework/terminal-bench/tree/4070d6cef56a7d20cb5dc98d5e10ada88a6b9440/tasks).
The counts below come from the [65-run analysis of the 4.1 leaderboard](https://turbo998.github.io/workshops/terminal-bench/index.en.html).
Each task had 325 trials, five apiece. The top 12 entries account for 60 of those
trials. Subtracting their passes from the overall count gives the other 265.

We chose tasks on which the leading entries solved a larger fraction than the
rest. Overall success ranges from 17% to 73%. The panel covers repair, generation,
numerical work, data processing and visual reasoning. All use CPU-only,
single-container workspaces with file outputs and separate verifiers.
A candidate, mvcc-lsm-compaction, took 243 seconds just to grade untouched
input, so the panel uses hof-topology-interpenetration instead. These are
historical signals at leaderboard budgets. Short, low-effort runs can score
much lower. The release subset stays fixed across both builds and repetitions.

## Release subset

We graded the untouched input of all 15 tasks in the separate verifiers.
Three remain available with `--task` for exploration only by default.

* `risk-scorer-replay` scored 2/5 and `photonic-waveguide-routing` scored
  12/14 with no edits. All eight submissions per task returned those same
  diagnostic counts, including interrupted trials.
* `wal-recovery-ordering` returned 1/2 on untouched input because its
  preliminary gate stopped evaluation. The original submissions reached a
  different suite of 97 checks. Those fractions cannot be paired reliably.

Across the remaining 12 tasks, untouched input passed 4/9 session checks,
3/11 embedding checks, 1/9 layout checks and none of the other checks.
[Replaying those controls](evidence/README.md) against both repetitions
detected a regression in all four arms. The models and low effort stay fixed.
The release panel keeps the second repetition because either repetition alone
missed a loss. This is a sensitivity check on historical data. The
[post-sweep measurements](evidence/post-sweep/README.md) use the revised
prompt and no agent deadline.

## Historical selection

| Task | Top 12 / 60 | Others / 265 | What distinguishes solutions |
| --- | ---: | ---: | --- |
| session-window-debug | 38 | 23 | Debugging a failure that spans watermarks, merges and event retention |
| embedding-drift-monitor | 59 | 138 | Matching several statistical estimators on the same input windows |
| risk-scorer-replay | 60 | 158 | Reconstructing a scorer from local observations and producing a consistent audit trail |
| wal-recovery-ordering | 33 | 74 | Getting replay order and crash recovery right across repeated executions |
| batched-eval-parity | 36 | 85 | Maintaining evaluation semantics across batching and caching strategies |
| sound-change-cascade | 59 | 137 | Inferring ordered transformations and generalizing beyond examples |
| layout-config-recreation2 | 60 | 178 | Recovering precise component positions and text styles from a reference layout |
| cad-model | 55 | 89 | Translating a dimensioned drawing into a valid solid model |
| telecom-entity-resolution | 56 | 174 | Linking noisy customer records without merging distinct people |
| photonic-waveguide-routing | 52 | 95 | Finding routes that meet geometric constraints simultaneously |
| retro-console-soc | 58 | 122 | Integrating synthesizable logic across a CPU and graphics subsystem |
| music-harmony | 37 | 19 | Satisfying multiple musical constraints in a machine-readable score |
| fin-saccr-rwa | 58 | 152 | Keeping a calculated portfolio report consistent with its spreadsheet workings |
| ks-solver-cpp | 37 | 30 | Producing accurate, stable numerical solutions in compiled code |
| hof-topology-interpenetration | 60 | 121 | Inferring graph structure from periodic three-dimensional coordinates |

To update the panel, inspect the new task metadata, including artifact paths,
resource requirements and verifier mode. Recompute SHA-256 for each downloaded
`task.toml` and `instruction.md` in [tasks.json](tasks.json), check clean inputs
and a positive control, and start a new reference series. Do not compare scores
between task versions.
