# Review of PR #59: adaptive web UI, dependency tree, scroll memory, calmer agents

Reviewed head `2f78967` against `c193ddb`. I read the diff and ran both versions in headless
Chromium with a mocked API, then ran the PR against a real daemon with `scripts/demo.sh`.

**Recommendation: request changes.** Findings 1 to 4 should be fixed before merging. The rest can
follow, but 5 to 8 are cheap to fix now.

## Are the four goals met?

| Goal | Verdict |
| --- | --- |
| 1. Adaptive at every width | **Mostly.** One container-query system now sizes every surface, and nothing overflows from 320 to 5120px. But panels vanish between 1081 and 1095px (finding 4), and chat and agents are still largely empty on an ultrawide (finding 12). |
| 2. Dependencies visible | **Partly.** The tree is clear for simple chains and for 30+ items, also on a phone. It says some tied items are not tied (finding 2) and can draw two chains as one (finding 3). |
| 3. Scroll remembered | **Partly.** It works for every page and for finished chat messages. It fails inside the reply being written (finding 1). |
| 4. Agents easier to read | **Met.** One line per agent, running subagents below it, detail one click away. A clear improvement, with small visual flaws. |

## Findings, most severe first

### Fix before merging

**1. Chat loses your place inside the reply being written.**
Let a long reply stream (60 parts), scroll up 900px inside it, open Queue and come back. You land
at the bottom: 900px above it becomes 0. `readingPlace` (`web/dom.js:94`) only anchors to rows with
a `data-id`. The running reply has none, so the place is `null`, which `web/chat.js:197` also uses
to mean "at the newest message". `main` does the same, so this is a gap in goal 3, not a
regression. The PR says chat returns to the same message if you had scrolled up.

**2. The tree says "Not tied to other items" about items that are tied.**
#25 waits for #19 and #15. It is drawn under #19 with the note "also after #15", while running #15
sits under **Not tied to other items**. Pointing at #15 highlights nothing, although #25 waits for
it. `web/queue.js:132` treats any root without drawn children as alone, and the highlight only
covers `.trees`. An operator could cancel #15 believing nothing needs it.

![#15 listed as not tied, although #25 waits for it](not-tied-1440.webp)

**3. Two separate chains read as one on a wide screen.**
At 2560px, #16 → #26 and the unrelated #7 → #23 → #24 share a row. The gap between the chains is
36px, the same as the gap between linked items (`web/board.css:73` and `:105`), so only a missing
hairline separates them. The PR's own `after/tree-2560-light.webp` shows it too: #39 → #40
continues the row of #17 → #34 → #35.

![#26 and #7 look linked](joined-chains-2560.webp)

**4. Widening the window from 1080 to 1081px removes panels (regression).**
From 1081 to 1095px the Live work panel disappears from chat, and Queue loses Board and falls back
to the list. Both are there at 1024 to 1080px and again from 1096px. The side rail grows from 88 to
196px at 1081, which pushes the view below its 900px container breakpoint. `main` keeps the panel
throughout.

![Chat at 1085px without Live work](chat-1085.webp)

### Should fix

**5. Deep stacks are unreadable on a phone.**
At 390px the title has 188px at depth 12, 108px at depth 20 and 8px at depth 30, where one node is
559px tall with its letters stacked. The indent never goes below 10px a level
(`web/board.css:75`). From 768px up it is fine.

![A 30-deep stack at 390px](deep-stack-390.webp)

**6. Queue remembers pixels, not the item you were reading.**
With #40 at the top, leave, let six higher-priority items arrive, and return. The scroll position
is the same 3161px, but #34 is now at the top. Chat and the log already anchor to a row.

**7. The highlight flickers on every live update.**
Point at #19 in the tree and let any item update. All 19 nodes in the trees drop to 34% opacity,
the one under the pointer included, and the related ones take about 160ms to fade back. The update
rebuilds the nodes, so the transition starts again. With agents working this keeps happening.

**8. An item's log forgets its place if you open Diff first.**
Scroll to 2000px, leave and return: correct. Scroll to 3500px, open Diff, then leave: you return to
the old 2000px. `web/item.js:273` saves nothing while the log is hidden.

**9. Live updates cost more, and the PR's chat figure did not reproduce.**
The PR says chat's style work fell from 2.8 to 1.0ms per second. At two updates a second, three
runs each at 1440px, I measured a rise:

| Style work, ms per second | `main` | PR |
| --- | --- | --- |
| Chat, agent updates | 2.3 to 3.3 | 4.1 to 8.2 |
| Chat, item updates | 2.6 to 4.0 | 4.2 to 6.7 |
| Queue board, agent updates | 1.4 to 2.2 | 7.8 to 8.3 |
| Queue board, item updates | 12.3 to 17.0 | 24.9 to 40.3 |

My fixtures and theirs differ, so the absolute numbers do too. None of this is visible jank at 47
items: total main-thread time stays under 100ms per second. With 200 items and rapid updates, one
board update costs about 46ms, up from 31ms. Please re-measure or drop the chat claim.

### Minor

**10. A slow page loses its place.** If a view takes more than 5 seconds to load, it opens at the
top and the remembered position is gone (`RESTORE_MS`, `web/dom.js:111`). Tested with a 6s reply.

**11. Opening an agent animates `height`.** That forces layout on every frame: 18 layouts, 5.6ms in
total, per open. It is not noticeable with a few agents.

**12. Visual polish.**
- A nested subagent's connector is a loose dash that does not touch its parent (below).
- At 1440px the tree can mix left-to-right chains with full-width indented bars on one screen. It
  looks like two designs.
- On item pages the state icons beside wrapped titles spill 4 to 5px out of the column.
- At 5120px chat is still mostly empty, while the waiting list stays in one column and stops at 14
  of 30. Agents is mostly empty from 2560px with four workers.

![Nested subagent connector](nested-subagent.webp) ![Chat at 5120px](chat-5120.webp)

## Evidence in the PR

- **Present and comparable.** Every touched surface has before and after shots at 390, 768, 1440
  and 2560px in light and dark. Board has only 1440 and 2560 because it is not offered below that,
  and Tree is new, so it has no before. I opened all the 2560 dark and 390 light pairs and two
  of the tree shots: same data, size and theme.
- **Tests hold up.** Browser tests pass on both sides (2 of 2). One in-RAM `cargo test` run each
  had no failures, and CI is green. I did not check the claim that `cargo test` is flaky on disk.
- **The scroll table is accurate** for what it covers, but not a reply in progress, a queue that
  changed while you were away, or a log hidden behind Diff. Findings 1, 6 and 8 are in those gaps.
- **Overstated:** "The per-file pixel caps are gone." Chat still has caps of 1080 and 1480px, the
  live panel 460px and tree nodes 400px. Some are sensible, but they exist.
- **Not backed by images:** widths of 320, 1024, 1920 and 3440px are claimed in text only. I
  checked them and they do not overflow. The performance figures come without a method or script.

## What works

- Switching tabs quickly while pages load slowly: memory and queue both return to the exact pixel.
- Chat scrolled up among finished messages: after five new messages and a reconnect it returned to
  the same message at the same offset, with the jump button shown.
- Failed, cancelled and blocked dependencies are drawn correctly. Cycles cannot occur, because the
  daemon only accepts dependencies on items that already exist.
- Offline: a lost connection shows "Reconnecting…" and recovers. A daemon that is down at load
  gives a clear message and a Reload button. Empty views read well.
- With `prefers-reduced-motion`, nothing animates. Light and dark both look deliberate.
- The real daemon with eight items: no page errors or failed requests on any page.
- Only `web/`, its tests, the README and screenshots change. There are no Rust, API or
  `design/redesign/` changes.

## Limits of this review

Chromium only, with emulated phone sizes rather than a real device. Finding 9 is the only
performance result I repeated; the 200-item figures and finding 11 are single runs.
