# Evidence for the re-review of PR #83 (round 2)

Reviewed: head `c94033d` (branch `aeon/5-chat-image-fixes`). "r1" = `8042459`, the commit the first review
covered; "head" = `c94033d`. Both built from source (debug), each in its own `scripts/demo.sh` demo on
its own port, with the fake bus the demo starts itself (`tests/fake/bus.py`). Before every run the daemon's
`/proc/PID/environ` was checked for `TAU_*` variables: 0 in each (`scripts/fresh.sh` prints it; the line
is in `logs/text-load.log`). Driven in headless Chromium 156 over CDP by `scripts/cdp.mjs` and
`scripts/page-lib.js`. Nothing is taken from the author's captures.

| File | What it shows |
| --- | --- |
| `logs/reason-r1.log`, `reason-head.log` | Finding 2. Damaged image between two 12 MP photos, Send, wait until the field text is back and the button is enabled (hold ended), attach another image 20 / 150 / 600 / 1500 ms later. Timestamps are `performance.now()` since Send. r1: reason hidden 1 to 13 ms after the attach, 4 of 4. head: reason still there 600 ms later, 4 of 4. |
| `scripts/paste.mjs`, `screens/paste-r1.png`, `paste-head.png` | Finding 1. A real Ctrl+V (clipboard written with `navigator.clipboard.write`, key sent with `Input.dispatchKeyEvent` + `commands:["paste"]`) with the viewer open. r1: 1 tile attached behind it; head: 0; after closing the viewer the same paste attaches. Output in this README's table below. |
| `logs/bounds-r1.log`, `bounds-head.log` | Finding 3. Text bytes beside a 29-byte image on `/api/chat/images`, and on `/api/chat`. |
| `logs/text-load.log` | Finding 3. Main-thread long tasks (`PerformanceObserver`, registered with `Page.addScriptToEvaluateOnNewDocument`) while the chat opens. One fresh daemon per case. r1 with 40,000,000 bytes: 6.8 to 7.5 s in total (4.9 to 5.1 s in an earlier set of 3 loads on a quieter machine); head with the 2,000,000 bytes it still takes: 0.16 to 0.18 s. |
| `logs/ninth-r1.log`, `ninth-head.log` | A ninth image while eight are on their way, with the eight then succeeding and failing. |
| `logs/vanish-*.log` (see `one-at-a-time` for the browser cases) | A real file chosen through the picker (`DOM.setFileInputFiles`), then deleted / appended / truncated / rewritten / touched on disk, then Send. Run with `MODES=...`. |
| `logs/pngonly-r1.log`, `pngonly-head.log` | A browser that writes only PNG: `shrink.js` is rewritten in flight (CDP `Fetch`) so `convertToBlob` ignores the WebP request. |
| `logs/names-r1.log`, `names-head.log` | 400,000-character names (refusal height, long tasks, field in viewport) and hostile names (`<img onerror>`, `<svg onload>`, `<script>`, RTL override) in refusal, tray and transcript. |
| `logs/ux-*.log`, `screens/held-late-*`, `screens/longname-*` | Text over the limit from the composer; the held state after a later attach, light 1440 and dark 390. |
| `logs/motion-head.log` | `document.getAnimations()` sampled every frame through attach, hold, attach, dismiss, remove. |
| `logs/mutations-web.log`, `mutations-rust.log`, `scripts/mutate*.sh` | One fix broken at a time; which test fails. |
| `logs/one-at-a-time.log`, `scripts/one.sh` | The six changed browser cases run one at a time, `web/` of r1 vs head. |
| `logs/cargo-head.log` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` filtered to result lines on head. |

Scratch builds and daemons were removed after the run.
