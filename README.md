# Aeon

One orchestrator you talk to, a work queue, and a memory that outlives every session.

You chat with a single orchestrator agent. It turns what you ask into work items.
Each worker gets its own Git worktree and can return a report or deliver changes
by commit, push or pull request. The daemon records the result. Agents run through
[Tau](https://github.com/devGunnin/tau) (Claude Code, Codex or agy, on their
subscription logins) and decide how to do the work.

```
you ── chat ──▶ orchestrator ── aeon queue ───▶ queue ──▶ worker (own worktree) ──▶ commit, push, PR
                     ▲   ▲                                         │                        │
                     │   └──── tau send orchestrator (stuck) ──────┘                        │
                     └──── outcome, one line ◀──── daemon: records the head, notes gaps ────┘
```

## Install

On Linux x86_64 (glibc) or macOS arm64, install Aeon v0.1.13 and Tau v0.1.4 together.
The script checks both SHA-256 sums before replacing either binary in
`~/.local/bin`. It needs `curl` and either `sha256sum` or `shasum`.

```sh
script=$(curl -fsSL https://raw.githubusercontent.com/devGunnin/aeon/v0.1.13/install.sh) &&
  sh -c "$script" &&
  export PATH="$HOME/.local/bin:$PATH"
```

Add the `export` line to your shell profile to keep it across sessions.
For optional hands-free voice on Linux x86_64, [install Talk separately](#talk).
To build Aeon from source, use Rust 1.89+ and `cargo install --locked --path .`
with Tau v0.1.4 on `PATH`.

## Quickstart

Install Git and sign in to Claude Code (the default orchestrator). For pull
requests, also sign in with `gh auth login`. Use a trusted checkout where agents
can run commands unattended. Replace `~/code/web` with its path.

```sh
tau models
aeon repo add web ~/code/web --base main --delivery pr
aeon serve
```

Open <http://127.0.0.1:7420> or run `aeon chat "Summarize the web repository"`
in a second terminal. Use `--delivery local` during setup to keep work local.

A new home opens in [setup](#setup), which checks your agent logins and takes a few
minutes. You can skip it. If you or someone else already has a profile you like, setup
can start from its [profile pack](#profile-packs).

State lives in one directory, `$AEON_HOME` (default `~/.local/share/aeon`): the SQLite
file `aeon.db`, Tau's private `bus.jsonl` journal, the items' worktrees and the
orchestrator's working directory. Keep the journal private. It contains raw prompts,
results and messages.
Use `aeon serve --tau PATH` or `$AEON_TAU` to select a specific Tau binary.

Aeon starts `tau serve --state FILE`, restarts the server if it exits and stops
it after the agents. Its URL in `TAU_BUS` grants access to run jobs on this
machine. Keep it private.

On Linux, Aeon adds `--cleanup tree`. Tau kills and reaps remaining descendants
when each engine exits, including background servers in new sessions. This
requires `/proc/thread-self/children` in the current PID namespace.
See the [process cleanup regression](docs/process-cleanup.md).
With a Tau that has the stop hook, a worker that ends its turn while processes
outside its CLI's session are still running is shown them once and asked to
wait for any it needs. If cleanup then stops some, the item keeps its work and
the orchestrator's warning names them and suggests `aeon retry ID --message TEXT`.

On macOS, Tau uses process groups. Detached processes can outlive a run,
and a daemon crash may leave Tau running. Stop Aeon with Ctrl-C before
restarting.

### The signal guard

A cleanup bug in an agent's code or tests can call `kill(-1)` by mistake, for example
through `killpg(1)`. That signals every process you own: it can end your desktop
session, Aeon and all its jobs. On Linux, an optional guard refuses that one call. It
is off by default because it costs agents `sudo`. To turn it on, restart Aeon after:

```sh
aeon config signal_guard on
```

The call then fails with `EPERM`, and only the program that made it has to cope. This
holds for the agents Tau runs and everything they start. Signals to a process or a
process group, SSH, `systemctl --user` and the process list work as before.

The cost: the kernel only accepts such a filter together with `no_new_privs`, so agents
cannot use `sudo` or any other program that raises its privileges. That includes
`newuidmap`, so rootless Podman likely fails too (untested).

If the filter cannot be installed, Aeon says so on stderr and runs without it. It guards
against an accident and is no sandbox. It does not stop `pkill -u "$USER"`, which
signals each process by its PID, a 32-bit program, or a process another service
starts for the agent (`systemd-run`, Docker). The setup assistant, which has no tools,
runs without it. So does everything on macOS and on processors other than x86-64 and ARM64.

## The orchestrator and its tools

The orchestrator is one agent in one conversation. Aeon budgets 625 estimated tokens for
its base system prompt (`ORCHESTRATOR_PROMPT` in `src/context.rs`). The orchestrator runs
the `aeon` command in its own shell.

| Command | What it does |
| --- | --- |
| `aeon queue --repo R --title T [--brief TEXT] --engine E --model M --effort X` | Queue an item with an explicit worker choice. The title supplies the scope if the brief is empty. Options: `--priority N`, `--after ID,ID` (run after these succeeded), `--stack ID` (start at that item's recorded commit), `--onto BRANCH\|#N\|SHA` (work on an existing branch or PR, or start a new branch at a commit), `--heavy`, `--time-limit SECS`, `--spend-limit USD`, `--key K` (idempotency). `--brief -` reads stdin. |
| `aeon list [--all]`, `show ID`, `status`, `repos` | Read the queue. |
| `aeon cancel ID`, `retry ID [--fresh]` | Stop an item (until its delivery has begun); run it again, continuing its work or (`--fresh`) from the start, without what it did before. |
| `aeon retry ID --message TEXT` | Send a correction to a failed worker or follow up on a success in the same session and branch. |
| `aeon notify TEXT` | Message the operator now. |
| `aeon ask [QUESTION] [--item ID\|--repo R [--pr N]] [--merge] [--note TEXT] [--blocks ID,ID]` | Put a question in the operator's [inbox](#the-inbox). `--merge` asks to merge the item. `--note` is for what nobody could find in the item, its diff or the pull request. `--blocks` names other items that need the answer: those still in the queue wait for it. Open items that depend on the item are found without it. The same open question twice is one card: what the second adds to `--blocks` and `--note` goes on it. |
| `aeon cards [--all]`, `card show ID`, `card withdraw ID [WHY]` | List the open cards, read one, or take back one that stopped mattering. |
| `aeon card preferences [TEXT\|-]` (`prefs`) | Print or replace how you want [cards made](#your-card-agent). `""` clears it. |
| `aeon merge ID [--asked QUOTE] [--reviewed-by ID]` | Merge an item's recorded head or, for a PR, the current head named by a succeeded independent review item in the same repo. Needs no quote once the operator answered Merge on the item's card, for exactly that commit, or while the repo's profile holds a [standing merge authority](#standing-merge-authority) they approved. Otherwise refused unless `QUOTE` is the operator's own words, a whole chat message or 8+ characters copied from one, no older than the request the item came from. A directive authorizes no merge. A message that names items (`#3`, `item 3`) speaks for those only, one that names another registered repo counts only if it names the item, and words a merge already answered do not carry over to items queued later. A pull request is merged with `gh`, and only while it still ends at the recorded or explicitly reviewed commit. Use `--reviewed-by ID` with the independent review item that recorded the current full head SHA on this pull request or named it in its worker report. If the head differs from the author's recorded commit, the review must have succeeded after the author's last delivery. Aeon checks the SHA evidence and names the matched commit or report line in the merge reply. The orchestrator reads the review verdict and decides whether it is merge-ready. Operator consent is still required for that commit; an earlier refusal requires a subsequent operator quote. After a Merge on a card it has to go into the branch the card showed; on quoted words a PR retargeted to another base merges, and the reply names that base. Without a PR the repo's base branch is fast-forwarded to the item's branch. |
| `aeon remember TEXT [--replaces ID]`, `forget ID`, `recall [QUERY]` | Facts and decisions. |
| `aeon directive set TEXT [--replaces ID]`, `directive clear ID`, `directive list` | Temporary instructions, in the operator's words. See [what goes where](#what-goes-where). |
| `aeon wakeup in 30m NOTE`, `wakeup at 14:00 NOTE`, `wakeup every 1h NOTE`, `wakeup list`, `wakeup cancel ID` | Wake the orchestrator later. When one is due and no turn is running, Aeon posts `Wakeup wN: NOTE` as an event, which starts a turn. A wakeup that comes due during a turn fires once that turn ends. A recurring wakeup that misses runs fires once, then keeps its schedule. Spans are `s`, `m`, `h` or `d`; `at` is the next local `HH:MM`. Wakeups are kept in `aeon.db` across restarts. |
| `aeon profile show\|set\|suggest\|withdraw [--repo R]` | Read or update the operator profile. `set` and `suggest` take the full Markdown or `-` for stdin; `withdraw` drops the pending suggestion. |
| `aeon vision show --repo R` | Read this repository’s approved Vision. Version 0 means no Vision yet. |
| `aeon vision propose --repo R --base N --rationale WHY --tradeoffs COSTS TEXT` | Orchestrator only. Send the full Markdown or `-` for stdin. The Inbox shows the change against version N. |
| `aeon context` | Print the session start again. |

Aeon checks `tau models` in the background. Each turn uses the latest available list.
The first list in a session shows the worker choices. Later turns show only models
the orchestrator has not seen for that engine in this session. Tau may fall back to offline
examples when discovery fails. Aeon asks the orchestrator to prefer the latest suitable
version for new work unless directed otherwise. The orchestrator still chooses the model.
Queued and running items keep theirs. If the check fails, the turn continues without it.

When the orchestrator runs `queue` or `retry --message`, the worker receives all
operator messages from the current turn in order, exactly as stored after
redaction. `--operator 1,3` selects the first and third operator messages
in this turn. `--operator 0` leaves them out for unrelated work. The brief, title
or follow-up appears separately. Terminal commands and event-only turns include
no chat. A fresh retry reuses the original assignment.

If a login shell changes which tools are available, agents can use
`PATH="$AEON_PATH" aeon help` to run the server's version.

The operator has the same command, plus `aeon chat TEXT`, `aeon repo add|remove` and
`aeon config [KEY [VALUE]]` (agent cap, load limit, models, default time limit, ...).

## Operator profile

Keep durable preferences in **Profile** in the web app, or edit the Markdown files under
`$AEON_HOME/profile/` by hand. `global.md` lives at a fixed position in the orchestrator's
system prompt. `repos/<name>.md` comes into the conversation when the operator names that
repo or references one of its items, or when the queue reports news for it. Other repos
appear as names in a one-line index. A session gets each of these rules, and the directives,
once and again when they change. Claude Code's system prompt holds them too, and brings them
back when it compacts the conversation. Codex and agy have no system prompt to set. Aeon
writes the same text to `$AEON_HOME/orchestrator/AGENTS.md`, which both read when a session
starts, resumes and compacts (checked with Codex 0.180 and agy 1.6.5). That file holds the
profiles of all repos if they fit. When it changes, the turn says which rules changed or are
gone, and Codex adds the whole file to the conversation again. Rules that do not fit travel in the turn: Claude Code takes 127 KiB, Codex
32 KiB and agy 24 KB. You can keep text of your own below the last line Aeon writes to
`AGENTS.md`; it uses up some of that room. If you keep an `AGENTS.override.md` there, Codex
reads only that one, so Aeon writes to it in the same way. If Aeon cannot read or write the
file (it must be UTF-8), every turn carries the rules instead and
says that those in the file are out of date. The orchestrator reads the repo's rules before
queueing and writes the applicable instructions into the worker's brief. The queue
confirmation repeats the repo rules for the orchestrator. Aeon asks the orchestrator to
condense profiles above roughly 1500 tokens globally or 1000 per repo.

### What goes where

Ask how long the words hold. Phrasing does not decide it: a lasting rule is often said in
passing, in the middle of other work.

| It holds | Store | Example |
| --- | --- | --- |
| On later, unrelated work too | Profile. Global, or the repo's if it is only about that repo | "I want PRs opened with before and after screenshots for UI/UX", "use only claude-code on this machine" |
| As a goal, architectural principle or essential constraint for a project | [Repository Vision](#repository-vision) | "Route planning must work without a network connection" |
| Until this work or a date is over | Directive, cleared afterwards | "Finish this project tonight, I will not be here to answer", "leave billing alone until Friday" |
| As something true or decided, not an instruction | Memory | "We chose Postgres because several writers need it at once" |

When a directive turns out to be a rule, suggest it for the profile and clear the directive
once the profile holds it. Until then the directive keeps applying.

When the orchestrator learns a durable preference, `aeon profile suggest [--repo R] TEXT`
puts a card with the diff in the [inbox](#the-inbox) at the end of the turn. Approve or reject it
there or in Profile. An answer in your own words rejects it and goes to the orchestrator.
Each profile has at most one pending suggestion: a new one replaces it, and
`aeon profile withdraw [--repo R]` drops it.
`aeon config profile_updates auto` applies future suggestions immediately and posts a
short confirmation. The default is `ask`. The operator can save edits directly in Profile
or with `aeon profile set`. Profiles, approval mode and pending suggestions survive restarts.

Write repo rules in plain language, such as “Never merge this repo” or “Run `make test`
before pushing.” The orchestrator follows these rules when deciding what work to do and
what to ask of a worker.

### Standing merge authority

This section in a repo's profile lets the orchestrator merge any item of that repo without a
card or a quote, whenever it was queued:

```markdown
## Standing merge authority

Merge without asking: yes

Merge when you think it is ready, after one independent review.
```

The heading and the line under it have to read exactly so. Aeon does not interpret prose: without
that line, with two such headings or answers, or with item numbers in it, the section grants
nothing. Nor does it check the conditions you add; the orchestrator follows them.

The section counts only while it reads exactly as you last approved it: on its card, which shows
all of it, or by adding it to the profile yourself, in the web app or with `aeon profile set` in
your own terminal. Anyone can write the file, so a section that got there otherwise needs its card,
and `profile_updates auto` still asks about it. Changes elsewhere in the profile leave the approval
alone. The global profile and other repos' profiles grant nothing, and “Not yet” on an item's merge
card outweighs it.

The approval is for the checkout the repo's name stands for. `aeon repo add` with another path, or
`repo remove`, voids it, and a new one does not cover items from before. To end the authority,
delete the section in the web app.

### Profile packs

A pack is your whole profile in one `.tar` of readable files: give it to someone, or take it
to another machine. **Export** under **Profile** offers two kinds:

- **Share with someone**: global, repository and card preferences, approved Visions, and the
  taste settings (the orchestrator's and card agent's model and effort, `merge_method`, `calm`
  and `max_session_turns`).
- **Move to another machine**: the same, plus your memories. Keep this file to yourself.

A pack carries preferences, never permissions, so importing one cannot widen what agents may
do. Repository paths, origins, agent and load limits, time limits, directives, standing merge
authority, items, cards, chat, assets and spend are never written to a pack or read from one.
Neither is `profile_updates`, so a pack cannot let agents change your profile without asking.
The preferences in it are still instructions your agents will follow: read what someone else
wrote before you take it in, and read your own before you publish it.

**Import** shows what the pack would change in your preferences line by line and in your
settings value by value. Memories are only counted. For a Vision it names the repository and
whether a new proposal would go to your Inbox. The text of memories and Visions is not shown.
Nothing is written until you choose:

- **Merge** adds the lines you do not have and leaves your settings alone. It removes and
  rewords nothing.
- **Overwrite** replaces each preference document and setting the pack holds. What the pack
  does not hold stays. A migration pack also removes the memories it does not hold.

Either way a Vision arrives as an Inbox proposal, never as approved text. Preferences and
Visions for a repository are matched by its registered name and skipped if there is none here.
A model and effort apply only if this machine uses the engine they were chosen for. **Undo
import** on Profile puts things back as they were, until you choose **Keep changes** or import
again. It names anything changed since the import and asks before taking that back too; a
Vision proposal you have already answered keeps your answer.

[Setup](#setup) can start from a pack as well. It saves at Review and offers no undo. The
format and the import API are in [docs/api.md](docs/api.md#profile-packs).

## Repository Vision

Vision starts empty. Work can start immediately. Under **Profile**, select a repository
in **Scope** and open **Vision**. The approved Markdown and its history live in
`aeon.db` in this Aeon home, keyed by repository name and checkout path. Aeon creates
no project file and imports no profile text.

The orchestrator proposes lasting direction as the project evolves. You can also draft
an edit here. **Send to Inbox** opens a decision with the exact diff, rationale,
tradeoffs and long-term effects. **Approve** applies only that proposal, even when
Profile updates apply automatically. Ask questions under the card without deciding.
Rejecting or answering in your own words leaves the current version in place.

**History** keeps the decisions and their original drafts. **Restore** proposes the
selected text against the current version. Approval adds a new revision. If another
change lands first, **Revise draft** lets you recover the older proposal and review
a new diff. Unsent edits stay in this page session across scope and tab changes.

The orchestrator sees an index such as `atlas@2/c7` (version 2, approved on card c7).
When you name a repository or item, or an item event or direction answer identifies
one, Aeon includes its approved text on first use in that session and again after a
revision or checkout change. For documents that exceed the turn’s Vision budget,
the orchestrator gets a command to read the full text. It passes workers only the
relevant constraints and reasons. Reviewers can read Vision on demand.

A narrow request alone doesn’t waive an essential constraint. You can explicitly
authorize an exception in chat or the Inbox. If the conflict is unresolved, the
orchestrator asks in the Inbox before proceeding with that part. Other work continues.
The exception applies only within the scope you authorized. Vision stays unchanged.

## The inbox

Everything the orchestrator cannot decide alone is a card in **Inbox**. Its kind says what your
answer does, and nothing about what the card shows:

| Card | Your answer |
| --- | --- |
| Direction: which way to go | Reaches the items that wait for it. They stay in the queue until then. |
| Question from a running worker | Goes back to that worker. |
| Merge | Merge authorizes the commit the card shows, into the branch it shows, and no other. |
| Change to a profile | Approve applies it, Reject drops it. |
| Repository Vision | Approve adopts the reviewed Markdown for that repository. Reject keeps the current version. |

The orchestrator hears every answer too. To add a kind, see `src/cards/kind.rs`.

```
orchestrator ── aeon ask (a referent) ──▶ card ◀── writes, replies ── card agent (small model)
     ▲                                     │ ▲                              │
     │                                     │ └──── you ask, you answer      └─ reads item, diff,
     └──────── one event: your answer ─────┘                                   PR, report, log
```

**The orchestrator hands over a referent and nothing more:** the item or pull request, the open
question in one line, and a note with what only it knows. Aeon starts a small agent for the
card, which reads the rest itself, writes the card, and answers what you ask under it. The
orchestrator runs no turn for any of that. It hears of the card once, when you have answered.
Workers have no inbox: they tell the orchestrator what blocks them, and it decides whether to ask.

**What stands on a card is up to the card agent.** It composes whatever shows this one decision
best, in any order. No part is required, and a thin card simply looks thin:

- A quick explanation, bullets and tables. The agent is asked to recommend a choice on every
  kind of card, explain the tradeoff in its own words and show evidence. A recommendation never
  selects an option or grants permission.
- The same screen before and after, as one comparison; pictures and recordings. They come from the
  item's [asset shelf](#assets), or the card agent fetches them from the pull request.
- Measurements and output of commands. Aeon looks for the quoted words in the worker's report and
  log and says where they were, or that they are only the card agent's word.
- Reasons for and against, of the change or of each way to go; lines of the change.
- A page it builds itself, for what none of these can show: a chart, a timeline, a mock-up. The
  page is a file on the asset shelf and stands on the card in the [same sandbox](#assets), without
  its scripts and with its animations at their end. **Open** runs it in the asset panel.
- Facets, below.

What the agent meant to show and could not says so on the card. So does a card without anything
to see for yourself, with a button to have some looked for; it can be answered all the same. A
merge that changes an interface (Aeon goes by the names of the files) and compares no before with
its after says that too.

**Facets** are the shape of a change at a glance:

| Facet | Says |
| --- | --- |
| Reach | Files and lines changed. Aeon counts them. |
| API | Routes, commands, flags or formats that callers use. |
| Data | Schema, migrations, stored formats, deletions. |
| Access | Secrets, permissions, origins, sandboxing, CI rights. |
| Network | New calls out, listeners, hosts. |
| Prompts | Text that agents read. |
| Packages | Dependencies added, removed or moved. |

Each has a level from 0 (nothing found) to 3 (breaks others or cannot be undone). Click one for
the lines of the diff it was read from. Aeon checks that these lines are in the diff, not that
the agent's words fit them. It also searches the diff itself for signs of each facet, by the
usual names: the card counts the files with a sign that the agent did not cite, and a facet reads
"none seen" only once the agent has accounted for each of them. Even then it is a judgement, not
proof. A line that drops a table or deletes rows must be cited, at level 3 unless marked as a
judgement. Those read **≈**. A facet nobody looked at, or whose claim does not hold, reads **not
checked**. To add a facet, add a row to `FACETS` in `src/cards/facets.rs`.

Beside these the card agent can draw facets of its own, such as cost or lock-in when ways to go are
weighed. Without a line of the diff they are marked as its judgement.

- **Answer** with an option, or in your own words. An answer is final. Agents cannot answer for
  you: on Linux Aeon refuses what they send to its [API](docs/api.md).
- **Where the answer went** is on the card: the items it was told to, and whether each has read it.
  A running worker gets it at its next step, any other with its next run.
- **Ask for another card** under the card: more on it, less, or another way to see it. The card agent
  rewrites it in place. The card then says when it was revised and marks the parts that changed, and
  the rest stays as it was on your screen.
- A card that changes while you read it names what you had picked and asks you to pick again: an
  answer counts only for what the card showed when you gave it. That holds for your own words too.
  Once you have answered, a rewrite still under way is refused.
- On a merge card, tap **Merge** or a choice marked **authorizes this commit, no other**.
  For example, **Merge, add to the release** sends the extra instruction and your approval to
  the orchestrator together. Other choices say **nothing is merged**. Talk cannot give approval.
  Aeon offers the merge once it has read what the commit brings into the branch shown.
  The orchestrator then runs `aeon merge ID`, which finds it. Your last answer about an item
  counts: a later "not yet" takes an earlier permission back. Newer work on the item closes the
  card, and the authorization does not carry over. Words never authorize a merge. If the item
  builds on unmerged work, the card shows that this lands too.
- **What waits** for a card is listed on it, and cards that hold up work come first.
- A card says when its item moved on since it was written, and offers to check again. A card
  whose item was merged or cancelled closes by itself, as does a merge card whose pull request
  was merged or closed on GitHub (Aeon looks once a minute). While other items wait for its answer
  it stays open unless the merge happened, and the orchestrator is told. The orchestrator can
  withdraw a card, which lets them go on.
- If the card agent fails, the card shows the bare question and the reason, and can be answered.

Nothing limits how many cards the orchestrator raises. Up to three card agents run at once, and
one more when you asked something, beside the queue: they do not count against `max_agents` or
`max_session_turns`. Each works in `$AEON_HOME/cards/ID/`, where Aeon keeps the diff the card was
read from.

### Your card agent

**Profile** has a section for the card agent, also linked from the foot of every card:

- **Engine and model** is the same control as the orchestrator's in the chat header: any engine Aeon
  knows, any model or effort you type. The default is Claude Code, `haiku`, `low`. A change applies
  from the next card turn. On another engine a card's agent starts a fresh conversation and is given
  the card as it stands. A model that the engine refuses shows as the reason on the card. In a
  terminal, set `card_engine`, `card_model` and `card_effort` with `aeon config`. For another engine,
  set `card_model` first: an engine is refused while the model is a Claude alias.
- **Card preferences** say how you want cards made, in Markdown of at most 16 KB. Edit them there, or
  tell the orchestrator, which keeps them with `aeon card preferences` and leaves a note in the chat
  when it changes them. Card agents read all of it at every turn. Workers and the orchestrator are
  never sent it. It is one file, `$AEON_HOME/profile/cards.md`. A file you made longer by hand is kept
  whole: card agents go without it, the Aeon log says so, and Profile shows how far over it is. The
  next card turn after you shorten it reads it again.

In the web app, `J` and `K` move through the cards, `1` to `9` choose, `Enter` answers, `R` asks,
`E` opens the evidence and `Esc` goes back.

## Memory: why it never forgets

The harness, not the model's context, owns what must last. Every orchestrator turn
starts with a block built from the database as it is now:

- all directives, word for word;
- one line per memory, newest first (`aeon recall` gives the full text);
- the open items with their state and waiting reason;
- at the start of a session, the last few chat lines.

The block is bounded to 1500 tokens (estimated at four characters a token). Directives
together may take 700 and are refused beyond that; memories and items that do not fit are
counted (`+212 more: aeon recall`). A new session starts after a daemon restart, after
`max_session_turns` turns (default 40, the harness's own compaction) and when the engine
lost the session (unless the lost turn had already used a tool: then the failure is
reported instead of doing things twice). Because the block is in front of every turn, an
engine that compacts a long session by itself takes nothing away.

The Chat header chooses the orchestrator's engine, model and effort (the same settings as
`aeon config orchestrator_engine`). Engines whose CLI is missing or signed out are shown
with the reason, and any model or effort name may be typed. A change applies from the
next turn: a turn in flight finishes as it began. A model or effort change continues the
conversation; an engine change starts a fresh session from the saved state.

The orchestrator keeps answering when its engine is signed out or missing. A turn that
fails before using a tool makes Aeon check the engines, the same check the Chat header
shows. If the selected engine is confirmed signed out or not installed and another engine
is signed in, that engine runs the turn with its general-purpose model (`opus`,
`gpt-6.3-astra` or `gemini-4-neon`), at the same effort or the closest one it lists. It
starts from the saved state, as after any engine change. A system line in chat says so
once, and the Chat header names the engine that answers. Before each later turn Aeon
checks again, and the selected engine takes over as soon as it is ready, which chat says
once too. If the stand-in is out as well, any other engine that is ready takes its place.
A turn runs on each engine at most once, so a login that comes and goes during the turn
cannot use it up while another engine is ready. An inconclusive check changes nothing,
and selecting another engine ends it.

## Helpers and messages

The orchestrator and workers share Tau's bus. Address them as `orchestrator`
and `item-4` (for item #4). Workers ask the orchestrator to queue more work by
message. The orchestrator answers simple questions directly. It queues reviews, tests,
investigations, coding and any other repository work, however small, then returns to chat.
Workers deliver from their own worktrees, not the source checkout. Aeon delivers outcomes on
a later turn.

If an orchestrator turn fails, pending events stay in the inbox across restarts.
Aeon retries in order after three seconds and doubles the delay up to five
minutes. If that last retry fails, or a failed turn used tools, Aeon pauses
automatic retries and tells you in chat. The next event or operator message
wakes the inbox. Aeon flags prior tool use for review. Failed operator requests
need to be resent. Operator messages can also wake the inbox during backoff.

Only workers start helpers and wait for them. For example, a worker can run

```sh
tau send orchestrator "Please queue a follow-up for the mobile layout"
id=$(tau run --detach --engine codex --model gpt-6.2-sol --effort high "Review the form")
tau send "$id" "Check keyboard navigation too"
tau wait "$id"
tau inbox
```

A turn starts for an operator message, an item outcome (succeeded, failed,
blocked or cancelled), a shipping problem or a message to `orchestrator`.
Successful deliveries include up to 1,500 characters of the worker's report,
with `aeon show ID` for longer reports. The operator's chat keeps the short
delivery notice. No scheduled wakeup is needed for completion.
Helper reports also start turns. Aeon waits 100 ms to group nearby
messages, then reads them in inbox order. A turn takes up to 128 messages or
64 KiB of text. A larger single message goes through intact on its own.
The rest, including arrivals during a turn, wait in SQLite for the next turn.
If shutdown interrupts a turn, the next daemon reads its unanswered batch again.

Worker helper registrations appear in the web item log and in `aeon show ID`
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

A worker starts with its item brief as the user message in Tau, followed by one
delivery line for the repo. A review or investigation can finish with a report alone.
For requested repository changes, the worker commits to the item's branch, pushes it
(`push`, `pr`) and opens or updates its pull request with `gh` (`pr`, and any item on a pull request).
A `local` worker delivers requested files, including new outputs, with a commit
on the item's branch. Explicit draft and no-commit requests still apply. A `push`
worker opens no pull request. Orchestrator briefs leave delivery to workers.
Merging stays with the orchestrator.
Aeon includes the worker's final reply in the outcome. Sending a separate
completion message can start a second turn. For mid-run requests, workers can use
`tau send orchestrator TEXT` and wait for a reply with `tau inbox --wait`.
Each message starts a turn as
``[event] item-ID says (reply with `tau send item-ID TEXT` while it runs): TEXT``.
`aeon retry --message` is for items that have already failed or succeeded.
The orchestrator's `tau send item-ID TEXT` reaches a running worker when its current
tool call returns. Codex workers need Tau with
[devGunnin/tau#11](https://github.com/devGunnin/tau/pull/11) for this. Without it,
they see a message only if they run `tau inbox` themselves.

When the worker exits, Aeon records its branch head and checks what the delivery
mode asks for: the branch on `origin` (`push`) or an open pull request at that head
(`pr`, and any item on a pull request). Aeon keeps the work and reports
any missing delivery steps and the number of uncommitted files. The worker's
report follows under “Worker report”. A follow-up with no new commit keeps
the previous `commit_sha`.

Uncommitted local edits stay in the item's worktree, outside the branch tip.
The completion notice points to `aeon show ID` for the saved path. If the changes
need a commit and the worker has a saved session, the orchestrator can ask the
same worker to finish delivery with `aeon retry ID --message TEXT`.

When a review leaves a generated branch unchanged, a stacked item starts at
the review's recorded SHA and targets the review's base branch. Reviews on an
existing branch or PR keep that branch as the child's target.

A fresh retry on a generated branch resets its commits after checking the worktree.
Resolve uncommitted changes, including ignored and untracked files, before starting
over. A refusal at that check keeps the old session available for a normal retry.
After shipping, Aeon removes a clean worktree only when Git reports no local
changes, untracked files or ignored files. Nonempty Cargo `target/` directories
and any other local output keep the worktree. Aeon reports the retained path and
its allocated disk size once at shipping (size is best effort). Final artifacts
remain for operator-approved cleanup.
On Linux, Aeon gives Cargo 1.91 and later workers a private, disposable
intermediate build directory at `<home>/cargo-intermediates/<item>/output/{workspace-path-hash}`.
Retries use the same cache while it remains available; final binaries stay in
`target/` while the worktree exists. An explicit `CARGO_BUILD_BUILD_DIR` overrides the
Aeon default. Aeon skips repositories without Cargo manifests and conservatively
skips checkouts containing Cargo configuration directories, including nested Git
repositories and submodules, and environments with Cargo configuration files
present at worker launch, so explicit build directories and includes stay under
Cargo control.
Hourly housekeeping reclaims only Aeon-created intermediate
caches after 24 hours in a settled state and when no open dependent or branch
user needs the item. A later retry recreates the cache if necessary. Keep user
files and assets in the worktree or asset shelf. Old worktree caches are kept
for operator-approved cleanup. Interrupted private trash directories are kept
for manual inspection.

When a failed worker has a saved session, `aeon retry 4 --message "Fix the failing test"`
resumes it in its worktree with the failure reason and the new instructions.
Cleanup and accounting warnings appear in the outcome and in `aeon show 4`.

For a small follow-up after success, the orchestrator can run
`aeon retry 4 --message "Also handle the empty case"`. The worker gets the new
request in its saved session, worktree and branch, with whatever it left there.

If the follow-up fails or is cancelled, the item stays succeeded with its last
delivery and report. `aeon show 4` gives the reason. You can still merge the PR,
continue that request with `aeon retry 4`, or send a replacement with `--message`.
Usage totals include every attempt. Time and spend limits apply to each run.
If a Tau client or Aeon stops after the worker reports its session, Aeon
checks the bus for final usage, including helpers, before reusing the worker name.
If the matching result is unavailable, Aeon keeps the last live usage.
On resume, Aeon subtracts the agent's previous usage from Claude session
results and from Codex token counts that Tau flags as cumulative. Live
Claude messages before a result and ordinary Codex and agy counts cover just this run.
Helper usage counts once per run. Claude saves its session counter only when
an invocation ends, so a run stopped by a time limit can be missing from later
results. Aeon keeps those unreported tokens apart. A priced result covers either
the whole session count or only the reported part, plus this turn's streamed
messages; Aeon subtracts the larger base that fits, counting each run once.
Tau R7 does not label Claude's fallback when a result omits model totals.
When neither base fits, the result counts as new. So does a session cost below the last one:
Claude's cost counter can restart on a resume.
A Claude run that is stopped reports no price. Aeon then reads the session cost that Claude
Code saves in its own transcript on exit. If there is none, the item's log says so.
Without enough stream data, a turn-only report can still look cumulative.

For older items without a checkpoint, Aeon first looks for the worker's own
usage on the bus or in its journal. Subtracting the whole item total could
hide a spend-limit breach because that total can include helpers and other
sessions. If the history is missing, Aeon logs a warning and subtracts only
verified usage, possibly zero. The next cumulative result can then count some
earlier usage again and trip the limit. Historical totals stay unchanged.

If the session is gone, use `aeon queue --onto '#7'` with a new brief for an open PR,
or queue a new item from the base after a merge. A follow-up cannot use `--fresh`.
Stacked items start from the last successful delivery.

With `--onto SHA`, Aeon resolves a local commit (full or unambiguous abbreviated
SHA) when queuing and starts the item's own branch at that commit. A matching
local or origin-tracking branch name takes precedence. Upgrade the daemon and CLI
together before using commit targets: an older daemon fails these items as a missing
branch, and an older CLI queues the SHA as a branch name that the daemon then fails.

An `--onto BRANCH` item starts from the branch as you and `origin` have it, and from
your local branch when the two have diverged; the worker reconciles them when it
pushes. Operator checkouts and locked worktrees require manual reconciliation.
If an earlier Aeon item still holds the branch, Aeon releases it for the next
worker. A kept worktree stays at its original commit with its index and files intact.
When that worktree's directory was deleted by hand, Aeon prunes only its Git entry.
Retrying that item reattaches it when the branch still points to the same commit.
If the branch has moved, Aeon reports the path so the edits can be reconciled.

With `--onto #N`, Aeon selects an open, same-repository pull request on `origin`
and records its base. At delivery, Aeon looks for the open PR whose head is the worktree
commit, preferring the checked-out branch, then the item's branch. For work onto a branch
with a new commit, it can also find a PR on another branch. If several PRs match equally,
Aeon keeps the work and asks the orchestrator to queue onto the intended PR. An item
with an unchanged commit keeps its recorded PR, and an unpublished commit leaves the
PR's last confirmed head intact. With `--onto SHA`, the worker can also publish the
starting commit from its own branch without making another commit.

A request for readiness alone never authorizes a merge. If the operator asks in chat
and repo rules allow it, merge an item that recorded the reviewed head. A review of a
pull request with no changes records the head it reviewed, so it can be merged too.
The review's recorded commit is evidence while it is the latest recorded head of that
PR. The merge command treats `#42` as an item number, even in “merge PR #42”.

Limits per run: `--time-limit` (off by default, 0 for none) covers the
agent's run, not the delivery after it; `--spend-limit` (off by default) is checked
against the cost the engine reports, during the run and at its end. A trip during the run
stops it and fails the item. A run that already completed is shipped, and the outcome tells
the orchestrator about the trip, or that the engine gave no cost to check. Each is recorded
as a `limit` event.
A timed-out item keeps its worktree, session and partial notes; `aeon retry` continues it.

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
  an access token before it enters Aeon's chat or logs.
- **Merge only on the operator's word.** `aeon merge` needs their Merge on the item's card,
  their quoted words, recent enough to be about that item, or the standing merge authority
  they approved in the repo's profile, and merges only the recorded head. Answering a card through
  the API records the authorization; no request merges.
- **Isolation.** Each item works in its own worktree and branch; your checkout is only
  fetched into.
- **Limits.** The agent cap, the load guard, and per-item time and spend limits.
- **Loopback by default.** The API listens on 127.0.0.1. A reverse proxy's origin
  must be explicitly allowed.
- **Agent files have no authority.** What an agent publishes is served from an origin of
  its own, which the API refuses. A page among those files runs no script until you run it,
  and then only in a view that covers the rest, so it cannot catch what you type in chat. It
  runs in a sandbox with external requests restricted, and the asset origin cannot queue,
  cancel, merge or read anything in Aeon.

Agents run as your user with their permission prompts off (that is how Tau runs the
CLIs), so these rules guard against mistakes, not against an agent set on breaking them.

## The web app

`aeon serve` serves it at <http://127.0.0.1:7420>. It is built into the binary and uses
only the API below.

![The chat beside the agents at work](docs/screenshots/adaptive/after/chat-1440-light.webp)

- **Chat** with the orchestrator is the main view. Messages and tool calls appear
  as the turn unfolds. Type `/` for commands
  (`/calm`, `/status`, `/cancel 3`, `/directive ...`, `/help`). Paste, drop or pick
  images to show the orchestrator something, or dictate with **Ctrl+M** (see below).
  For a hands-free conversation, tap **Talk** in the Chat header. It starts the
  [optional Talk companion](talk/README.md#open-from-chat) on demand and opens it in a new tab.
- **Live work** beside Chat shows active workers, their running subagents and the reasons
  other items are waiting. Open a worker to see its item, or open **Agents** for one line
  per agent with its subagents below it. Click an agent for its activity, model, usage
  and messages. The activity marks slow down while an agent thinks and stop when it has
  been quiet for five minutes.
- **Inbox** holds what needs you, as cards you can decide from without reading code
  ([see above](#the-inbox)).
- **Queue** groups running, waiting, finished and failed items on a board or in a list.
  **Tree** draws open items by what they wait for: each hangs below the deepest item it
  depends on, and it and any others it waits for name each other. Point at an item to pick
  out everything it waits for and everything that waits for it. An item's page has its brief, dependencies, live log,
  diff, pull request, cost and time, and Cancel and Retry when available.
- **Assets** shows what the agents produced, as they produce it (see below).
- **Memory** lists saved facts and decisions and lets you forget them. **Directives** lists
  temporary instructions and lets you add and clear them.
- **Profile** shows and edits global and repository preferences and sets their approval mode.
  Select a repository for its Vision, pending diffs and revision history. **Export** and
  **Import** move it all as a [profile pack](#profile-packs). **Run setup** opens
  [setup](#setup) again.
- **Usage** shows each subscription's 5-hour and weekly limits, whether the current pace
  runs out before the reset, and spend and limits over the last 7 or 30 days (see below).
- **Calm** (the switch, or `/calm on`) makes the orchestrator report only outcomes,
  blockers and decisions in chat. A worker's progress note with none of these gets no reply.
  Agent activity, details and motion stay the same.
  The system’s reduced motion preference stops animation.

### Setup

![Setup on a new home](docs/screenshots/setup/after/first-run-1360-light.webp)

The first time you open a new home, the web app starts with seven short steps:

1. **Accounts** checks the Claude Code, Codex and agy logins on the computer running
   Aeon. For one that is missing it shows the provider's own sign-in command. Aeon never
   asks for a key or a password.
2. **Starting point** lets you build a new profile or import a
   [profile pack](#profile-packs). A pack fills in the steps that follow, for you to change.
3. **Orchestrator** says what the agent you talk to does and starts on the engine, model
   and thinking level suggested for the logins it found.
4. **Voice** installs dictation and lets you try it. It is optional.
5. **Inbox** explains cards and starts with a short list of card preferences that suit
   most people. An example card follows the list as you change it.
6. **Profile** does the same for how Aeon works with you in every project, with an
   example reply.
7. **Review** shows the exact text agents will follow and what else a pack will add. Memories
   are only counted and a Vision is only named. Nothing is saved before **Save and finish**.

The preferences are plain sentences. Remove one, reword it in place, add your own, pick
from a few more ideas, or switch to editing the whole text. A new home starts from the
suggested lines; a home with saved texts starts from those, and a pack's text takes the
place of either.

Each step says what to do and what to avoid. The panel on the right explains the step,
and with a Claude Code login you can tell it about yourself in a sentence ("I’m new to
coding and mostly check in from my phone") and it rewrites the lists to fit, with
**Undo**. It only fills in the form. The model's tools are disabled and its prompt
includes the form's choices and preference lines. The Claude Code CLI and any managed
hooks that run share Aeon's same-user trust model and have the permissions of the account
running Aeon. You review everything before saving. Its small cost shows on **Usage**.
With only Codex or agy signed in the panel explains each step and you fill in the form
yourself. The same holds where an organization manages Claude Code on the computer, since
its policy can run hooks that setup cannot switch off, and on non-Linux systems for now:
the panel says why, and every step works by hand.

Saving goes through the same settings and profile as editing by hand. Each part is saved
by itself, so one that fails can be tried again, and a text changed elsewhere in the
meantime is shown to you with your change made to it, never written over. A setting
changed elsewhere, even in the moment of saving, is shown beside your choice and kept
until you save again. While the assistant is still answering, **Save and finish** waits,
so nothing is saved that you have not seen.

**Skip setup** keeps the defaults. If the default agents use an engine that is not signed
in, skipping moves them to one that is, so Chat works. It says where it moves them before
you confirm; if one of their settings was changed elsewhere meanwhile, nothing is written
and it asks again with the change shown. A home that was in use before
setup existed is never sent there: **Profile** offers it once, and **Run setup** on
Profile opens it at any time with your saved values filled in.

No agent hears of setup. Its state is kept apart from the settings, and nothing about it
appears in a prompt.

### Images in chat

![A message with images](docs/screenshots/chat-images/after/sent-1440-light.webp)

Paste an image or drop files anywhere on the chat, or pick them with the button beside
**Commands**. They wait above the text until you send, and each can be removed. A message takes
up to 8 PNG, JPEG, WebP or GIF images of up to 20 MB and 120 megapixels each. Anything else is
refused in the composer, by name and with the reason, while the rest stays attached.

The orchestrator is given the original files. On Claude Code it sees one of up to 256 KiB right
away. A larger one, so most photos, reaches it as a path that it is asked to open; it did so each
time this was tried, but the choice is the model's. Other engines are not verified.

Images are kept in `chat/` in Aeon's home and stay with the conversation. If one is deleted there,
its place in the chat says so and the orchestrator is told that it is missing.

### Talk

Talk lets you check the Inbox, answer cards, discuss a plan and send it to the orchestrator
by voice. Approve an ordinary answer by saying **approve** or holding a button. Authorizing a
merge takes an exact spoken phrase after a read-back. The phrase shows that someone answered
through your paired Talk tab, not that it was you.
It runs separately on the Aeon computer. The default install skips Talk entirely.

On **Linux x86_64 (glibc)**, install Aeon and Tau above and start `aeon serve`.
Talk also needs standard CPython 3, curl and Claude Code signed in with a personal
subscription. **Keep paid extra usage, usage credits and auto-reload off for the
whole session.** Talk caches the usage check for up to five minutes.

Install just Talk with

```sh
script=$(curl -fsSL https://raw.githubusercontent.com/devGunnin/aeon/v0.1.13/install.sh) &&
  sh -c "$script" install.sh --talk
```

Keep `aeon-talk` in the same directory as `aeon`, then tap **Talk** in the Chat header.
Aeon starts Talk and opens a paired tab. Don’t also start it by hand. Stop any copy
you already run once, so the button can use the port. The first time you use the mic,
Talk downloads about 1 GB for local speech. Text goes to Claude. Talk stops with Aeon.
To upgrade, install both again, then restart Aeon.
See the [Talk guide](talk/README.md) for tested versions, source builds, private phone access
and [known limits](talk/README.md#known-limits). Release testing used synthetic speech, not a
physical phone, real microphone or speakers.

### Voice dictation

![Dictating into the chat](docs/screenshots/dictation/after/listening-1440-light.webp)

Press **Ctrl+M** (**⌃M** on a Mac) or tap the microphone beside **Commands**, in the chat or in a
card's reply box, and speak. Press or tap again to stop, or hold Ctrl+M while you speak and let
go when you are done; switching to another window or tab while you hold it stops the recording
too. The words go where the cursor was, or at the end if you typed meanwhile, and you can edit
them before you send or take them back with Ctrl+Z. **Esc** throws the recording away. Enter or
**Send** only ends the recording, so you see the words before anything is sent.

The first time in a browser, a panel says where your voice goes. If the Aeon host cannot write it
down yet, the panel offers to set up Whisper there: the whisper.cpp program from GitHub and its
English model from Hugging Face, about 70 MB to download and 85 MB on disk, each checked against
the SHA-256 it was pinned to.
Nothing downloads until you choose **Install**, and **Stop** keeps what has arrived for the next
try. Aeon installs both by itself on Linux (x86_64 and arm64). On a Mac, run
`brew install whisper-cpp` on the Aeon host first; elsewhere, put a `whisper-cli` on Aeon's PATH.
Everything is kept in `voice/` in Aeon's home; delete it to remove dictation.

What you say is written down on the computer that runs Aeon, not in the browser and not by anyone
else. No recording is kept: the sound goes from the page to Whisper and is gone once the words
are back. When you open Aeon from another device, or through a tunnel such as an SSH port forward
to `127.0.0.1`, your voice travels to that computer. Browsers allow the microphone only on HTTPS
or a loopback address; over HTTPS the panel names the host and asks you to agree before the
browser asks for the microphone. That choice is remembered by the browser for that address.

- English only, up to two minutes a recording. The words appear when you stop, and a minute
  without speech stops the recording.
- Only what is louder than the quietest moment of a recording is sent, so a silent recording, or
  one of noise that keeps on, sends nothing. Noise that starts after a quiet moment, such as a fan,
  is sent, and Whisper may write a word or two for it.
- Until you use it, dictation loads only its button and asks the daemon nothing. Each recording
  runs one Whisper process at low priority on at most half of the processor (2 to 4 threads), and
  none runs otherwise. On a 12-core host, 11 seconds of speech were written down in half a second,
  and two minutes in four seconds.
- Agents cannot set dictation up or send it recordings.
- The Linux arm64 build has not been tried on arm64 hardware yet.

### Assets

![The asset shelf beside the chat](docs/screenshots/shelf/after/chat-shelf-1440-light.webp)

An agent publishes a file by writing it to `.aeon/assets/` in its worktree. There is nothing
to call and nothing to register: the file appears in the panel while you watch, under the item
that made it. The orchestrator has a shelf too. The directory is a link into Aeon's home
(`assets/<item>`), so the files outlive the worktree, and Git ignores it.

- An agent or the orchestrator can name `.aeon/assets/FILE` or write a Markdown link like
  `[Sign-in](.aeon/assets/after/sign-in.png)`. Chat shows the file inline and a click or tap
  opens it in **Assets**. A filename like `sign-in.png` also works for top-level files on
  the sender's loaded shelf. These names are relative to the sender's shelf. To name another
  shelf's file, such as an item's screenshot in an orchestrator reply, write its path in Aeon's
  home: `$AEON_HOME/assets/4/after-board.png`, or that path with the home written out.
  A file's **Open in a new tab** URL also works from any shelf.
- Images and videos show thumbnails in chat. For a PDF, put a first-page image named
  `FILE.pdf.preview.png` beside `FILE.pdf` to show it in chat. Other files and PDFs without
  a thumbnail show a file chip.
- Images, video, Markdown, JSON, diffs, plain text and self-contained HTML open in the
  panel. Other files are available to download. This includes PDFs because the browser's
  PDF viewer can send form input to other sites. Never type private information into a
  PDF from an agent, even after downloading it. Firefox may automatically open a downloaded
  PDF in a tab. If an old PDF link still opens inline after an upgrade, clear the browser's
  cache for the asset site and download the file from the shelf instead.
- HTML opens without scripts. **Run page** covers the view while the page runs. **Stop**
  ends it. Put libraries on the shelf with the page. External resources are restricted.
- **Run page** requires HTTPS or localhost and a browser that identifies itself as Chromium
  152 or newer. The preview checks for `Connection-Allowlist: (response-origin)` on the asset
  server. If that takes longer than five seconds, choose **Retry**. Keep that header
  intact on both HEAD and GET responses through a proxy. Aeon checks the browser version
  and the HEAD response, but cannot verify enforcement. Without enforcement a running page
  can send data outside the shelf. Do not enter secrets. A running page can also add
  entries to browser history. Use **Stop** to leave it.
- **Assets** loads up to 50 shelves initially. Open an older item to see its assets. The panel sits
  beside the view from 1200 px, covers it below that, and can be expanded over it.
- Click a picture to zoom, drag to move, and use the arrow keys or a swipe for the next file.
- A file named `shot.png.meta.json` beside `shot.png` may set any of `title`, `caption` and
  `order` (a number; ordered files come first): `{"title": "Sign-in", "order": 1}`.
- A shelf lists up to 1000 recent files, six directories deep, and says when there are more.
  Each scan visits at most 20,000 entries, including hidden names. An incomplete scan can miss
  new files. Move unrelated files off the shelf to bring it under the limit.
  Names starting with `.` are left out, and links are not followed. A directory that cannot be
  read is listed with the reason. Aeon never deletes a shelf; remove its directory to clear it.

Agent files come from a port of their own, 10000 above Aeon's (17420 by default), or a free
one when that is taken. The text of a file is shown as it is: unlike chat and logs, it is not
searched for access tokens.

### Subscription usage

`/usage` in chat (or `aeon chat /usage`) and the **Usage** tab show what Claude, Codex
and agy report about their subscription limits. Aeon asks each provider's own usage
source: the usage endpoints of Claude Code and Codex with their saved logins (read only;
Aeon never refreshes a login), and `agy usage --json`. No agent is started or contacted.
A provider without a login or CLI shows as not available, with the reason.

`aeon serve` records a check every 15 minutes (`--usage-every MINUTES`, `0` for none)
and keeps 35 days. `/usage` and the tab reuse a check from the last 5 minutes.
The pace is the average rate since the window began; Aeon calls it from 5% of the window.
Each bar turns red at 90% used. Below that, green means the limit should last until
reset. Amber means the share used exceeds the share of time elapsed, and the note
says how early the limit may run out. Gray means there is no pace estimate yet.
Spend is the cost the engines reported for Aeon's own items, by the day they finished.

Light and dark follow the system until you choose one. Every view fills the window, from
a phone to an ultrawide screen. On a phone the sections move to the bottom of the screen
and the agents become a strip above the chat. While the page stays open, each view returns
to what you were reading; Chat returns to the newest message unless you had scrolled up.

The app uses plain HTML, CSS and JavaScript modules in `web/`. It needs no build step
or external services. The binary includes Inter and IBM Plex Mono alongside the app.
`aeon serve --web web` serves the files from disk so an edit shows on the next reload.

To see it at work without a model, `scripts/demo.sh [PORT [SERVE OPTIONS]]` starts a
throwaway Aeon (two small git repositories, scripted agents, nothing leaves the machine)
and prints the address to open; the port defaults to 7421, and `scripts/demo.sh 7421
--web web` serves the files from disk. The demo records no usage in the background;
opening **Usage** there reads your own subscription usage. `AEON_BIN` names the binary (default
`target/debug/aeon`, built if missing) and `AEON_DEMO_DIR` the directory to use, which must
be new or empty (default a new temporary one). Ctrl-C stops it. More pictures are in
[the adaptive layout gallery](docs/screenshots/adaptive/).

### Open it from another device (tailnet)

Aeon has no login. Restrict [Tailscale Serve](https://tailscale.com/docs/reference/tailscale-cli/serve)
to trusted devices and **never use [Funnel](https://tailscale.com/docs/features/tailscale-funnel)**,
which exposes the service to the public internet. Aeon listens on loopback. Agent-written
pages need a separate origin so their scripts cannot use the app's API.

For the app **and** assets, check `tailscale serve status` and choose two unused HTTPS
ports. Check the local ports belong to Aeon before forwarding them (run `aeon serve`
to see both addresses, then stop it). With the default local ports and HTTPS ports
443 and 8443 free, run on the Aeon machine:

```sh
tailscale serve --bg --https=443 http://127.0.0.1:7420
tailscale serve --bg --https=8443 http://127.0.0.1:17420
aeon serve --tailscale
```

Open the printed app URL on your phone over the tailnet. If the routes already exist,
only the last command is needed (add `--port 7430` for local ports 7430 and 17430).
At each startup `--tailscale` reads `tailscale serve status --json` and uses those
origins instead of saved origins or `AEON_ALLOW_ORIGIN`. It changes no settings or
routes. It requires one dedicated HTTPS root proxy per bound address on the same
`.ts.net` host. Targets can use `127.0.0.1` or `localhost`. If discovery fails, including
when Funnel is enabled anywhere, Aeon logs the reason and serves this machine only.
If the usual local asset port is taken, free it so the proxy can reach the right port.
Restart Aeon to retry discovery or after changing routes.

#### Manual origins or app only

Replace `aeon.example.ts.net` with the machine's full Tailscale DNS name. Run Aeon in
one terminal and configure Serve in another:

```sh
aeon serve --allow-origin https://aeon.example.ts.net
tailscale serve --bg 7420
```

To see [assets](#assets) and images in chat there too, run `tailscale serve status` and
pick an unused HTTPS port for the asset origin. Use `8443` if it is free, or `10000` if
your app is already on `8443`. Save the asset origin in the same Aeon home you use to
run the app:

```sh
aeon config asset_origin https://aeon.example.ts.net:8443
```

Restart Aeon with the same app options, including any `--allow-origin` flag. Copy the
local address from the new `aeon: serving assets at` line and forward the chosen HTTPS
port to it. The local asset address is usually `http://127.0.0.1:17420` for app port
`7420`, or `http://127.0.0.1:17430` for app port `7430`:

```sh
tailscale serve --bg --https=8443 http://127.0.0.1:17420
```

Use the same HTTPS port in both commands. If Aeon reports that its usual local asset
port is occupied, the fallback can change on restart. Free the usual port for a stable
route, or update the route to match the new address after each restart. A separate
origin keeps agent-written pages isolated from the app. Until that origin is configured
and forwarded, the shelf lists files without previews or downloads, chat shows
placeholders for attachments and cards show no images; `aeon serve` warns at startup when
`allow_origin` is set without `asset_origin`. The orchestrator can still open the attached images.

Repeat `--allow-origin` for multiple origins. Alternatively, set a comma-separated
list in `AEON_ALLOW_ORIGIN` or save it with
`aeon config allow_origin 'https://aeon.example.ts.net'` and restart Aeon. The
flags override the environment variable, which overrides saved config. Use exact
`http(s)://host[:port]` values with any non-default port and no trailing slash or
wildcard. Host names are case-insensitive.

## API

HTTP and WebSocket on 127.0.0.1: chat, the inbox, items, their logs and diffs, live agents,
memory, directives, profiles, events. See [docs/api.md](docs/api.md). `/calm` and `/status` are chat
commands the harness answers itself.

## Release benchmark

Before releasing Aeon or Tau, [run the manual benchmark](bench/README.md) against the
candidate builds. It compares Aeon, Tau, Claude Code and Codex on the same 12 pinned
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
`tests/fake/tau` to run commands from a scripted prompt. They exercise queueing,
local Git delivery and pull requests against a fake `gh`. To include the real
Tau server tests with scripted `claude` and `codex` binaries, run the following
from a shell outside any agent session.

```sh
AEON_TEST_TAU=/path/to/tau cargo test -- --include-ignored
```

| File | Holds |
| --- | --- |
| `src/planner.rs` | The queue's rules. |
| `src/daemon.rs` | The loop: recover, plan, start agents, feed the live stream. |
| `src/worker.rs`, `src/ship.rs` | An item's run; recording its delivery; merge. |
| `src/orchestrator.rs`, `src/context.rs` | The orchestrator's turns; every prompt Aeon writes. |
| `src/cards.rs`, `src/cards/` | The inbox: a card's life, its kinds (`kind.rs`), its agent (`agent.rs`), what that writes (`draft.rs`, `canvas.rs`, `page.rs`) and later changes (`rewrite.rs`), how the operator wants it made (`preferences.rs`), its evidence (`proof.rs`) and facets (`facets.rs`), and how an answer reaches the items that wait (`answers.rs`). |
| `src/store.rs`, `src/items.rs`, `src/memory.rs` | The SQLite file. |
| `src/tau.rs`, `src/bus.rs` | Running agents and following the shared Tau server. |
| `src/api.rs`, `src/caller.rs` | HTTP/WebSocket; keeping agents from speaking as the operator there. |
| `src/chat.rs`, `src/cli.rs` | Chat commands, the `aeon` command. |
| `src/web.rs`, `src/log.rs`, `src/diff.rs` | Serving the web app; an item's log and diff. |
| `src/assets.rs`, `src/asset_site.rs`, `src/origin.rs` | Agents' shelves; serving them from their own origin. |
| `src/chat_images.rs` | Images the operator attaches: checked, stored and named in a turn's prompt. |
| `web/` | The web app: `app.js` routes, `state.js` follows the live stream, one module per view; `shelf.js` is the asset panel; `inbox.js` lists the cards, `card.js` draws one, `canvas.js` and `proof.js` what its agent put on it. |
| `scripts/demo.sh`, `scripts/demo-tau`, `scripts/demo-cards/` | The demo: a scripted stand-in for Tau, and its cards. |
