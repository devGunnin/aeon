# Release benchmark for Aeon v0.1.12 · 30 December 2026

**No accuracy regression was shown at this sample size.** The repository's [paired test](../../BASELINES.md) flags nothing, and two repetitions cannot establish equivalence. Haiku partial credit is lower here than in most earlier Aeon series, but a [same-day paired rerun against v0.1.8](#same-day-paired-rerun-against-v018), on tasks where v0.1.12 had lost checks, found no regression. The 22 December Haiku series have four repetitions and only the first two are used below; over all four, v0.1.8 scored 405/576 and v0.1.5 406/576.

| Scored panel | Checks | Full passes | USD | Tokens | Wall |
|---|---:|---:|---:|---:|---:|
| Haiku 5.5 low | 200/288 (69.4%) | 5/24 | $5.160 | 67.12M | 22,876s |
| Sol medium | 274/288 (95.1%) | 16/24 | ≥$6.264 | ≥19.38M | 6,360s |

**Two of Haiku's missing checks are a grading artefact.** On session windows repetition 2, stray Python cache files made one chain of stacked workers look like competing answers, so the unchanged input was graded (4/9). A later offline check rebuilt the final saved branch from its diffs and the official verifier gave it 6/9, which would make Haiku 202/288. The official score stays **200/288**. Every table here uses the original grades.

This run, on 30 December, measured Aeon v0.1.12 with Tau v0.1.4 only, using a Tau binary built on the benchmark host, not the one the installer downloads (see [release pins](#release-pins)). Apart from the 31 December rerun, comparison arms are **reused** grades from earlier dates, so provider behavior and host load differ between the sides.

## What the headline hides

- **Some earlier zeros inflate the gains.** v0.1.12 is +27 checks over v0.1.9 on Haiku. More than all of it comes from two v0.1.9 slots where two workers left competing files and the collector graded the unchanged input. Without those two, v0.1.12 is **5 checks lower** (111/158 vs 116/158, passes 5 vs 3).
- On Sol, v0.1.12 is +16 over v0.1.10, but two v0.1.10 slots produced nothing. On the 17 slots both delivered, it is **4 checks and one pass lower**.
- Wherever an earlier Aeon series has slots with a zero or no delivery, dropping them leaves v0.1.12 2 to 11 checks lower, on both models. Sol has two series without such slots, and v0.1.12 is +6 and +2 against them. No drop reaches p ≤ 0.05.
- The closest to the threshold are Haiku against v0.1.5 (20–21 December, p = 0.0547) and against v0.1.10 (p = 0.0625). The same-day rerun below covers only v0.1.8. These are many nominal comparisons on 12 tasks, so none confirms or rules out a small loss.

## Against the pinned baselines

`bench/baselines.py` on the 60 graded trials gives no flag on either arm.

| Arm | Mean per-task credit vs [baseline](../../BASELINES.md) | p(drop) | Passes | On the baseline's slots |
|---|---:|---:|---|---|
| Haiku · Aeon | −5.86 pp | 0.2070 | 5/24 vs 3/13 | 109/153 vs 113/153, 2 vs 3 passes |
| Sol · Aeon | −6.58 pp | 0.1562 | 16/24 vs 19/24 | 274/288 vs 281/288, 16 vs 19 passes |

The result is exploratory: the baselines used an older submission selector (v3, this run v4), one repetition for most Haiku tasks, and for Sol another Codex CLI. v0.1.12 does not beat either baseline, so they stay as they are.

## Release comparisons

Both sides use the same graded task and repetition slots. p(loss) is the one-sided task sign-flip test. Δ pp gives each task equal weight. W/T/L counts tasks. The checks column counts every verifier check once, so it can disagree in sign with Δ pp.

| Model | v0.1.12 against | Slots | v0.1.12 checks · passes | Reference checks · passes | Δ checks · passes | Δ pp | W/T/L | p(loss) |
|---|---|---:|---|---|---|---:|---:|---:|
| Haiku | v0.1.10 | 19 | 143/203 · 5 | 149/203 · 4 | −6 · +1 | −3.23 | 1/6/5 | 0.0625 |
| Haiku | v0.1.9 | 19 | 143/203 · 5 | 116/203 · 3 | +27 · +2 | +7.93 | 5/4/3 | 0.8320 |
| Haiku | v0.1.8 (22 Dec, reps 1–2 of 4) | 24 | 200/288 · 5 | 212/288 · 5 | −12 · 0 | −3.76 | 2/3/7 | 0.1465 |
| Haiku | v0.1.5 (20–21 Dec) | 24 | 200/288 · 5 | 212/288 · 5 | −12 · 0 | −5.28 | 2/4/6 | 0.0547 |
| Haiku | v0.1.5 (22 Dec, reps 1–2 of 4) | 24 | 200/288 · 5 | 202/288 · 2 | −2 · +3 | +0.41 | 4/4/4 | 0.5586 |
| Haiku | v0.1.4 (20–21 Dec) | 23 | 198/280 · 5 | 206/280 · 4 | −8 · +1 | +0.52 | 2/5/5 | 0.5391 |
| Sol | v0.1.10 | 19 | 191/203 · 13 | 175/203 · 13 | +16 · 0 | +9.29 | 3/7/2 | 0.8438 |
| Sol | v0.1.9 | 19 | 191/203 · 13 | 184/203 · 13 | +7 · 0 | +2.78 | 1/9/2 | 0.6250 |
| Sol | v0.1.8 (22 Dec) | 24 | 274/288 · 16 | 259/288 · 16 | +15 · 0 | +6.33 | 3/6/3 | 0.6719 |
| Sol | v0.1.5 (20–21 Dec) | 24 | 274/288 · 16 | 268/288 · 16 | +6 · 0 | +4.16 | 3/7/2 | 0.8750 |
| Sol | v0.1.5 (22 Dec) | 24 | 274/288 · 16 | 229/288 · 13 | +45 · +3 | +17.70 | 4/6/2 | 0.9219 |
| Sol | v0.1.4 (20–21 Dec) | 23 | 266/280 · 15 | 264/280 · 13 | +2 · +2 | −1.58 | 4/7/1 | 0.5000 |

The two 22 December Haiku series ran four repetitions. These tables use only the first two, matched to this run's two. Over all four, v0.1.8 is 405/576 and v0.1.5 is 406/576. Those four-repetition totals cover twice the slots of v0.1.12's 200/288.

The v0.1.4 row omits CAD repetition 1, which the 20–21 December report took from a smoke trial. With it, the difference is −7 checks on Haiku and +2 on Sol, on 24 slots.

### Without zero and no-delivery slots

A slot is dropped from both sides when either scored zero or the reference delivered nothing. This removes real failures as well as collection failures, so it is a sensitivity check. The table above is the official one. Comparisons with no such slot are omitted.

**The rows are not independent evidence:** every row compares against the same single v0.1.12 panel, so a slightly low panel pulls them all down together. **On Sol the rule removes only reference failures,** because every slot it drops is one where the reference delivered nothing. The two 22 December Haiku rows again use only the first two of four repetitions.

| Model | v0.1.12 against | Slots dropped | Slots | v0.1.12 checks · passes | Reference checks · passes | Δ checks · passes | p(loss) |
|---|---|---:|---:|---|---|---|---:|
| Haiku | v0.1.10 | 1 (0 reference no-delivery) | 18 | 143/195 · 5 | 147/195 · 4 | −4 · +1 | 0.1250 |
| Haiku | v0.1.9 | 3 (0 reference no-delivery) | 16 | 111/150 · 5 | 114/150 · 3 | −3 · +2 | 0.5312 |
| Haiku | v0.1.8 (22 Dec, reps 1–2 of 4) | 1 (0 reference no-delivery) | 23 | 200/280 · 5 | 211/280 · 5 | −11 · 0 | 0.1797 |
| Haiku | v0.1.5 (20–21 Dec) | 1 (0 reference no-delivery) | 23 | 200/280 · 5 | 210/280 · 5 | −10 · 0 | 0.1016 |
| Haiku | v0.1.5 (22 Dec, reps 1–2 of 4) | 1 (0 reference no-delivery) | 23 | 200/280 · 5 | 202/280 · 2 | −2 · +3 | 0.5586 |
| Haiku | v0.1.4 (20–21 Dec) | 1 (0 reference no-delivery) | 22 | 198/272 · 5 | 206/272 · 4 | −8 · +1 | 0.5391 |
| Sol | v0.1.10 | 2 (2 reference no-delivery) | 17 | 171/180 · 12 | 175/180 · 13 | −4 · −1 | 0.3750 |
| Sol | v0.1.9 | 1 (1 reference no-delivery) | 18 | 181/193 · 12 | 184/193 · 13 | −3 · −1 | 0.2500 |
| Sol | v0.1.8 (22 Dec) | 2 (2 reference no-delivery) | 22 | 254/268 · 14 | 259/268 · 16 | −5 · −2 | 0.3438 |
| Sol | v0.1.5 (22 Dec) | 5 (5 reference no-delivery) | 19 | 225/235 · 13 | 229/235 · 13 | −4 · 0 | 0.3750 |

## Same-day paired rerun against v0.1.8

On 31 December, published v0.1.8 with Tau v0.1.3 ran interleaved with published v0.1.12 with Tau v0.1.4: 120 trials, three at a time, with the same Claude Code and Codex binaries. Both Tau binaries were the published release assets. All 266 sessions, helpers included, ran Haiku 5.5 low or `gpt-6.2-sol` medium. Each model got five tasks on which v0.1.12 had lost checks here, with six repetitions per release. These results are separate from the 30 December panel and every other table on this page. Per-trial numbers are in [rerun-trials.csv](rerun-trials.csv).

| Model and slots | Pairs | v0.1.8 checks | v0.1.12 checks | Difference | 95% interval |
|---|---:|---:|---:|---:|---|
| Haiku, all | 30 | 138/288 | 159/288 | +21 | −2 to +46 |
| Haiku, without zero and no-delivery | 22 | 136 | 137 | +1 | −13 to +15 |
| Sol, all | 30 | 362/396 | 351/396 | −11 | −42 to +20 |
| Sol, without zero and no-delivery | 29 | 362 | 351 | −11 | −28 to +6 |

| Model and release | Full passes | USD | Tokens | Wall, summed |
|---|---:|---:|---:|---:|
| Haiku v0.1.8 | 2/30 | $3.20 | 82.3M | 332 min |
| Haiku v0.1.12 | 2/30 | $3.02 | 104.0M | 275 min |
| Sol v0.1.8 | 17/30 | $0.39 | 18.1M | 134 min |
| Sol v0.1.12 | 14/30 | $0.37 | 17.1M | 129 min |

One v0.1.12 Haiku CAD file crashed the verifier and counts as 0/8 (v0.1.8 also scored 0/8 in that slot). One v0.1.8 Haiku trial was lost to a host-load spike and run again. Other work loaded the host, with similar load at trial start for both releases.

**Limits**

- The tasks were chosen because v0.1.12 had lost checks on them. The other scored tasks were not rerun.
- Only v0.1.8 was rerun, so this says nothing direct about v0.1.5, v0.1.9 or v0.1.10.
- Six repetitions cannot exclude a small loss. The Sol intervals also allow a loss of more than ten checks.

**Open points,** none of which has been tied to the release

- Sol on music harmony scored 61 checks against v0.1.8's 70 (p = 0.06 for this one task, picked after the fact among ten task and model pairs). v0.1.12 failed the chord-spelling check in six of six trials and v0.1.8 in two of six. It scored 10 and 12 of 13 there on 30 December.
- v0.1.12 started a second worker pass less often: 9 of 60 trials against 19 of 60 (p = 0.05). The 22 and 30 December runs do not show this, and v0.1.12 did not score lower overall in the rerun (510 checks against 500).
- Two of 60 v0.1.12 trials queued no worker, against none for v0.1.8 (p = 0.50). In one the Haiku orchestrator did the task itself. In the other Sol declined a task that v0.1.8's worker also declined.

## Cost, tokens and wall time

Each cell is v0.1.12 against the reference on shared slots. Positive percentages mean v0.1.12 used more. Where v0.1.12 is marked ≥, its percentage is a lower bound too, so a saving is an upper bound.

| Model | v0.1.12 against | Slots | USD | Tokens | Wall |
|---|---|---:|---|---|---|
| Haiku | v0.1.10 | 19 | $3.57 vs $3.35 (+6.4%) | 50.57M vs 50.50M (+0.1%) | 19,460s vs 16,422s (+18.5%) |
| Haiku | v0.1.9 | 19 | $3.57 vs $2.86 (+24.9%) | 50.57M vs 46.06M (+9.8%) | 19,460s vs 19,101s (+1.9%) |
| Haiku | v0.1.8 (22 Dec) | 24 | $5.16 vs $6.00 (−14.0%) | 67.12M vs 81.98M (−18.1%) | 22,876s vs 24,639s (−7.2%) |
| Haiku | v0.1.5 (20–21 Dec) | 24 | $5.16 vs $7.49 (−31.1%) | 67.12M vs 106.96M (−37.2%) | 22,876s vs 38,734s (−40.9%) |
| Haiku | v0.1.5 (22 Dec) | 24 | $5.16 vs $5.40 (−4.5%) | 67.12M vs 78.68M (−14.7%) | 22,876s vs 31,733s (−27.9%) |
| Sol | v0.1.10 | 19 | ≥$4.62 vs $4.09 (+13.0%) | ≥14.81M vs 12.91M (+14.7%) | 5,014s vs 4,998s (+0.3%) |
| Sol | v0.1.10, both delivered | 17 | ≥$4.04 vs $4.08 (−1.1%) | ≥12.68M vs 12.89M (−1.6%) | 4,454s vs 4,967s (−10.3%) |
| Sol | v0.1.9 | 19 | ≥$4.62 vs $4.36 (+5.8%) | ≥14.81M vs 13.38M (+10.7%) | 5,014s vs 4,813s (+4.2%) |
| Sol | v0.1.9, both delivered | 18 | ≥$4.19 vs $4.36 (−4.0%) | ≥13.01M vs 13.37M (−2.7%) | 4,610s vs 4,797s (−3.9%) |
| Sol | v0.1.8 (22 Dec) | 24 | ≥$6.26 vs $5.51 (+13.6%) | ≥19.38M vs 16.05M (+20.8%) | 6,360s vs 6,395s (−0.6%) |
| Sol | v0.1.8 (22 Dec), both delivered | 22 | ≥$5.42 vs $5.51 (−1.6%) | ≥15.64M vs 16.02M (−2.4%) | 5,541s vs 6,343s (−12.6%) |
| Sol | v0.1.5 (20–21 Dec) | 24 | ≥$6.26 vs $8.23 (−23.9%) | ≥19.38M vs 27.27M (−28.9%) | 6,360s vs 8,090s (−21.4%) |
| Sol | v0.1.5 (22 Dec) | 24 | ≥$6.26 vs $5.22 (+20.0%) | ≥19.38M vs 17.13M (+13.2%) | 6,360s vs 5,917s (+7.5%) |
| Sol | v0.1.5 (22 Dec), both delivered | 19 | ≥$4.83 vs $5.15 (−6.1%) | ≥14.05M vs 16.88M (−16.7%) | 4,835s vs 5,724s (−15.5%) |

- **Against v0.1.10 and v0.1.9,** which ran closest in time, v0.1.12 cost more in dollars on Haiku (+6% and +25%). Haiku tokens were level with v0.1.10 and 10% above v0.1.9. Haiku wall time was 18.5% above v0.1.10.
- On Sol, the extra usage against v0.1.10 and v0.1.9 goes with slots where the older release delivered nothing. On slots both delivered, the observed v0.1.12 token use is 1.6–2.7% lower. One Sol helper's usage is incomplete, so that saving is an upper bound: the actual saving could be smaller or disappear.
- Against v0.1.8, Haiku used less and Sol used ≥21% more tokens. The observed extra comes from two slots v0.1.8 declined.
- **Exploratory Haiku usage rose sharply** against v0.1.9 (28.30M to 57.65M tokens) and v0.1.8 (39.73M to 57.65M) on shared slots. It stayed below v0.1.10 (≥63.91M). Risk replay alone used 53.09M over its two repetitions.
- No speed claim is warranted from these reused comparisons. Removing the slots where other work overlapped turns the Haiku wall difference against v0.1.10 around (10,465s vs 13,205s on 14 pairs). The older series also ran several trials at once.

## Per task

Cells give checks · full passes · USD · tokens · wall. Columns under "those slots" match the v0.1.10 slots. v0.1.10 lacks repetition 2 of retro console, music, finance, solver and topology.

### Haiku per task

| Scored task | v0.1.12 (2 reps) | v0.1.10 | v0.1.12 on those slots | v0.1.8 (22 Dec, 2 reps) |
|---|---|---|---|---|
| batched-eval-parity | 10/10 · 2 · $0.494 · 5.96M · 846s | 9/10 · 1 · $0.292 · 4.70M · 1,461s | 10/10 · 2 · $0.494 · 5.96M · 846s | 8/10 · 1 · $0.280 · 4.36M · 814s |
| cad-model | 2/16 · 0 · $0.138 · 2.36M · 943s | 4/16 · 0 · $0.609 · 5.76M · 1,178s | 2/16 · 0 · $0.138 · 2.36M · 943s | 3/16 · 0 · $0.069 · 1.30M · 462s |
| embedding-drift-monitor | 22/22 · 2 · $0.062 · 1.61M · 1,393s | 22/22 · 2 · $0.048 · 1.07M · 503s | 22/22 · 2 · $0.062 · 1.61M · 1,393s | 20/22 · 1 · $0.056 · 1.54M · 1,054s |
| fin-saccr-rwa | 40/48 · 0 · $0.179 · 1.77M · 710s | 20/24 · 0 · $0.068 · 1.28M · 347s | 20/24 · 0 · $0.101 · 1.04M · 406s | 41/48 · 0 · $0.183 · 2.45M · 895s |
| hof-topology-interpenetration | 52/76 · 0 · $1.268 · 11.95M · 4,021s | 27/38 · 0 · $0.293 · 3.45M · 991s | 27/38 · 0 · $0.722 · 5.49M · 2,408s | 54/76 · 0 · $0.628 · 7.68M · 3,559s |
| ks-solver-cpp | 2/4 · 0 · $0.066 · 0.87M · 413s | 1/2 · 0 · $0.055 · 1.29M · 370s | 1/2 · 0 · $0.031 · 0.33M · 203s | 2/4 · 0 · $0.121 · 2.13M · 751s |
| layout-config-recreation2 | 17/18 · 1 · $0.449 · 13.99M · 8,463s | 17/18 · 1 · $0.920 · 17.68M · 3,943s | 17/18 · 1 · $0.449 · 13.99M · 8,463s | 17/18 · 1 · $1.158 · 22.93M · 6,700s |
| music-harmony | 14/26 · 0 · $0.094 · 1.55M · 549s | 10/13 · 0 · $0.049 · 0.87M · 276s | 9/13 · 0 · $0.059 · 0.81M · 336s | 17/26 · 0 · $0.515 · 6.06M · 1,335s |
| retro-console-soc | 12/16 · 0 · $1.709 · 16.37M · 2,628s | 7/8 · 0 · $0.759 · 7.38M · 1,367s | 6/8 · 0 · $0.813 · 8.28M · 1,553s | 16/16 · 2 · $2.153 · 17.83M · 2,576s |
| session-window-debug | 10/18 · 0 · $0.133 · 2.62M · 671s | 12/18 · 0 · $0.043 · 0.89M · 238s | 10/18 · 0 · $0.133 · 2.62M · 671s | 13/18 · 0 · $0.050 · 0.88M · 313s |
| sound-change-cascade | 10/14 · 0 · $0.046 · 1.02M · 1,245s | 10/14 · 0 · $0.150 · 4.62M · 5,313s | 10/14 · 0 · $0.046 · 1.02M · 1,245s | 10/14 · 0 · $0.096 · 3.17M · 2,680s |
| telecom-entity-resolution | 9/20 · 0 · $0.523 · 7.06M · 996s | 10/20 · 0 · $0.069 · 1.50M · 435s | 9/20 · 0 · $0.523 · 7.06M · 996s | 11/20 · 0 · $0.694 · 11.65M · 3,500s |
| **Total** | 200/288 · 5 · $5.160 · 67.12M · 22,876s | 149/203 · 4 · $3.354 · 50.50M · 16,422s | 143/203 · 5 · $3.569 · 50.57M · 19,460s | 212/288 · 5 · $6.003 · 81.98M · 24,639s |

### Sol per task

| Scored task | v0.1.12 (2 reps) | v0.1.10 | v0.1.12 on those slots | v0.1.8 (22 Dec, 2 reps) |
|---|---|---|---|---|
| batched-eval-parity | 10/10 · 2 · $0.399 · 1.00M · 559s | 8/10 · 1 · $0.399 · 1.07M · 684s | 10/10 · 2 · $0.399 · 1.00M · 559s | 9/10 · 1 · $0.841 · 2.54M · 1,038s |
| cad-model | 11/16 · 1 · $0.264 · 0.47M · 385s | 16/16 · 2 · $0.434 · 0.89M · 579s | 11/16 · 1 · $0.264 · 0.47M · 385s | 16/16 · 2 · $0.312 · 0.60M · 477s |
| embedding-drift-monitor | 20/22 · 0 · $0.292 · 0.81M · 436s | 20/22 · 0 · $0.298 · 0.82M · 444s | 20/22 · 0 · $0.292 · 0.81M · 436s | 21/22 · 1 · $0.313 · 0.95M · 554s |
| fin-saccr-rwa | 47/48 · 1 · $0.436 · 1.03M · 472s | 24/24 · 1 · $0.185 · 0.45M · 209s | 23/24 · 0 · $0.249 · 0.67M · 256s | 48/48 · 2 · $0.473 · 1.14M · 531s |
| hof-topology-interpenetration | 76/76 · 2 · ≥$0.349 · ≥0.90M · 302s | 38/38 · 1 · $0.276 · 1.08M · 222s | 38/38 · 1 · ≥$0.187 · ≥0.51M · 149s | 76/76 · 2 · $0.418 · 1.26M · 367s |
| ks-solver-cpp | 2/4 · 0 · $0.359 · 0.95M · 566s | 1/2 · 0 · $0.149 · 0.29M · 232s | 1/2 · 0 · $0.138 · 0.31M · 214s | 2/4 · 0 · $0.305 · 0.69M · 534s |
| layout-config-recreation2 | 18/18 · 2 · $0.612 · 2.54M · 630s | 18/18 · 2 · $0.473 · 1.76M · 510s | 18/18 · 2 · $0.612 · 2.54M · 630s | 18/18 · 2 · $0.453 · 1.70M · 541s |
| music-harmony | 22/26 · 0 · $0.332 · 0.79M · 386s | 0/13 · 0 · $0.002 · 0.01M · 14s | 10/13 · 0 · $0.151 · 0.33M · 156s | 21/26 · 0 · $0.335 · 0.86M · 423s |
| retro-console-soc | 16/16 · 2 · $1.614 · 4.86M · 872s | 8/8 · 1 · $0.427 · 1.15M · 579s | 8/8 · 1 · $0.718 · 2.15M · 477s | 16/16 · 2 · $1.273 · 4.05M · 961s |
| session-window-debug | 18/18 · 2 · $0.226 · 0.46M · 317s | 18/18 · 2 · $0.275 · 0.59M · 381s | 18/18 · 2 · $0.226 · 0.46M · 317s | 18/18 · 2 · $0.239 · 0.50M · 360s |
| sound-change-cascade | 14/14 · 2 · $0.534 · 1.82M · 616s | 14/14 · 2 · $0.488 · 1.68M · 504s | 14/14 · 2 · $0.534 · 1.82M · 616s | 14/14 · 2 · $0.544 · 1.73M · 557s |
| telecom-entity-resolution | 20/20 · 2 · $0.847 · 3.74M · 819s | 10/20 · 1 · $0.681 · 3.11M · 640s | 20/20 · 2 · $0.847 · 3.74M · 819s | 0/20 · 0 · $0.008 · 0.03M · 52s |
| **Total** | 274/288 · 16 · ≥$6.264 · ≥19.38M · 6,360s | 175/203 · 13 · $4.086 · 12.91M · 4,998s | 191/203 · 13 · ≥$4.616 · ≥14.81M · 5,014s | 259/288 · 16 · $5.514 · 16.05M · 6,395s |

Against v0.1.10, the net Haiku loss comes from repetition 2. On session windows, the collection artefact described above accounts for two checks (4/9 vs 6/9). The CAD worker delivered unfused solids (0/8 vs 2/8). Telecom lost two precision checks (4/10 vs 6/10). On Sol's jointly delivered slots, CAD repetition 2 lost five geometry checks, finance lost one and batched evaluation gained two. The logs do not isolate a defect in what the release changed.

## Controls

Native means Claude Code for Haiku and Codex for Sol. Tau is standalone Tau v0.1.4.

| Model | Arm | Slots | Reference: checks · passes · USD · tokens · wall | v0.1.12 on the same slots | p(loss) |
|---|---|---:|---|---|---:|
| Haiku | Tau v0.1.4 | 19 | 142/203 · 3 · $3.001 · 44.16M · 16,714s | 143/203 · 5 · $3.569 · 50.57M · 19,460s | 0.4219 |
| Haiku | Native | 24 | 195/288 · 4 · $3.125 · 45.36M · 20,657s | 200/288 · 5 · $5.160 · 67.12M · 22,876s | 0.7578 |
| Sol | Tau v0.1.4 | 19 | 175/203 · 11 · $3.198 · 8.85M · 4,070s | 191/203 · 13 · ≥$4.616 · ≥14.81M · 5,014s | 0.9375 |
| Sol | Native | 24 | 250/288 · 12 · $3.800 · 10.43M · 5,486s | 274/288 · 16 · ≥$6.264 · ≥19.38M · 6,360s | 0.9688 |

## Exploratory panel

Risk, WAL and photonics stay outside the verdict under the [task rules](../../tasks.md). Unchanged inputs can earn checks, and WAL's denominator can change.

| Model | Against | Slots | v0.1.12: checks · passes · USD · tokens · wall | Reference |
|---|---|---:|---|---|
| Haiku | v0.1.10 | 5 | 207/218 · 1 · $4.538 · 57.65M · 5,028s | 211/218 · 2 · ≥$3.861 · ≥63.91M · 17,688s (one trial has no dollar figure) |
| Haiku | v0.1.9 | 5 | 207/218 · 1 · $4.538 · 57.65M · 5,028s | 213/218 · 2 · $2.279 · 28.30M · 12,135s |
| Haiku | v0.1.8 (22 Dec) | 5 | 207/218 · 1 · $4.538 · 57.65M · 5,028s | 212/218 · 2 · $3.419 · 39.73M · 10,251s |
| Haiku | Tau v0.1.4 | 5 | 207/218 · 1 · $4.538 · 57.65M · 5,028s | 211/218 · 2 · $3.373 · 40.55M · 11,475s |
| Haiku | Native | 6 | 219/232 · 1 · $4.789 · 60.03M · 6,056s | 220/232 · 1 · $4.101 · 44.95M · 13,088s |
| Sol | v0.1.10 | 6 | 232/232 · 6 · $1.079 · 2.97M · 2,119s | 229/232 · 5 · $0.909 · 2.33M · 2,285s |
| Sol | v0.1.9 | 6 | 232/232 · 6 · $1.079 · 2.97M · 2,119s | 228/232 · 4 · $1.178 · 3.32M · 2,300s |
| Sol | v0.1.8 (22 Dec) | 6 | 232/232 · 6 · $1.079 · 2.97M · 2,119s | 226/232 · 4 · $0.710 · 2.37M · 2,264s |
| Sol | Tau v0.1.4 | 6 | 232/232 · 6 · $1.079 · 2.97M · 2,119s | 229/232 · 5 · $0.844 · 2.32M · 2,119s |
| Sol | Native | 6 | 232/232 · 6 · $1.079 · 2.97M · 2,119s | 226/232 · 4 · $0.626 · 2.12M · 2,155s |

## Outcomes and delivery

All 60 measured trials were graded, with no agent errors, infrastructure failures or pin mismatches. All 48 scored trials had a worker branch: 14 per model confirmed automatically and 10 by reading the branch diff. 58 of 60 trials delivered on a branch overall. Both Haiku photonics trials delivered no route, and the unchanged input scored 12/14 each time. One cancelled Sol helper on topology repetition 1 left that trial's usage incomplete (513,312 tokens observed). Its parent finished and the output scored 38/38.

## Method and limits

- 15 [locked Terminal-Bench 4.1.0 tasks](../../tasks.json) (12 scored, 3 exploratory), 2 repetitions, `claude-haiku-5-5` low and `gpt-6.2-sol` medium on subscription CLIs. No agent deadline. Same prompts and official separate verifier as earlier d61 runs. Submissions were collected by `working-copy-v4`.
- One Aeon trial ran at a time on a shared 16 GB host. Median one-minute load was 3.27 and peak 21.13. Available memory fell to 4.80 GiB. Nine trials may have overlapped another job's build or browser checks (`host_overlap` in the ledger).
- Dispatch paused twice between trials for host upgrades. No trial was lost and the tested binaries did not change.
- v0.1.9, v0.1.10 and Tau grades come from a run that stopped early to free the host, with 147 trials graded and not published before. It ran up to four trials at once for its first 60 grades, then one at a time, with peak load 82.8. Its interrupted trials carry no grade. Five scored slots per model, ten across both models, are missing on all three arms.
- Native controls are 54 grades from 22 December and six Haiku second repetitions from 20–21 December.
- USD is the Claude CLI's reported dollars, or Sol list-price equivalents at $2 input, $10 output and $0.10 cache read per million tokens. These are subscription estimates, not invoices. ≥ includes incomplete usage at observed rates. Wall seconds sum trials and include grading.

## Ledgers

- [trials.csv](trials.csv): this run, including two excluded smoke trials.
- [rerun-trials.csv](rerun-trials.csv): the 120 trials of the 31 December paired rerun.
- [reused-trials.csv](reused-trials.csv): the 147 v0.1.9, v0.1.10 and Tau trials.
- Other reused grades are in the [20–21 December](../2026-12-20-d61/trials.csv) and [22 December](../2026-12-22-d61/trials.csv) ledgers.
- [launches.csv](launches.csv) and [reused-launches.csv](reused-launches.csv): engine, model, effort and role per launch.
- [branch-review.csv](branch-review.csv): outputs checked against saved branch diffs.

## Release pins

| Tool | Revision or version | SHA-256 |
|---|---|---|
| aeon 0.1.12 (published Linux x86_64 asset) | `3831314ac30a1ccec225744b2ae92167ee39e3c4` | `0e820937e72c89e422887c71962d62b5e445165894b86bc5aa02e06af91cda46` |
| tau 0.1.4 (built on the benchmark host) | `326115faee3673c3bff7cb3a9864dc929b04c68e` | `8942cfc55f6f66a6b7efaf591df1554b6a0eab42e89adb380c4846bd9a827c8e` |
| Claude Code | `2.1.346` | `b76dfbed1b73751a5485bb8d44ea15325854909ac82010a77143b6210c220d06` |
| Codex CLI | `0.179.0` | `edfc602904a8b44824d8741ee1c38574ba880734157e17181de72aa56deac316` |

The benchmarked Tau reports `tau 0.1.4`, but its SHA-256 differs from the Linux x86_64 asset the installer downloads at the v0.1.4 tag (`7a6b24e311d3c1bbf7d041d203a50ab5607320b21eab776d025f6c4891ab7f9f`). The run scripts recorded its commit as a fixed value and did not read it from the binary. The 30 December run therefore did not measure the Tau binary users install. The reused v0.1.9, v0.1.10 and Tau grades used the same local binary.

The reused v0.1.10 is `85a5e7b224dae6a92cf05078512f6b001584ea0b` and v0.1.9 is `451ebab28e294fce4a99631924d0657bfd67919d`.

The 31 December rerun used the published v0.1.12 Aeon and v0.1.4 Tau assets (Tau SHA-256 `7a6b24e3…`, the installer's), and these for the older side:

| Tool | Revision or version | SHA-256 |
|---|---|---|
| aeon 0.1.8 (published Linux x86_64 asset) | `58bf1f4908924ee1ed9a953d6b7bcc3c7369080c` | `a8a72b4ab93e30f8ae09a437cb4d8e4e7a50620c9e51575b6500dac86e0d5195` |
| tau 0.1.3 (published Linux x86_64 asset) | v0.1.3 tag | `eae7c5a9c06261698d6ada553a4b0051918a533056cd208fb3e098985e8bc32b` |
