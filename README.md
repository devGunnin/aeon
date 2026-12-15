# Decision inbox review

## What changed

The decision, the reason for the recommendation and the evidence share one reading column. The operator can inspect a comparison, expand the recording, ask a question or jump to the options. Wide screens keep the options alongside the evidence. The selected answer is always a separate, explicit action.

- The agent gets guidance for every kind of decision. Explain the impact in plain language, recommend a course with its main cost, give the alternative a fair hearing and bring proof. The canvas stays optional and free-form. A sparse card can still be answered.
- The original resolution paths from #81 stay in charge. A direction releases the waiting items with the answer. A question goes back to the worker. A merge choice grants authority for that commit. Approving applies the pending profile change and rejecting drops it.
- Discussion stays on the card. An offscreen reply gets a marker, a stopped item keeps its status, and a closed card keeps any unsent draft. The next action follows arrivals and withdrawals.
- The inbox draws detail near the viewport and batches updates. Press **J** or **K** to move, **E** for proof, **R** to ask, a number to choose and **Enter** on the selected option to submit. The motion respects reduced motion.

[Review just the changes since the previous head of #81](https://github.com/devGunnin/aeon/compare/00cc2359f98d1920c06fdf904a899393bb7f32a4...b5e602127f513509a4cd80395c610cee293f634e)

![direction after, 1440 light](after/direction-1440-light.png)

## Motion

| Arrival | Resolution |
| --- | --- |
| ![A direction arrives in light mode](motion/arrival-light.webp) | ![A direction resolves in light mode](motion/resolution-light.webp) |
| ![A direction arrives in dark mode](motion/arrival-dark.webp) | ![A direction resolves in dark mode](motion/resolution-dark.webp) |

These are Chromium screencasts at 1440 × 960 with motion enabled. The first puts a direction into an empty inbox. The second starts after choosing option 2 and submits with Enter against a recorded response. The animated WebPs use capture timestamps and hold the last frame for 1.7 seconds. Like any screen capture, they can omit frames.

## Verification

| Check | Previous #81 · `00cc235` | This revision · `b5e6021` |
| --- | --- | --- |
| `cargo fmt --check` | Passed | Passed |
| `cargo clippy --all-targets -- -D warnings` | Passed | Passed |
| `cargo test` | 395 passed, 9 ignored | 395 passed, 9 ignored |
| `AEON_TEST_TAU="$(command -v tau)" cargo test -- --ignored` | All 9 passed | All 9 passed |
| `node --test tests/web-ui.test.mjs` | Both viewports passed | Both viewports passed with new regressions covered |

The browser suite ran at 390 × 844 and 1440 × 960. Tests used isolated state, a separately verified Tau listener and test doubles. The demo used scripted agents. No live operator bus or additional service was needed.

- Checked a failed producer, cancellation during drafting, a stale answer refusal and retry, a new revision, and a question arriving while an outcome is open. The routing tests cover worker delivery, releasing blocked work, profile suggestions and commit-specific merge authority.
- Exercised updates while reading, playing a recording and viewing an asset. Checked scroll, playback time and node identity, a live change to reduced motion, a resize from phone to desktop and access to row 500. Rewrote and then deleted a demo shelf file. The original page stayed up until Refresh and the removal produced a visible message.
- Inline HTML still uses the shelf origin and empty iframe sandbox. Previews are inert and skipped by keyboard navigation. Checked the response policy, including `connect-src 'none'` and `form-action 'none'`, a preview with a form control and SVG, and literal markup in labels, Markdown, captions and quoted JSON. Interactive pages still require opening the shelf. No sandbox permissions were widened.

### Frame gaps

Largest interval in milliseconds between consecutive `requestAnimationFrame` callbacks in each of three runs, measured with `performance.now()`. A shorter interval means a shorter pause.

| Scenario | Before, runs 1 / 2 / 3 | After, runs 1 / 2 / 3 |
| --- | --- | --- |
| Idle | 17 / 17 / 17 | 17 / 17 / 17 |
| Insert 500 cards in one task | 426 / 453 / 444 | 51 / 51 / 79 |
| Scroll down and back | 20 / 24 / 26 | 19 / 18 / 18 |
| Replay all 500 unchanged | 36 / 25 / 30 | 17 / 17 / 17 |
| Move between cards with J | 41 / 34 / 44 | 45 / 25 / 28 |
| Open 320 KiB of continuous text in an HTML preview | 25 / 25 / 21 | 25 / 25 / 30 |

The 500-card burst can still cause a visible hitch. Navigation and preview timings overlap across builds. These are local measurements under variable machine load, with no claim about a physical device.

<details><summary>How to read and reproduce the measurements</summary>

Headless Chromium 156.0.8078.79 on Linux, GPU disabled, 1440 × 960, light appearance, normal motion. Start each pass on a fresh empty page with the fonts ready. Use the five scripted decisions plus 495 copies with distinct IDs, repeated sample titles and no extra blockers. Disable live websocket traffic and serve local fixture replies.

1. Wait 30 idle frames. On the first of 60 frames call `putCard` for every card synchronously.
2. Set list scroll position each frame for 90 frames to the list height times `1 - abs(45 - i) / 45`, starting at frame zero.
3. Replay the same cards in one task and observe 25 frames. Dispatch J once per frame for the first 40 of 50 frames.
4. Add a direction with one page and wait two frames. Click its row on the first of 90 frames, then confirm the iframe loaded. The shelf file is 327,680 bytes including a small HTML header with `overflow-wrap:anywhere` and one uninterrupted run of X characters.

The timer starts on a frame immediately before each step. Results include browser scheduling, layout and drawing delays. Network and agent latency are outside this comparison.

</details>

## Matched views

Both versions render the same scripted demo data, including the revised copy, example measurements, images and timeline. The example numbers and costs in the cards are fictional. The original web bundle comes from `00cc235` and the new one from `b5e6021`. The screenshots isolate the presentation change. The earlier comparison to main remains on #81.

Each pair uses the same clock, card state, appearance and viewport. Stills use reduced motion. The two smaller viewports use touch emulation. The discussion includes an actual scripted reply plus an unsent draft. The sparse case omits the body and suggestion. The comparison opens the overlay. The selected option, discussion and result are shown at the decision end of the card.

390 × 844 · 768 × 1024 · 1440 × 960 · 2560 × 1440. All 112 pairs were decoded and checked for expected dimensions and distinct pixels.

<details><summary>Empty inbox</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![empty before, 390 light](before/empty-390-light.png) | ![empty after, 390 light](after/empty-390-light.png) |
| 390 dark | ![empty before, 390 dark](before/empty-390-dark.png) | ![empty after, 390 dark](after/empty-390-dark.png) |
| 768 light | ![empty before, 768 light](before/empty-768-light.png) | ![empty after, 768 light](after/empty-768-light.png) |
| 768 dark | ![empty before, 768 dark](before/empty-768-dark.png) | ![empty after, 768 dark](after/empty-768-dark.png) |
| 1440 light | ![empty before, 1440 light](before/empty-1440-light.png) | ![empty after, 1440 light](after/empty-1440-light.png) |
| 1440 dark | ![empty before, 1440 dark](before/empty-1440-dark.png) | ![empty after, 1440 dark](after/empty-1440-dark.png) |
| 2560 light | ![empty before, 2560 light](before/empty-2560-light.png) | ![empty after, 2560 light](after/empty-2560-light.png) |
| 2560 dark | ![empty before, 2560 dark](before/empty-2560-dark.png) | ![empty after, 2560 dark](after/empty-2560-dark.png) |

</details>

<details><summary>One decision</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![single before, 390 light](before/single-390-light.png) | ![single after, 390 light](after/single-390-light.png) |
| 390 dark | ![single before, 390 dark](before/single-390-dark.png) | ![single after, 390 dark](after/single-390-dark.png) |
| 768 light | ![single before, 768 light](before/single-768-light.png) | ![single after, 768 light](after/single-768-light.png) |
| 768 dark | ![single before, 768 dark](before/single-768-dark.png) | ![single after, 768 dark](after/single-768-dark.png) |
| 1440 light | ![single before, 1440 light](before/single-1440-light.png) | ![single after, 1440 light](after/single-1440-light.png) |
| 1440 dark | ![single before, 1440 dark](before/single-1440-dark.png) | ![single after, 1440 dark](after/single-1440-dark.png) |
| 2560 light | ![single before, 2560 light](before/single-2560-light.png) | ![single after, 2560 light](after/single-2560-light.png) |
| 2560 dark | ![single before, 2560 dark](before/single-2560-dark.png) | ![single after, 2560 dark](after/single-2560-dark.png) |

</details>

<details><summary>Four kinds in one inbox</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![mixed before, 390 light](before/mixed-390-light.png) | ![mixed after, 390 light](after/mixed-390-light.png) |
| 390 dark | ![mixed before, 390 dark](before/mixed-390-dark.png) | ![mixed after, 390 dark](after/mixed-390-dark.png) |
| 768 light | ![mixed before, 768 light](before/mixed-768-light.png) | ![mixed after, 768 light](after/mixed-768-light.png) |
| 768 dark | ![mixed before, 768 dark](before/mixed-768-dark.png) | ![mixed after, 768 dark](after/mixed-768-dark.png) |
| 1440 light | ![mixed before, 1440 light](before/mixed-1440-light.png) | ![mixed after, 1440 light](after/mixed-1440-light.png) |
| 1440 dark | ![mixed before, 1440 dark](before/mixed-1440-dark.png) | ![mixed after, 1440 dark](after/mixed-1440-dark.png) |
| 2560 light | ![mixed before, 2560 light](before/mixed-2560-light.png) | ![mixed after, 2560 light](after/mixed-2560-light.png) |
| 2560 dark | ![mixed before, 2560 dark](before/mixed-2560-dark.png) | ![mixed after, 2560 dark](after/mixed-2560-dark.png) |

</details>

<details><summary>In discussion, with an unsent draft</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![discussion before, 390 light](before/discussion-390-light.png) | ![discussion after, 390 light](after/discussion-390-light.png) |
| 390 dark | ![discussion before, 390 dark](before/discussion-390-dark.png) | ![discussion after, 390 dark](after/discussion-390-dark.png) |
| 768 light | ![discussion before, 768 light](before/discussion-768-light.png) | ![discussion after, 768 light](after/discussion-768-light.png) |
| 768 dark | ![discussion before, 768 dark](before/discussion-768-dark.png) | ![discussion after, 768 dark](after/discussion-768-dark.png) |
| 1440 light | ![discussion before, 1440 light](before/discussion-1440-light.png) | ![discussion after, 1440 light](after/discussion-1440-light.png) |
| 1440 dark | ![discussion before, 1440 dark](before/discussion-1440-dark.png) | ![discussion after, 1440 dark](after/discussion-1440-dark.png) |
| 2560 light | ![discussion before, 2560 light](before/discussion-2560-light.png) | ![discussion after, 2560 light](after/discussion-2560-light.png) |
| 2560 dark | ![discussion before, 2560 dark](before/discussion-2560-dark.png) | ![discussion after, 2560 dark](after/discussion-2560-dark.png) |

</details>

<details><summary>Tradeoffs and a selected option before committing</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![choice before, 390 light](before/choice-390-light.png) | ![choice after, 390 light](after/choice-390-light.png) |
| 390 dark | ![choice before, 390 dark](before/choice-390-dark.png) | ![choice after, 390 dark](after/choice-390-dark.png) |
| 768 light | ![choice before, 768 light](before/choice-768-light.png) | ![choice after, 768 light](after/choice-768-light.png) |
| 768 dark | ![choice before, 768 dark](before/choice-768-dark.png) | ![choice after, 768 dark](after/choice-768-dark.png) |
| 1440 light | ![choice before, 1440 light](before/choice-1440-light.png) | ![choice after, 1440 light](after/choice-1440-light.png) |
| 1440 dark | ![choice before, 1440 dark](before/choice-1440-dark.png) | ![choice after, 1440 dark](after/choice-1440-dark.png) |
| 2560 light | ![choice before, 2560 light](before/choice-2560-light.png) | ![choice after, 2560 light](after/choice-2560-light.png) |
| 2560 dark | ![choice before, 2560 dark](before/choice-2560-dark.png) | ![choice after, 2560 dark](after/choice-2560-dark.png) |

</details>

<details><summary>Answered and delivered</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![resolved before, 390 light](before/resolved-390-light.png) | ![resolved after, 390 light](after/resolved-390-light.png) |
| 390 dark | ![resolved before, 390 dark](before/resolved-390-dark.png) | ![resolved after, 390 dark](after/resolved-390-dark.png) |
| 768 light | ![resolved before, 768 light](before/resolved-768-light.png) | ![resolved after, 768 light](after/resolved-768-light.png) |
| 768 dark | ![resolved before, 768 dark](before/resolved-768-dark.png) | ![resolved after, 768 dark](after/resolved-768-dark.png) |
| 1440 light | ![resolved before, 1440 light](before/resolved-1440-light.png) | ![resolved after, 1440 light](after/resolved-1440-light.png) |
| 1440 dark | ![resolved before, 1440 dark](before/resolved-1440-dark.png) | ![resolved after, 1440 dark](after/resolved-1440-dark.png) |
| 2560 light | ![resolved before, 2560 light](before/resolved-2560-light.png) | ![resolved after, 2560 light](after/resolved-2560-light.png) |
| 2560 dark | ![resolved before, 2560 dark](before/resolved-2560-dark.png) | ![resolved after, 2560 dark](after/resolved-2560-dark.png) |

</details>

<details><summary>A hand-built timeline of two sign-out rules</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![canvas before, 390 light](before/canvas-390-light.png) | ![canvas after, 390 light](after/canvas-390-light.png) |
| 390 dark | ![canvas before, 390 dark](before/canvas-390-dark.png) | ![canvas after, 390 dark](after/canvas-390-dark.png) |
| 768 light | ![canvas before, 768 light](before/canvas-768-light.png) | ![canvas after, 768 light](after/canvas-768-light.png) |
| 768 dark | ![canvas before, 768 dark](before/canvas-768-dark.png) | ![canvas after, 768 dark](after/canvas-768-dark.png) |
| 1440 light | ![canvas before, 1440 light](before/canvas-1440-light.png) | ![canvas after, 1440 light](after/canvas-1440-light.png) |
| 1440 dark | ![canvas before, 1440 dark](before/canvas-1440-dark.png) | ![canvas after, 1440 dark](after/canvas-1440-dark.png) |
| 2560 light | ![canvas before, 2560 light](before/canvas-2560-light.png) | ![canvas after, 2560 light](after/canvas-2560-light.png) |
| 2560 dark | ![canvas before, 2560 dark](before/canvas-2560-dark.png) | ![canvas after, 2560 dark](after/canvas-2560-dark.png) |

</details>

<details><summary>Overlay of two screenshots</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![comparison before, 390 light](before/comparison-390-light.png) | ![comparison after, 390 light](after/comparison-390-light.png) |
| 390 dark | ![comparison before, 390 dark](before/comparison-390-dark.png) | ![comparison after, 390 dark](after/comparison-390-dark.png) |
| 768 light | ![comparison before, 768 light](before/comparison-768-light.png) | ![comparison after, 768 light](after/comparison-768-light.png) |
| 768 dark | ![comparison before, 768 dark](before/comparison-768-dark.png) | ![comparison after, 768 dark](after/comparison-768-dark.png) |
| 1440 light | ![comparison before, 1440 light](before/comparison-1440-light.png) | ![comparison after, 1440 light](after/comparison-1440-light.png) |
| 1440 dark | ![comparison before, 1440 dark](before/comparison-1440-dark.png) | ![comparison after, 1440 dark](after/comparison-1440-dark.png) |
| 2560 light | ![comparison before, 2560 light](before/comparison-2560-light.png) | ![comparison after, 2560 light](after/comparison-2560-light.png) |
| 2560 dark | ![comparison before, 2560 dark](before/comparison-2560-dark.png) | ![comparison after, 2560 dark](after/comparison-2560-dark.png) |

</details>

<details><summary>500 open decisions</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![long before, 390 light](before/long-390-light.png) | ![long after, 390 light](after/long-390-light.png) |
| 390 dark | ![long before, 390 dark](before/long-390-dark.png) | ![long after, 390 dark](after/long-390-dark.png) |
| 768 light | ![long before, 768 light](before/long-768-light.png) | ![long after, 768 light](after/long-768-light.png) |
| 768 dark | ![long before, 768 dark](before/long-768-dark.png) | ![long after, 768 dark](after/long-768-dark.png) |
| 1440 light | ![long before, 1440 light](before/long-1440-light.png) | ![long after, 1440 light](after/long-1440-light.png) |
| 1440 dark | ![long before, 1440 dark](before/long-1440-dark.png) | ![long after, 1440 dark](after/long-1440-dark.png) |
| 2560 light | ![long before, 2560 light](before/long-2560-light.png) | ![long after, 2560 light](after/long-2560-light.png) |
| 2560 dark | ![long before, 2560 dark](before/long-2560-dark.png) | ![long after, 2560 dark](after/long-2560-dark.png) |

</details>

<details><summary>A question without evidence or advice</summary>

| View | Before | After |
| --- | --- | --- |
| 390 light | ![sparse before, 390 light](before/sparse-390-light.png) | ![sparse after, 390 light](after/sparse-390-light.png) |
| 390 dark | ![sparse before, 390 dark](before/sparse-390-dark.png) | ![sparse after, 390 dark](after/sparse-390-dark.png) |
| 768 light | ![sparse before, 768 light](before/sparse-768-light.png) | ![sparse after, 768 light](after/sparse-768-light.png) |
| 768 dark | ![sparse before, 768 dark](before/sparse-768-dark.png) | ![sparse after, 768 dark](after/sparse-768-dark.png) |
| 1440 light | ![sparse before, 1440 light](before/sparse-1440-light.png) | ![sparse after, 1440 light](after/sparse-1440-light.png) |
| 1440 dark | ![sparse before, 1440 dark](before/sparse-1440-dark.png) | ![sparse after, 1440 dark](after/sparse-1440-dark.png) |
| 2560 light | ![sparse before, 2560 light](before/sparse-2560-light.png) | ![sparse after, 2560 light](after/sparse-2560-light.png) |
| 2560 dark | ![sparse before, 2560 dark](before/sparse-2560-dark.png) | ![sparse after, 2560 dark](after/sparse-2560-dark.png) |

</details>

<details><summary>Four kinds side by side at 390 px</summary>

| View | Direction | Merge | Worker question | Profile |
| --- | --- | --- | --- | --- |
| Before · light | ![direction before, 390 light](before/direction-390-light.png) | ![merge before, 390 light](before/merge-390-light.png) | ![question before, 390 light](before/question-390-light.png) | ![profile before, 390 light](before/profile-390-light.png) |
| After · light | ![direction after, 390 light](after/direction-390-light.png) | ![merge after, 390 light](after/merge-390-light.png) | ![question after, 390 light](after/question-390-light.png) | ![profile after, 390 light](after/profile-390-light.png) |
| Before · dark | ![direction before, 390 dark](before/direction-390-dark.png) | ![merge before, 390 dark](before/merge-390-dark.png) | ![question before, 390 dark](before/question-390-dark.png) | ![profile before, 390 dark](before/profile-390-dark.png) |
| After · dark | ![direction after, 390 dark](after/direction-390-dark.png) | ![merge after, 390 dark](after/merge-390-dark.png) | ![question after, 390 dark](after/question-390-dark.png) | ![profile after, 390 dark](after/profile-390-dark.png) |

</details>

<details><summary>Four kinds side by side at 768 px</summary>

| View | Direction | Merge | Worker question | Profile |
| --- | --- | --- | --- | --- |
| Before · light | ![direction before, 768 light](before/direction-768-light.png) | ![merge before, 768 light](before/merge-768-light.png) | ![question before, 768 light](before/question-768-light.png) | ![profile before, 768 light](before/profile-768-light.png) |
| After · light | ![direction after, 768 light](after/direction-768-light.png) | ![merge after, 768 light](after/merge-768-light.png) | ![question after, 768 light](after/question-768-light.png) | ![profile after, 768 light](after/profile-768-light.png) |
| Before · dark | ![direction before, 768 dark](before/direction-768-dark.png) | ![merge before, 768 dark](before/merge-768-dark.png) | ![question before, 768 dark](before/question-768-dark.png) | ![profile before, 768 dark](before/profile-768-dark.png) |
| After · dark | ![direction after, 768 dark](after/direction-768-dark.png) | ![merge after, 768 dark](after/merge-768-dark.png) | ![question after, 768 dark](after/question-768-dark.png) | ![profile after, 768 dark](after/profile-768-dark.png) |

</details>

<details><summary>Four kinds side by side at 1440 px</summary>

| View | Direction | Merge | Worker question | Profile |
| --- | --- | --- | --- | --- |
| Before · light | ![direction before, 1440 light](before/direction-1440-light.png) | ![merge before, 1440 light](before/merge-1440-light.png) | ![question before, 1440 light](before/question-1440-light.png) | ![profile before, 1440 light](before/profile-1440-light.png) |
| After · light | ![direction after, 1440 light](after/direction-1440-light.png) | ![merge after, 1440 light](after/merge-1440-light.png) | ![question after, 1440 light](after/question-1440-light.png) | ![profile after, 1440 light](after/profile-1440-light.png) |
| Before · dark | ![direction before, 1440 dark](before/direction-1440-dark.png) | ![merge before, 1440 dark](before/merge-1440-dark.png) | ![question before, 1440 dark](before/question-1440-dark.png) | ![profile before, 1440 dark](before/profile-1440-dark.png) |
| After · dark | ![direction after, 1440 dark](after/direction-1440-dark.png) | ![merge after, 1440 dark](after/merge-1440-dark.png) | ![question after, 1440 dark](after/question-1440-dark.png) | ![profile after, 1440 dark](after/profile-1440-dark.png) |

</details>

<details><summary>Four kinds side by side at 2560 px</summary>

| View | Direction | Merge | Worker question | Profile |
| --- | --- | --- | --- | --- |
| Before · light | ![direction before, 2560 light](before/direction-2560-light.png) | ![merge before, 2560 light](before/merge-2560-light.png) | ![question before, 2560 light](before/question-2560-light.png) | ![profile before, 2560 light](before/profile-2560-light.png) |
| After · light | ![direction after, 2560 light](after/direction-2560-light.png) | ![merge after, 2560 light](after/merge-2560-light.png) | ![question after, 2560 light](after/question-2560-light.png) | ![profile after, 2560 light](after/profile-2560-light.png) |
| Before · dark | ![direction before, 2560 dark](before/direction-2560-dark.png) | ![merge before, 2560 dark](before/merge-2560-dark.png) | ![question before, 2560 dark](before/question-2560-dark.png) | ![profile before, 2560 dark](before/profile-2560-dark.png) |
| After · dark | ![direction after, 2560 dark](after/direction-2560-dark.png) | ![merge after, 2560 dark](after/merge-2560-dark.png) | ![question after, 2560 dark](after/question-2560-dark.png) | ![profile after, 2560 dark](after/profile-2560-dark.png) |

</details>
