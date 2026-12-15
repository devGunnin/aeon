# Re-review of #81 at 4c7bec8

- `probes.rs`: put it in `tests/` and run `cargo test --test probes -- --nocapture --test-threads=1`. The helpers on top are those of `tests/inbox.rs`. It uses the fake Tau and a stand-in for `gh`.
- `revisions.py`: run it after the suite, from the repository root. It compares every stored state of every open card and lists fields that changed under one revision.
- `switch-after.webp`, `switch-before.webp`: 28 consecutive frames, one J or K every second frame, through all five demo cards. After is `4c7bec8`; before is the same server with the web files of `b5e6021`.
- `walk.cjs`: makes those frames, with `frames.cjs` from `review-81/scripts`.
