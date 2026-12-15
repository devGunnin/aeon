# Review of #62 (item #9): choose the orchestrator's engine, model and effort

Reviewed `e133fb4` against its base. I built it, ran it against the real `tau`, `claude` and
`codex` on this machine (`agy` is absent), drove the control in Chromium by mouse and keyboard,
and called the API directly. Nothing in #62 was changed.

**Recommendation: request changes.** The central claim holds and the model list is not a cage:
a typed `claude-fable-5-2` is accepted, stored and shown as Custom, and the tests prove a change
reaches the next turn. Two defects break the "never appear to apply a change that has not taken
effect" and "a choice the CLI takes is never refused" goals from the other side, and one layout
failure makes the control unusable on a phone held sideways.

## Findings, most severe first

### 1. A value Tau rejects is accepted and saved, and every orchestrator turn then fails

`validate_setting` only requires `orchestrator_model` and `orchestrator_effort` to be non-blank
(`src/store.rs`). Tau refuses more: an effort must be a single word of letters, digits, `_` or
`-`, and a model or effort may not start with `-` or hold a control character
(`tau/src/spec.rs`, `validate`). Those are not values the CLI would take, so refusing them is not
a cage. Because Aeon does not, the operator can break chat from the control.

Failing case (real `tau`, fresh home): in the panel choose **Other…** and type `very high`, or
`curl -X PUT /api/settings -d '{"orchestrator_effort":"very high"}'`. The reply is `200`, the
note says the change applies from the next turn, then the first chat message produces the system
message *"The orchestrator could not answer (tau ended without a result (exit status: 2): tau:
invalid run: effort must be a single word …"*. The panel does not connect the failure to the
setting. The same happens for `a"b` and `-x` (all `200`). `" opus\n"` is stored untrimmed, so the
trigger shows a model with a stray newline and Tau gets a control character. A 100 000 character
model is also accepted and written into the event log.

Fix: mirror Tau's rules in `validate_setting` (trim, single-word effort, no leading `-`, no
control characters, a sane length cap) so the `400` names the problem, and cover them in
`tests/orchestrator_settings.rs`. The test there currently asserts only `ultra`.

### 2. With the daemon unreachable, the UI shows a change that was never applied

`write()` in `web/orchestrator.js` paints the new choice at once and keeps `before`, but never
restores it. On failure it calls `refresh()`, and when that also fails the optimistic value
stays. Failing case: open the panel, stop the daemon, click `claude-code` while `codex` is
saved. The trigger reads `claude-code · claude-fable-5-2 · high` and the panel ticks it, while
`codex / gpt-6.3-astra` is what is stored. The inline message says *"Could not read the settings:
Failed to fetch"*, replacing the *"Not changed"* that the toast showed (`daemon-down.webp`).
Fix: on a failed write put `before` back, and keep the "Not changed" text when the re-read fails.

### 3. An unavailable engine is one click from breaking chat, and the closed control gives no hint

Clicking `agy` (not installed) saves it at once. Closed, the trigger reads `gemini-4-neon · agy ·
high` exactly as it would for a working engine; the only warning is a line in the open panel. The
next message then fails. Availability is shown honestly in the list, but the choice is applied
without friction and the resting state looks fine. Show a quiet unavailable mark on the trigger
(the pending dot's idiom would do), or ask before saving a `not_installed` or `not_signed_in`
engine. `unknown` should stay selectable.

### 4. On a phone in landscape the panel is about 98 px tall

At 844×390 the container is narrower than 900 px, so `max-height: calc(100dvh - 290px)` leaves
98.5 px: one engine row is visible and the model and effort sections need scrolling inside a
sliver while about 290 px sit free below (`landscape-844x390.webp`). That constant only suits a
tall portrait screen. Use the space under the trigger (for example `calc(100dvh - 120px)` with a
sensible floor).

### 5. Engine and model are read at different moments (not reproduced)

`run_turn` reads `orchestrator_engine` first, and `turn_spec` reads `orchestrator_model` and
`orchestrator_effort` after `prepare` and the context queries. The UI saves engine, model and
effort in one atomic `PUT`, but a turn starting between those two reads could run the old engine
with the new engine's model (`claude-code` with `gpt-6.3-astra`). The window is small. Read
`orchestrator::selected()` once and pass it down; the same value then feeds `running`.

### 6. Evidence does not fully back the claims

- The `agy` screenshots show the reason ``agy` is not installed``; the committed code and my run
  say "No agy found on PATH. Install it to use this engine." Those shots came from an earlier
  build, not `e133fb4`.
- Keyboard use is shown only at 1440 light, and there is no `prefers-reduced-motion` evidence
  (the global rule in `base.css` does cover the new transitions and animation; I read it).
- Before at 390 has no header row and a different scroll position; after adds a 56 px header on
  phones. The pairs are not like for like, and the cost to phone height is not mentioned.
- The next-turn proof uses the fake `tau`; no real `tau` turn is shown.
- `engines_report_what_is_installed...` asserts only loose facts about `codex` and `agy`, so it
  depends on the machine's `PATH`.

### Smaller points

- At 1440×900 the panel has an outer scroller and a 200 px model scroller, and the model list's
  last row is cut in half at its edge (`typed-model-1440.webp`).
- `orchestrator.css` overrides `.chat-head` rules from `chat.css` inside a container query, so it
  depends on stylesheet order.
- `PUT /api/settings` takes every known key (`merge_method`, `profile_updates`, `calm`,
  `max_agents`...), not only the three the control needs. Unknown keys are refused as required;
  this is wider than necessary, and none of it opens a new capability.
- The 2 px accent focus ring around the first engine row on open is loud for a quiet control.

## Checked and fine

- **Write path.** Unknown key, `allow_origin`, empty body, non-string value, bad engine, blank
  model all give `400`; a mixed batch changes nothing; `Origin: https://evil.test` and a foreign
  `Host` give `403`; `text/plain` gives `400`. Values are parameterised SQL, shown as text
  (`<img onerror>` as a model renders inert), and reach Tau as a single argument, never a shell.
- **Not a cage.** `claude-fable-5-2`, typed in the real UI, was saved, shown as Custom, and the
  settings read back as typed.
- **Detection.** `/api/engines` returned in about 50 ms here: `claude-code` and `codex` ready,
  `agy` `not_installed` with its reason. Probes are asynchronous, cut off at 4 s and `kill_on_drop`;
  a silent CLI reads `unknown` (unit-tested). I could not make a CLI signed-out here.
- **Keyboard.** Focus trigger, `Enter` opens, `ArrowDown` + `Enter` chose `codex` (saved with its
  first model), `Escape` closed and returned focus to the trigger.
- **Layout.** 390, 844×390, 1440 and 2560, light and dark: no horizontal overflow; the panel stays
  in view except for finding 4. Motion uses `--ease`, no bounce.
- **Footprint.** No change to `base.css`, `design/` or navigation. `chat.css` loses the now unused
  `.chat-model` rule; `index.html`, `state.js` and `web.rs` gain one line each.
- **Tests.** `cargo test`: all suites pass (lib 94). `node --test tests/web-ui.test.mjs`: 2 pass.
  `orchestrator_settings` proves a model change resumes, an engine change starts fresh, and a turn
  in flight keeps its choices.

## Not verified

A real `claude` or `codex` turn after a change; a daemon restart (by reading: settings persist,
the in-memory session does not, so the next turn is fresh and the note says so); an in-flight
turn through the browser; a signed-out engine.
