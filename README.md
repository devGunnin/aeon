# Evidence for the review of PR #83 (reviewed at `8042459`, base `e45d54f`)

Made with my own builds of `e45d54f` ("base") and `8042459` ("pr"), each in a throwaway demo
(`scripts/demo.sh`) and driven in headless Chromium 156 over CDP. Nothing here is from the authors.
The orchestrator error cards in the transcripts are the demo's scripted `tau` failing after I
restarted the demo daemon without `AEON_DEMO_PLAYS`; they are unrelated.

| File | What it shows |
| --- | --- |
| `race-base-*.png` / `race-pr-*.png` | A damaged image between two photos; a fourth attached 80 ms after Send. Base: sent without the damaged one, no reason. PR: held, reason shown. |
| `held-pr-*.png` | The held state in light, dark and with `prefers-reduced-motion` (0 running animations). |
| `viewer-paste.png` | Image viewer (modal dialog) open; a paste put two tiles in the composer behind it. |
| `longname.png` | A refused file with a 400 KB name: the refusal is 78,032 px tall and pushes the composer off screen. |
| `logs/race-s2.log` | Base vs PR across Send-to-attach gaps of 10 to 600 ms. |
| `logs/reason-erased.log` | Timeline: reason visible about 30 ms after Send, hold done about 230 ms, a second attach at 261 ms hides it 5 ms later. |
| `logs/refusal-reasons.log` | Each distinct refusal reason, with and without a second attach in flight. |
| `logs/api-bounds.log` | Bounds checked on the daemon: preview, image, megapixels, count, **text**. |
| `logs/text-40mb-load.log` | Opening the chat after a 40 MB text message was stored through `/api/chat/images`: 9.7 s main-thread block. |
| `logs/long-filename.log` | Long file names: tray and refusal cost, long tasks. |
| `logs/paste-viewer.log` | Paste targets: heading, and with the viewer open. |
| `logs/fuzz-40-seeds.log` | 40 seeded random sequences of attach, send, remove, dismiss, refuse; 0 violations. |
| `logs/cargo-test-pr-4-runs.log` | `cargo test` on the PR head, 4 runs, filtered to result lines. |
| `scripts/` | The harness (`cdp.mjs`, `lib.js`) and each scenario. |
| `logs/preview-sizes-noise.log` | Worst-case preview sizes (random noise) as WebP and PNG: confirms 3.0 MB WebP and 13.5 MB PNG for an 8192×480 strip; 1280×1280 PNG is 5.6 MB. |
| `logs/file-changes-or-vanishes.log` | A file picked from disk, then deleted or appended to before Send: "Not sent: Failed to fetch", the tile stays, every retry fails the same way. |
| `logs/zero-images.log` | Text only with an empty drop, and Send with nothing. |
