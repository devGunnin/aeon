# Choosing the orchestrator's engine, model and effort

Same fixture, size and theme in the same headless Chromium. This machine has `claude-code` and
`codex` signed in and `agy` not installed, so all three engine states are real.
*Before* is `web/` at `2f78967`: a read-only model label, no control. *After* adds the control
to the Chat header; on a phone it stays in the header, since the title is hidden there.

## Closed, before and after

| Width | Before (light) | After (light) | Before (dark) | After (dark) |
| --- | --- | --- | --- | --- |
| 390 | ![](before/chat-390-light.webp) | ![](after/closed-390-light.webp) | ![](before/chat-390-dark.webp) | ![](after/closed-390-dark.webp) |
| 768 | ![](before/chat-768-light.webp) | ![](after/closed-768-light.webp) | ![](before/chat-768-dark.webp) | ![](after/closed-768-dark.webp) |
| 1440 | ![](before/chat-1440-light.webp) | ![](after/closed-1440-light.webp) | ![](before/chat-1440-dark.webp) | ![](after/closed-1440-dark.webp) |
| 2560 | ![](before/chat-2560-light.webp) | ![](after/closed-2560-light.webp) | ![](before/chat-2560-dark.webp) | ![](after/closed-2560-dark.webp) |

## Open, claude-code selected and ready

| Width | Light | Dark |
| --- | --- | --- |
| 390 | ![](after/open-390-light.webp) | ![](after/open-390-dark.webp) |
| 768 | ![](after/open-768-light.webp) | ![](after/open-768-dark.webp) |
| 1440 | ![](after/open-1440-light.webp) | ![](after/open-1440-dark.webp) |
| 2560 | ![](after/open-2560-light.webp) | ![](after/open-2560-dark.webp) |

## Other engine states

Each is a click on the engine row. Switching engine also picks that engine's first listed model,
or the one last used on it.

| State | 390 light | 1440 light | 390 dark | 1440 dark |
| --- | --- | --- | --- | --- |
| `codex`: signed in, a different engine | ![](after/codex-390-light.webp) | ![](after/codex-1440-light.webp) | ![](after/codex-390-dark.webp) | ![](after/codex-1440-dark.webp) |
| `agy`: not installed, with the reason and a warning | ![](after/agy-390-light.webp) | ![](after/agy-1440-light.webp) | ![](after/agy-390-dark.webp) | ![](after/agy-1440-dark.webp) |
| `claude-fable-5-2`, typed: in no listing, accepted and marked Custom | ![](after/typed-390-light.webp) | ![](after/typed-1440-light.webp) | ![](after/typed-390-dark.webp) | ![](after/typed-1440-dark.webp) |

## Keyboard

At 1440 in light: focus the trigger, then `Enter` opens the panel and `ArrowDown` moves to `codex`
(first image); `Enter` selects it, and `ArrowRight` twice moves within the effort row (second
image); `Escape` closes and returns focus to the trigger. The setting read back from
`GET /api/settings` was `codex` / `gpt-6.3-astra` / `high`.

| Focus on `codex` | After selecting and moving on |
| --- | --- |
| ![](after/kbd1-1440-light.webp) | ![](after/kbd2-1440-light.webp) |

## A change reaches the next turn

Against the fixture daemon, with a fake `tau` that records what each orchestrator turn was
started with (`resumed=yes` means the session was continued):

```
turn one                                          claude-code opus high resumed=
set orchestrator_model=claude-fable-5-2, turn two claude-code claude-fable-5-2 high resumed=yes
set engine=codex model=gpt-6.3-astra, turn three  codex gpt-6.3-astra high resumed=
```

`tests/orchestrator_settings.rs` asserts the same, and that a turn in flight finishes on the
choices it began with.
