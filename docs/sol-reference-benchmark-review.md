# v0.1.0 Sol reference benchmark review

PR #69 is merge-ready at `fe677d9beb5fd798cbb4f5038efe3c432ba6bb3e`. The
published results show that Aeon trails both Tau and native Codex on Sol.
[GitHub review](https://github.com/devGunnin/aeon/pull/69#pullrequestreview-6348840543)

Replaying item #161's local records in
`~/.local/share/agora-bench/c193ddb-bb5612d-161` confirmed that all 90 trials
graded, including 72 release trials and 18 exploratory trials. There were
20 verifier misses, zero engine errors, zero infrastructure failures, and zero
spend stops. The separate smoke run accounted for three additional trials.

| Release arm | Verifier checks passed | Trials passed | List equivalent |
| --- | ---: | ---: | ---: |
| Aeon | 274/288 | 16/24 | $10.40 |
| Tau | 281/288 | 19/24 | $7.47 |
| Native Codex | 282/288 | 19/24 | $7.67 |

The totals match the per-trial grader records and replayed token counters.
The list equivalents use standard short-context token rates.
[OpenAI Sol pricing](https://developers.openai.com/api/docs/models/gpt-6.2-sol)

On exploratory WAL, Aeon got 96/97 on repetition 1 and 0/1 on repetition 2.
The structural gate rejected a new `unittest` import in `test_recovery.py` on
repetition 2. The changed denominator makes Aeon's aggregate noncomparable.
Replaying the report from the saved records returned exit code 2 and marked the
comparison unavailable, as documented in the PR.

The diff adds documentation, JSON evidence, and screenshots, with zero changes
to product code, the benchmark harness, or checks. All 69 local benchmark unit
tests passed. GitHub CI passed for the reviewed PR.
[CI job](https://github.com/devGunnin/aeon/actions/runs/49515940355/job/152442489323)
