# Release baselines

The results a later Aeon or Tau release must not fall below. One entry per model
and arm, each pinned to the exact commits and the bench run it came from. This
file and [`baselines.json`](baselines.json) are the only record. The orchestrator
updates both after each release bench. [`baselines.py`](baselines.py) decides
whether a new run is a real drop or noise.

Last updated 2026-12-18 from #360, #380, #277 and #291, regraded in #398.
Scored panel only: 12 Terminal-Bench 4.1.0 tasks, two repetitions where the run
has them. Exploratory tasks are not baselined.

## Results

Partial credit is verifier checks passed over checks. Passes are the official
binary reward. USD is the Claude CLI's reported dollars or Sol list-price
equivalents ($2 input, $10 output, $0.10 cache read per million tokens), not an
invoice. Wall seconds sum overlapping trials, including grading.

| Entry | Run | Trials | Partial credit | Passes | USD | Tokens | Wall s |
|---|---|---:|---:|---:|---:|---:|---:|
| Haiku 5.5 low · Aeon | #360, 2026-12-17 | 13 of 24 | 113/153 (73.9%) | 3/13 | 1.72 | 30.31M | 8,593 |
| Haiku 5.5 low · Tau | #277, 2026-12-16 | 24 | 189/288 (65.6%) | 2/24 | 3.76 | 49.32M | 23,961 |
| Haiku 5.5 low · Claude (native) | #277 plus #291, 2026-12-16 and 17 | 24 | 209/288 (72.6%) | 6/24 | 5.45 | 69.24M | 20,752 |
| Sol medium · Aeon | #360, 2026-12-17 | 24 | 281/288 (97.6%) | 19/24 | 14.35* | 43.92M* | 12,065 |
| Sol medium · Tau | #380, 2026-12-18 | 24 | 275/288 (95.5%) | 18/24 | 5.80 | 17.67M | 5,379 |
| Sol medium · Codex (native) | #380, 2026-12-18 | 24 | 269/288 (93.4%) | 16/24 | 4.38 | 12.29M | 5,523 |

\* Lower bound. One cancelled solver worker in Sol Aeon rep 1 has partial usage.

Per-task rows (checks, reward, USD, tokens, wall seconds for every trial) are in
`baselines.json`.

## Exact pins

| Entry | Aeon commit | Tau commit | Native CLI |
|---|---|---|---|
| Haiku Aeon | `87a553ab40d019dfddddad2d3b7339bdd50e5aeb` | `b2ca419277eb1ee3dcf206ce274446bbbd84a209` | claude 2.1.346 |
| Haiku Tau | none | `b2ca419277eb1ee3dcf206ce274446bbbd84a209` | claude 2.1.346 |
| Haiku Claude | none | none | claude 2.1.346 |
| Sol Aeon | `87a553ab40d019dfddddad2d3b7339bdd50e5aeb` | `b2ca419277eb1ee3dcf206ce274446bbbd84a209` | codex-cli 0.178.0 |
| Sol Tau | none | `ada1fc386e6e383858a62a139aee6d964e1c007d` | codex-cli 0.179.0 |
| Sol Codex | none | none | codex-cli 0.179.0 |

**The Aeon baselines are not the v0.1.3 tag.** The tag is `269364e13fd9692e91b1071b4ded67bcad2dc438`.
#360 measured `87a553ab`, two commits earlier. The tag adds Ctrl+M dictation (#141)
and release prep (#142), which none of these baseline runs exercised. Tau's pins are the exact
commits too: `b2ca419` is `v0.1.1` (`e5e078f6b34b06aff1385c51b0785cffcccf7bf1`)
without its version bump and README note, and `ada1fc3` is `v0.1.2`
(`9ed0ae84039321336b162c74a5c5a6cfece4913e`) without its version bump.

Sol Aeon's workers ran on codex 0.178.0, but its native control was remeasured on
0.179.0. The CLI changed between the Sol Aeon and Sol Codex entries.

Run records: `$AEON_HOME/assets/<run>/` (sanitized reports and CSVs) and
`~/.local/share/agora-bench/<run>/` (private trial journals, not for
publication). #277 and #291 hold the Haiku Tau and Claude trials. #360 reused the
Tau arm from #277 unchanged. #398 re-exported every row used here in
`assets/398/baselines.csv` (sha256 `9cc8341396ea…`) and `slots.csv`
(sha256 `a8ee792d6a73…`).

## Grader

* Official Terminal-Bench 4.1.0 verifiers, task manifest sha256
  `1fbf634874349812413b45a0492780306bdfa6e7aa10d1fb10c59179b0997ef7`. Every
  baseline run used this manifest and the same per-task prompt hashes.
* Bench commit `d972dc20be202984b23b9e9ed7c495538d380d06` (`working-copy-v3`
  submission selection), the grader #398 used to regrade everything here. Tau
  and native arms grade `/app` directly, so selection does not touch them. For
  Aeon, all 13 Haiku and 23 of 24 Sol baseline grades are the saved records. One
  was regraded by replaying the worker output under the official verifier: #360
  Retro 2 (0/8 to 8/8, in the Sol Aeon baseline). #380 HOF 2 was regraded the
  same way (0/38 to 38/38). It is not in a baseline.
* **That commit is not on `main`.** It is on PR #150's branch, which is open.
  Until it merges, `main` still has `working-copy-v2`, and the baselines are
  pinned to the grader that produced them.

### Is PR #150's selector a sound grader? (#401)

#401's verdict was **merge with fixes**. The rule is generic, with no task names
or run IDs, and every arm is graded on its final declared files under the same
verifier. But v3 grouped identical worker outputs before building the carrier
graph, which broke two cases: a stacked revert `W1(A), W2(B), W3(A)` (v2 picked
worker 3, v3 flagged it ambiguous), and an independent twin of a superseded draft
(v3 credited worker 2, v2 left it ambiguous). Both are fixed in v4 (`2520076`,
`working-copy-v4`, PR head `ade0fb4`), which keeps the cherry-pick handling.

The #404 replay ran v3 and v4 over 266 saved results, including every Aeon row
behind these baselines (#360, #380, #398). **Zero selections and zero scores
changed.** So no baseline here needs regrading for #401's bugs. This holds for
the saved trials only. Any new run must use the merged selector, and the bench
gate rejects a baseline recorded under a different protocol label. `baselines.py`
does not check the label, because the selectors agree on every trial recorded here.

## How each baseline was chosen

Candidates are runs of the same model, effort, task manifest and CLI pin for that
arm, from v0.1.3 (#360), #380 and the partial #398 (stopped by the operator after
74 of 120 trials; not releasable). All were compared on their shared slots with
the same test used below. The pick is the highest partial credit on the complete
panel. A partial run replaces a complete one only if it is significantly better
on the shared slots. Those runs are the fastest finishers and are a biased sample.

| Entry | Chosen | Not chosen | Shared-slot evidence |
|---|---|---|---|
| Haiku Aeon | #360, 13 trials | #398, 7 graded | 45/59 vs 39/59, 2 vs 1 passes, p=0.19 that #398 is worse |
| Haiku Tau | #277, 24 | #398, 9 graded | 51/80 vs 54/80, 1 vs 2 passes, p=0.44 that #398 is better. Noise, and 9 of 24 trials |
| Haiku Claude | #277 + #291 | none | only run on the pinned CLI |
| Sol Aeon | #360 281/288, 19 | #380 269/288, 17; #398 205/224, 12 on 21 | #380 vs #360 p=0.12; #398 vs #360 217/224 to 205/224, p=0.13 |
| Sol Tau | #380 275/288, 18 | #277 272/288, 16; #398 202/224, 11 on 21 | #380 vs #277 p=0.38 that #380 is better; #398 vs #380 212/224 to 202/224, p=0.06 |
| Sol Codex | #380, codex 0.179.0 | #277, codex 0.178.0: 280/288, 19 | 11 checks apart, p=0.25. Noise |

**Operator decisions (2026-12-18):** the Codex baseline stays on 0.179.0 and Haiku
Tau stays on the full #277 panel. The #277 Codex 0.178.0 run scored higher
(280/288, 19) but is not used: #398 and later benches run 0.179.0, and the gap is
within noise (p=0.25). #398's nine Haiku Tau trials are fewer and the gain is noise.

**Caveats for every entry**

* Haiku Aeon is thin: 13 trials, one repetition on 11 tasks and two on session-window-debug.
  The operator froze it at the first 15 completions, so it favors fast tasks. It is
  still the best available Haiku Aeon record, and the test below needs a full
  panel to see a drop.
* Each baseline is the best of two or three noisy draws. A same-code rerun tends to
  land below it, so treat a single flagged drop as a reason to rerun, not to block.
* #398 is incomplete (16 of 48 Haiku Aeon and Tau scored trials graded, 42 of 48 for Sol). It is evidence for the
  next update, not a baseline. Its Sol numbers (Aeon 205/224, 12 passes; Tau
  202/224, 11) are below both baselines, but see the test results below.

## Is a new run within noise of the baseline?

`bench/run.py` does this by default at the end of a release bench. It never
refuses a run for lack of a baseline. A focused run (`--task cad-model`), a new
model or effort, or a changed task manifest proceeds, and the report under
"Pinned baselines" names every arm or task that was left out of the comparison
because it has no baseline or a mismatched manifest. Read those warnings: a run
that left everything out was not checked. The Sol baselines are at medium effort,
so a Sol bench is `--engine codex --effort medium`. `--reference` and
`--baseline PATH` skip the pinned comparison.
To check saved results by hand:

```bash
python3 bench/baselines.py runs/<timestamp>/results.json
```

It compares each model, arm and effort in the run with its baseline entry. An arm
with no baseline at that effort, such as the native Codex arm of a Haiku bench, is
left out with a warning. Within an arm, tasks the run lacks, tasks with an error or
infra trial, and tasks whose verifier has a different check count are also left
out with a warning, and the test uses the tasks that remain. Exit codes: 0 no
significant drop (including when nothing could be compared, which is warned about),
1 a significant drop. Results are kept either way.

**The rule.** The unit is the task. For each of the 12 tasks take the mean
partial credit over its repetitions, in the new run and in the baseline, and
subtract. Ask whether the average of those differences is lower than chance. The
test is exact and one-sided: flip the sign of every nonzero difference in every
possible way, and count the share of flips whose average is at least as low as the
observed one. That share is the p-value. **p ≤ 0.05 is a real drop. Anything else
is within noise.** Noise here means "not distinguishable", not "equal".

Why this and not something heavier:

* Pairing by task removes task difficulty. Per-task fractions give each task one
  vote, so HOF's 38 checks do not outweigh a 5-check task in the average.
* It uses the size of each loss, which `gate.py`'s sign test does not, and shares
  its conventions: one-sided, 5%, task as the unit, `_check_score` for timeouts
  and spend stops.
* It is exact and has no random draws, so the same results always give the same
  verdict. There are no distributional assumptions beyond symmetric noise.
* Binary passes, cost and wall time are printed beside it but are not tested.

**Power limit.** With 12 tasks, p cannot go below 1/2^k when only k tasks changed,
so **at least five tasks must lose credit before a drop can be called**
(1/32 = 0.031). Four lost tasks at best give 0.0625. The checker says so when
fewer than five tasks moved.

**Worked example, #398 (partial) against these baselines.**

| Arm | Mean change per task | Tasks changed | p(drop) | Verdict |
|---|---:|---:|---:|---|
| Sol Aeon | -0.100 | 4 of 12 | 0.125 | within noise |
| Sol Tau | -0.047 | 4 of 12 | 0.0625 | within noise |

Both arms lost checks and passes (Aeon 12 of 21 against 19 of 24), and the
#398 report called both falls. With only four tasks changing, this panel cannot
confirm it. The correct response is to add repetitions (more reps of the same
tasks, pooled by task) and test again, not to call it either way. The Haiku rows
cannot be tested at all yet: #398 did not finish the panel.

**When flagged or inconclusive.**

1. Exit 1: rerun that arm once. If the rerun drops again, or the pooled result
   does, it is real. This guards against the best-of-N baseline.
2. Exit 0 with fewer than five tasks changed: the run is inconclusive, not clean.
3. Warnings that name left-out arms or tasks: the verdict covers only what remains.
   Run the missing tasks, or accept that they were not compared.

## Updating this record

The orchestrator does this after each release bench, in the same PR as the
results.

1. Compare the new complete run with the entry. If its total partial credit is
   higher on the same panel and the same grader, replace the entry: new run
   ID and date, the exact Aeon and Tau commits and CLI versions, and every
   trial row. Never edit rows by hand. The previous entry stays in git history.
2. If the grader changed, regrade the baseline rows first, as #398 did. Record
   the new bench commit and the method.
3. A baseline never moves down. A worse run is a finding, not a new baseline.
4. Keep partial runs out. They count as evidence only.
5. `python3 -m unittest discover -s bench` checks that totals, pins and this
   table agree.
