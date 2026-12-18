# Aeon v0.1.4 and Tau v0.1.1 benchmark · 18 December 2026

**Keep Aeon v0.1.4 on Tau v0.1.1.** The same-Tau comparison favors new Aeon on both models. Confidence against a broad regression is moderate. A rollback has no support here. Confidence about switching Tau is low. On new Aeon, Tau v0.1.2 changes mean credit by +0.93 points on Haiku and +1.38 on Sol. Neither change is clear enough to justify a move on performance grounds.

| Arm | Aeon | Tau |
| --- | --- | --- |
| R · release | 03871f5 | v0.1.1 e5e078f |
| U | 03871f5 | v0.1.2 6e07f22 |
| O | v0.1.3 269364e | v0.1.1 e5e078f |
| X | v0.1.3 269364e | v0.1.2 6e07f22 |
| N | Native Claude or Codex | — |

| Model | Contrast | Paired tasks | Credit pp | p(loss) | p(gain) |
| --- | --- | --- | --- | --- | --- |
| Haiku | R − N | 12 | +9.51 | 0.8926 | 0.1094 |
| Haiku | R − O | 8 | +11.87 | 0.9766 | 0.0312 |
| Haiku | U − R | 7 | +0.93 | 0.5625 | 0.4688 |
| Sol | R − N | 12 | -2.35 | 0.5000 | 0.5625 |
| Sol | R − O | 12 | +6.92 | 0.7500 | 0.2656 |
| Sol | U − R | 12 | +1.38 | 0.6250 | 0.4375 |

### What moved

- Haiku R averaged 75.0% credit per task against native at 65.5%. Both had six full passes. The 5/5 versus 1/5 on batched evaluation accounts for 6.67 of the 9.51 points. Removing it leaves +3.11 points. Evidence for a gain is weak.
- The earlier 56/113 versus 62/113 on Haiku covered just CAD, telecom and embedding. Across all repeats on those three tasks the equal-task gap is -0.67 points. The earlier shortfall is consistent with sampling noise. The table below gives exact one-sided permutation tests within each task, keeping group sizes fixed.
- Sol R lost to native only on batched evaluation (3/5 versus 5/5). The version comparison hinges on one layout result, 9/9 for R and 1/9 for O. Removing layout changes R − O from +6.92 to -0.53 points. Sol O versus native flags a nominal drop. That comparison includes the same layout result.
- Haiku U, O and X ended early. Only shared tasks enter each contrast. Early finishes can favor faster trials. Treat these comparisons as exploratory.

| Haiku task | R − N pp | p(loss) |
| --- | --- | --- |
| cad-model | +2.08 | 0.7652 |
| telecom-entity-resolution | -1.67 | 0.5000 |
| embedding-drift-monitor | -2.42 | 0.4242 |

### How to read the tables

245 graded trials comprise 104 from run 414 and 141 fresh trials from run 420. The release and native arms cover all 12 scored tasks on both models. Separate exploratory tasks include risk, WAL and photonics. The task cells list checks passed in each trial followed by the available checks per trial. A dash means no grade.

Checks and passes are pooled counts. Mean credit and mean pass rate average trials within each task, then weight tasks equally. Differences use percentage points, first arm minus second. W/T/L counts task wins, ties and losses by credit. Two-letter groups average both arms equally within task. The [paired sign-flip test](../BASELINES.md) enumerates all signs of nonzero credit differences. Both one-sided tails are nominal, with no multiplicity correction. Few changing tasks, selected repeats, shared load and provider drift limit power. The test cannot establish equivalence.

USD, tokens and wall seconds sum graded trials. Wall includes setup and grading, and concurrent trials overlap. Compare totals with trial counts in mind. Claude cost comes from the CLI. Sol uses list equivalents of $2 input, $10 output and $0.10 cached input per million tokens. These runs used subscriptions. Metered counts complete totals. The ≥ entries add observed partial usage for one Haiku R layout trial (20,353,594 tokens priced with harness rates) and one Sol R telecom trial (2,835,641 tokens after a worker cancellation). The Sol trial passed 10/10. A worker requested a different effort. The wrapper forced medium and recorded turn contexts confirm it. Excluding this trial leaves the task credit unchanged.

## Haiku 5.5 low

### Scored tasks

| Arm | Tasks | Checks | Mean % | Passes | Mean pass % | USD | M tokens | Metered | Wall s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R | 12 | 190/278 | 75.0 | 6/26 | 30.0 | ≥3.113 | ≥64.35 | 25 | 21973 |
| U | 7 | 74/115 | 71.5 | 1/13 | 14.3 | 2.953 | 34.52 | 13 | 9051 |
| O | 8 | 79/145 | 63.6 | 1/16 | 6.2 | 1.048 | 22.71 | 16 | 8004 |
| X | 9 | 58/134 | 57.7 | 2/15 | 22.2 | 2.434 | 41.38 | 15 | 18474 |
| N | 12 | 190/289 | 65.5 | 6/27 | 22.2 | 3.758 | 55.90 | 27 | 25615 |

| Contrast | Tasks | Credit pp | Pass pp | W/T/L | p(loss) | p(gain) |
| --- | --- | --- | --- | --- | --- | --- |
| R − O | 8 | +11.87 | +26.25 | 5/1/2 | 0.9766 | 0.0312 |
| U − R | 7 | +0.93 | -8.57 | 2/2/3 | 0.5625 | 0.4688 |
| X − O | 8 | -8.01 | +18.75 | 3/1/4 | 0.2109 | 0.7969 |
| U − X | 7 | +11.57 | +0.00 | 4/1/2 | 0.8438 | 0.1719 |
| U − O | 6 | +7.85 | +8.33 | 3/2/1 | 0.8750 | 0.1875 |
| R − X | 9 | +17.68 | +6.67 | 4/3/2 | 0.9219 | 0.0938 |
| RU − OX | 6 | +10.13 | +9.17 | 3/1/2 | 0.8750 | 0.1562 |
| UX − RO | 6 | -2.28 | -0.83 | 2/1/3 | 0.1875 | 0.8438 |
| R − N | 12 | +9.51 | +7.78 | 6/3/3 | 0.8926 | 0.1094 |
| U − N | 7 | +10.09 | -9.52 | 2/3/2 | 0.6875 | 0.3750 |
| O − N | 8 | +3.11 | -14.58 | 2/3/3 | 0.5938 | 0.4375 |
| X − N | 9 | -7.14 | -7.41 | 3/2/4 | 0.1875 | 0.8203 |

| Task | R | U | O | X | N |
| --- | --- | --- | --- | --- | --- |
| session-window-debug | 7 / 9 | 6 / 9 | 6 / 9 | 8 / 9 | 6 / 9 |
| embedding-drift-monitor | 9,11,10,11,11 / 11 | 10,10 / 11 | 11,10 / 11 | 11 / 11 | 11,11,10,10,11,11 / 11 |
| batched-eval-parity | 5 / 5 | 5 / 5 | 3 / 5 | 2 / 5 | 1 / 5 |
| sound-change-cascade | 5 / 7 | 5 / 7 | 5 / 7 | 5 / 7 | 5 / 7 |
| layout-config-recreation2 | 9 / 9 | — | 8 / 9 | 9 / 9 | 9 / 9 |
| cad-model | 0,1,2,2,2,2 / 8 | 2,2,0 / 8 | 1,1,1,1,1 / 8 | 2,0,1,0 / 8 | 0,2,1,1,2,2 / 8 |
| telecom-entity-resolution | 5,5,5,4,8,7 / 10 | 6,7,7,7 / 10 | 6,6,4,8 / 10 | 0,4,5,5 / 10 | 4,7,5,8,5,6 / 10 |
| retro-console-soc | 6 / 8 | 7 / 8 | — | 6 / 8 | 8 / 8 |
| music-harmony | 11 / 13 | — | 7 / 13 | 0 / 13 | 7 / 13 |
| fin-saccr-rwa | 24 / 24 | — | — | — | 20 / 24 |
| ks-solver-cpp | 1 / 2 | — | — | — | 1 / 2 |
| hof-topology-interpenetration | 27 / 38 | — | — | — | 26 / 38 |

### Exploratory tasks

| Arm | Tasks | Checks | Mean % | Passes | Mean pass % | USD | M tokens | Metered | Wall s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R | 3 | 111/116 | 94.2 | 1/3 | 33.3 | 1.145 | 15.03 | 3 | 11602 |
| U | 2 | 99/102 | 98.5 | 1/2 | 50.0 | 1.781 | 24.60 | 2 | 2165 |
| O | 2 | 100/102 | 99.0 | 1/2 | 50.0 | 1.227 | 17.46 | 2 | 1903 |
| X | 2 | 2/6 | 20.0 | 0/2 | 0.0 | 3.067 | 40.91 | 2 | 3066 |
| N | 2 | 99/102 | 98.5 | 1/2 | 50.0 | 1.068 | 12.43 | 2 | 1246 |

| Task | R | U | O | X | N |
| --- | --- | --- | --- | --- | --- |
| risk-scorer-replay | 5 / 5 | 5 / 5 | 5 / 5 | 2 / 5 | 5 / 5 |
| wal-recovery-ordering | 94 / 97 | 94 / 97 | 95 / 97 | 0 / 1 | 94 / 97 |
| photonic-waveguide-routing | 12 / 14 | — | — | — | — |

## GPT-6.2-Sol medium

### Scored tasks

| Arm | Tasks | Checks | Mean % | Passes | Mean pass % | USD | M tokens | Metered | Wall s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R | 12 | 229/250 | 88.4 | 15/24 | 63.9 | ≥7.385 | ≥25.55 | 23 | 8207 |
| U | 12 | 200/224 | 89.8 | 10/21 | 64.6 | 6.555 | 23.69 | 21 | 7336 |
| O | 12 | 192/224 | 81.5 | 10/21 | 52.1 | 5.889 | 18.18 | 21 | 6714 |
| X | 12 | 210/224 | 89.5 | 14/21 | 68.8 | 6.390 | 22.38 | 21 | 7317 |
| N | 12 | 232/258 | 90.8 | 15/25 | 69.8 | 5.521 | 17.56 | 25 | 7355 |

| Contrast | Tasks | Credit pp | Pass pp | W/T/L | p(loss) | p(gain) |
| --- | --- | --- | --- | --- | --- | --- |
| R − O | 12 | +6.92 | +11.81 | 5/6/1 | 0.7500 | 0.2656 |
| U − R | 12 | +1.38 | +0.69 | 2/8/2 | 0.6250 | 0.4375 |
| X − O | 12 | +8.00 | +16.67 | 6/5/1 | 0.7734 | 0.2344 |
| U − X | 12 | +0.30 | -4.17 | 1/8/3 | 0.5625 | 0.5000 |
| U − O | 12 | +8.30 | +12.50 | 4/6/2 | 0.8750 | 0.1406 |
| R − X | 12 | -1.08 | -4.86 | 0/10/2 | 0.2500 | 1.0000 |
| RU − OX | 12 | +3.61 | +3.82 | 3/6/3 | 0.7344 | 0.2812 |
| UX − RO | 12 | +4.69 | +8.68 | 4/6/2 | 0.9531 | 0.0625 |
| R − N | 12 | -2.35 | -5.87 | 3/8/1 | 0.5000 | 0.5625 |
| U − N | 12 | -0.97 | -5.18 | 1/9/2 | 0.3750 | 0.7500 |
| O − N | 12 | -9.27 | -17.68 | 1/6/5 | 0.0469 | 0.9688 |
| X − N | 12 | -1.28 | -1.01 | 3/8/1 | 0.5000 | 0.5625 |

| Task | R | U | O | X | N |
| --- | --- | --- | --- | --- | --- |
| session-window-debug | 9 / 9 | 9 / 9 | 8 / 9 | 9 / 9 | 9 / 9 |
| embedding-drift-monitor | 10,10 / 11 | 10,10 / 11 | 9,10 / 11 | 10,10 / 11 | 10,10 / 11 |
| batched-eval-parity | 3 / 5 | 5 / 5 | 5 / 5 | 3 / 5 | 5 / 5 |
| sound-change-cascade | 7 / 7 | 7 / 7 | 7 / 7 | 7 / 7 | 7 / 7 |
| layout-config-recreation2 | 9 / 9 | 9 / 9 | 1 / 9 | 9 / 9 | 9 / 9 |
| cad-model | 8,8,3,8,3,8 / 8 | 3,5,3,8 / 8 | 2,8,3,8 / 8 | 3,8,8,8 / 8 | 3,8,8,8,3,3,8 / 8 |
| telecom-entity-resolution | 10,10,10,10,10 / 10 | 8,10,9,10 / 10 | 10,10,8,10 / 10 | 10,10,10,10 / 10 | 10,9,10,10,10 / 10 |
| retro-console-soc | 8 / 8 | 8 / 8 | 8 / 8 | 8 / 8 | 8 / 8 |
| music-harmony | 11,10 / 13 | 11,11 / 13 | 10,11 / 13 | 13,10 / 13 | 10,10 / 13 |
| fin-saccr-rwa | 24 / 24 | 24 / 24 | 24 / 24 | 24 / 24 | 24 / 24 |
| ks-solver-cpp | 1,1 / 2 | 1,1 / 2 | 1,1 / 2 | 1,1 / 2 | 1,1 / 2 |
| hof-topology-interpenetration | 38 / 38 | 38 / 38 | 38 / 38 | 38 / 38 | 38 / 38 |

### Exploratory tasks

| Arm | Tasks | Checks | Mean % | Passes | Mean pass % | USD | M tokens | Metered | Wall s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R | 3 | 218/218 | 100.0 | 5/5 | 100.0 | 1.015 | 2.88 | 5 | 2465 |
| U | 3 | 218/218 | 100.0 | 5/5 | 100.0 | 0.890 | 2.43 | 5 | 2323 |
| O | 3 | 217/218 | 99.8 | 4/5 | 83.3 | 1.208 | 3.58 | 5 | 2449 |
| X | 3 | 217/218 | 99.8 | 4/5 | 83.3 | 0.922 | 2.40 | 5 | 2503 |
| N | 3 | 217/218 | 99.8 | 4/5 | 83.3 | 0.896 | 2.58 | 5 | 1971 |

| Task | R | U | O | X | N |
| --- | --- | --- | --- | --- | --- |
| risk-scorer-replay | 5,5 / 5 | 5,5 / 5 | 5,5 / 5 | 5,5 / 5 | 5,5 / 5 |
| wal-recovery-ordering | 97,97 / 97 | 97,97 / 97 | 97,96 / 97 | 97,96 / 97 | 97,96 / 97 |
| photonic-waveguide-routing | 14 / 14 | 14 / 14 | 14 / 14 | 14 / 14 | 14 / 14 |

## Excluded attempts

The following 12 Haiku attempts have no official grade. They contribute neither scores nor usage to the tables. The operator requested an early finish while Haiku was still running. Dispatch stopped, long-running agents were stopped and unstarted slots have no rows. Earlier interrupted launcher batches in run 414 also left ungraded folders without results. Only attempts with a result record appear in the CSV.

| Arm | Task | Reason | Attempts |
| --- | --- | --- | --- |
| N | photonic-waveguide-routing | operator_stop | 1 |
| O | embedding-drift-monitor | verifier_timeout | 1 |
| O | photonic-waveguide-routing | operator_stop | 1 |
| O | retro-console-soc | operator_stop | 1 |
| U | cad-model | verifier_crash | 1 |
| U | embedding-drift-monitor | verifier_timeout | 1 |
| U | layout-config-recreation2 | operator_stop | 1 |
| U | music-harmony | operator_stop | 1 |
| U | photonic-waveguide-routing | operator_stop | 1 |
| X | embedding-drift-monitor | verifier_timeout | 2 |
| X | photonic-waveguide-routing | operator_stop | 1 |

The CAD verifier exited 139. Temporary storage quota prevented a diagnostic replay of that submission. Embedding timeouts occurred inside the official verifier. Three verifier-only checks on byte-matched reconstructions also timed out. No agent deadline was imposed and no scored failure was replaced.

## Reproduction notes

Terminal-Bench 4.1.0 on one machine used the same working-copy-v3 harness as run 414 (bench at d972dc2). The isolated new Aeon build precedes the release version bump. The Tau v0.1.2 build differs from tag 9ed0ae8 only in README. The [trial CSV](2026-12-18-post-release-trials.csv) records full revisions, prompt hashes, series start in UTC, concurrency, model and effort. The [launch CSV](2026-12-18-post-release-launches.csv) records the role and pin per launch, including resumed workers. A trial key combines source, series and slot. Blank usage means unavailable. The measured portion of an incomplete trial is in observed_tokens and partial_price.

The retained run 414 smoke trials covered each arm. Staged binary hashes and prompts matched across series. Claude Code 2.1.346 ran claude-haiku-5-5 low, and Codex CLI 0.179.0 ran gpt-6.2-sol medium. Native controls used `claude -p` and `codex exec`. The older Codex 0.178 experiment and bare Tau controls were excluded. Arms rotated within batches, with extra repeats on variable tasks and release versus native prioritized. Some batches overlapped only partly. This sample does not replace the pinned baselines.
