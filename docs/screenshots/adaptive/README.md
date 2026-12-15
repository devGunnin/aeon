# The web app at any width, before and after

Every pair shows the same data, size and theme in the same headless Chromium: 47 items, 5 agents
with 8 subagents, 14 notes, 6 directives and 2 profile suggestions, with the clock frozen.
*Before* is `web/` at `c193ddb`, except under "Fixed after review".

## Coming back to a view

Each view was scrolled to 60% of its height, left for another view and opened again. A pair of
numbers is the scroll position on leaving and after returning.

| View | Before | After |
| --- | --- | --- |
| agents at 1440 | 621 → 0 | fits, no scrolling |
| queue at 1440 | 2750 → 0 | 2745 → 2745 |
| item/14 at 1440 | fits, no scrolling | fits, no scrolling |
| memory at 1440 | 570 → 0 | 123 → 123 |
| directives at 1440 | 77 → 0 | fits, no scrolling |
| profile at 1440 | 278 → 0 | 93 → 93 |
| usage at 1440 | 274 → 0 | 108 → 108 |
| chat left at the newest message at 1440 | 0px from it | 0px from it |
| chat left scrolled up at 1440 | 420px → 0px from the newest | 420px → 420px from the newest |
| agents at 390 | 1142 → 0 | 200 → 200 |
| queue at 390 | 2646 → 0 | 2684 → 2684 |
| item/14 at 390 | 257 → 0 | 365 → 365 |
| memory at 390 | 871 → 0 | 860 → 860 |
| directives at 390 | 233 → 0 | 221 → 221 |
| profile at 390 | 417 → 0 | 422 → 422 |
| usage at 390 | 713 → 0 | 686 → 686 |
| chat left at the newest message at 390 | 0px from it | 0px from it |
| chat left scrolled up at 390 | 420px → 0px from the newest | 420px → 420px from the newest |

These cases need more than the same scroll position. Each shows what was at the top of the view
on leaving and after returning, at 1440px.

| Left while reading | Before | After |
| --- | --- | --- |
| A reply being written | Paragraph 33 → 49 | Paragraph 14 → 14 |
| The same, and it grew by 3 paragraphs meanwhile | Paragraph 33 → 52 | Paragraph 14 → 14 |
| A reply of more than 50 parts, of which the daemon keeps the latest 50; 10 more arrived | Paragraph 37 → 54 | Paragraph 19 → 19 |
| A reply that was finished meanwhile | Paragraph 26 → 53 | Paragraph 2 → 1, the same distance down |
| The queue, with 6 urgent items added meanwhile | #40 → #14 | #40 → #40 |
| An item's log, left from its diff | Row 6 → 11 | Row 6 → 6 |
| Memory, when the daemon takes 6.5 s to answer | 300px → 0 | 300px → 300px |

## Fixed after review

*Before* is the reviewed version of this change, `web/` at `2f78967`. The first two use a small
queue with more than one dependency per item, the stack one of 30 items that each build on the last.

### #25 also waits for #15, 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![ties, 1440px light, before](review/before/ties-1440-light.webp) | ![ties, 1440px light, after](review/after/ties-1440-light.webp) |
| Dark | ![ties, 1440px dark, before](review/before/ties-1440-dark.webp) | ![ties, 1440px dark, after](review/after/ties-1440-dark.webp) |

### Chains that share a row, 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![chains, 2560px light, before](review/before/chains-2560-light.webp) | ![chains, 2560px light, after](review/after/chains-2560-light.webp) |
| Dark | ![chains, 2560px dark, before](review/before/chains-2560-dark.webp) | ![chains, 2560px dark, after](review/after/chains-2560-dark.webp) |

### Chat beside the wide rail, 1085px

| | Before | After |
| --- | --- | --- |
| Light | ![narrow-chat, 1085px light, before](review/before/narrow-chat-1085-light.webp) | ![narrow-chat, 1085px light, after](review/after/narrow-chat-1085-light.webp) |
| Dark | ![narrow-chat, 1085px dark, before](review/before/narrow-chat-1085-dark.webp) | ![narrow-chat, 1085px dark, after](review/after/narrow-chat-1085-dark.webp) |

### Queue beside the wide rail, board picked, 1085px

| | Before | After |
| --- | --- | --- |
| Light | ![narrow-queue, 1085px light, before](review/before/narrow-queue-1085-light.webp) | ![narrow-queue, 1085px light, after](review/after/narrow-queue-1085-light.webp) |
| Dark | ![narrow-queue, 1085px dark, before](review/before/narrow-queue-1085-dark.webp) | ![narrow-queue, 1085px dark, after](review/after/narrow-queue-1085-dark.webp) |

### The end of a 30-item stack, 390px

| | Before | After |
| --- | --- | --- |
| Light | ![deep, 390px light, before](review/before/deep-390-light.webp) | ![deep, 390px light, after](review/after/deep-390-light.webp) |
| Dark | ![deep, 390px dark, before](review/before/deep-390-dark.webp) | ![deep, 390px dark, after](review/after/deep-390-dark.webp) |

### Nested subagents, 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![nested, 1440px light, before](review/before/nested-1440-light.webp) | ![nested, 1440px light, after](review/after/nested-1440-light.webp) |
| Dark | ![nested, 1440px dark, before](review/before/nested-1440-dark.webp) | ![nested, 1440px dark, after](review/after/nested-1440-dark.webp) |

### Chat on an ultrawide screen, 5120px

| | Before | After |
| --- | --- | --- |
| Light | ![ultrawide-chat, 5120px light, before](review/before/ultrawide-chat-5120-light.webp) | ![ultrawide-chat, 5120px light, after](review/after/ultrawide-chat-5120-light.webp) |
| Dark | ![ultrawide-chat, 5120px dark, before](review/before/ultrawide-chat-5120-dark.webp) | ![ultrawide-chat, 5120px dark, after](review/after/ultrawide-chat-5120-dark.webp) |

## Chat and live work

### Chat and live work at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![chat, 390px light, before](before/chat-390-light.webp) | ![chat, 390px light, after](after/chat-390-light.webp) |
| Dark | ![chat, 390px dark, before](before/chat-390-dark.webp) | ![chat, 390px dark, after](after/chat-390-dark.webp) |

### Chat and live work at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![chat, 768px light, before](before/chat-768-light.webp) | ![chat, 768px light, after](after/chat-768-light.webp) |
| Dark | ![chat, 768px dark, before](before/chat-768-dark.webp) | ![chat, 768px dark, after](after/chat-768-dark.webp) |

### Chat and live work at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![chat, 1440px light, before](before/chat-1440-light.webp) | ![chat, 1440px light, after](after/chat-1440-light.webp) |
| Dark | ![chat, 1440px dark, before](before/chat-1440-dark.webp) | ![chat, 1440px dark, after](after/chat-1440-dark.webp) |

### Chat and live work at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![chat, 2560px light, before](before/chat-2560-light.webp) | ![chat, 2560px light, after](after/chat-2560-light.webp) |
| Dark | ![chat, 2560px dark, before](before/chat-2560-dark.webp) | ![chat, 2560px dark, after](after/chat-2560-dark.webp) |

## Agents

### Agents at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![agents, 390px light, before](before/agents-390-light.webp) | ![agents, 390px light, after](after/agents-390-light.webp) |
| Dark | ![agents, 390px dark, before](before/agents-390-dark.webp) | ![agents, 390px dark, after](after/agents-390-dark.webp) |

### Agents at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![agents, 768px light, before](before/agents-768-light.webp) | ![agents, 768px light, after](after/agents-768-light.webp) |
| Dark | ![agents, 768px dark, before](before/agents-768-dark.webp) | ![agents, 768px dark, after](after/agents-768-dark.webp) |

### Agents at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![agents, 1440px light, before](before/agents-1440-light.webp) | ![agents, 1440px light, after](after/agents-1440-light.webp) |
| Dark | ![agents, 1440px dark, before](before/agents-1440-dark.webp) | ![agents, 1440px dark, after](after/agents-1440-dark.webp) |

### Agents at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![agents, 2560px light, before](before/agents-2560-light.webp) | ![agents, 2560px light, after](after/agents-2560-light.webp) |
| Dark | ![agents, 2560px dark, before](before/agents-2560-dark.webp) | ![agents, 2560px dark, after](after/agents-2560-dark.webp) |

## One agent opened

### One agent opened at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![agent-open, 390px light, before](before/agent-open-390-light.webp) | ![agent-open, 390px light, after](after/agent-open-390-light.webp) |
| Dark | ![agent-open, 390px dark, before](before/agent-open-390-dark.webp) | ![agent-open, 390px dark, after](after/agent-open-390-dark.webp) |

### One agent opened at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![agent-open, 768px light, before](before/agent-open-768-light.webp) | ![agent-open, 768px light, after](after/agent-open-768-light.webp) |
| Dark | ![agent-open, 768px dark, before](before/agent-open-768-dark.webp) | ![agent-open, 768px dark, after](after/agent-open-768-dark.webp) |

### One agent opened at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![agent-open, 1440px light, before](before/agent-open-1440-light.webp) | ![agent-open, 1440px light, after](after/agent-open-1440-light.webp) |
| Dark | ![agent-open, 1440px dark, before](before/agent-open-1440-dark.webp) | ![agent-open, 1440px dark, after](after/agent-open-1440-dark.webp) |

### One agent opened at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![agent-open, 2560px light, before](before/agent-open-2560-light.webp) | ![agent-open, 2560px light, after](after/agent-open-2560-light.webp) |
| Dark | ![agent-open, 2560px dark, before](before/agent-open-2560-dark.webp) | ![agent-open, 2560px dark, after](after/agent-open-2560-dark.webp) |

## Queue, board

At 390 and 768px the board gives way to the list, before and after.

### Queue, board at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![board, 1440px light, before](before/board-1440-light.webp) | ![board, 1440px light, after](after/board-1440-light.webp) |
| Dark | ![board, 1440px dark, before](before/board-1440-dark.webp) | ![board, 1440px dark, after](after/board-1440-dark.webp) |

### Queue, board at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![board, 2560px light, before](before/board-2560-light.webp) | ![board, 2560px light, after](after/board-2560-light.webp) |
| Dark | ![board, 2560px dark, before](before/board-2560-dark.webp) | ![board, 2560px dark, after](after/board-2560-dark.webp) |

## Queue, list

### Queue, list at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![list, 390px light, before](before/list-390-light.webp) | ![list, 390px light, after](after/list-390-light.webp) |
| Dark | ![list, 390px dark, before](before/list-390-dark.webp) | ![list, 390px dark, after](after/list-390-dark.webp) |

### Queue, list at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![list, 768px light, before](before/list-768-light.webp) | ![list, 768px light, after](after/list-768-light.webp) |
| Dark | ![list, 768px dark, before](before/list-768-dark.webp) | ![list, 768px dark, after](after/list-768-dark.webp) |

### Queue, list at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![list, 1440px light, before](before/list-1440-light.webp) | ![list, 1440px light, after](after/list-1440-light.webp) |
| Dark | ![list, 1440px dark, before](before/list-1440-dark.webp) | ![list, 1440px dark, after](after/list-1440-dark.webp) |

### Queue, list at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![list, 2560px light, before](before/list-2560-light.webp) | ![list, 2560px light, after](after/list-2560-light.webp) |
| Dark | ![list, 2560px dark, before](before/list-2560-dark.webp) | ![list, 2560px dark, after](after/list-2560-dark.webp) |

## Queue, tree

New. The old app did not show dependencies, so there is no before.

### Queue, tree at 390px

| | Before | After |
| --- | --- | --- |
| Light | — | ![tree, 390px light, after](after/tree-390-light.webp) |
| Dark | — | ![tree, 390px dark, after](after/tree-390-dark.webp) |

### Queue, tree at 768px

| | Before | After |
| --- | --- | --- |
| Light | — | ![tree, 768px light, after](after/tree-768-light.webp) |
| Dark | — | ![tree, 768px dark, after](after/tree-768-dark.webp) |

### Queue, tree at 1440px

| | Before | After |
| --- | --- | --- |
| Light | — | ![tree, 1440px light, after](after/tree-1440-light.webp) |
| Dark | — | ![tree, 1440px dark, after](after/tree-1440-dark.webp) |

### Queue, tree at 2560px

| | Before | After |
| --- | --- | --- |
| Light | — | ![tree, 2560px light, after](after/tree-2560-light.webp) |
| Dark | — | ![tree, 2560px dark, after](after/tree-2560-dark.webp) |

## Item

### Item at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![item, 390px light, before](before/item-390-light.webp) | ![item, 390px light, after](after/item-390-light.webp) |
| Dark | ![item, 390px dark, before](before/item-390-dark.webp) | ![item, 390px dark, after](after/item-390-dark.webp) |

### Item at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![item, 768px light, before](before/item-768-light.webp) | ![item, 768px light, after](after/item-768-light.webp) |
| Dark | ![item, 768px dark, before](before/item-768-dark.webp) | ![item, 768px dark, after](after/item-768-dark.webp) |

### Item at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![item, 1440px light, before](before/item-1440-light.webp) | ![item, 1440px light, after](after/item-1440-light.webp) |
| Dark | ![item, 1440px dark, before](before/item-1440-dark.webp) | ![item, 1440px dark, after](after/item-1440-dark.webp) |

### Item at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![item, 2560px light, before](before/item-2560-light.webp) | ![item, 2560px light, after](after/item-2560-light.webp) |
| Dark | ![item, 2560px dark, before](before/item-2560-dark.webp) | ![item, 2560px dark, after](after/item-2560-dark.webp) |

## Memory

### Memory at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![memory, 390px light, before](before/memory-390-light.webp) | ![memory, 390px light, after](after/memory-390-light.webp) |
| Dark | ![memory, 390px dark, before](before/memory-390-dark.webp) | ![memory, 390px dark, after](after/memory-390-dark.webp) |

### Memory at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![memory, 768px light, before](before/memory-768-light.webp) | ![memory, 768px light, after](after/memory-768-light.webp) |
| Dark | ![memory, 768px dark, before](before/memory-768-dark.webp) | ![memory, 768px dark, after](after/memory-768-dark.webp) |

### Memory at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![memory, 1440px light, before](before/memory-1440-light.webp) | ![memory, 1440px light, after](after/memory-1440-light.webp) |
| Dark | ![memory, 1440px dark, before](before/memory-1440-dark.webp) | ![memory, 1440px dark, after](after/memory-1440-dark.webp) |

### Memory at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![memory, 2560px light, before](before/memory-2560-light.webp) | ![memory, 2560px light, after](after/memory-2560-light.webp) |
| Dark | ![memory, 2560px dark, before](before/memory-2560-dark.webp) | ![memory, 2560px dark, after](after/memory-2560-dark.webp) |

## Directives

### Directives at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![directives, 390px light, before](before/directives-390-light.webp) | ![directives, 390px light, after](after/directives-390-light.webp) |
| Dark | ![directives, 390px dark, before](before/directives-390-dark.webp) | ![directives, 390px dark, after](after/directives-390-dark.webp) |

### Directives at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![directives, 768px light, before](before/directives-768-light.webp) | ![directives, 768px light, after](after/directives-768-light.webp) |
| Dark | ![directives, 768px dark, before](before/directives-768-dark.webp) | ![directives, 768px dark, after](after/directives-768-dark.webp) |

### Directives at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![directives, 1440px light, before](before/directives-1440-light.webp) | ![directives, 1440px light, after](after/directives-1440-light.webp) |
| Dark | ![directives, 1440px dark, before](before/directives-1440-dark.webp) | ![directives, 1440px dark, after](after/directives-1440-dark.webp) |

### Directives at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![directives, 2560px light, before](before/directives-2560-light.webp) | ![directives, 2560px light, after](after/directives-2560-light.webp) |
| Dark | ![directives, 2560px dark, before](before/directives-2560-dark.webp) | ![directives, 2560px dark, after](after/directives-2560-dark.webp) |

## Profile

### Profile at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![profile, 390px light, before](before/profile-390-light.webp) | ![profile, 390px light, after](after/profile-390-light.webp) |
| Dark | ![profile, 390px dark, before](before/profile-390-dark.webp) | ![profile, 390px dark, after](after/profile-390-dark.webp) |

### Profile at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![profile, 768px light, before](before/profile-768-light.webp) | ![profile, 768px light, after](after/profile-768-light.webp) |
| Dark | ![profile, 768px dark, before](before/profile-768-dark.webp) | ![profile, 768px dark, after](after/profile-768-dark.webp) |

### Profile at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![profile, 1440px light, before](before/profile-1440-light.webp) | ![profile, 1440px light, after](after/profile-1440-light.webp) |
| Dark | ![profile, 1440px dark, before](before/profile-1440-dark.webp) | ![profile, 1440px dark, after](after/profile-1440-dark.webp) |

### Profile at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![profile, 2560px light, before](before/profile-2560-light.webp) | ![profile, 2560px light, after](after/profile-2560-light.webp) |
| Dark | ![profile, 2560px dark, before](before/profile-2560-dark.webp) | ![profile, 2560px dark, after](after/profile-2560-dark.webp) |

## Usage

### Usage at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![usage, 390px light, before](before/usage-390-light.webp) | ![usage, 390px light, after](after/usage-390-light.webp) |
| Dark | ![usage, 390px dark, before](before/usage-390-dark.webp) | ![usage, 390px dark, after](after/usage-390-dark.webp) |

### Usage at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![usage, 768px light, before](before/usage-768-light.webp) | ![usage, 768px light, after](after/usage-768-light.webp) |
| Dark | ![usage, 768px dark, before](before/usage-768-dark.webp) | ![usage, 768px dark, after](after/usage-768-dark.webp) |

### Usage at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![usage, 1440px light, before](before/usage-1440-light.webp) | ![usage, 1440px light, after](after/usage-1440-light.webp) |
| Dark | ![usage, 1440px dark, before](before/usage-1440-dark.webp) | ![usage, 1440px dark, after](after/usage-1440-dark.webp) |

### Usage at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![usage, 2560px light, before](before/usage-2560-light.webp) | ![usage, 2560px light, after](after/usage-2560-light.webp) |
| Dark | ![usage, 2560px dark, before](before/usage-2560-dark.webp) | ![usage, 2560px dark, after](after/usage-2560-dark.webp) |

### Reading on in a reply that is still being written

Here *Before* is `web/` at `9a9c51c`. The steps: 20 paragraphs of a reply are there, scroll up 300px,
20 more arrive, scroll down 400px, one more arrives. The pictures show the view after that last one,
which came without any input from the reader.

| Width | `main` (`c193ddb`) | Before | After |
| --- | --- | --- | --- |
| 1440 | stays at paragraph 11 | paragraph 4 → 22, 597px | stays at paragraph 4 |
| 390 | stays at paragraph 12 | paragraph 12 → 32, 1088px | stays at paragraph 12 |

| | Before | After |
| --- | --- | --- |
| 1440 | ![chat-jump, 1440px light, before](review/before/chat-jump-1440-light.webp) | ![chat-jump, 1440px light, after](review/after/chat-jump-1440-light.webp) |
| 390 | ![chat-jump, 390px light, before](review/before/chat-jump-390-light.webp) | ![chat-jump, 390px light, after](review/after/chat-jump-390-light.webp) |
