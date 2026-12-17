# Voice dictation, before and after

Headless Chromium 152 captures of `scripts/demo.sh`: the same scripted agents, started together, once
with the web app of `main` (before, `--web`) and once with this change (after). The after daemon set
dictation up for real from an empty home: it downloaded Whisper from GitHub and its model from
Hugging Face, checked both and tried them. Chromium's fake microphone played a recording of
John F. Kennedy (whisper.cpp's sample `jfk.wav`), and Whisper wrote down what it heard on this host.
Phone captures emulate touch at 390 × 844.

## At rest

Nothing else changes: the microphone sits after **Commands**, and the composer keeps its height.

| | Before | After |
| --- | --- | --- |
| Chat, 1440, light | ![chat before](before/chat-1440-light.webp) | ![chat after](after/chat-1440-light.webp) |
| Chat, 1440, dark | ![chat before, dark](before/chat-1440-dark.webp) | ![chat after, dark](after/chat-1440-dark.webp) |
| Chat, 390, light | ![phone chat before](before/chat-390-light.webp) | ![phone chat after](after/chat-390-light.webp) |
| Chat, 390, dark | ![phone chat before, dark](before/chat-390-dark.webp) | ![phone chat after, dark](after/chat-390-dark.webp) |
| Card, 1440, light | ![card before](before/card-1440-light.webp) | ![card after](after/card-1440-light.webp) |

## First use, then dictating

![The panel, listening, transcribing and the words in the box](after/motion.gif)

| Setup offered | Installing | Listening |
| --- | --- | --- |
| ![setup](after/setup-1440-light.webp) | ![installing](after/installing-1440-light.webp) | ![listening](after/listening-1440-light.webp) |

| Transcribing | Written into the box | Listening, dark |
| --- | --- | --- |
| ![transcribing](after/transcribing-1440-light.webp) | ![written](after/written-1440-light.webp) | ![listening, dark](after/listening-1440-dark.webp) |

## A card's reply box

| Listening | Enter ends the recording; nothing is sent | Phone, dark |
| --- | --- | --- |
| ![card listening](after/card-listening-1440-light.webp) | ![card written](after/card-written-1440-light.webp) | ![phone card listening](after/card-listening-390-dark.webp) |

## Phones, and a page from another computer

| Phone, light | Phone, dark | A new browser | Another computer's page |
| --- | --- | --- | --- |
| ![phone listening](after/listening-390-light.webp) | ![phone listening, dark](after/listening-390-dark.webp) | ![first use on a phone](after/first-use-390-light.webp) | ![remote consent](after/remote-consent-1440-light.webp) |

The last one is the page at `http://aeon-host.test:7432`, a name mapped to this machine and treated
as secure by a Chromium flag, which stands in for Aeon opened over HTTPS from another device. Start
stays off until the box is ticked, and the microphone is not asked for before.

## Review fixes

Headless Chrome 152 against two demo daemons sharing one real Whisper install: one with the
previous head of this change (`a6f6693`, before) and one with the fixes (after).

| | Before | After |
| --- | --- | --- |
| Ctrl+M held while speaking, another tab brought to the front and the key let go there; Aeon 4 s after coming back | ![still listening, nothing added](review/before/left-with-key-down-1440-light.webp) | ![the microphone closed, the words after the draft](review/after/left-with-key-down-1440-light.webp) |
| The control opening, held still every 35 ms | ![the stop square over the word](review/before/opening-1440-light.webp) | ![the word revealed whole](review/after/opening-1440-light.webp) |

Before, Aeon never saw the key come up, so the microphone stayed on. After, leaving Aeon with
the key down ends the recording, and what was said goes after the draft. While the control
opens, the word used to shrink under the stop square; now it keeps its width and is uncovered as
the control grows.
