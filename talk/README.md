# Talk

Talk is an optional voice companion for a running Aeon. It has its own executable, UI, tests, storage and model processes. You can leave Aeon working and interrupt Talk at any time. Nothing in the Aeon build or installer starts Talk or downloads speech models.

## Open from Chat

Tap **Talk** in the Chat header on your computer or phone. It opens a paired tab and leaves your draft in Chat. Tap the mic there when you want to speak. If Talk stops or the computer restarts, open Aeon and tap **Talk** again. Choose **Continue last conversation** to review the transcript and pick up where you left off. The browser remembers the conversation number. Ending the conversation clears that shortcut.

On the Aeon computer, use either the local Chat address or the private Tailscale Serve address. On the phone, use Serve. If an Aeon agent holds a connection to the same Serve port, operator requests from this computer through that port are refused until the agent disconnects. Serve hides which connection it is forwarding. The refusal gives the local Chat URL, which still works in the operator's browser. Agents should use the `aeon` command.

Install the separate `aeon-talk` executable beside `aeon` on the Aeon computer. For a source build, put both release binaries in the same directory. Stop any manually started copy once to free its port. The button starts its own copy and reuses it until it or Aeon stops. No background service is needed. Both ways of starting Talk use the same default conversations and model cache.

For [phone access](#phone-on-a-private-tailnet), set up the private Serve routes before tapping. Use `http://127.0.0.1` targets for both apps. Talk listens two ports above Aeon (7422 by default, 7432 for Aeon on 7430). Leave the app and assets on their own HTTPS ports. Aeon checks the routes on each phone tap and never changes them. If you add or change a route, tap again on the phone. Talk restarts with the new route.

## Start manually on the Aeon computer

Use a Linux host with Rust 1.89 or later, standard CPython 3 with a compatible sherpa-onnx wheel, curl and a recent Claude Code CLI on PATH. The tested combination was Linux x86-64, CPython 3.14 and Claude Code 2.1.358. Run Aeon from this checkout with Tau available for model discovery.

Use a personal Claude subscription with **usage credits, paid overflow and auto-reload disabled**. Keep them off in the account throughout the session. Sign in with `claude auth login`. Talk reads the CLI’s file-based subscription login and checks the local account flag and Claude’s usage endpoint. It reuses an affirmative usage check for up to five minutes on the same token, including checks made during warm-up. Turning on paid extra usage during the session may go unnoticed until the cached check expires. At a limit, keep the conversation and resume when usage resets. There is no API key, paid fallback or automatic top-up.

From this directory, in a second terminal, run

```sh
cargo run --locked --release
```

Open the private link printed by Talk. Its fragment pairs this browser tab for the life of that process. Keep the link private. Restarting Talk changes it. The defaults are Talk on `127.0.0.1:7422` and Aeon on `127.0.0.1:7420`. For other ports, append `-- --port 7432 --aeon-port 7430`.

If you started Aeon with a custom home, set `AEON_HOME` to that directory when starting Talk manually so it can identify that Aeon's agents. Starting Talk from Chat supplies the directory automatically. For a separate test instance, set `AEON_TALK_AEON_HOME` to the test Aeon's home.

Tap the mic once, grant audio access, and wait for **Listening**. First use downloads about 1 GB. Allow 2 GB of free space. Setup shows progress for each file and continues on the Aeon computer if you leave the page. After an interruption Talk can resume a partial file when the server supports it. The UI and conversation library work without downloading any voice files. Keep the tab in front. Talk pauses when hidden, and keeps the screen on while you talk where the browser allows it. Speaking cuts off a reply, including one in progress. While speaking, pause briefly or tap the mic to finish your phrase. Starting again interrupts a reply while earlier phrases finish transcribing in order. After a trailing “um” Talk waits a few seconds longer before it answers, and does not prompt you. What you have said so far stays readable on the screen while you go on, while Talk recognizes it and while it thinks. Leaving the page, switching apps or pausing the mic ends the call but keeps the unfinished request on that page, including a phrase cut off mid-word. Back on the page it shows the words with **Continue** and **Drop it**. Continue, or the mic, reconnects, waits a few seconds for more and then answers. An approval that was waiting is never restored. Reloading the page or ending the conversation drops the request. If the microphone paused mid-phrase, a save failed, frames skipped, or a long stretch of an open request produced no words, Talk keeps the rest of the request and flags the gap. Talk can discuss the draft and asks about the missing part before sending or changing anything. You can speak or type the correction. A short sound recognized as silence or a lone “uh” does not join the request or leave a warning behind. While Talk thinks, such a sound does not start the answer over: the same question picks up the model call already running, and nothing is said or done until the sound turns out to hold no words. During playback the answer stops at once and goes on from where it was cut. A receipt for a message that was already on its way is still spoken. An interrupted approval always needs a fresh read-back. The speaker control mutes replies. The mic pauses while idle and interrupts during playback. Tapping it to interrupt before Talk answers drops that request for good. The words stay in your saved conversation, but Talk never uses them again. Speaking over Talk continues the request instead. If the model or a read fails, say “try again”. Talk still has the request. The red button ends the conversation and can cut off unfinished speech. Try headphones if background sound or echo causes interruptions.

## Now and sources

**Now** shows the Inbox, running work, queue and recent results without asking a model. The overview uses `GET /api/items?recent=50` for unfinished items and up to 50 finished items. It displays the six latest finishes. Worker and orchestrator costs cover different periods. Ask for subscription usage separately.

Try “Catch me up”, “Which agents are running?”, “Which files changed in item 8?” or “Show me the screenshots for item 8.” You can also name an item from the overview by its title. Talk starts reading the item early if the words point to a single match. Tap a source below the answer for an excerpt, the measurements or a link to Aeon. Several sources mean Talk read several things. On phones, tap the strip to expand it. The question stays above the wave. Tap the card number to return to a decision.

The typed field and suggested questions use the same conversation. Without a call, replies stay on screen. During a call, Talk reads replies unless muted. Typing cancels a pending confirmation on that page and cannot approve a change. A typed question on a second device leaves your call alone. Starting voice there takes over the call and cancels pending confirmation on the first device. To hear a fresh read-back, start voice and ask again.

While the page is visible, **Activity** collects receipts and updates, even between calls. A message number means the orchestrator has been sent the request. The latest reply can cover several requests. Talk never reads it aloud unprompted.

## Inbox and voice controls

Open **Inbox** beside the waveform or from the bottom of the phone screen. Browse without starting the mic. **Read options** starts Talk if necessary and reads the current choices. The mic stays on until you pause or end the call. Teal lines follow your voice, orange lines follow playback, and three dots show work in progress. The waveform rests in silence and respects reduced motion.

When you open Talk from Chat, a card’s HTML and SVG drawings appear inline. Tap **Enlarge** and swipe across a wide drawing. **Ask the card** sends the typed question to that card’s agent. **Decide** jumps to the choices and leaves confirmation to you. For interactive pages, use **Open in Aeon**. The same link replaces a drawing when Talk runs manually or Aeon is older than Talk, so update both together.

On a question or direction card, tap a choice to hear the same read-back as a spoken request. Check the consequence. After playback, say **approve** or press and hold **Hold to approve** until the decision starts recording. A short press cancels. The keyboard equivalent is holding Space or Enter on the focused button. Use Cancel or Escape to leave the card open. Use **Next card** on the receipt to continue with the next open decision. Check **Activity** for earlier receipts.

Merge cards are voice-only in Talk. Neither choosing an option by touch nor holding a button can grant a merge. Profile and Vision changes also have no hold control.

## What to say

- “List my directives.” Try “Set a directive to hold Friday releases” or “Clear directive 3.” Ask “What does Aeon remember about the build?” or “Forget memory 6.” A memory here is an Aeon note. Manage saved Talk conversations separately with the clock.
- “Turn on calm mode” or “Allow four agents at once.” Talk can set an agent limit of 1 to 16. As with directives and forgetting a note, listen to the exact change and say **approve**. Other work orders such as “Retry item 8” go straight to the orchestrator.

- “What’s waiting in my Inbox?” Then “Read card 42” or “Read the options on card 42.” Talk reads the current choices in order without waiting for the chat model. “Ask its agent if that also affects desktop” sends a question and leaves the card open. Activity shows requests, receipts and later replies. On a phone, tap Activity for the full list.
- “Answer with the second option.” Talk reads the card, choice and consequence. Say **approve**, or a natural form such as “Yes, I approve that,” after it finishes. A free answer uses a whole original turn. Changes to standing merge permission still need a tap in Aeon.
- “Merge card 42.” Listen to the repository, target, scope, risks and exact choice. A choice can also carry a follow-up instruction. Independent review and checks are unverified. After playback finishes, say **confirm merge**, the PR or item number including “PR” or “item”, and the two fresh words. For example, for PR 12 with the words yellow silver, say “Confirm merge PR twelve, yellow silver.” Plain “approve” cannot authorize a merge. During the spoken echo or the brief wait after it, say **stop** to cancel. Talk records permission for the reviewed revision. Only the orchestrator merges.
- “Cancel” leaves the card open. Choosing **Not yet** and confirming with **approve** closes the card and can revoke an earlier unused permission. Free answers never grant permission. When Talk asks to repeat a readback, say “yes” for a fresh one. If a receipt is uncertain, check the current card before trying again.
- “Read the global profile, the card preferences and the garden Vision.” Try “Change the garden Vision to say we grow herbs.” After the exact readback, **approve** applies the reviewed change. An interrupted or muted readback gives no approval. Say “cancel” or make a correction. For safety, use the Profile page for edits in or below an existing standing merge section.
- “Ask the orchestrator when the build finishes.” Or work out a plan together, then say “Send that to the orchestrator.” Talk sends the relevant original turns and agreed points immediately, even with replies muted. Interrupting the receipt won’t cancel the send. The receipt means Aeon queued the message. Ask “What did the orchestrator reply?” to read back chat. If Aeon doesn’t confirm a send, Talk looks in recent Chat for the same transcript and agreed points. It never automatically sends the request again. Check Aeon before retrying an uncertain write.

Wait a beat after the readback before speaking. You have up to 20 seconds to start and 30 seconds total, including the pause for corrections. If confirmation audio skips or arrives too late, Talk leaves the card open and asks whether to read it again. Say **yes** for a fresh readback and follow the new prompt.

Recognition can be wrong. Confirmations depend on the words the recognizer heard and do not identify a speaker. Use a private headset away from other voices. Someone nearby who repeats the current prompt could authorize the choice. Keep the tab visible and use Inbox if the audio is unreliable. Speech may normalize punctuation, numbers and Markdown. Check the exact caption if spelling or formatting matters.

## Recall and settings

The clock opens saved conversations. Search by keyword, read a transcript, continue it from either device or delete it. Mentioning a keyword automatically supplies up to three ranked excerpts from other conversations, one per dialogue and up to 320 characters each. The activity list shows which conversations matched. Recent turns and a rolling note keep track of a longer discussion. Only original Captain turns in the active dialogue can be used as handoff excerpts. Resume an earlier conversation to send its original words.

The sliders open reply preferences, model and effort. On first run, Talk defaults to the newest Sonnet in the Claude Code catalogue returned by Aeon’s `/api/engines`, at low effort. If Sonnet is unavailable, Talk uses the Quick chat recommendation. Quick chat prefers a smaller model at low effort. Deeper thinking prefers a larger one at high effort. Model access can vary by account. Saved choices take precedence over the first-run default, and the choices affect only Talk. If the list changes, reopen settings to refresh it and select an available model.

## Phone on a private tailnet

Talk binds only to loopback. Use [private Tailscale Serve for Aeon](../README.md#open-it-from-another-device-tailnet) to make tap links available. For Talk, choose another unused HTTPS port on that same host, separate from the app and assets. Restrict access to trusted devices. **Never enable Funnel or a public proxy.** For example, with 10000 free and Talk on 7422, run

```sh
tailscale serve --bg --https=10000 http://127.0.0.1:7422
cargo run --locked --release -- --tailscale
```

Open the printed HTTPS link on the phone. Talk checks Serve configuration at startup and refuses discovery with Funnel enabled. Requests that Tailscale marks as coming through Funnel are refused at any time. Restart after route changes. Only audio, captions and app data travel between Talk and the phone. No camera, screen sharing or remote control is needed. Keep the computer awake and the phone unlocked in a secure browser context.

## Boundaries

- Microphone audio travels to the host as 16 kHz mono PCM. Two independent CPU processes load [Parakeet Ultra](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8) and [Kokoro English](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-en-v0_19.tar.bz2) only for voice. The downloader verifies model sizes and SHA-256 and checks the pinned [sherpa-onnx](https://pypi.org/project/sherpa-onnx/1.13.3/) wheels against PyPI release metadata. Workers exit after 90 seconds idle. No Python packages are installed globally.
- The private directory defaults to `~/.local/share/aeon-talk` (override with `--home`). It contains `settings.json`, a plaintext SQLite dialogue library and a versioned cache in `talk/`. Talk saves text, including readbacks and action receipts. It does not save audio. To repair a damaged model, stop Talk and remove only its cache directory before reconnecting.
- Claude receives text, relevant history, preferences and requested tool results. When available, a question also carries a short view of Aeon with up to six repositories and the start of each Vision, open work and recent Chat with the orchestrator. Talk reuses this view for 20 seconds. A pending answer keeps the view it started with. It lets Talk follow a plan across repositories without asking which one you mean. Anything longer is still read on request. A fresh isolated CLI handles each generation with no native tools, plugins, hooks, MCP or project context. A spare can warm for 60 seconds without receiving a conversation. It starts when you begin to speak, along with the usage check and any unloaded speech model. Naming a list, such as your Inbox, reads it before the model is asked, which saves a model turn. An answer interrupted by a sound is kept in memory for the same question only, saved nowhere, and dropped by a stop or a different question. The model can correct a failed read. A failed write ends the turn with a spoken error so the model won’t repeat it. Talk supports one active voice session at a time.
- Source cards are prepared alongside tool observations. Display data and thumbnail bytes stay out of the model prompt. Talk can describe asset names and captions. On the paired page, visible thumbnails load from Aeon's asset service through Talk. Only listed raster images up to 8 MiB pass through Talk. Card pages load directly from Aeon’s separate asset origin into the same inert, script-free frame used in Inbox. The launcher supplies the asset addresses. The asset service allows the paired Talk origin to frame only a still page and gives it no read access.
- `src/aeon.rs` translates a closed set of requests into Aeon frontend calls. No URL, shell, code editing, worker, merge or general chat tool is exposed. Card decisions and document edits stay in memory until approved. A new voice session replaces the previous one. After ordered synthesis and completed playback, the browser sends a continuous answer including its quiet start and 1.6 seconds for corrections. The server checks timing, signal and the entire local transcript, then requires a separate completion request. Merge grants additionally require a spoken echo, another quiet interval and rechecking the current card, discussion and pinned head. For an ordinary answer, a hold can instead consume the armed voice ticket. The server issues a fresh completion key with a minimum wait of 1.2 seconds. This relies on the paired browser reporting playback, input and continued contact honestly. Approval consumes the pending change once. Profile saves carry the old text, card choices carry the revision and Vision uses the existing proposal and scoped decision flow. A failure between those two Vision calls can leave a draft in Inbox.
- [`POST /api/talk/open`](../docs/api.md) pairs the browser without posting in chat. [`POST /api/talk/handoff`](../docs/api.md) queues an attributed, redacted event. Neither generated wording nor transcribed speech is eligible as operator chat for merge authorization. Requests still use the normal Aeon origin and caller protections.
- Both the Aeon pairing route and Talk's own HTTP listener require Linux caller identification. They refuse identifiable agents of this Aeon, even with a pairing key. Remote requests require the single source IP set by Serve. For requests from this computer, a connection held by an agent to the same Serve port temporarily prevents even the operator from using it. Use the local Chat URL until the agent disconnects. Use current builds of both executables. Processes running as the same Unix user can hide their ancestry, relay through another trusted process or device, use the operator's browser, or access the user's files and database directly. The checks prevent accidental operator actions under Aeon's same-user trust model.

## Test separately

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
node --test tests/*.mjs
```

These tests use local fixtures and synthetic frames. They need no model download, subscription call, microphone, speakers or running Aeon. Use Node 22 or later for the browser audio tests.
