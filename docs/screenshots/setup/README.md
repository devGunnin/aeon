# Setup, before and after

Headless Chromium captures of `aeon serve` on throwaway homes, at 1360 × 850 unless said otherwise;
phone captures emulate touch at 390 × 844. Before is the web app of `main` (`--web`), after is this
change, on the same daemon. Signed-out agents are the real CLIs behind a wrapper that answers their
login check as signed out. The assistant's answers are real ones from Claude Code. Whisper was
installed for real into the empty home, and Chromium's fake microphone played whisper.cpp's sample
`jfk.wav`. The still of the assistant is a frame of that recording. The grey dot in the recording is a pointer drawn for the recording, not part of the app.

## A new home, and a home in use

A new home opens setup once. A home that was in use is not interrupted: Profile offers setup once
and keeps **Run setup**.

| | Before | After |
| --- | --- | --- |
| New home | ![chat](before/first-run-1360-light.webp) | ![setup opens](after/first-run-1360-light.webp) |
| Profile of a home in use | ![profile](before/profile-1360-light.webp) | ![profile with the offer](after/profile-1360-light.webp) |

## The walk through

![The list edited by hand, then a sentence to the assistant](after/motion.webp)

The whole run, 74 seconds from a new home to Chat: [walkthrough.mp4](after/walkthrough.mp4).
It installs Whisper, dictates a sentence, takes a line out of the card preferences, adds one
from the ideas and one typed by hand, and then tells the assistant "I'm new to coding and mostly
check in from my phone".

Each step says what its part of Aeon does and starts from a choice that suits most people.

| Orchestrator | Voice | Review |
| --- | --- | --- |
| ![orchestrator](after/orchestrator-1360-light.webp) | ![voice](after/voice-1360-light.webp) | ![review](after/review-1360-light.webp) |

Card preferences and the profile are short lists of plain sentences. A new home starts from
lines that suit most people. The example above the list follows what the lines ask for.

| Inbox, as a new home finds it | A line removed, one idea and one own line added | Profile |
| --- | --- | --- |
| ![inbox](after/inbox-1360-light.webp) | ![inbox edited](after/inbox-edited-1360-light.webp) | ![profile step](after/profile-step-1360-light.webp) |

With a Claude Code login, a sentence to the assistant rewrites the lists. It changes the form
only, names what it changed and can be undone.

![the assistant's change on the Profile step](after/assistant-1360-light.webp)

## A home in use

Setup run again starts from what is saved and adds nothing by itself. A text with headings or
Markdown of its own is edited as text and never turned into a list.

| Saved card preferences | Review, with changes | A profile with headings |
| --- | --- | --- |
| ![inbox of a home in use](after/rerun-inbox-1360-light.webp) | ![review of a home in use](after/rerun-review-1360-light.webp) | ![profile as text](after/profile-text-1360-light.webp) |

## Logins

| Nothing signed in | How to sign in | Only Codex signed in |
| --- | --- | --- |
| ![no login](after/no-login-1360-light.webp) | ![sign in](after/sign-in-1360-light.webp) | ![codex only](after/codex-only-1360-light.webp) |

Without Claude Code the assistant is off and says why, and the steps work the same by hand.
Setup suggests agents that can run, and skipping moves the two agents to them instead of
leaving defaults that cannot start.

| Orchestrator with only Codex | Inbox with only Codex | Skip |
| --- | --- | --- |
| ![codex orchestrator](after/codex-only-orchestrator-1360-light.webp) | ![codex inbox](after/codex-only-inbox-1360-light.webp) | ![skip](after/skip-1360-light.webp) |

## A text changed elsewhere while setup was open

The profile was edited in another tab. Setup makes its changes to the new text, shows it, and saves
only on the second press. What was already saved is marked and not written again.

![conflict](after/conflict-1360-light.webp)

## Saving while something else is happening

In this section before is the web app of the commit under review (`14dd949`) on the same
daemon.

An answer from the assistant can change the form, so **Save and finish** waits for it and
says so. Before, a save could start under a pending answer and break off half way.

| | Before | After |
| --- | --- | --- |
| Review, answer on its way | ![save offered](before/review-answering-1360-light.webp) | ![save waits](after/review-answering-1360-light.webp) |
| Phone | ![save offered](before/review-answering-390-light.webp) | ![save waits](after/review-answering-390-light.webp) |

Another tab set the orchestrator's thinking level to low between this page's look at the
settings and its write of high. The capture holds the page's write back until the other one
is made. Before, high was written over it without a word. After, the daemon refuses the
write, low stays, and both values are shown until the operator saves again.

| Before: saved, the other change is gone | After: both values, nothing written over |
| --- | --- |
| ![written over](before/setting-changed-1360-light.webp) | ![shown](after/setting-changed-1360-light.webp) |

## Skipping while a setting changes elsewhere

In this section before is the web app of the commit under review (`51e6c84`) on the same
daemon. Only Codex is signed in, so skipping moves both agents to it. While the question was
open, `aeon config orchestrator_effort low` was run in a terminal. Before, skipping wrote the
move it had shown: high went over low without a word, and setup was over. After, the daemon
refuses the move, low stays, and the question is put again with what changed and what
skipping would do now.

| | Before: skipped, low is gone | After: asked again, nothing written over |
| --- | --- | --- |
| Skip confirmed after the change | ![written over](before/skip-changed-1360-light.webp) | ![asked again](after/skip-changed-1360-light.webp) |
| Phone | ![written over](before/skip-changed-390-light.webp) | ![asked again](after/skip-changed-390-light.webp) |

## Claude Code under an organization's policy

Such a policy can run hooks that setup cannot switch off, so the assistant is not started and
says why. Every step works by hand. For this capture Claude Code's directory was a throwaway
one holding settings sent by an organization, behind a wrapper that answers the login check as
signed in. Without a policy the panel is the one in the first picture of this page.

![the assistant is off and says why](after/managed-1360-light.webp)

## Dark, phones and reduced motion

| Dark | Dark, Inbox | Reduced motion: nothing moves |
| --- | --- | --- |
| ![dark](after/first-run-1360-dark.webp) | ![dark inbox](after/inbox-1360-dark.webp) | ![reduced motion](after/orchestrator-reduced-motion-1360-light.webp) |

| Phone | Help | Inbox | Inbox, the list |
| --- | --- | --- | --- |
| ![phone](after/first-run-390-light.webp) | ![help](after/help-390-light.webp) | ![phone inbox](after/inbox-390-light.webp) | ![phone inbox list](after/inbox-list-390-light.webp) |

| Profile step | Profile page |
| --- | --- |
| ![phone profile step](after/profile-step-390-light.webp) | ![phone profile](after/profile-390-light.webp) |
