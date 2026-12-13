# agora

One orchestrator you talk to, a work queue, and a memory that outlives every session.

You chat with a single orchestrator agent. It turns what you ask into work items; each
item gets one worker agent in its own git worktree; the daemon delivers the work
as a pull request by default. Agents run through [Pneuma](https://github.com/devGunnin/pneuma)
(Claude Code or Codex, on their subscription logins) and are left to work as they see fit:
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

Agora requires Pneuma R7, from Pneuma main at
[`d53b46b`](https://github.com/devGunnin/pneuma/commit/d53b46b447f8d3f5de1c7aa768bfcba20def6d76)
or later, for `serve --state` and reusable run names. Agora starts one local server,
restarts it if it exits and stops it after the agents. Its URL in `PNEUMA_BUS` grants
access to run jobs on this machine. Keep it private.

## The orchestrator and its tools

The orchestrator is one agent in one conversation. Its base system prompt is under 600 tokens
(`ORCHESTRATOR_PROMPT` in `src/context.rs`); its tools are the `agora` command in its own
shell:

| Command | What it does |
| --- | --- |
| `agora queue --repo R --title T --brief TEXT --engine E --model M --effort X` | Queue an item with an explicit worker choice. Options: `--priority N`, `--after ID,ID` (run after these succeeded), `--stack ID` (build on that item's branch), `--onto BRANCH\|#N` (work on an existing branch or on pull request N's; never the base branch), `--heavy`, `--time-limit SECS`, `--spend-limit USD`, `--key K` (idempotency). `--brief -` reads stdin. |
| `agora list [--all]`, `show ID`, `status`, `repos` | Read the queue. |
| `agora cancel ID`, `retry ID [--fresh]` | Stop an item (until its delivery has begun); run it again, continuing its work or (`--fresh`) from the start, without what it did before. |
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
message. They can choose and start their own helpers directly.

```sh
pneuma send orchestrator "Please queue a follow-up for the mobile layout"
id=$(pneuma run --detach --engine codex --model gpt-6.2-sol --effort high "Review the form")
pneuma send "$id" "Check keyboard navigation too"
pneuma wait "$id"
pneuma inbox
```

Agora feeds messages to `orchestrator` and worker helper registrations into the
next turn. Final usage includes the whole helper tree. Existing items without an
effort and the orchestrator default to `high`.

## The queue

`src/planner.rs` is a pure function: the queue's state in, decisions out. Every tick it
decides for each waiting item whether it starts, and otherwise records why not:

- highest priority first, then oldest; an item that must wait holds nobody back;
- `--after` and `--stack` items wait for their dependencies, and are `blocked` when one
  failed or was cancelled (retrying the dependency unblocks them);
- at most `max_agents` workers (default 2), one `--heavy` item at a time, one item per
  `--onto` branch, and no further start while the 1-minute load is above `max_load`
  (default: the CPU count) and an agent is already running.

A worker starts with its item brief as the user message in Pneuma. Agora uses the
worker's final reply as the item report and the description of a new pull request.

### Follow-up

When a worker's run succeeds, the orchestrator reads its reply, with the brief, the repo's
rules, its directives and the state of the worktree, and decides from that what the item
still needs. Its message goes into the worker's own session: ask for a commit or evidence,
send it back to unfinished work, answer a question. The worker replies, and this repeats
until the orchestrator declares the item delivered. It runs as its own session per item,
with the orchestrator's engine, model and effort, so your chat is not held up. A failed or
cancelled run gets no follow-up.

`agora config follow_up_limit` caps the messages per run (default 3; `0` turns follow-ups
off). At the cap, on a failed or timed out follow-up, or over the item's spend limit, the
item ships as it is, with a note in its report. A follow-up turn of the worker stops after
the item's time limit and at most 30 minutes; the orchestrator's read after 10 minutes.
The item's `follow_up` field and its page show the number of exchanges and what the first
turn, the follow-up turns and the orchestrator each used.

When a worker finishes successfully with changes and no new commit, Agora uses Git's
configured identity, hooks and ignore rules to commit the worktree. If the worker
staged changes, Agora commits the staged version and keeps the unstaged edits in the
worktree. A worker can also make its own commits and leave other changes in the
worktree. The item result reports how many files it kept and where. A worker that
changed nothing succeeds with its report.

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

An `--onto` item starts from the branch as you and `origin` have it; when the two have
diverged it fails instead of dropping either side, and it also fails when the branch is
checked out in another worktree (git's own rule). With `--onto #N`, Agora selects an
open, same-repository pull request on `origin` and records its base. A push updates that
pull request, which is also the target of any later `agora merge`.

Limits per run: `--time-limit` (off by default, 0 for none) covers the
agent's run, not the delivery after it; `--spend-limit` (off by default) is checked
against the cost the engine reports, during the run and at its end. A trip fails the item
and is recorded as a `limit` event, as is a spend limit the engine gave no cost for.

Stopping the daemon stops its agents and puts their items back in the queue; the next
start resumes them in the same worktree and session. After a crash the next daemon first
stops the agents the dead one left behind.

## Safety

Only these, and nothing else is policed:

- **Subscription login.** `git`, `gh` and the CLIs
  use their own logins. An `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` or `CODEX_API_KEY` in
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

![The chat beside the agents at work](docs/screenshots/desktop-light-chat.png)

- **Chat** with the orchestrator is the main view. Its reply appears as it is written:
  each message and each tool it runs, while the turn is still going. Type `/` for the
  commands (`/calm`, `/status`, `/cancel 3`, `/directive ...`, `/help`).
- **Agents** shows who is working on what. Every agent has a band along which a thread
  runs while it works: slow and blue while it thinks, fast and yellow while a tool runs,
  green when it shipped, broken and red when it failed, and paused once it has been
  silent for five minutes. Each card shows the engine, model and effort, with chips
  for helpers. Expand Messages on a card or helper to see its thread, even in calm mode.
- **Queue** is the board (waiting with the reason, running, done, failed). An item's page
  has its live log, its diff, its pull request, cost and time, and Cancel and Retry.
- **Memory** and **Directives** list what lasts, and let you forget, add and clear.
- **Profile** edits global and repo preferences, reviews pending diffs and sets approval mode.
- **Calm** (the switch, or `/calm on`) makes the orchestrator report only outcomes,
  blockers and decisions, and makes the page hold still: no motion, one line per agent.
  A system set to reduce motion gets the still page always.

Light and dark follow the system until you choose one. On a phone the sections move to
the bottom of the screen and the agents become a strip above the chat.

The app is plain HTML, CSS and JavaScript modules in `web/`: no framework, no build step,
no fonts or scripts from elsewhere. That keeps it small (about 95 kB before compression)
and lets it ship inside the one binary. `agora serve --web web` serves the files from
disk instead, so an edit shows on the next reload.

To see it at work without a model, `scripts/demo.sh [PORT [SERVE OPTIONS]]` starts a
throwaway Agora (two small git repositories, scripted agents, nothing leaves the machine)
and prints the address to open; the port defaults to 7421, and `scripts/demo.sh 7421
--web web` serves the files from disk. `AGORA_BIN` names the binary (default
`target/debug/agora`, built if missing) and `AGORA_DEMO_DIR` the directory to use, which must
be new or empty (default a new temporary one). Ctrl-C stops it. More pictures are in
[docs/screenshots](docs/screenshots).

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

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Run the browser regressions with `node --test tests/web-ui.test.mjs` (Node and Chromium).
Set `CHROMIUM` to use a different Chromium binary.

The demo and tests use Python 3 for a scripted bus. The tests call no model. `tests/fake/pneuma` stands in for Pneuma and obeys directive
lines in the prompt, so an end-to-end test is: the operator's chat message makes the
orchestrator run `agora queue`, the worker commits, the daemon pushes to a local bare
remote and opens the pull request with a fake `gh`. One ignored test runs the same flow
through the real Pneuma with a fake `claude`:

```sh
AGORA_TEST_PNEUMA=/path/to/pneuma cargo test --test e2e -- --ignored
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
