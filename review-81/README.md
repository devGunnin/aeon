# After the second review of pull request 81

| | Build |
| --- | --- |
| `before/`, `motion/*-before-*` | `b5e6021`, the head that was reviewed |
| `after/`, `motion/*-after-*` | `57733d7`, the head with the fixes |

Both builds ran `scripts/demo.sh` with scripted agents, plus three cards made for this. The demo's people, numbers and costs are made up. Stills use reduced motion and are named `VIEW-WIDTH-THEME.webp`.

| View | What it shows |
| --- | --- |
| `pictures` | A merge that changes the interface, with no pictures of it before and after |
| `unread` | A merge card in its first moment, from the API's own answer then, before Aeon has read what the merge brings |
| `revised` | A card that was written anew while an option was picked |

`motion/switch-*-28-frames.webp` holds every frame while K and J are held, one key every second frame, numbered in order. `switch-*-slowed.webp` plays the same 28 frames at 8 a second. Chromium was asked for each frame, so none is missing.

| J and K held | Blank frames |
| --- | --- |
| `b5e6021` | 14 of 28 |
| `b5e6021`, entrance animation off | 0 of 28 |
| `57733d7` | 0 of 28 |
| `57733d7`, reduced motion | 0 of 28 |

A card holding a page with 40 blurred, animated boxes, watched for 4 seconds, three runs each, software rendering:

| | Animations running | Longest gap between frames | Frames |
| --- | --- | --- | --- |
| `b5e6021` | 40, 40, 40 | 50.0, 50.0, 50.0 ms | 222, 222, 231 |
| `57733d7` | 0, 0, 0 | 16.8, 16.8, 16.8 ms | 241, 241, 241 |

## Full test runs

`cargo test --no-fail-fast`, 16 cores. "Busy" is both branches at once beside 32 processes that only burn CPU.

| | `99f4890` (`main`) | `57733d7` |
| --- | --- | --- |
| Quiet, 4 runs, passed | 326, 326, 326, 326 | 410, 410, 410, 410 |
| Busy, 4 runs, passed | 326, 326, 325, 324 | 409, 410, 408, 410 |
| Busy, 4 runs, failed | 0, 0, 1, 2 | 1, 0, 2, 0 |

| Failed when busy | On | Why |
| --- | --- | --- |
| `a_running_item_shows_its_phase_and_uncommitted_change` | both | reads the worktree between two writes of the fake agent |
| `a_running_turn_keeps_its_helpers_inbox_report` | `main` | timeout |
| `bus_wakes_the_orchestrator_and_replays_threads_only_to_the_web` | `main` | timeout |
| `legacy_follow_up_recovers_earlier_spend_after_an_unpriced_stop` | `57733d7` | timeout |
| `several_legacy_runs_can_end_with_a_priced_turn_local_token_report` | `57733d7` | timeout |

`scripts/` is what made all of this. It is kept as it ran, with the paths of that machine.
