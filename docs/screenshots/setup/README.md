# Setup, before and after

Headless Chromium captures of `aeon serve` on throwaway homes, at 1360 × 850 unless said otherwise;
phone captures emulate touch at 390 × 844. Before is the web app of `main` (`--web`), after is this
change, on the same daemon. Signed-out agents are the real CLIs behind a wrapper that answers their
login check as signed out. The assistant's answers are real ones from Claude Code. Whisper was
installed for real into the empty home, and Chromium's fake microphone played whisper.cpp's sample
`jfk.wav`. The grey dot in the recording is a pointer drawn for the recording, not part of the app.

## A new home, and a home in use

A new home opens setup once. A home that was in use is not interrupted: Profile offers setup once
and keeps **Run setup**.

| | Before | After |
| --- | --- | --- |
| New home | ![chat](before/first-run-1360-light.webp) | ![setup opens](after/first-run-1360-light.webp) |
| Profile of a home in use | ![profile](before/profile-1360-light.webp) | ![profile with the offer](after/profile-1360-light.webp) |

## The walk through

![Two step changes and an answer from the assistant](after/motion.webp)

The whole run, 56 seconds from a new home to Chat: [walkthrough.mp4](after/walkthrough.mp4).

| Orchestrator | Voice | Inbox |
| --- | --- | --- |
| ![orchestrator](after/orchestrator-1360-light.webp) | ![voice](after/voice-1360-light.webp) | ![inbox](after/inbox-1360-light.webp) |

| Profile | Review | Review, run again with changes |
| --- | --- | --- |
| ![profile step](after/profile-step-1360-light.webp) | ![review](after/review-1360-light.webp) | ![review of a home in use](after/rerun-review-1360-light.webp) |

## Logins

| Nothing signed in | How to sign in | Only Codex signed in |
| --- | --- | --- |
| ![no login](after/no-login-1360-light.webp) | ![sign in](after/sign-in-1360-light.webp) | ![codex only](after/codex-only-1360-light.webp) |

Without Claude Code the assistant is off and says why. Setup suggests agents that can run, and
skipping moves the two agents to them instead of leaving defaults that cannot start.

| Orchestrator with only Codex | Skip |
| --- | --- |
| ![codex orchestrator](after/codex-only-orchestrator-1360-light.webp) | ![skip](after/skip-1360-light.webp) |

## A text changed elsewhere while setup was open

The profile was edited in another tab. Setup makes its changes to the new text, shows it, and saves
only on the second press. What was already saved is marked and not written again.

![conflict](after/conflict-1360-light.webp)

## Dark, phones and reduced motion

| Dark | Dark, Inbox | Reduced motion: nothing moves |
| --- | --- | --- |
| ![dark](after/first-run-1360-dark.webp) | ![dark inbox](after/inbox-1360-dark.webp) | ![reduced motion](after/orchestrator-reduced-motion-1360-light.webp) |

| Phone | Help | Inbox | Profile |
| --- | --- | --- | --- |
| ![phone](after/first-run-390-light.webp) | ![help](after/help-390-light.webp) | ![phone inbox](after/inbox-390-light.webp) | ![phone profile](after/profile-390-light.webp) |
