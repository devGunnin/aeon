# Agora · conversation and live work

Run `lavish-axi design/redesign/index.html` and switch to Explore, or open [index.html](index.html) directly. No build, network or daemon needed. Reload to reset edits and appearance.

The operator gives one orchestrator a goal and lets agents work independently. Chat opens first. Live work explains progress without interrupting the conversation. Threads, logs and intervention controls stay one click away.

## Try it

- Reply **yes** to retry #2. Ask how work is going for a streamed update. Type `/` for commands. Arrows select, Tab completes and Escape closes.
- Choose **Queue → Play update**. Watch #3 ship and #5 start. Compare board and list, open #3 for the diff or cancel a worker.
- Expand Messages in Agents. Try Calm. Edit the web profile, then approve the suggestion to exercise conflict recovery.
- Additional states include [empty](index.html?scenario=empty), [quiet](index.html?scenario=quiet#/agents) and [offline](index.html?scenario=offline).

## Decisions and tokens

- Fine rules align jobs across lanes. Below 961 px a grouped list preserves their order and live work becomes a strip. At 760 px navigation moves under the thumb.
- Light / dark pairs are paper `#fff / #181918`, rail `#f6f6f4 / #121312`, ink `#1c1d1b / #f3f3ef` and rules `#e7e7e4 / #30312f`. Orange marks activity and focus (`#e95112 / #ff7338`, text `#b93e06 / #ff8951`). Icons and reasons distinguish failures from activity.
- Inter carries dialogue, controls and headings (15, 13 and 17–34 px). IBM Plex Mono separates IDs, timestamps and code (11–13 px). [Embedded WOFF2](fonts/type.css) keeps both available inside Lavish. OFL licenses are adjacent.
- A 4 px grid uses 8, 12, 16, 24, 32 and 48 px steps. Dialogue caps at 744 px for readability.
- `cubic-bezier(.2,.75,.2,1)` guides view entry (240 ms), navigation (260 ms) and jobs moving from their previous positions (420 ms). Hover and focus take 150 ms. Phrases fade in over 140 ms. Activity marks ease in and out over 1.5 s for tools and 3 s for thinking. Calm and reduced motion both stop animation. Calm also condenses agent details.

## Implementation map

Adapted from [Agora’s demo](../../scripts/demo.sh). Replies, delivery, PR links and usage are local simulations. Replace `sample.js` and the review-only Play button with the existing snapshots and WebSocket events in `web/api.js` and `web/state.js`. No [API](../../docs/api.md) or Rust changes needed.

| Surface | Current files under `web/` |
| --- | --- |
| Navigation, theme, Calm | `index.html`, `app.js`, `base.css`, `theme.js`, `dom.js`, `favicon.svg` |
| Chat, composer, slash commands | `chat.js`, `composer.js`, `commands.js`, `markdown.js`, `chat.css` |
| Live work, mobile strip, Agents | `agents.js`, `agents.css` |
| Queue, item facts, brief, log and diff | `queue.js`, `item.js`, `board.css` |
| Memory and Directives | `notes.js`, `board.css` |
| Scoped editor, updates and suggestions | `profile.js`, `profile.css` |

[Before](screenshots/before/) and [after](screenshots/) use matching fixtures at 1440 × 960 and 390 × 844. Chrome loaded unmodified `web/` from a throwaway Agora home with browser-supplied HTTP and WebSocket samples.
