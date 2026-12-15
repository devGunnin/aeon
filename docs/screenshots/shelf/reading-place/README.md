# Holding the reader's place when a step above changes

Each strip is a screencast of one update arriving while the reader sits at step 12.1 (desktop) or
9.6 (phone) of a 35-section file. Top row is `main` (7389d55), bottom row is the fix. The edit
removes one step from section 1, above the reader. Frames: while reading, the first frame of the
new version, settled.

| | reader before | reader after, `main` | reader after, fix |
|---|---|---|---|
| desktop 1440×960 | 11.7 | 13.2 (15 steps down) | 12.1 → 12.1 |
| phone 390×844 | 9.6 | 10.1 (5 steps down) | 9.6 → 9.6 |

`desktop-light.webp`, `phone-light.webp`.

## Method

- Fixture: 35 sections of 10 wrapped steps, steps tagged `section.step`, one list per section, so
  the lists are `content-visibility: auto` and skipped until near the viewport.
- Isolated `aeon serve` on its own `--home`, with `tests/fake/tau` as the bus, serving each build's
  `web/` through `--web`. Headless Chromium over raw CDP, one fresh profile per trial.
- The reader's step is the list item under the horizontal middle of the pane, 35 px below its top,
  read before the write and after the old view is removed. Reported as steps and pixels moved.
- Edits: append, edit below, one step removed/added/lengthened above, three sections added above,
  a list removed above, a short list inserted at the top, the step being read removed, its whole
  section removed, file emptied. Reader at 0.3, 0.6 and 0.95 of the file, three runs each, at both
  widths.
- Blank frames: `Page.startScreencast` over the update; a frame counts as blank when the ink in the
  pane is under 20% of the run's maximum. Positive control: the build before the blank-frame work
  (3c37c92) flashes in 20 of 20 updates.
- Wait: first scroll on the hidden new view until it is shown, builds alternated update by update.
- Long lists: 102,400 numbered or 128,000 bulleted one-word lines; longest long task after
  appending a line.
