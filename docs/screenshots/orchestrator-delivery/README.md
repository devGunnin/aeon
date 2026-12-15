# Orchestrator picker: the four review defects, before and after

Evidence for the second round of #62. The first review is `docs/reviews/pr-62/README.md` on #64.
*Before* is `c9e3912`, the picker as first reviewed (the first commit of this branch, built and
run on its own); *after* is the head of this branch. Both ran as real daemons with the real
`tau 0.1.0`, fresh homes, in the same headless Chromium. `claude-code` and `codex` are signed in
here and `agy` is not installed.

## 1. Values Tau rejects were saved, then broke every turn

`api-cases.sh PORT` sends each value with `PUT /api/settings` and reads the setting back.
Tau refuses (`tau/src/spec.rs`): an empty value, a leading `-`, a control character, and an
effort that is not one word.

| Value | Before: status, stored | After: status, stored |
| --- | --- | --- |
| effort `very high` | 200, `very high` | 400, `high` kept: *must be a single word of letters, digits, `_` or `-`* |
| effort `a"b` | 200, `a"b` | 400, `high` kept: same reason |
| model `-x` | 200, `-x` | 400, `opus` kept: *must not start with `-`* |
| model `" opus\n"` | 200, stored untrimmed | 200, stored as `opus` |
| model of 100 000 characters | 200, stored whole | 400, `opus` kept: *must be at most 128 characters* |
| model `claude-fable-5-2` (in no listing) | 200 | 200, stored as typed |
| effort `high` | 200 | 200 |

Before, with effort `very high` stored and one chat message sent, the real `tau` ended the turn:
*The orchestrator could not answer (tau ended without a result (exit status: 2): tau: invalid run:
effort must be a single word*. After, that value never reaches the store.

Where this goes beyond Tau, deliberately: Tau does not trim (it would refuse `" opus\n"`;
Aeon trims and stores `opus`), and Tau has no length limit, only the OS argument limit.
The 128-character cap is Aeon's own, the "sane length cap" the review asked for, so a 100 KB
string does not land in the event log. No allowlist is involved: any other name is accepted.

In the UI each refusal shows the daemon's reason, keeps what is stored, and the control does not
move. Each is shown at 1440 and 390, light and dark.

| Case | 1440 light | 1440 dark | 390 light | 390 dark |
| --- | --- | --- | --- | --- |
| effort `very high` | ![](reject-effort-1440-light.webp) | ![](reject-effort-1440-dark.webp) | ![](reject-effort-390-light.webp) | ![](reject-effort-390-dark.webp) |
| model `-x` | ![](reject-model-dash-1440-light.webp) | ![](reject-model-dash-1440-dark.webp) | ![](reject-model-dash-390-light.webp) | ![](reject-model-dash-390-dark.webp) |
| model of 200 characters | ![](reject-model-long-1440-light.webp) | ![](reject-model-long-1440-dark.webp) | ![](reject-model-long-390-light.webp) | ![](reject-model-long-390-dark.webp) |
| typed `claude-fable-5-2`, accepted, marked Custom | ![](typed-1440-light.webp) | ![](typed-1440-dark.webp) | ![](typed-390-light.webp) | ![](typed-390-dark.webp) |

## 2. Daemon unreachable: an optimistic value stuck

Open the panel with `claude-code` saved, stop the daemon, click `codex`.

| | Before | After |
| --- | --- | --- |
| Trigger | `gpt-6.3-astra codex · high`, and `codex` ticked: a change that was never applied | `opus claude-code · high`, `claude-code` still ticked |
| Message | *Could not read the settings: Failed to fetch* (the re-read replaced "Not changed") | *Not changed: Failed to fetch* |

| | 1440 light | 390 dark |
| --- | --- | --- |
| Before | ![](before-daemon-down-1440-light.webp) | ![](before-daemon-down-390-dark.webp) |
| After | ![](daemon-down-1440-light.webp) | ![](daemon-down-390-dark.webp) |
| After, other theme | ![](daemon-down-1440-dark.webp) | ![](daemon-down-390-light.webp) |

## 3. An unavailable engine looked fine when the panel was closed

Choosing `agy` (not installed) is still allowed, and `unknown` engines stay selectable, as
the review asked. What changed is the resting state: the closed trigger now says
`agy · Not installed` in the accent colour (and its accessible label says so) in place of the
effort.

| | 1440 light | 1440 dark |
| --- | --- | --- |
| Before: closed, reads like a working engine | ![](before-unavailable-closed-1440-light.webp) | ![](before-unavailable-closed-1440-dark.webp) |
| After: closed | ![](unavailable-closed-1440-light.webp) | ![](unavailable-closed-1440-dark.webp) |
| After: open | ![](unavailable-open-1440-light.webp) | ![](unavailable-open-1440-dark.webp) |

| 390 light, open | 390 dark, closed |
| --- | --- |
| ![](unavailable-open-390-light.webp) | ![](unavailable-closed-390-dark.webp) |

## 4. Phone in landscape: the panel was about 100 px tall

At 844×390 the panel measured 100 px before and 271.5 px after (it takes the room under the
trigger). It has one scroller, and it scrolls to the effort row and the note. There is no
horizontal overflow. The second row is the panel scrolled to its end.

| | Light | Dark |
| --- | --- | --- |
| Before (100 px) | ![](before-landscape-open-844-light.webp) | ![](before-landscape-open-844-dark.webp) |
| After (271.5 px) | ![](landscape-open-844-light.webp) | ![](landscape-open-844-dark.webp) |
| After, scrolled to the end | ![](landscape-scrolled-844-light.webp) | ![](landscape-scrolled-844-dark.webp) |

## The control and the panel

| Width | Closed, light | Closed, dark | Open, light | Open, dark |
| --- | --- | --- | --- | --- |
| 1440 | ![](closed-1440-light.webp) | ![](closed-1440-dark.webp) | ![](open-1440-light.webp) | ![](open-1440-dark.webp) |
| 390 | ![](closed-390-light.webp) | ![](closed-390-dark.webp) | ![](open-390-light.webp) | ![](open-390-dark.webp) |

## Tests, at `a3dbce3`

| Check | Result |
| --- | --- |
| `cargo test --no-fail-fast` | 20 suites, 293 passed, 0 failed, 9 ignored |
| `node --test tests/web-ui.test.mjs` | 2 pass, 0 fail (1440×960 and 390×844) |
| `cargo clippy --all-targets`, `cargo fmt --check` | clean |
| `tests/orchestrator_settings.rs` run against `c9e3912`'s source | fails at the first value Tau refuses (`very high` gets 200, expected 400); passes on this branch |

Covered by tests: the refusals and the trimmed, unlisted names (`only_known_settings_are_written…`);
the failed write restoring the daemon's value, with the re-read failing too, and the closed trigger
marking an unavailable engine (`orchestrator_control_never_shows_a_change_the_daemon_did_not_take`).
Not covered by a test: the landscape panel height, which is shown above.

The runs above had the agent session's `AEON_HOME` and `TAU_*` variables unset. With them set,
two bus tests in `tests/web.rs` timed out when run from this worktree, which sits inside that
`AEON_HOME`; the same commits pass from another path and so does `main`.
