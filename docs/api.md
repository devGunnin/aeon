# Aeon API

The daemon (`aeon serve`) serves HTTP and one WebSocket on `127.0.0.1` (default port
7420). The web app uses nothing else. Bodies are JSON; times are Unix seconds.

- By default, a request's `Host` and its `Origin`, if present, must name a loopback
  host (`127.0.0.1`, `localhost` or `[::1]`). Each configured
  [reverse proxy origin](../README.md#open-it-from-another-device-tailnet) also allows
  its exact scheme, host and port for `Origin` and its exact host and port for `Host`.
  The same checks apply to the page, API and WebSocket. Refusals return `403`.
- [Agent files](#agent-files) have an origin of their own, and the API refuses it although
  it is a loopback one. A request that changes something and has no `Origin` is also refused
  when its `Sec-Fetch-Site` says that another site made it.
  Anyone who can reach Aeon through the loopback port or an allowed proxy has
  operator access.
- Errors are `{"error": "..."}` with status `404` for an unknown item, memory, directive,
  pending profile suggestion, web file or path. Invalid requests return `400`, including
  unreadable bodies or queries. A failed settings transaction returns `500`.
- There is deliberately no endpoint that merges: a merge happens only when the operator
  asks the orchestrator for it in chat.

## Objects

**Message**: `{"id": 12, "role": "operator", "text": "...", "at": 1797112030}`.
`role` is `operator`, `orchestrator`, `system` (the harness: answers to chat commands,
failed turns) or `event` (item success, failure, blocking or cancellation, shipping
problems and messages addressed to `orchestrator`, including its helpers’ final reports).
A message with images also has `images`: `[{"name", "size", "width", "height", "src", "preview"}]`.
`src` is the picture as it was sent and `preview` a smaller copy, or `null`; both are paths on the
[asset origin](#chat-images). `name` comes from outside: show it as text only. `text` may be empty.

**Item**:

| Field | Meaning |
| --- | --- |
| `id`, `key` | Number, and the idempotency key it was queued with, if any. |
| `repo`, `title`, `brief` | What the worker was asked. |
| `priority` | Higher runs first. |
| `state` | `queued`, `running`, `shipping`, `succeeded`, `failed`, `blocked` or `cancelled`. |
| `waiting` | Why a `queued` or `blocked` item is not running, e.g. `waiting for #3`, `agent cap reached (2 of 2)`, `heavy job #5 is running; one at a time`, `host load is above 8.0`, `dependency #3 failed`. |
| `depends_on`, `stack_on`, `onto` | Ids that must succeed first, the item whose branch this one builds on, and the existing branch it works on. |
| `onto_commit` | The full commit SHA selected at queue time for an item starting its own branch at `--onto SHA`. |
| `onto_pr` | The selected pull request's `number`, `base` and `url`. Present for items queued with `--onto #N`, with the head branch in `onto`. |
| `engine`, `model`, `effort`, `heavy` | The three required worker choices and whether the item is heavy. Legacy items with no effort show `high`. |
| `time_limit_secs`, `spend_limit_usd` | Limits of one run, `null` for none. |
| `branch`, `base_ref`, `start_sha`, `worktree` | Where it works, once started. |
| `session`, `pid`, `attempt` | The agent's session to resume, its process, and the run count. |
| `activity`, `tokens`, `cost_usd` | Current activity and total usage across all attempts, including follow-ups. Final usage includes descendants and sums reported costs only (`null` if none). |
| `commit_sha`, `pr_url`, `result`, `error` | The latest shipped commit and pull request, report and any error. A successful report starts with this attempt's delivery summary followed by the worker's earlier notes. A follow-up with no new commit keeps the previous `commit_sha`. A failed or cancelled follow-up leaves the item `succeeded` with its delivered report and the reason in `error`. |
| `created_at`, `started_at`, `finished_at`, `merged_at`, `cancel_requested` | Lifecycle. |

**Agent** (the live overview; the orchestrator is always first):

```json
{"id": "item-4", "kind": "worker", "item_id": 4, "title": "Add login",
 "engine": "claude-code", "model": "opus", "effort": "high", "state": "running",
 "started_at": 1797112030, "elapsed_secs": 85, "tokens": 48211, "cost_usd": 0.42,
 "activity": "Bash: cargo test", "repo": "demo", "phase": "tool", "quiet_secs": 12}
```

`kind` is `orchestrator` (id `orchestrator`, state `idle` or `working`, tokens summed
since the daemon started) or `worker` (state `running` or `shipping`).

- `repo`: the worker's repository; `null` for the orchestrator.
- `phase`: for the orchestrator `idle`, or while a turn runs `thinking` (it started, or
  last wrote a message) or `tool` (last called a tool). For a worker `starting` (no output
  yet in this run), `thinking`, `tool` or `shipping`.
- `quiet_secs`: seconds since the agent last wrote or called a tool in this run, counted
  from the run's start until it does; `0` for an idle orchestrator.

**Log entry**: `{"id": 301, "item_id": 4, "at": 1797112030, "kind": "tool", "text": "Bash: cargo test"}`.
What a worker's runs said and did. `kind` is `text` (a message of the agent), `tool`
(`Name: summary`) or `note` (run starts, worker helper registrations and endings such as
`the agent finished`, `the agent failed: <error>`, `cancelled` or `timed out`). `text` is
redacted and at most 8000 characters. Ids only grow, over all items.

**Diff**: `{"diff": "diff --git ...", "from": "4f2a9c1...", "to": "worktree", "truncated": false}`.
The unified diff from `from`, the item's `start_sha`. While the item's worktree exists, `to`
is `worktree`: commits, uncommitted edits, and up to 100 new files not yet added (ignored
files stay out). After that `to` is the item's `commit_sha`, else its `branch`. Without a
`start_sha`, `diff` is empty and `from` and `to` are `null`; with neither commit nor branch
left, `diff` is empty and `to` is `null`. `diff` is redacted and cut at 512 KiB after a
whole line. `truncated` is `true` when anything is missing: the text past the cut, new files
past the hundredth, and new files that are not shown at all (a link, a nested repository,
a name that is not UTF-8 or holds a control character, a file that cannot be read). The
daemon reads a new file itself and follows no link on the way to it.

**Shelf**: what one item published, or the orchestrator with `item_id` and `title` `null`.

```json
{"item_id": 4, "title": "Add login", "repo": "demo", "truncated": false, "assets": [
  {"id": "4/after/login.png", "path": "after/login.png", "kind": "image",
   "src": "4/after/login.png?v=19b1e2f4a10-4aa6", "size": 19110, "modified_at": 1797112030,
   "title": "Sign-in", "caption": null, "order": 1, "excerpt": null,
   "writing": false, "problem": null}]}
```

- `id` stays the same when the file is rewritten; `src` changes with its content.
- `kind` is `image`, `video`, `pdf`, `html`, `markdown`, `json`, `diff`, `text` or `file`
  (anything else: list it and offer the download).
- `src` is relative to the `origin` that `GET /api/assets` names, and `null` while the file
  cannot be shown: it is still being written (`writing`), or `problem` says what is wrong.
  A file with a broken sidecar has both a `src` and a `problem`. A directory that cannot be
  read is listed like a file, with a `problem`; the shelf itself as `.aeon/assets`.
- `title`, `caption` and `order` come from the sidecar `NAME.meta.json`, and `excerpt` is the
  start of a text file. All but `order` are redacted; the file itself is not.
- `assets` are in the order to show them: by `order`, then the newest first.
- `truncated` is `true` when the directory holds more files than are listed: the 1000 that
  arrived last, not counting sidecars, out of the first 20,000 found.

**Stream part**: `{"kind": "tool", "text": "Bash: cargo test"}`; `kind` is `text` or `tool`.
What the orchestrator wrote and did in the turn it is in: redacted, each at most 4000
characters, only the last 50.

**Event**: `{"id": 88, "at": 1797112030, "kind": "item", "item_id": 4, "data": {...}}`.
Ids only grow, so a client can resume from the last one it saw.

| `kind` | `data` |
| --- | --- |
| `chat` | A Message. |
| `item` | `{"what": ..., "item": Item without brief}`; `what` is `queued`, `started`, `shipping`, `succeeded`, `failed`, `cancelled`, `cancel_requested`, `blocked`, `unblocked`, `requeued`, `retried`, `follow_up` (a CLI request requeued a succeeded item), `follow_up_failed`, `follow_up_cancelled` or `waiting` (the reason a queued item waits changed). |
| `memory` | `{"what": "remembered" or "forgotten", "id": ..}` |
| `directive` | `{"what": "set" or "cleared", "id": ..}` |
| `wakeup` | `{"what": "scheduled" or "cancelled", "id": ..}`. A firing wakeup posts an `event` chat message. |
| `profile` | `{"repo": "name"}` or `{"repo": null}`. Refresh the document and pending suggestions. |
| `merge` | `{"asked": "the operator's words"}` for `item_id`. |
| `worktree` | `{"kept": "/path", "files": 2}` or `{"kept": "/path", "why": "..."}`: a shipped item's worktree was kept, for its uncommitted files or because it could not be removed. |
| `limit` | `{"limit": "time limit of 60 s reached", "tokens": ..}` for `item_id`. |
| `setting`, `repo` | The change. A `setting` is `{"key", "value"}`. |

## HTTP

| Request | Answer |
| --- | --- |
| `GET /api/status` | `{"version", "calm", "items": {"queued": 2, ...}, "max_agents", "last_event_id", "text"}`; `text` is what `/status` prints. |
| `GET /api/chat?after=ID&limit=N` | `{"messages": [...]}` after `ID`, oldest first; without `after`, the latest `N` (default 200, at most 1000). |
| `POST /api/chat` `{"text": "..."}` | The operator speaks. `{"messages": [...]}`: the message as stored and, for a chat command, the harness's answer. The orchestrator's reply arrives later, as an event. |
| `POST /api/chat/images` | The operator speaks and shows images. A `multipart/form-data` body: `text`, then one to eight `image` files, each followed by its `preview` if it has one. `{"messages": [...]}`. See [chat images](#chat-images). |
| `GET /api/items?all=true` | `{"items": [...]}` in queue order: open items, or with `all` every item. |
| `GET /api/items/{id}` | `{"item": ...}` |
| `POST /api/items/{id}/cancel` | Cancels a waiting item at once; asks the daemon to stop a running one (`cancel_requested`); refused once delivery has begun. `{"item": ...}` |
| `POST /api/items/{id}/retry` | Queues a failed, cancelled or blocked item again, continuing in its worktree and session. `{"item": ...}` |
| `GET /api/items/{id}/log?after=ID&limit=N` | `{"log": [Log entry, ...]}` after `ID`, oldest first (`after=0`: from the first entry); without `after`, the latest `N` (default 200, at most 1000). |
| `GET /api/items/{id}/diff` | A Diff. |
| `GET /api/agents` | `{"agents": [...]}` |
| `GET /api/assets?item=ID` | `{"origin": "http://127.0.0.1:17420", "shelves": [Shelf, ...], "more": false}`. Without `item`, the 50 newest shelves that hold anything, the orchestrator's first; `more` says there are others. `origin` is where this client finds [agent files](#agent-files), or `null` when `asset_origin` is not set for a proxied address. |
| `GET /api/memory?q=QUERY` | `{"memories": [{"id", "text", "created_at"}]}`, newest first; `q` is words that must all occur, or an id. |
| `DELETE /api/memory/{id}` | `{"forgotten": id}` |
| `GET /api/directives` | `{"directives": [{"id", "text", "created_at"}]}` |
| `POST /api/directives` `{"text": "..."}` | Adds a standing directive in the operator's words. `{"directive": ...}`; `400` when all directives together would no longer fit the session start. |
| `DELETE /api/directives/{id}` | `{"cleared": id}` |
| `GET /api/profile` | `{"mode": "ask" or "auto", "repos": [registered names], "suggestions": [{"id", "repo", "diff"}]}`. A suggestion's `repo` is `null` for the global profile. |
| `GET /api/profile/document?repo=NAME` | `{"text": "Markdown"}`. Omit `repo` for the global document. |
| `PUT /api/profile/document?repo=NAME` `{"text", "base"}` | Saves the Markdown and returns `{}`. Omit `repo` for global. An optional `base` rejects the edit if the saved text has changed. |
| `PUT /api/profile/mode` `{"mode": "ask" or "auto"}` | Sets how future suggestions are applied and returns `{}`. |
| `POST /api/profile/suggestions/{id}` `{"approve": true or false}` | Approves or rejects a pending suggestion and returns `{}`. Approval fails if the profile has changed since the diff was made. |
| `GET /api/settings` | `{"settings": [{"key", "value", "default", "about"}], "orchestrator": {"busy", "running", "turns", "max_turns", "fresh_because"}}`. `running` is the `{engine, model, effort}` a turn in flight began with, else `null`. `fresh_because` says why the next turn starts a fresh session (`no conversation is open`, `the engine changed`, `the session reached its turn limit` or `the profile changed`), else `null`: the next turn continues the conversation. |
| `PUT /api/settings` `{"KEY": "value", ...}` | Sets known settings, all or none, and returns the `GET` body. A failed write or verification rolls back the batch and returns `500`. `400` for an unknown key, an invalid value or a startup-only setting (`allow_origin` or `asset_origin`; use `aeon config` and restart). A model or effort is trimmed and must pass what Tau checks in a run, so a bad one is refused now and not on every turn: no leading `-`, no control characters, at most 128 characters, and an effort of one word (letters, digits, `_`, `-`). Any other name is accepted, listed or not; the engine must be `claude-code`, `codex` or `agy`. One pairing is refused with `400`: a Claude alias (`opus`, `sonnet`, `haiku`) with any engine but `claude-code`, judged on the engine and model the write would leave, so change both in one request. The reply holds the values as stored. A turn in flight finishes on the choices it began with: the change applies from the next turn, which resumes the session for a model or effort change and starts a fresh one for an engine change. |
| `GET /api/engines` | `{"checking", "engines": [{"id", "state", "reason", "models", "efforts"}], "catalog_error"}`. When no result is less than 10 seconds old, the daemon starts or shares a background check and returns `checking: true` with an empty list. Poll until `checking: false`. Each CLI has 4 seconds. A confirmed subscription login reads `ready` (a Claude login made with `CLAUDE_CODE_OAUTH_TOKEN` is `not_signed_in`: Tau 0.1.0 refuses it), a missing CLI `not_installed`, and a confirmed sign-out or incompatible login `not_signed_in`. Failed, timed-out or inconclusive checks read `unknown`. The reason never includes sign-in output. Suggestions come from `tau models` plus the Claude aliases. |
| `GET /api/events?after=ID&limit=N` | `{"events": [...]}` after `ID`, oldest first. |
| `GET /api/repos` | `{"repos": [{"name", "path", "base", "delivery"}]}` |
| `GET /api/usage` | Subscription usage; checks the providers first when the last check is over 5 minutes old. `{"checked_at", "providers": [{"provider": "claude", "codex" or "agy", "plan", "error", "windows": [{"label", "used", "resets_at", "window_secs", "pace", "status", "note"}]}], "history": [{"provider", "label", "points": [[hour, used]]}], "spend": [{"at", "engine", "cost_usd", "tokens"}]}`. `used` is a percentage; `pace` is `{"projected", "runs_out_at"}` or `null` early in a window; `status` is `out` (100%), `nearly_out` (90% to below 100%), `unknown` (no pace available), `at_risk` (runs out before reset) or `on_pace`, in that priority order, and `note` says it in words, as `/usage` does; `error` says why a provider is not available. `history` has each hour's highest reading for 31 days, and `spend` the items finished in that time. |
| `GET /` | The web app's `index.html`, with a `Content-Security-Policy` that keeps it to this daemon. |
| `GET /assets/{name}` | Another file of the web app, by its flat name. |

The web app's files are built into `aeon`; `aeon serve --web DIR` reads them from `DIR` on
each request instead (names of letters, digits, `.`, `_` and `-`, not starting with `.`).
Every file is served with `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`.

### Agent files

A second loopback listener serves what agents published, at `GET /{item id or orchestrator}/{path}`
on the `origin` above. It knows no other request, reads only regular files inside the shelf and
follows no link. `?v=` (part of `src`) lets a browser cache that version for good, `&download=1`
asks for a download, and single byte ranges are answered.

Agents write these files, so a page among them must never act for the operator:

- Put a page in `<iframe sandbox="">`, which runs no script. A running page can take the focus at
  any time, and with it what is typed elsewhere, so use `sandbox="allow-scripts"` only when the
  operator asks to run it, while nothing else on screen takes text. Never add `allow-same-origin`.
- The listener sends a policy with every file. A page may run scripts and load files from this
  origin. The policy disables `connect-src`, `form-action` and WebRTC. In supporting browsers,
  `Connection-Allowlist` also restricts connection hints such as `preconnect`. The app's
  `frame-src` keeps the frame on the asset origin. An HTML or SVG file opened in its own tab
  runs no scripts.
- A PDF can carry scripts and has no `sandbox`, because Chrome's viewer refuses to run in one:
  treat it like a running page. The API's `Origin` and `Sec-Fetch-Site` checks do not depend on it.
- Only the app's own origins may read the bytes across origins or frame a file.

### Chat images

- PNG, JPEG, WebP and GIF, told by their bytes and not by name or claimed type. Up to 8 in a
  message, each up to 20 MB (20,000,000 bytes) and 120 megapixels.
- A message is stored with all its images or refused with `400` and the reason, which names the
  file. `text` may have 2 MB (2,000,000 bytes). Nothing is converted or shrunk: the sender makes
  the `preview` (the app's has a long side of 1280 pixels), which is checked like an image but may
  have only 6 MB (6,000,000 bytes).
- The files are in `chat/` in Aeon's home under random names, and stay as long as the chat does.
- The asset origin serves them at `GET /chat/{file}` under the rules of agent files. An address
  never gets other bytes, so a browser may cache it for good. A missing file is a `404` there and
  changes nothing about the message.
- The orchestrator's turn gets the path of each original as `@"/path"`, with a request to open
  it if it is not visible yet. Claude Code (2.1.347) turns a file of up to 256 KiB (262,144
  bytes) into an image in the prompt. A larger one stays a path until the model opens it, which
  an agent without file tools cannot. Other engines get the same text; that they open the file
  is not verified. For a missing file the turn says so.
- Chat commands take no images.

### Chat commands

Answered by the harness with a `system` message, without a model turn; the orchestrator
never sees them.

- `/calm`, `/calm on`, `/calm off`: toggles or sets calm mode. While it is on, the
  orchestrator reports only outcomes, blockers and decisions, one line each.
- `/status`: the queue at a glance.
- `/usage`: subscription usage for Claude, Codex and agy, as `GET /api/usage` checks it.
- `yes`: approves a sole pending profile suggestion when it follows the announcement directly.

## WebSocket

`GET /api/ws?after=ID` upgrades to a WebSocket. Every message is a JSON text frame with a
`type`:

| Server sends | When |
| --- | --- |
| `{"type": "hello", "last_event_id": 88}` | First. |
| `{"type": "agents", "agents": [...]}` | On connect and whenever the overview changed (checked every half second while agents run, `elapsed_secs` included). |
| `{"type": "bus", "reset": true, "runs": [...], "messages": [...]}` | After `stream` on connect and on registry refresh. Replace both lists. With `reset: false`, upsert runs by id and append messages. |
| `{"type": "log", "entry": Log entry}` | Every new log entry of any item, live only. |
| `{"type": "assets", "shelf": Shelf}` | When a shelf changed: the whole shelf, with no `assets` left when it is empty. Not replayed: read `GET /api/assets` after each `hello`. |
| `{"type": "stream", "parts": [Stream part, ...]}` | Whenever the parts of the orchestrator's turn changed, and always on connect (after `agents`). Empty `parts`: no turn is writing. |
| `{"type": "event", "event": Event}` | Every stored event after `ID` (`after=0`: all of them), then live. Without `after`, live only. |
| `{"type": "resync", "after": 88}` | The client read too slowly and missed messages. Apply no later event before the missed ones: reconnect with `?after=88` (or read `GET /api/events?after=88` first), and read the shown items' logs after their last entry. |
| `{"type": "error", "error": "..."}` | A message from the client could not be handled. |

The client may send `{"type": "chat", "text": "..."}`, which is `POST /api/chat`; the
stored messages come back as `chat` events.

### Agent tree and threads

The bus frame joins Tau's registry to `agents` by id (`orchestrator` or `item-<id>`).
Keep using `agents` for queue phases, activity and usage. The bus frame carries only
run choices, status, parent links and message history. For example,

```json
{"type":"bus","reset":false,
 "runs":[{"id":"review","parent":"item-4","engine":"codex","model":"gpt-6.2-sol","effort":"high","status":"running"}],
 "messages":[{"from":"item-4","to":"review","text":"Check keyboard navigation","ts":1797112030.4}]}
```

Root runs have `parent: null`. Status is `pending`, `running`, `ok`, `failed`, `timed_out`,
`cancelled` or `blocked`. A thread includes both sent and received messages, including
helper completion reports. `ts` is Unix seconds. Bus frames have no Aeon event id.
Reconnect for a fresh snapshot after a disconnect or `resync`.

### Loading initial snapshots

1. Read `last_event_id` from `/api/status` and save it.
2. Load `/api/chat`, `/api/items?all=true` and `/api/agents`.
3. Connect to `/api/ws?after=ID` using the saved cursor to replay events that arrived
   while the snapshots were loading. Deduplicate replayed events by event ID and
   upsert items and chat messages by their IDs since they can already be in the snapshots.
