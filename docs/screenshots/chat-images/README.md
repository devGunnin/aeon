# Images in chat, before and after

Every picture is a headless Chromium capture of `scripts/demo.sh`: the same scripted agents, once on a
build of the base commit (before) and once on this change (after). In both, the operator pastes an
image and sends the same text; before, the paste does nothing. The message is sent once, and each
capture opens the chat afresh, so the transcripts are also what a reload shows. The attached pictures
are made up.

Both builds predate the review fixes to the asset shelf (`4134be9`). With those fixes (`2381b56`) the 16
“after” captures of the composer and transcript were taken again: at most 0.11% of the pixels differ.

The captures of the composer, the transcript, the three ways in, refused and missing files, and the
viewer predate #86, which moved the Assets link to the top of the sidebar, and were not taken again. The
held, kept, gone and long-name captures were.

## Composer at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![composer, 390px light, before](before/compose-390-light.webp) | ![composer, 390px light, after](after/compose-390-light.webp) |
| Dark | ![composer, 390px dark, before](before/compose-390-dark.webp) | ![composer, 390px dark, after](after/compose-390-dark.webp) |

## Composer at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![composer, 768px light, before](before/compose-768-light.webp) | ![composer, 768px light, after](after/compose-768-light.webp) |
| Dark | ![composer, 768px dark, before](before/compose-768-dark.webp) | ![composer, 768px dark, after](after/compose-768-dark.webp) |

## Composer at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![composer, 1440px light, before](before/compose-1440-light.webp) | ![composer, 1440px light, after](after/compose-1440-light.webp) |
| Dark | ![composer, 1440px dark, before](before/compose-1440-dark.webp) | ![composer, 1440px dark, after](after/compose-1440-dark.webp) |

## Composer at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![composer, 2560px light, before](before/compose-2560-light.webp) | ![composer, 2560px light, after](after/compose-2560-light.webp) |
| Dark | ![composer, 2560px dark, before](before/compose-2560-dark.webp) | ![composer, 2560px dark, after](after/compose-2560-dark.webp) |

## Transcript at 390px

| | Before | After |
| --- | --- | --- |
| Light | ![transcript, 390px light, before](before/sent-390-light.webp) | ![transcript, 390px light, after](after/sent-390-light.webp) |
| Dark | ![transcript, 390px dark, before](before/sent-390-dark.webp) | ![transcript, 390px dark, after](after/sent-390-dark.webp) |

## Transcript at 768px

| | Before | After |
| --- | --- | --- |
| Light | ![transcript, 768px light, before](before/sent-768-light.webp) | ![transcript, 768px light, after](after/sent-768-light.webp) |
| Dark | ![transcript, 768px dark, before](before/sent-768-dark.webp) | ![transcript, 768px dark, after](after/sent-768-dark.webp) |

## Transcript at 1440px

| | Before | After |
| --- | --- | --- |
| Light | ![transcript, 1440px light, before](before/sent-1440-light.webp) | ![transcript, 1440px light, after](after/sent-1440-light.webp) |
| Dark | ![transcript, 1440px dark, before](before/sent-1440-dark.webp) | ![transcript, 1440px dark, after](after/sent-1440-dark.webp) |

## Transcript at 2560px

| | Before | After |
| --- | --- | --- |
| Light | ![transcript, 2560px light, before](before/sent-2560-light.webp) | ![transcript, 2560px light, after](after/sent-2560-light.webp) |
| Dark | ![transcript, 2560px dark, before](before/sent-2560-dark.webp) | ![transcript, 2560px dark, after](after/sent-2560-dark.webp) |

## Three ways in, and out again

| Step | |
| --- | --- |
| Pasted from the clipboard | ![Pasted from the clipboard](after/way-1-paste.webp) |
| A second file dragged over the chat | ![A second file dragged over the chat](after/way-2-drag-over.webp) |
| Dropped | ![Dropped](after/way-2-drop.webp) |
| A third chosen with the button | ![A third chosen with the button](after/way-3-picker.webp) |
| The second removed | ![The second removed](after/way-4-removed.webp) |

## Refused, and missing

Five files dropped at once: one good, a PDF, an SVG, a 23.3 MB PNG and a damaged PNG.

![refused files, 390px dark](after/refused-390-dark.webp)
![refused files, 1440px light](after/refused-1440-light.webp)

A damaged image sent between two photos, and a fourth image attached while the message waits for its
previews. Here “before” is main at `3680c12`: it sends the two photos and says nothing about the third.
After, the message is held and the reason stays. These four were taken again on the branch merged with
main (headless Chromium, `scripts/demo.sh`, 4000×3000 photos, the second attach 150 ms after Send).

| | Before | After |
| --- | --- | --- |
| 1440px, light | ![sent without the refused image, 1440px light, before](before/held-1440-light.webp) | ![held with the reason, 1440px light, after](after/held-1440-light.webp) |
| 390px, dark | ![sent without the refused image, 390px dark, before](before/held-390-dark.webp) | ![held with the reason, 390px dark, after](after/held-390-dark.webp) |

In the next three, “before” is `8042459` merged with main `3680c12`, an earlier state of the same
change. All of them were taken again on the merged tree.

| | Before | After |
| --- | --- | --- |
| Another image attached after the message was held, 1440px light | ![Another image attached after the message was held, 1440px light, before](before/kept-1440-light.webp) | ![Another image attached after the message was held, 1440px light, after](after/kept-1440-light.webp) |
| The same, 390px dark | ![The same, 390px dark, before](before/kept-390-dark.webp) | ![The same, 390px dark, after](after/kept-390-dark.webp) |
| A file deleted between attaching and sending, 1440px light | ![A file deleted between attaching and sending, 1440px light, before](before/gone-1440-light.webp) | ![A file deleted between attaching and sending, 1440px light, after](after/gone-1440-light.webp) |
| The same, 390px dark | ![The same, 390px dark, before](before/gone-390-dark.webp) | ![The same, 390px dark, after](after/gone-390-dark.webp) |
| A refused file with a name of 400,000 characters, 1440px light | ![A refused file with a name of 400,000 characters, 1440px light, before](before/longname-1440-light.webp) | ![A refused file with a name of 400,000 characters, 1440px light, after](after/longname-1440-light.webp) |

A stored file deleted from `chat/` in Aeon’s home:

![a missing image, 1440px light](after/missing-1440-light.webp)

## Opened large

![viewer, 390px dark](after/viewer-390-dark.webp)
![viewer, 1440px light](after/viewer-1440-light.webp)

## What the orchestrator sees

A running daemon with the real Tau and engines, not the demo. `a.png` was drawn from random words, a
random code and a random number of shapes, and its content was told to nobody: 6 blue circles,
“orchid magnet pelican”, ADDFED. The photo has 3.2 MB, so it reached the model as a path to open,
not as an image in the prompt (see [Images in chat](../../../README.md#images-in-chat)).

| | Claude Code (opus, low) |
| --- | --- |
| One random image | ![Claude Code reads the random image](engines/claude-code-unguessable.webp) |
| Three images, a 48 MP photo among them | ![Claude Code compares three images](engines/claude-code-three-images.webp) |
