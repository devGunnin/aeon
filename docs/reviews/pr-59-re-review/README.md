# Second review of PR #59: adaptive web UI, dependency tree, scroll memory, calmer agents

Reviewed `9a9c51c`, the commit that answers the [first review](https://github.com/devGunnin/aeon/pull/60),
against `main` at `c193ddb` (the branch point) and the first version, `2f78967`.

**Recommendation: not mergeable yet. One blocker: chat can throw a reader to the end of a running
reply.** The fix is one line. [`chat-jump.patch`](chat-jump.patch) holds it with a regression test.
With that applied I would merge. All twelve answers to the first review hold, except that the
"53 ms against 56" figure is parity, not a speed-up.

## Outstanding, most severe first

### Blocker

**1. Chat jumps to the end while you read a running reply (regression from `main`).**

1. Scroll up 300px while a reply is being written, and let 20 more parts arrive.
2. Scroll down 400px to read on. You are still well above the newest text.
3. The next part arrives, and chat jumps to the end.

| | `main` | #59 | #59 with the patch |
| --- | --- | --- | --- |
| 1440px | stays | jumps 925px, paragraph 0 to 18 | stays |
| 390px | stays | jumps 1784px, paragraph 4 to 24 | stays |

"New messages" also disappears as soon as you pass the old end. It happens again after returning to
Chat from another page, and a queue notice triggers it as well as a reply.

The cause is `web/chat.js:177`. `newestTop` is where the end was when chat last followed. Scrolling
down past that stale point counts as being at the newest message. It should only count while chat is
still following:

```js
following = (following && scroll.scrollTop >= newestTop) ||
```

The bug was already in `2f78967`, and the first review missed it. The new test fails on `9a9c51c` in
3 of 3 runs and passes with the fix in 3 of 3, at both sizes. With the fix, returning to a place,
following a burst of parts and following through a resize still work.

![Before and after one more part arrives, with no input from the reader](chat-jump-1440.webp)

### Before merging the stacked pull requests

**2. #62, #67 and #74 are still built on `2f78967`.** They have this bug and everything the first
review found. Each needs `9a9c51c` plus this fix before it is judged or merged.

### Can follow later

**3. A wide fan-out leaves most of a large screen empty.** With 20 items waiting on one, the tree
uses 942 of 2312px at a 2560px window and is 1621px tall, so it scrolls beside empty space. It is
readable, and mixed queues fill the width.

![Twenty items waiting on one, at 2560px](fan-out-2560.webp)

**4. Rows still move under you while you stay on the queue.** Leaving and coming back now keeps the
item being read. Staying there while urgent items arrive above it does not.

## The author's twelve answers

| # | Answer | Result |
| --- | --- | --- |
| 1 | Chat returns to the same paragraph | **Holds**, within 1px, when the reply grew or dropped old parts. A finished reply returns to the same distance down, or to its end if it is shorter. |
| 2 | "unblocks #N" and both ends highlighted | **Holds** at 1440 and 390px. |
| 3 | 108px between chains, 36px within | **Holds** at 2560 and 3440px. |
| 4 | Panels kept at 1081 to 1095px | **Holds.** Live work and Board are there from 948px up. |
| 5 | 197px title at depth 30 on a phone | **Holds**, exactly 197px. At 320px it is 147px. |
| 6 | Queue returns to the item being read | **Holds** in List, Board and Tree. |
| 7 | Highlight survives updates | **Holds.** Related nodes stay at full opacity (0.34 before). |
| 8 | Log keeps its place behind Diff | **Holds**, within 1px after 20 switches. |
| 9 | Performance | **Holds as parity.** See below. |
| 10 | Slow views keep their place | **Holds** with a 7 s delay on memory, directives, usage and profile. |
| 11 | Agent-open height animation left alone | **Right call.** Opening an agent with 20 workers costs 4.5 ms of layout in total, and no frame took over 20 ms. |
| 12 | Agents mostly empty on very wide screens | **Acceptable, not a blocker.** Four workers fill four lanes across the whole width. The space is below them, because there is nothing more to say. |

![Agents at 2560px](agents-2560.webp)

### Performance

All main-thread time per update in ms, median of 7 runs. Builds were interleaved, but the machine
had other work on it, so small differences mean little.

| Case | Method | `main` | `2f78967` | `9a9c51c` |
| --- | --- | --- | --- | --- |
| Board, item update, 200 items | author's (browser counters) | 59.9 | 79.8 | 59.2 |
| List, item update, 200 items | author's | 61.8 | 79.4 | 60.3 |
| Board, item update, 200 items | mine (trace events) | 119.3 | 161.6 | 128.2 |
| List, item update, 200 items | mine | 123.8 | 156.7 | 130.7 |
| Board, item update, normal queue | mine | 54.1 | 60.3 | 47.2 |
| Chat, reply part | mine | 22.3 | 26.7 | 18.1 |

Style work was no higher than `main` on any view I measured, by either method; layout was up to 0.9 ms
higher in some cases, within the totals above. At 200 items the
`main` and #59 ranges overlap in both methods. The slowdown in the first version was real and is gone.

## The four goals

| Goal | Verdict |
| --- | --- |
| Adaptive width | **Met**, apart from item 3. No sideways overflow at 12 widths from 320 to 3440px in both themes, nor with very long unbroken titles. |
| Dependency tree | **Met.** Clear with 30+ items and on a phone. Even 60 levels deep, a title has 195px at 390px. |
| Scroll memory | **Met for returning to a view.** Item 1 is about staying in one. |
| Calmer live work and agents | **Met.** |

Light and dark both look deliberate, and motion is restrained. With `prefers-reduced-motion`, no
animation runs on any of the 8 views I checked (164 without it). `design/` is untouched, and no
framework or build step was added. The branch merges cleanly into `main` at `ee9cae1`.

I re-shot five of the author's surfaces: the tree at 2560 and 390px, separate chains, a deep stack
and tied items. The data differs, but they show the same thing. I found no disagreement.

## Tests

| What | Where | Result |
| --- | --- | --- |
| Browser tests, `9a9c51c` | | 5 of 5 runs pass, 42 cases at each size |
| Browser tests, with the patch | | 3 of 3 runs pass, 43 cases at each size |
| `cargo test`, `9a9c51c` | in RAM | 3 of 3 runs pass: 279 passed, 0 failed, 9 ignored |
| `cargo test`, `9a9c51c` | on disk | 5 of 6 runs pass; one run had 4 failures |
| `cargo test`, `main` (`c193ddb`) | on disk | 4 of 6 runs pass; two runs had 1 failure each |

The on-disk failures hit different tests each time. Five of the six are a daemon or worker missing a
deadline on a busy machine. The sixth, `follow_up_usage_sums_run_totals_once_and_limits_each_run` on
`main`, is a bare assertion that I did not trace. #59 changes no Rust, so I do not hold these against
it, but the suite is flaky on disk and deserves its own item.

The real daemon, run with `scripts/demo.sh`, gave no page errors, failed requests or overflow at 1440
and 390px. I left Usage out there because it reads the operator's own subscription.

## Limits

Headless Chromium only, with emulated phone sizes. Most checks used a mocked API. I did not test an
item that changes section while you are away from the queue.
