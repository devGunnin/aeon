# Pre-fix measurements (historical)

[baseline.json](baseline.json) holds the first 120 trials: Aeon `29f4491` and
Tau `d53b46b`, Claude Haiku 5.5 and Codex `gpt-6-luna` at low effort, graded
before the delivery and submission fixes. It is **not a release baseline** and
nothing gates against it. `test_gate.py` replays its trials to check that
untouched submissions still regress. The release baselines are in
[`BASELINES.md`](../../BASELINES.md).
