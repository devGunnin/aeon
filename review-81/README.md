# After the second review of pull request 81

| | Build |
| --- | --- |
| `before/`, `motion/*-before-*` | `b5e6021`, the head that was reviewed |
| `after/`, `motion/*-after-*` | `57733d7`, the fixes. `4c7bec8` only merges `main` (#85) into it |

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

`cargo test --no-fail-fast`, 16 cores, 9 ignored each time. "Busy" is both branches at once beside 32 processes that only burn CPU. Other work ran on the machine throughout, so "ordinary" is not idle.

| | Passed, each run | Failed, each run |
| --- | --- | --- |
| `99f4890`, `main` before #85, ordinary | 326, 326, 326, 326 | 0, 0, 0, 0 |
| `57733d7`, ordinary | 410, 410, 410, 410 | 0, 0, 0, 0 |
| `99f4890`, busy | 326, 326, 325, 324 | 0, 0, 1, 2 |
| `57733d7`, busy | 409, 410, 408, 410 | 1, 0, 2, 0 |
| `7389d55`, `main` with #85, ordinary | 327, 327, 327, 319 | 0, 0, 0, 8 |
| `4c7bec8`, this branch with that `main`, ordinary | 411, 410, 411, 411 | 0, 1, 0, 0 |

| Failed | On | Why |
| --- | --- | --- |
| `a_running_item_shows_its_phase_and_uncommitted_change` | `main` and branch | reads a worktree while the fake agent is still writing it |
| `a_running_turn_keeps_its_helpers_inbox_report`, `bus_wakes_the_orchestrator_and_replays_threads_only_to_the_web` | `main` | timeout |
| `a_killed_daemon_leaves_agents_that_the_next_daemon_stops_and_resumes`, `a_timed_out_item_reports_its_notes_and_a_retry_continues_its_work`, `claude_gets_the_brief_and_its_delivery_steps`, `items_left_active_by_a_dead_daemon_are_recovered`, `onto_pr_delivers_to_the_selected_pull_request_and_base`, `onto_pr_fetches_the_selected_head_in_a_single_branch_checkout`, `onto_pr_keeps_the_workers_push_when_the_base_changes_after_queueing`, `the_harness_starts_a_new_session_when_one_is_lost_or_long` | `main`, all in one run | timeout |
| `legacy_follow_up_recovers_earlier_spend_after_an_unpriced_stop`, `several_legacy_runs_can_end_with_a_priced_turn_local_token_report` | branch | timeout |
| `a_wakeup_set_during_a_turn_fires_as_the_next_turn` | branch | timeout |

The last one was run again: `tests/wakeups.rs` 25 times on `4c7bec8` and 25 times on `7389d55`, at once, beside 24 CPU burners. Three of 25 failed on each. A run that fails waits out the whole limit of 20 to 30 seconds.

`scripts/` is what made all of this. It is kept as it ran, with the paths of that machine.
