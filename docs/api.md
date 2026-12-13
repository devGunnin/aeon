# Agora API

The daemon (`agora serve`) serves HTTP and one WebSocket on `127.0.0.1` (default port
7420). The web app uses nothing else. Bodies are JSON; times are Unix seconds.

- A request is served only when its `Host` is this machine (`127.0.0.1`, `localhost` or
  `[::1]`) and so is its `Origin`, if it has one. Anything else gets `403`. There is no
  login: whoever can reach the loopback port is the operator.
- Errors are `{"error": "..."}` with status `404` for an unknown item, memory, directive
  or path and `400` for everything else, a body or query that cannot be read included.
- There is deliberately no endpoint that merges: a merge happens only when the operator
  asks the orchestrator for it in chat.

## Objects

**Message**: `{"id": 12, "role": "operator", "text": "...", "at": 1797112030}`.
`role` is `operator`, `orchestrator`, `system` (the harness: answers to chat commands,
failed turns) or `event` (queue news written for the orchestrator, such as
`#4 "Add login" succeeded: https://...`).

**Item**:

| Field | Meaning |
| --- | --- |
| `id`, `key` | Number, and the idempotency key it was queued with, if any. |
| `repo`, `title`, `brief` | What the worker was asked. |
| `priority` | Higher runs first. |
| `state` | `queued`, `running`, `shipping`, `succeeded`, `failed`, `blocked` or `cancelled`. |
| `waiting` | Why a `queued` or `blocked` item is not running, e.g. `waiting for #3`, `agent cap reached (2 of 2)`, `heavy job #5 is running; one at a time`, `host load 9.5 is above 8.0`, `dependency #3 failed`. |
| `depends_on`, `stack_on`, `onto` | Ids that must succeed first, the item whose branch this one builds on, and the existing branch it works on. |
| `onto_pr` | The selected pull request's `number`, `base` and `url`. Present for items queued with `--onto #N`, with the head branch in `onto`. |
| `engine`, `model`, `effort`, `heavy` | How the worker runs. |
| `time_limit_secs`, `spend_limit_usd` | Limits of one run, `null` for none. |
| `branch`, `base_ref`, `start_sha`, `worktree` | Where it works, once started. |
| `session`, `pid`, `attempt` | The agent's session to resume, its process, and the run count. |
| `activity`, `tokens`, `cost_usd` | What the agent is doing now, and its usage in this run (`cost_usd` is `null` for Codex). |
| `commit_sha`, `pr_url`, `result`, `error` | The outcome: shipped commit, pull request, the worker's report, why it failed. |
| `created_at`, `started_at`, `finished_at`, `merged_at`, `cancel_requested` | Lifecycle. |

**Agent** (the live overview; the orchestrator is always first):

```json
{"id": "item-4", "kind": "worker", "item_id": 4, "title": "Add login",
 "engine": "claude-code", "model": "opus", "effort": "high", "state": "running",
 "started_at": 1797112030, "elapsed_secs": 85, "tokens": 48211, "cost_usd": 0.42,
 "activity": "Bash: cargo test"}
```

`kind` is `orchestrator` (id `orchestrator`, state `idle` or `working`, tokens summed
since the daemon started) or `worker` (state `running` or `shipping`).

**Event**: `{"id": 88, "at": 1797112030, "kind": "item", "item_id": 4, "data": {...}}`.
Ids only grow, so a client can resume from the last one it saw.

| `kind` | `data` |
| --- | --- |
| `chat` | A Message. |
| `item` | `{"what": ..., "item": Item without brief}`; `what` is `queued`, `started`, `shipping`, `succeeded`, `failed`, `cancelled`, `cancel_requested`, `blocked`, `unblocked`, `requeued` or `retried`. |
| `memory` | `{"what": "remembered" or "forgotten", "id": ..}` |
| `directive` | `{"what": "set" or "cleared", "id": ..}` |
| `merge` | `{"asked": "the operator's words"}` for `item_id`. |
| `worktree` | `{"kept": "/path", "files": 2}` or `{"kept": "/path", "why": "..."}`: a shipped item's worktree was kept, for its uncommitted files or because it could not be removed. |
| `limit` | `{"limit": "time limit of 60 s reached", "tokens": ..}` for `item_id`. |
| `setting`, `repo` | The change. |

## HTTP

| Request | Answer |
| --- | --- |
| `GET /api/status` | `{"version", "calm", "items": {"queued": 2, ...}, "max_agents", "last_event_id", "text"}`; `text` is what `/status` prints. |
| `GET /api/chat?after=ID&limit=N` | `{"messages": [...]}` after `ID`, oldest first; without `after`, the latest `N` (default 200, at most 1000). |
| `POST /api/chat` `{"text": "..."}` | The operator speaks. `{"messages": [...]}`: the message as stored and, for a chat command, the harness's answer. The orchestrator's reply arrives later, as an event. |
| `GET /api/items?all=true` | `{"items": [...]}` in queue order: open items, or with `all` every item. |
| `GET /api/items/{id}` | `{"item": ...}` |
| `POST /api/items/{id}/cancel` | Cancels a waiting item at once; asks the daemon to stop a running one (`cancel_requested`); refused once delivery has begun. `{"item": ...}` |
| `POST /api/items/{id}/retry` | Queues a failed, cancelled or blocked item again, continuing in its worktree and session. `{"item": ...}` |
| `GET /api/agents` | `{"agents": [...]}` |
| `GET /api/memory?q=QUERY` | `{"memories": [{"id", "text", "created_at"}]}`, newest first; `q` is words that must all occur, or an id. |
| `DELETE /api/memory/{id}` | `{"forgotten": id}` |
| `GET /api/directives` | `{"directives": [{"id", "text", "created_at"}]}` |
| `POST /api/directives` `{"text": "..."}` | Adds a standing directive in the operator's words. `{"directive": ...}`; `400` when all directives together would no longer fit the session start. |
| `DELETE /api/directives/{id}` | `{"cleared": id}` |
| `GET /api/events?after=ID&limit=N` | `{"events": [...]}` after `ID`, oldest first. |
| `GET /api/repos` | `{"repos": [{"name", "path", "base", "delivery"}]}` |
| `GET /` | A placeholder page until the web app is installed. |

### Chat commands

Answered by the harness with a `system` message, without a model turn; the orchestrator
never sees them.

- `/calm`, `/calm on`, `/calm off`: toggles or sets calm mode. While it is on, the
  orchestrator reports only outcomes, blockers and decisions, one line each.
- `/status`: the queue at a glance.

## WebSocket

`GET /api/ws?after=ID` upgrades to a WebSocket. Every message is a JSON text frame with a
`type`:

| Server sends | When |
| --- | --- |
| `{"type": "hello", "last_event_id": 88}` | First. |
| `{"type": "agents", "agents": [...]}` | On connect and whenever the overview changed (checked every half second while agents run, `elapsed_secs` included). |
| `{"type": "event", "event": Event}` | Every stored event after `ID` (`after=0`: all of them), then live. Without `after`, live only. |
| `{"type": "resync", "after": 88}` | The client read too slowly and missed messages: fetch `GET /api/events?after=88`. |
| `{"type": "error", "error": "..."}` | A message from the client could not be handled. |

The client may send `{"type": "chat", "text": "..."}`, which is `POST /api/chat`; the
stored messages come back as `chat` events.

### Loading initial snapshots

1. Read `last_event_id` from `/api/status` and save it.
2. Load `/api/chat`, `/api/items?all=true` and `/api/agents`.
3. Connect to `/api/ws?after=ID` using the saved cursor to replay events that arrived
   while the snapshots were loading. Deduplicate replayed events by event ID and
   upsert items and chat messages by their IDs since they can already be in the snapshots.
