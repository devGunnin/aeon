# agora

One orchestrator you talk to, a work queue, and a memory that outlives every session.

You chat with a single orchestrator agent. It turns what you ask into work items; each
item gets one worker agent in its own git worktree; the daemon delivers the work
as a pull request by default. Agents run through [Pneuma](https://github.com/devGunnin/pneuma)
(Claude Code, Codex or agy, on their subscription logins) and are left to work as they see fit:
Agora gives them a brief, not a process.

```
you ── chat ──▶ orchestrator ── agora queue ──▶ queue ──▶ worker (own worktree) ──▶ commit
                     ▲                            │                                   │
                     └──── outcome, one line ─────┴──── daemon: identity check, push, PR
```

## Start

Needs Linux, Rust 1.89+, `git`, `gh` (for pull requests) and `pneuma` on `PATH`.

```sh
cargo install --path .
agora repo add web ~/code/web --base main --delivery pr   # pr | push | local
agora serve                                                # http://127.0.0.1:7420
agora chat "Add a dark mode toggle to web"                 # or POST /api/chat, or the web app
```

State lives in one directory, `$AGORA_HOME` (default `~/.local/share/agora`): the SQLite
file `agora.db`, Pneuma's private `bus.jsonl` journal, the items' worktrees and the
orchestrator's working directory. Keep the journal private. It contains raw prompts,
results and messages.
`agora serve --pneuma PATH` or `$AGORA_PNEUMA` names a Pneuma that is not on `PATH`.

Agora requires Pneuma main at
[`5e77713`](https://github.com/devGunnin/pneuma/commit/5e777131adaa3048c45d2a1424abccef3a82d226)
or later, for `serve --state FILE --cleanup tree`. An older Pneuma rejects the flag
and Agora refuses to start. Agora starts one local server, restarts it if it exits
and stops it after the agents. Its URL in `PNEUMA_BUS` grants access to
run jobs on this machine. Keep it private.

Each worker, helper and orchestrator turn owns its subprocesses until its engine
exits. Pneuma then kills and reaps any remaining descendants, including background
servers that started new sessions. Bus helpers have their own lifetimes. This
requires Linux with `/proc/thread-self/children` in the current PID namespace.
See the [process cleanup regression](docs/process-cleanup.md).

### Upgrading a running daemon

The running `agora serve` decides what ships. An older daemon can still reject a
verified rebase with “the branch no longer contains its start commit” after a CLI update.

1. From a clean checkout of the merged revision, run `cargo test --locked --test rebase`
   and `cargo build --locked --release`. Work outside the service. Save its launch
   command and environment privately first. Stopping a transient systemd unit can
   remove its definition.
2. Pause new requests. Using the installed CLI with the service’s home, wait for
   `agora list` to be empty and the orchestrator and helpers to be idle.
3. Stop the service and confirm all writers have exited. Back up the entire home
   and both executables to a private directory outside the home. Verify the backup.
   Install the compatible Pneuma first, then `target/release/agora` at the service’s
   executable path.
4. Relaunch with the same settings and home. For the operator user service, run
   `pid=$(systemctl --user show agora-operator.service -p MainPID --value)`.
   Require a live PID, a successful `cmp target/release/agora /proc/$pid/exe`
   and a responsive web UI before resuming requests. Builds can share a version.

## The orchestrator and its tools

The orchestrator is one agent in one conversation. Its base system prompt is under 600 tokens
(`ORCHESTRATOR_PROMPT` in `src/context.rs`); its tools are the `agora` command in its own
shell:

| Command | What it does |
| --- | --- |
| `agora queue --repo R --title T --brief TEXT --engine E --model M --effort X` | Queue an item with an explicit worker choice. Options: `--priority N`, `--after ID,ID` (run after these succeeded), `--stack ID` (build on that item's branch), `--onto BRANCH\|#N\|SHA` (work on an existing branch or PR, or start a new branch at a commit), `--heavy`, `--time-limit SECS`, `--spend-limit USD`, `--key K` (idempotency). `--brief -` reads stdin. |
| `agora list [--all]`, `show ID`, `status`, `repos` | Read the queue. |
| `agora cancel ID`, `retry ID [--fresh]` | Stop an item (until its delivery has begun); run it again, continuing its work or (`--fresh`) from the start, without what it did before. |
| `agora retry ID --message TEXT` | Resume a succeeded worker in its own session on the same branch and update its open PR. |
| `agora notify TEXT` | Message the operator now. |
| `agora merge ID --asked QUOTE` | Merge a shipped item. Refused unless `QUOTE` is the operator's own words: from a chat message no older than the request the item came from, or from chat words of theirs that stand as a directive; a message that names items (`#3`, `item 3`) speaks for those only, and words a merge already answered do not carry over to items queued later. A pull request is merged with `gh`, and only while it still ends at the shipped commit; without one the repo's base branch is fast-forwarded to the item's branch. |
| `agora remember TEXT [--replaces ID]`, `forget ID`, `recall [QUERY]` | Long-term memory. |
| `agora directive set TEXT [--replaces ID]`, `directive clear ID`, `directive list` | Standing directives, in the operator's words. |
| `agora profile show\|set\|suggest [--repo R]` | Read or update the operator profile. `set` and `suggest` take the full Markdown or `-` for stdin. |
| `agora context` | Print the session start again. |

The operator has the same command, plus `agora chat TEXT`, `agora repo add|remove` and
`agora config [KEY [VALUE]]` (agent cap, load limit, models, default time limit, ...).

## Operator profile

Keep durable preferences in **Profile** in the web app, or edit the Markdown files under
`$AGORA_HOME/profile/` by hand. `global.md` lives at a fixed position in the orchestrator's
system prompt. `repos/<name>.md` comes into the current turn when the operator names that
repo or references one of its items, or when the queue reports news for it. Other repos
appear as names in a one-line index. The orchestrator reads the repo's rules before
queueing and writes the applicable instructions into the worker's brief. The queue
confirmation repeats the repo rules for the orchestrator. Agora asks the orchestrator to
condense profiles above roughly 1500 tokens globally or 1000 per repo. Use directives for
instructions you expect to clear soon.

When the orchestrator learns a durable preference, `agora profile suggest [--repo R] TEXT`
posts a diff in chat and in Profile at the end of the turn. Approve or reject it in Profile,
or reply `yes` immediately after the diff when there is only one pending suggestion.
`agora config profile_updates auto` applies future suggestions immediately and posts a
short confirmation. The default is `ask`. The operator can save edits directly in Profile
or with `agora profile set`. Profiles, approval mode and pending suggestions survive restarts.

Write repo rules in plain language, such as “Never merge this repo” or “Run `make test`
before pushing.” The orchestrator follows these rules when deciding what work to do and
what to ask of a worker.

## Memory: why it never forgets

The harness, not the model's context, owns what must last. Every orchestrator turn
starts with a block built from the database as it is now:

- all standing directives, word for word;
- one line per memory, newest first (`agora recall` gives the full text);
- the open items with their state and waiting reason;
- at the start of a session, the last few chat lines.

The block is bounded to 1500 tokens (estimated at four characters a token). Directives
together may take 700 and are refused beyond that; memories and items that do not fit are
counted (`+212 more: agora recall`). A new session starts after a daemon restart, after
`max_session_turns` turns (default 40, the harness's own compaction) and when the engine
lost the session (unless the lost turn had already used a tool: then the failure is
reported instead of doing things twice). Because the block is in front of every turn, an
engine that compacts a long session by itself takes nothing away.

## Helpers and messages

The orchestrator and workers share Pneuma's bus. Address them as `orchestrator`
and `item-4` (for item #4). Workers ask the orchestrator to queue more work by
message. The orchestrator answers simple questions directly. It queues reviews,
tests, investigations and coding, then returns to chat. Agora delivers outcomes on a later turn.

If an orchestrator turn fails, pending events stay in the inbox across restarts.
Agora retries in order after three seconds and doubles the delay up to five
minutes. If that last retry fails, or a failed turn used tools, Agora pauses
automatic retries and tells you in chat. Check any work already done and send
a message to wake the inbox. Failed operator requests need to be resent.
A new message can also wake the inbox during backoff.

Only workers start helpers and wait for them. For example, a worker can run

```sh
pneuma send orchestrator "Please queue a follow-up for the mobile layout"
id=$(pneuma run --detach --engine codex --model gpt-6.2-sol --effort high "Review the form")
pneuma send "$id" "Check keyboard navigation too"
pneuma wait "$id"
pneuma inbox
```

A turn starts for an operator message, an item outcome (succeeded, failed,
blocked or cancelled), a shipping problem or a message to `orchestrator`.
This includes final reports from its helpers. Agora waits 100 ms to group nearby
messages, then reads them in inbox order. A turn takes up to 128 messages or
64 KiB of text. A larger single message goes through intact on its own.
The rest, including arrivals during a turn, wait in SQLite for the next turn.
If shutdown interrupts a turn, the next daemon reads its unanswered batch again.

Worker helper registrations appear in the web item log and in `agora show ID`
under `run_notes`. Registrations and progress updates stay out of the inbox.
Each turn already includes a compact view of open items and their current activity.
Final usage includes the whole helper tree. Existing items without an effort and
the orchestrator default to `high`.

## The queue

`src/planner.rs` is a pure function: the queue's state in, decisions out. Every tick it
decides for each waiting item whether it starts, and otherwise records why not:

- highest priority first, then oldest; an item that must wait holds nobody back;
- `--after` and `--stack` items wait for their dependencies, and are `blocked` when one
  failed or was cancelled (retrying the dependency unblocks them);
- at most `max_agents` workers (default 2), one `--heavy` item at a time, one item per
  `--onto` branch, and no further start while the 1-minute load is above `max_load`
  (default: the CPU count) and an agent is already running.

A worker starts with its item brief as the user message in Pneuma. On success, Agora
reports the commit shipped in this attempt and any changes left in the worktree.
The completion event, `agora show` and a new pull request use the same summary.
The report and PR keep the worker's earlier notes under “Worker notes before shipping”.
A follow-up that ships nothing new keeps the previous `commit_sha` on the item.

A fresh retry on a generated branch resets its commits after checking the worktree.
Resolve uncommitted changes, including ignored and untracked files, before starting
over. A refusal at that check keeps the old session available for a normal retry.
After shipping, Agora removes the worktree when only disposable output remains.
A Git-ignored Cargo `target/` with its standard `CACHEDIR.TAG` qualifies, as do
other tagged cache directories and recognized ignored compiler outputs. Unknown
ignored files, including local configuration, keep the worktree on disk.

For a small follow-up, the orchestrator can run
`agora retry 4 --message "Also handle the empty case"`. The worker gets the new
request in its saved session on the same branch. Agora can reuse the worktree when
only ignored files or excluded untracked outputs remain. Resolve other changes
before sending a new message. Agora checks the original PR before queueing and
again before pushing. Merged, closed or changed PRs are refused.

If the follow-up fails or is cancelled, the item stays succeeded with its last
delivery and report. `agora show 4` gives the reason. You can still merge the PR,
continue that request with `agora retry 4`, or send a replacement with `--message`.
Usage totals include every attempt. Time and spend limits apply to each run.
If a Pneuma client or Agora stops after the worker reports its session, Agora
checks the bus for final usage, including helpers, before reusing the worker name.
If the matching result is unavailable, Agora keeps the last live usage.
On resume, Agora subtracts the agent's previous usage from Claude session
results and from Codex token counts that Pneuma flags as cumulative. Live
Claude messages before a result and ordinary Codex and agy counts cover just this run.
Helper usage counts once per run. Claude saves its session counter only when
an invocation ends, so a run stopped by a time limit can be missing from later
results. Agora keeps those unreported tokens apart. A priced result covers either
the whole session count or only the reported part, plus this turn's streamed
messages; Agora subtracts the larger base that fits, counting each run once.
Pneuma R7 does not label Claude's fallback when a result omits model totals.
When neither base fits, the result counts as new.
Without enough stream data, a turn-only report can still look cumulative.

For older items without a checkpoint, Agora first looks for the worker's own
usage on the bus or in its journal. Subtracting the whole item total could
hide a spend-limit breach because that total can include helpers and other
sessions. If the history is missing, Agora logs a warning and subtracts only
verified usage, possibly zero. The next cumulative result can then count some
earlier usage again and trip the limit. Historical totals stay unchanged.

If the session is gone, use `agora queue --onto '#7'` with a new brief for an open PR,
or queue a new item from the base after a merge. A follow-up cannot use `--fresh`.
If a failed request left local commits or edits, resolve them before reusing the
branch with another worker. Stacked items start from the last successful delivery.

When a worker finishes successfully with changes and no new commit, Agora uses Git's
configured identity, hooks and ignore rules to commit the worktree. If the worker
staged changes, Agora commits the staged version and keeps the unstaged edits in the
worktree. A worker can also make its own commits and leave other changes in the
worktree. The item result reports how many files it kept and where. A worker that
changed nothing succeeds with its report.

When the worker leaves the index empty, Agora stages the tracked edits and
deletions plus new files from a single Git status check. It leaves common
[cache directories and compiler outputs](src/ship/changes.rs) on disk, including
`node_modules`, `.pytest_cache`, Python bytecode and Java class files.
An output-only run creates no commit. Stage or commit intended outputs explicitly.

Use Git ignore rules for project-specific builds. Agora includes new files in
`build`, `target`, `coverage` and `dist` unless they match an output rule.
These directories can contain source, lockfiles and assets. After a push,
if Git cannot check the remaining changes, Agora reports the pushed commit
and the inspection error and skips cleanup.

Automatic commits use a detached Git HEAD before updating the item's branch. If the
effective Git configuration or hooks directory differs in that context, Agora keeps
the worktree and reports that the changes need an explicit commit.

When the daemon ships, it refuses when any commit the push would
publish (all that `origin` lacks, also ones from before the run) has an author or
committer other than Git's configured identity for the registered checkout. Git can
use global or system config when the repository has no local identity. If Git has no
configured identity, set it with `git config user.name ...` and `git config user.email ...`.
Agora pushes the commit it checked and opens the pull request with
`gh` (`push` delivery only pushes, `local` leaves the branch in your repository). The
commit it records is the SHA it shipped.

With `--onto SHA`, Agora resolves a local commit (full or unambiguous abbreviated
SHA) when queuing and starts the item's own branch at that commit. A matching
local or origin-tracking branch name takes precedence. Upgrade the daemon and CLI
together before using commit targets: an older daemon fails these items as a missing
branch, and an older CLI queues the SHA as a branch name that the daemon then fails.

An `--onto BRANCH` item starts from the branch as you and `origin` have it. Divergent
histories, operator checkouts and locked worktrees require manual reconciliation.
If an earlier Agora item still holds the branch, Agora releases it for the next
worker. A kept worktree stays at its original commit with its index and files intact.
When that worktree's directory was deleted by hand, Agora prunes only its Git entry.
Retrying that item reattaches it when the branch still points to the same commit.
If the branch has moved, Agora reports the path so the edits can be reconciled.

With `--onto #N`, Agora selects an open, same-repository pull request on `origin`
and records its base. A push updates that pull request, which is also the target of
any later `agora merge`.

A worker can rebase a selected PR or a follow-up onto its current base on
`origin`, by any method (`git rebase`, `git pull --rebase`, reset and cherry-pick).
Agora checks the result: the branch must build on the current base, and one of its
commits must hold the PR’s changes as `git merge-tree --write-tree` (Git 2.38+)
replays them. A resolution can differ from Git’s merge on conflicted paths. Review
fixes can come before or after the rebase. If the replay can’t be verified, Agora
stops delivery and keeps the worktree.

The worker can push the rebase itself. Agora can also push with a lease on the
exact PR head fetched for the review, even when the local branch started ahead.
A different remote head stops delivery. Use the item that shipped the new head
for `agora merge` or as the parent of a new stack. Restoring the original head
doesn’t make the old item mergeable again after a newer delivery.

For “get PR #42 merge-ready”, the orchestrator queues one item with `--onto '#42'`.
The worker reviews the PR, fixes issues, runs tests and reports whether it’s ready and
why. The orchestrator reads the verdict with `agora show ID` and reports back.
A request for readiness alone never authorizes a merge. If the operator asks in chat
and repo rules allow it, merge only the item that shipped the reviewed head.
A review with no changes ships no commit of its own. For example, if item 7 shipped
that head, ask for “merge item 7” in chat. The merge command treats `#42` as an
item number, even in “merge PR #42”.

Limits per run: `--time-limit` (off by default, 0 for none) covers the
agent's run, not the delivery after it; `--spend-limit` (off by default) is checked
against the cost the engine reports, during the run and at its end. A trip fails the item
and is recorded as a `limit` event, as is a spend limit the engine gave no cost for.
A timed-out item keeps its worktree, session and partial notes; `agora retry` continues it.

Stopping the daemon stops its agents and puts their items back in the queue; the next
start resumes them in the same worktree and session. After a crash the next daemon first
stops the agents the dead one left behind.

## Safety

Only these, and nothing else is policed:

- **Subscription login.** `git`, `gh` and the CLIs
  use their own logins. An `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `CODEX_API_KEY`,
  `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GENAI_USE_VERTEXAI` or `AGY_ADC_AUTH` in
  the daemon's environment is kept from every process it starts, so agents work on the
  subscription login. Text from agents and commands is stripped of anything shaped like
  an access token before it enters Agora's chat or logs.
- **Identity.** Nothing is pushed unless every new commit is by the repository's own git
  identity.
- **Merge only on the operator's word.** `agora merge` needs their quoted words from the
  chat, recent enough to be about that item; the API has no merge.
- **Isolation.** Each item works in its own worktree and branch; your checkout is only
  fetched into.
- **Limits.** The agent cap, the load guard, and per-item time and spend limits.
- **Loopback by default.** The API listens on 127.0.0.1. A reverse proxy's origin
  must be explicitly allowed.

Agents run as your user with their permission prompts off (that is how Pneuma runs the
CLIs), so these rules guard against mistakes, not against an agent set on breaking them.

## The web app

`agora serve` serves it at <http://127.0.0.1:7420>. It is built into the binary and uses
only the API below.

![The chat beside the agents at work](docs/screenshots/redesign/after/desktop-light-chat.png)

- **Chat** with the orchestrator is the main view. Messages and tool calls appear
  as the turn unfolds. Type `/` for commands
  (`/calm`, `/status`, `/cancel 3`, `/directive ...`, `/help`).
- **Live work** beside Chat shows active workers and the reasons other items are waiting.
  Open a worker to see its item, or open **Agents** for the orchestrator, workers and
  their helpers. Expand **Messages** to read a thread. The activity marks slow down
  while an agent thinks and stop when it has been quiet for five minutes.
- **Queue** groups running, waiting, finished and failed items on a board or in a list.
  An item's page has its brief, live log, diff, pull request, cost and time, and
  Cancel and Retry when available.
- **Memory** and **Directives** list what lasts, and let you forget, add and clear.
- **Profile** edits global and repo preferences, reviews pending diffs and sets approval mode.
- **Usage** shows each subscription's 5-hour and weekly limits, whether the current pace
  runs out before the reset, and spend and limits over the last 7 or 30 days (see below).
- **Calm** (the switch, or `/calm on`) makes the orchestrator report only outcomes,
  blockers and decisions in chat. Agent activity, details and motion stay the same.
  The system’s reduced motion preference stops animation.

### Subscription usage

`/usage` in chat (or `agora chat /usage`) and the **Usage** tab show what Claude, Codex
and agy report about their subscription limits. Agora asks each provider's own usage
source: the usage endpoints of Claude Code and Codex with their saved logins (read only;
Agora never refreshes a login), and `agy usage --json`. No agent is started or contacted.
A provider without a login or CLI shows as not available, with the reason.

`agora serve` records a check every 15 minutes (`--usage-every MINUTES`, `0` for none)
and keeps 35 days. `/usage` and the tab reuse a check from the last 5 minutes.
The pace is the average rate since the window began; Agora calls it from 5% of the window.
Each bar turns red at 90% used. Below that, green means the limit should last until
reset. Amber means the share used exceeds the share of time elapsed, and the note
says how early the limit may run out. Gray means there is no pace estimate yet.
Spend is the cost the engines reported for Agora's own items, by the day they finished.

Light and dark follow the system until you choose one. On a phone the sections move to
the bottom of the screen and the agents become a strip above the chat.

The app uses plain HTML, CSS and JavaScript modules in `web/`. It needs no build step
or external services. The binary includes Inter and IBM Plex Mono alongside the app.
`agora serve --web web` serves the files from disk so an edit shows on the next reload.

To see it at work without a model, `scripts/demo.sh [PORT [SERVE OPTIONS]]` starts a
throwaway Agora (two small git repositories, scripted agents, nothing leaves the machine)
and prints the address to open; the port defaults to 7421, and `scripts/demo.sh 7421
--web web` serves the files from disk. The demo records no usage in the background;
opening **Usage** there reads your own subscription usage. `AGORA_BIN` names the binary (default
`target/debug/agora`, built if missing) and `AGORA_DEMO_DIR` the directory to use, which must
be new or empty (default a new temporary one). Ctrl-C stops it. More pictures are in
[the redesign gallery](docs/screenshots/redesign/).

### Open it from another device (tailnet)

On the Agora machine, replace `agora.example.ts.net` with its full Tailscale DNS
name. Run Agora in one terminal and Tailscale Serve in another. [Tailscale Serve docs](https://tailscale.com/docs/reference/tailscale-cli/serve)

```sh
agora serve --allow-origin https://agora.example.ts.net
tailscale serve 7420
```

Open that HTTPS address from your phone while it is on the tailnet. Agora still
listens on 127.0.0.1. **Never use `tailscale funnel`.** Funnel exposes Agora to the
public internet, and Agora has no login. Restrict Serve access to trusted devices.
[Tailscale Funnel docs](https://tailscale.com/docs/features/tailscale-funnel)

Repeat `--allow-origin` for multiple origins. Alternatively, set a comma-separated
list in `AGORA_ALLOW_ORIGIN` or save it with
`agora config allow_origin 'https://agora.example.ts.net'` and restart Agora. The
flags override the environment variable, which overrides saved config. Use exact
`http(s)://host[:port]` values with any non-default port and no trailing slash or
wildcard. Host names are case-insensitive.

## API

HTTP and WebSocket on 127.0.0.1: chat, items, their logs and diffs, live agents, memory,
directives, profiles, events. See [docs/api.md](docs/api.md). `/calm` and `/status` are chat
commands the harness answers itself.

## Release benchmark

Before releasing Agora or Pneuma, [run the manual benchmark](bench/README.md) against the
candidate builds. It compares Agora, Pneuma, Claude Code and Codex on the same 12 pinned
Terminal-Bench tasks. No pull request or merge runs it.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Run the browser regressions with `node --test tests/web-ui.test.mjs` (Node and Chromium).
Set `CHROMIUM` to use a different Chromium binary.

The demo and tests use Python 3 for a scripted bus. The default tests use
`tests/fake/pneuma` to run commands from a scripted prompt. They exercise queueing,
local Git delivery and pull requests against a fake `gh`. To include the real
Pneuma server tests with scripted `claude` and `codex` binaries, run the following
from a shell outside any agent session.

```sh
AGORA_TEST_PNEUMA=/path/to/pneuma cargo test -- --include-ignored
```

| File | Holds |
| --- | --- |
| `src/planner.rs` | The queue's rules. |
| `src/daemon.rs` | The loop: recover, plan, start agents, feed the live stream. |
| `src/worker.rs`, `src/ship.rs` | An item's run; identity check, push, pull request, merge. |
| `src/orchestrator.rs`, `src/context.rs` | The orchestrator's turns; every prompt Agora writes. |
| `src/store.rs`, `src/items.rs`, `src/memory.rs` | The SQLite file. |
| `src/pneuma.rs`, `src/bus.rs` | Running agents and following the shared Pneuma server. |
| `src/api.rs`, `src/chat.rs`, `src/cli.rs` | HTTP/WebSocket, chat commands, the `agora` command. |
| `src/web.rs`, `src/log.rs`, `src/diff.rs` | Serving the web app; an item's log and diff. |
| `web/` | The web app: `app.js` routes, `state.js` follows the live stream, one module per view. |
| `scripts/demo.sh`, `scripts/demo-pneuma` | The demo: a scripted stand-in for Pneuma. |
