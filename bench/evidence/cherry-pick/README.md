# Cherry-picked handoffs in submission selection

Two Sol release checks lost a whole task to the same selection step. In #380
HOF 2, the reviewer item started at the same commit as the implementation and
ran `git cherry-pick 45c04a7`. Both branches held the same
`solution/output.json` blob, `3fcd7c7`. In #360 Retro 2, the reviewer ran
`git cherry-pick 8494d35` and then committed a one-line sprite fix as
`1dcd273`. Both times `working-copy-v2` saw two writers with no recorded stack,
called them competing drafts and graded the unchanged input: 0/38 and 0/8.

**Where the fault lay.** The selector followed commit IDs, while a cherry-pick
copies content under a new ID. Its own rule says a later writer supersedes the
complete output it inherited. In both trials the reviewer did inherit that
output. It held the first worker's exact declared files in a commit of its own
before changing anything, or without changing anything. Native and Tau submit
their one working copy, where a repeated write or a fix on top of a copy is
simply the last state. `working-copy-v4` treats Aeon worktrees the same way:

* A writer also carries another writer's complete output once a first-parent
  commit on its own branch, after its start, holds exactly those declared
  files. Cherry-picks and merges both qualify. A merge that keeps only its own
  side, such as `-s ours`, does not. The comparison uses Git blob IDs of the
  snapshotted bytes, so it needs no extra checkouts.
* Every superseded draft must lead to the selected result through these links
  or a verified stack. Drafts that only carry each other in a cycle stay
  competing, so a third writer cannot win by default.
* Remaining writers with byte-identical declared files are one result, listed
  in `identical_workers`. The gate lists those trials for review. Carrier links
  belong to individual writers, so a fix stacked on one draft leaves an
  identical independent draft eligible. A stack may restore an earlier draft
  without creating a cycle through that draft.
* A copy edited before its first commit never existed on that branch as the
  other worker's output, so it stays an independent draft, as do uncommitted
  edits that nobody carried.

Aeon itself is unchanged. Past grades stand. The new label makes the gate
reject v2 and v3 baselines, so the next comparison needs fresh controls.

## Replay

`python3 replay.py HOF2_HANDOFF.json RETRO2_EVIDENCE.json [BEFORE_REF]` takes the saved
`380/handoff.json` and `360/retro-evidence.json`. It rebuilds each recorded Git
shape with stand-in bytes, because the graded files are private, and runs both
selectors, defaulting BEFORE_REF to `ac26aa6` (working-copy-v2). For both trials
it first checks that the old selector reproduces the saved `selected`, `ambiguous_workers`, `writers` and `source_changes`
fields exactly. The private #360 journal shows the Retro fix as its own commit
after the cherry-pick.

| Case | Selector | Selected | Ambiguous | Identical | Graded bytes |
|---|---|---|---|---|---|
| #380 HOF 2 | before (ac26aa6) | source | [1, 2] | — | unchanged input |
| #380 HOF 2 | after | 1 | — | [1, 2] | item 1 output = item 2 output |
| #360 Retro 2 | before (ac26aa6) | source | [1, 2] | — | unchanged input |
| #360 Retro 2 | after | 2 | — | — | item 2 output |
| Control: copied commit leaves declared files alone | before (ac26aa6) | source | — | — | item 1 output = item 2 output = unchanged input |
| Control: copied commit leaves declared files alone | after | source | — | — | item 1 output = item 2 output = unchanged input |
| Boundary: copy edited before its first commit | before (ac26aa6) | source | [1, 2] | — | unchanged input |
| Boundary: copy edited before its first commit | after | source | [1, 2] | — | unchanged input |

The same cases are offline regressions in
[test_submission.py](../../test_submission.py), together with:

* a merge that carries an executable file;
* a cherry-pick that misses an uncommitted output;
* an `-s ours` merge that discards the other answer;
* two drafts that carry each other beside a third;
* reviews whose resets link back to each other, which must not hang selection;
* a fix stacked on one draft beside an identical independent draft, which
  must remain ambiguous;
* a stack that restores an earlier draft, which must select its final writer.
