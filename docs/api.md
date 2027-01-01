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
  The loopback port and allowed proxies reach the operator API, subject to the caller
  check below.
- Aeon's agents may read, but a change or a chat message from one is refused with `403`: here it
  would pass for the operator's word. On Linux Aeon looks up the process at the other end of the
  connection, whichever spelling of the address it used, and refuses a change when it cannot tell
  whose connection it is. Private Tailscale Serve supplies the original source IP in
  `X-Forwarded-For`. For a source on this computer, Aeon looks up the connections to every
  allowed Serve port as well. If an identifiable agent holds one, operator actions
  from this computer through Serve are refused, since the proxy does not identify which
  connection it is forwarding. A request from this computer through Serve that names a
  loopback `Host` is refused too. If the check cannot establish the caller, it also refuses.
  A separate operator browser on this computer can use the local Chat URL given in the
  refusal until the agent disconnects. Requests from other devices through Serve continue
  to work. Other proxies may hide the source, and on macOS Aeon cannot identify agent
  processes. These checks are guards against mistakes by agents running as the same user.
- Errors are `{"error": "..."}` with status `404` for an unknown item, card, memory, directive,
  pending profile suggestion, web file or path. Invalid requests return `400`, including
  unreadable bodies or queries. A failed settings transaction returns `500`.
- There is deliberately no endpoint that merges. The operator asks the orchestrator for it in
  chat, or selects an option with `effect: "merge"` on a merge card to authorize that commit
  by tap or [Talk confirmation](../talk/README.md#what-to-say).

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

**Card**: one thing that needs the operator. `kind` says what the answer does; `canvas` is whatever
the card agent composed to show this decision.

```json
{"id": 5, "kind": "merge", "state": "open", "question": "Merge the audit log export?",
 "repo": "api", "item_id": 1, "pr_url": null, "commit_sha": "4f2a9c1...", "has_diff": true,
 "lands": {"into": "main", "commits": 3, "earlier": 2, "with": [4]}, "grants": null,
 "change": "6 files, 81 lines", "title": "Merge the audit log export?",
 "canvas": [{"kind": "text", "text": "Admins get a button that downloads the whole audit log."},
            {"kind": "facets"},
            {"kind": "pair", "caption": "Audit page, with the new button",
             "before": {"path": "before.png", "width": 960, "height": 480, "moves": false},
             "after": {"path": "after.png", "width": 960, "height": 480, "moves": false}},
            {"kind": "measure", "label": "A year of rows", "before": 41.2, "after": 3.8, "unit": "s",
             "quote": "export of one year: 41.2 s before, 3.8 s after", "source": "report"}],
 "backed": true,
 "options": [{"label": "Merge", "detail": "authorizes this commit, no other", "effect": "merge"},
             {"label": "Not yet", "detail": "nothing is merged", "effect": "answer"},
             {"label": "Merge, add to the release", "detail": "authorizes this commit, no other", "effect": "merge"}],
 "suggest": "Merge",
 "facets": [{"key": "data", "label": "Data", "level": 2, "value": "1 index added",
             "basis": "cited", "evidence": [{"file": "db/0007_audit.sql", "at": 41}],
             "missed": {"files": 1, "places": [{"file": "db/seed.sql", "at": 97}]}},
            {"key": "network", "label": "Network", "level": null, "value": "not checked",
             "basis": null, "evidence": [], "missed": {"files": 0, "places": []}}],
 "withheld": null, "unpictured": null,
 "revision": 1, "work": null, "problem": null, "blocks": [3], "told": [],
 "stale": null, "resolution": null, "settled_why": null, "taken_back_by": null,
 "agent": {"model": "haiku", "runs": 1, "tokens": 178787, "cost_usd": 0.0065},
 "created_at": 1797112030, "settled_at": null}
```

| Field | Meaning |
| --- | --- |
| `kind` | What the answer does. `direction`: it goes to the items that wait for it. `question`: back to the running worker that asked. `merge`: it can authorize `aeon merge`. `profile`: it applies or drops a suggestion. `vision` reviews an immutable repository proposal and requires a scoped decision. |
| `state` | `open`, `resolved` (answered), `withdrawn` (taken back) or `overtaken` (its item was merged or cancelled, has newer work than a merge card, or the pull request of a merge card ended on GitHub, or a Vision base or repository changed). While other items wait for its answer, a card stays open and says so in `stale`: only a merge decides them too. Only an open card changes. |
| `question` | The orchestrator's words. Show them while `title` is `null`: the card agent has not written the card yet, or `problem` says why it could not. |
| `commit_sha`, `pr_url` | The item's when the card was raised. A merge card authorizes no other commit, and no branch but `lands.into`. |
| `lands` | For a merge card, what reaches the branch `into`: `commits` in all, of which `earlier` were there before the item started, because it builds on other work; `with` lists the unmerged items these belong to. Otherwise `null`. |
| `grants` | For an open Profile card, the whole "Standing merge authority" section that approving gives force, if the suggested text has one that grants. Show it word for word: the diff may leave it out. Otherwise `null`. |
| `change` | The size of the change behind the card, in words, or `null`. |
| `canvas` | What the card agent composed, top to bottom: a list of blocks, described below. Can be empty. |
| `backed` | Whether the canvas has something the operator can see for themselves: a file, a comparison, a measurement, a quote, a diff or facets read from one. A view has to say when it does not. |
| `options` | What can be chosen. `effect` is `answer` (says what to do, gives no right), `defer` (tells the orchestrator to use its judgement), `merge`, `approve` or `reject` (a Profile or Vision proposal). Only a merge card can offer `merge`. Show its detail. Each grant needs its own tap or a complete Talk readback and spoken confirmation. Talk posts the same revision-bound choice. A handoff or free card answer never grants it. |
| `withheld` | Why an open merge card does not offer Merge: Aeon has not read yet what the merge brings, could not read it, or the card no longer fits its item. Otherwise `null`. |
| `unpictured` | For a merge that changes an interface while `canvas` compares no before with its after: `{"files", "first"}`, how many such files and one of them. Otherwise `null`. Aeon goes by the names of the files. A view has to say it. |
| `suggest` | The label of the option the card agent would pick, or `null`. |
| `facets` | What the change does, the known ones always all of them in the same order; empty when the card agent drew none. A `key` that starts with `own:` is a facet of the card agent's own. They stand where `canvas` has its `facets` block. `level` is 0 (nothing found, which is no proof) to 3 (breaks others or cannot be undone), or `null`: nobody checked. `basis` is `measured` (by Aeon), `cited` (the card agent's reading of lines it cites; Aeon checked only that the diff has them) or `inferred` (its judgement; always so for level 0). `evidence` gives files and the lines, from 1, of the diff text that `GET /api/cards/{id}/evidence` returns. `missed` counts the files where Aeon's search found signs that the card agent did not cite, with a place in each of the first 12. |
| `revision` | Counts the changes to what the card shows: its words, the evidence kept for it and what waits for it. An answer names the one it was read at. |
| `revised` | What the card agent last changed on a card that was there to read already, or `null`: `{"at", "title", "answers", "facets", "blocks", "removed", "moved"}`. `blocks` are the positions in `canvas` of parts that are new or different, `removed` counts parts that are gone, and the others say whether that part of the card changed. A view has to say that a card was revised. |
| `work` | `composing` or `replying` while the card agent has work to do, else `null`. |
| `blocks` | Open items that cannot go on before the answer. Those in the queue are not started. |
| `told` | Once answered, the items the answer is for: `{"item", "read"}`, `read` once a worker has read it. A running worker gets it over the bus, any other in the prompt of its next run. |
| `stale` | What moved since the card was written, such as `#4 was running, now failed` or a pull request that ended on GitHub, or `null`. |
| `resolution` | `{"label", "words", "effect"}`: the option chosen, or the operator's own words. |
| `settled_why` | Why the card was withdrawn or overtaken, if known. |
| `taken_back_by` | On a card answered Merge, the later merge card whose answer ended that permission before it was used. |
| `agent` | What the card agent has used on this card, replies included. |

On a merge card, the card agent can extend the fixed Merge action in `aeon card write` with
`{"label":"Merge","also":"add to the release","merge_now":true}`. Aeon supplies the full label shown above.
Send that label and the displayed revision in `choice`. The orchestrator gets the label and
any agent-supplied detail with the approval. Ordinary labels, suggestions, free text and
voice handoffs grant no permission, even when they repeat the same words.
The card agent must set `merge_now: true` only when the whole choice, including its detail,
unconditionally authorizes merging now. Leave it out for a delay, condition or change needed
before merging. Its default is false, so the choice only answers.

**Canvas block**: an object with a `kind`. All text in it is written by an agent: insert it as text.

| `kind` | Fields |
| --- | --- |
| `text` | `text`: Markdown. |
| `file` | `file`, `caption`. With `height` it is a page the card agent built, to be shown that many pixels tall in a frame with an empty `sandbox`, asked for with `&still=1`; `scripted` says that it does more once it may run scripts. Without `height`, a file like any other on the shelf. |
| `pair` | `before`, `after`, `caption`: the same thing without and with the change. |
| `measure` | `label`, `before` (`null` for a single number), `after`, `unit`, `quote`, `source`. |
| `quote` | `text`, `caption`, `source`: copied output. |
| `sides` | `title`, `pros`, `cons`: reasons for and against. |
| `diff` | `text`, `caption`: lines of a patch as the card agent copied them. Aeon did not check them. |
| `facets` | None: the card's `facets` stand here. |
| `broken` | `what`, `why`, `text`: what the card agent meant to show, and why it cannot be. |

A file is `{"path", "width", "height", "moves"}`: a file on the item's shelf, or on the
orchestrator's if `item_id` is `null`. `width` and `height` are `null` for a recording or a page, and
`moves` marks a picture that plays by itself. `source` says where Aeon found the quoted words, the
worker's `report` or its `log`; `null`: nowhere, so they are the card agent's word. New kinds can
come: name what you cannot show.

**Card message**: `{"id": 9, "card_id": 5, "role": "agent", "text": "...", "at": 1797112030}`.
`role` is `operator`, `agent`, `note` (Aeon says why there is no reply or no diff), or `revision`
(Aeon says what the card agent changed on the card, just before its reply).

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

| `kind` | What the answer does. `direction`: it goes to the items that wait for it. `question`: back to the running worker that asked. `merge`: it can authorize `aeon merge`. `profile`: it applies or drops a suggestion. `vision` reviews an immutable repository proposal and requires a scoped decision. |
| --- | --- |
| `chat` | A Message. |
| `item` | `{"what": ..., "item": Item without brief}`; `what` is `queued`, `started`, `shipping`, `succeeded`, `failed`, `cancelled`, `cancel_requested`, `blocked`, `unblocked`, `requeued`, `retried`, `follow_up` (a CLI request requeued a succeeded item), `follow_up_failed`, `follow_up_cancelled` or `waiting` (the reason a queued item waits changed). |
| `memory` | `{"what": "remembered" or "forgotten", "id": ..}` |
| `directive` | `{"what": "set" or "cleared", "id": ..}` |
| `wakeup` | `{"what": "scheduled" or "cancelled", "id": ..}`. A firing wakeup posts an `event` chat message. |
| `profile` | `{"repo": "name"}` or `{"repo": null}`. Refresh Profile and any open Vision for this repository. |
| `card_preferences` | `{}`. The card preferences changed. |
| `card` | A Card, with its `item_id` if it is about an item. Sent whenever the card itself changed. |
| `card_message` | A Card message. |
| `merge` | `{"asked": "the operator's words"}` for `item_id`, or the card and full chosen label, e.g. `{"asked":"inbox card c5, answered Merge, add to the release"}`. |
| `worktree` | `{"kept": "/path", "files": 2}` or `{"kept": "/path", "why": "..."}`: a shipped item's worktree was kept, for its uncommitted files or because it could not be removed. |
| `limit` | `{"limit": "time limit of 60 s reached", "tokens": ..}` for `item_id`. |
| `setting`, `repo` | The change. A `setting` is `{"key", "value"}`. |

## HTTP

| Request | Answer |
| --- | --- |
| `GET /api/status` | `{"version", "calm", "items": {"queued": 2, ...}, "max_agents", "last_event_id", "text"}`; `text` is what `/status` prints. |
| `GET /api/chat?after=ID&limit=N` | `{"messages": [...]}` after `ID`, oldest first; without `after`, the latest `N` (default 200, at most 1000). |
| `POST /api/talk/open` | Starts or reuses the optional Talk executable beside this daemon. Returns a private `{"url":"…"}` with `Cache-Control: no-store`. The fragment pairs one tab. Never log or share it. Requires Linux caller identification and a matching Chat Origin and Host. Remote pairing requires dedicated private Tailscale Serve routes on the same host for this Aeon and Talk, with a single source IP supplied by Serve. The operator check also covers connections from the Aeon computer to the Serve port. Funnel is refused. Talk also checks the caller at its own listener. |
| `POST /api/talk/handoff` `{"words":["..."],"agreed":"..."}` | Returns `{"message": ...}` on local acceptance. Queues a redacted event for the orchestrator, separating transcript turns from Talk’s brief. No part can count as an operator chat quote. |
| `POST /api/chat` `{"text": "..."}` | The operator speaks. `{"messages": [...]}`: the message as stored and, for a chat command, the harness's answer. The orchestrator's reply arrives later, as an event. |
| `POST /api/chat/images` | The operator speaks and shows images. A `multipart/form-data` body: `text`, then one to eight `image` files, each followed by its `preview` if it has one. `{"messages": [...]}`. See [chat images](#chat-images). |
| `GET /api/dictation` | How [dictation](#dictation) stands on the Aeon host: `{"ready", "unsupported", "parts": [{"what", "from", "bytes", "have"}], "job": {"status", "error"}, "host"}`. `ready` says a recording can be written down. `unsupported` says why Aeon cannot set it up by itself and what the operator can do, else `null`. `parts` are the downloads with what of each has arrived (`from` is a page about it), `job.status` is `idle`, `downloading`, `checking` or `failed` (with `error`), and `host` is the name of the computer that hears recordings. |
| `POST /api/dictation/setup` | Starts setting dictation up in the background, unless it is ready or a setup runs, and returns the `GET` body. Poll that for progress. |
| `DELETE /api/dictation/setup` | Stops a setup and returns the `GET` body. What has arrived stays, and the next setup goes on from there. |
| `POST /api/dictation/transcribe` | A recording as `application/octet-stream`: 16 kHz mono signed 16-bit little-endian samples, up to two minutes (3,840,000 bytes). `{"text": "..."}`, empty when no words were heard. `400` when dictation is not set up or the body is not whole samples, `413` for a longer recording, refused by its `Content-Length` before it is read. |
| `GET /api/cards?all=true` | `{"cards": [...]}`: the open cards, longest wait first, and with `all` the last 100 settled ones. |
| `GET /api/cards/{id}` | `{"card": ..., "messages": [Card message, ...]}` |
| `GET /api/cards/{id}/evidence` | The Diff the card's facets were read from, kept when it was written. For Profile or Vision, the proposed change. Empty when the card is about no change. |
| `POST /api/cards/{id}/messages` `{"text": "..."}` | The operator asks the card agent something, in at most 4000 characters. `{"message": ...}`; the reply arrives later, as an event. |
| `POST /api/cards/{id}/recheck` | Has the card agent read everything again and write the card anew. `{"card": ...}` |
| `POST /api/cards/{id}/resolve` `{"choice": {"label", "revision"}}` or `{"said": {"text", "revision"}}` | The operator's answer, which is final. `{"card": ...}`. Refused when the card is settled, changed since `revision`, or no longer fits its item, and for Merge while the card is `withheld`. `{"words": "..."}` answers without naming a revision, so no change to the card refuses it. Words never merge or approve: on Profile and Vision cards they reject. For Vision choices send `{"vision":{"repo","base","revision","label"}}` with the displayed repository, approved base version, card revision and `Approve` or `Reject`. |
| `GET /api/items?all=true` | `{"items": [...]}` in queue order: open items, or with `all` every item. |
| `GET /api/items/{id}` | `{"item": ...}` |
| `POST /api/items/{id}/cancel` | Cancels a waiting item at once; asks the daemon to stop a running one (`cancel_requested`); refused once delivery has begun. `{"item": ...}` |
| `POST /api/items/{id}/retry` | Queues a failed, cancelled or blocked item again, continuing in its worktree and session. `{"item": ...}` |
| `GET /api/items/{id}/log?after=ID&limit=N` | `{"log": [Log entry, ...]}` after `ID`, oldest first (`after=0`: from the first entry); without `after`, the latest `N` (default 200, at most 1000). |
| `GET /api/items/{id}/diff` | A Diff. |
| `GET /api/agents` | `{"agents": [...]}`. The orchestrator's `engine`, `model` and `effort` are those of the turn in flight, else of the next turn: the settings, or the engine that stands in while the selected one is signed out or missing. `GET /api/settings` names that one as `orchestrator.standby`: `{"for", "engine", "model", "effort"}`, where `for` is the selected engine, else `null`. While it is set, `fresh_because` is about a next turn on the stand-in. |
| `GET /api/assets?item=ID` | `{"origin": "http://127.0.0.1:17420", "dir": "/home/me/.local/share/aeon/assets", "shelves": [Shelf, ...], "more": false}`. Without `item`, the 50 newest shelves that hold anything, the orchestrator's first; `more` says there are others. `origin` is where this client finds [agent files](#agent-files), or `null` when a proxied address has no asset origin configured or discovered via `aeon serve --tailscale`. `dir` is where agents find the shelves (`$AEON_HOME/assets`, `<dir>/<item>/FILE`), or `null` if that path is not UTF-8. |
| `GET /api/memory?q=QUERY` | `{"memories": [{"id", "text", "created_at"}]}`, newest first; `q` is words that must all occur, or an id. |
| `DELETE /api/memory/{id}` | `{"forgotten": id}` |
| `GET /api/directives` | `{"directives": [{"id", "text", "created_at"}]}` |
| `POST /api/directives` `{"text": "..."}` | Adds a directive, a temporary instruction in the operator's words. `{"directive": ...}`; `400` when all directives together would no longer fit the session start. |
| `DELETE /api/directives/{id}` | `{"cleared": id}` |
| `GET /api/vision/{repo}` | `{"repo","path","version","text","history"}`. Version 0 has empty text. History lists proposals newest first, with card ID, author, rationale, tradeoffs, state, creation and settlement times, approved version and any restore source. |
| `POST /api/vision/{repo}` | Submit `{"path","base","text","rationale","tradeoffs"}` for review against the current checkout path and version. For a restore replace `text` with `restore` (an approved version number). Returns `{"card": ...}`. |
| `GET /api/cards/{id}/vision` | `{"repo","path","base","text","author","rationale","tradeoffs","diff"}`. Show the literal diff before enabling choices. Vision cards need no agent composition and cannot be rewritten. |
| `GET /api/profile` | `{"mode": "ask" or "auto", "repos": [registered names], "suggestions": [{"id", "repo", "diff"}]}`. A suggestion's `repo` is `null` for the global profile. |
| `GET /api/profile/document?repo=NAME` | `{"text": "Markdown"}`. Omit `repo` for the global document. |
| `PUT /api/profile/document?repo=NAME` `{"text", "base"}` | Saves the Markdown and returns `{}`. Omit `repo` for global. An optional `base` rejects the edit if the saved text has changed. |
| `GET /api/profile/cards` | `{"text": "Markdown", "max_bytes": 16384}`: how the operator wants cards made. Only card agents are sent it. |
| `PUT /api/profile/cards` `{"text", "base"}` | Saves it and returns `{}`. Empty clears it. `base` works as above. `400` when it is longer than `max_bytes`. |
| `PUT /api/profile/mode` `{"mode": "ask" or "auto"}` | Sets how future suggestions are applied and returns `{}`. |
| `POST /api/profile/suggestions/{id}` `{"approve": true or false}` | Approves or rejects a pending suggestion and returns `{}`. Approval fails if the profile has changed since the diff was made. |
| `GET /api/profile/pack?kind=share` or `kind=migration` | The profile as a [pack](#profile-packs): an `application/x-tar` file named in `Content-Disposition`. |
| `GET /api/profile/pack/contents` | What a pack exported now would hold: `{"names": {"share", "migration"}, "global", "repos", "cards", "visions", "settings", "engines", "memories"}`. |
| `POST /api/profile/pack?name=FILE` | A pack file as the body. What importing it would change, in each mode; writes nothing. See [profile packs](#profile-packs). |
| `POST /api/profile/import?name=FILE&mode=MODE&fingerprint=F` | A pack file as the body. Imports it: `{"restore", "sums", "proposals"}`. |
| `GET /api/profile/import` | `{"restore": {"at", "name", "mode", "sums", "proposals"}}` for the last import, or `null` when there is none to undo. |
| `DELETE /api/profile/import` | Keeps the last import: its restore point ends. `{}` |
| `POST /api/profile/import/undo` `{"force"}` | Puts the profile back as it was before the last import and withdraws the Vision proposals it sent. `{"undone", "at", "conflicts"}`. |
| `GET /api/settings` | `{"settings": [{"key", "value", "default", "about"}], "orchestrator": {"busy", "running", "turns", "max_turns", "fresh_because"}}`. `running` is the `{engine, model, effort}` a turn in flight began with, else `null`. `fresh_because` says why the next turn starts a fresh session (`no conversation is open`, `the engine changed` or `the session reached its turn limit`), else `null`: the next turn continues the conversation. |
| `PUT /api/settings` `{"KEY": "value", ...}` | Sets known settings, all or none, and returns the `GET` body. A failed write or verification rolls back the batch and returns `500`. `400` for an unknown key, an invalid value or a startup-only setting (`allow_origin` or `asset_origin`; use `aeon config` and restart). A model or effort is trimmed and must pass what Tau checks in a run, so a bad one is refused now and not on every turn: no leading `-`, no control characters, at most 128 characters, and an effort of one word (letters, digits, `_`, `-`). Any other name is accepted, listed or not; the engine must be `claude-code`, `codex` or `agy`. One pairing is refused with `400`: a Claude alias (`opus`, `sonnet`, `haiku`) with any engine but `claude-code`, for the orchestrator (`orchestrator_*`) as for the card agent (`card_*`), judged on the engine and model the write would leave, so change both in one request. The reply holds the values as stored. A page that saves what it showed sends `{"set": {"KEY": "value", ...}, "base": {"KEY": "value it read", ...}}` instead: the write happens only if every setting in `base` still has that value, checked in the same transaction as the write. If one has moved, nothing is written and the reply is `400` with ``the settings changed: `KEY` is now `value`; reload them before saving``, so a change made elsewhere in between is never written over. A turn in flight finishes on the choices it began with: the change applies from the next turn, which resumes the session for a model or effort change and starts a fresh one for an engine change. |
| `GET /api/engines[?after=N]` | `{"checking", "check", "engines": [{"id", "state", "reason", "models", "efforts"}], "catalog_error"}`. When no result is less than 10 seconds old, the daemon starts or shares a background check and returns `checking: true` with `check: null` and an empty list. Poll until `checking: false`. `check` numbers the finished check; `after=N` asks for one later than check `N`, so a "check again" never answers with what is already on screen. Each CLI has 4 seconds. A confirmed subscription login reads `ready`, and so does a Claude login made with a setup token (`CLAUDE_CODE_OAUTH_TOKEN`) on Anthropic's own API, as Tau accepts it; a missing CLI reads `not_installed`, and a confirmed sign-out or incompatible login `not_signed_in`. Failed, timed-out or inconclusive checks read `unknown`. The reason never includes sign-in output. Suggestions come from `tau models` plus the Claude aliases. |
| `GET /api/events?after=ID&limit=N` | `{"events": [...]}` after `ID`, oldest first. |
| `GET /api/repos` | `{"repos": [{"name", "path", "base", "delivery"}]}` |
| `GET /api/usage` | Subscription usage; checks the providers first when the last check is over 5 minutes old. `{"checked_at", "providers": [{"provider": "claude", "codex" or "agy", "plan", "error", "windows": [{"label", "used", "resets_at", "window_secs", "pace", "status", "note"}]}], "history": [{"provider", "label", "points": [[hour, used]]}], "spend": [{"at", "source", "engine", "cost_usd", "tokens"}]}`. `used` is a percentage; `pace` is `{"projected", "runs_out_at"}` or `null` early in a window; `status` is `out` (100%), `nearly_out` (90% to below 100%), `unknown` (no pace available), `at_risk` (runs out before reset) or `on_pace`, in that priority order, and `note` says it in words, as `/usage` does; `error` says why a provider is not available. `history` has each hour's highest reading for 31 days, and `spend` what was used in that time: a row per finished item (`source` `item`, its whole cost), per orchestrator turn (`orchestrator`) and per answer of the setup helper (`setup`). |
| `GET /` | The web app's `index.html`, with a `Content-Security-Policy` that keeps it to this daemon. |
| `GET /assets/{name}` | Another file of the web app, by its flat name. |

The web app's files are built into `aeon`; `aeon serve --web DIR` reads them from `DIR` on
each request instead (names of letters, digits, `.`, `_` and `-`, not starting with `.`).
Every file is served with `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`.

### Setup

These routes are intended for the operator. Requests identified as agents of this home
receive `403`, including `GET`. Where setup stands is kept in a table of its own, apart
from the settings.

The helper behind `/api/setup/session` and `/api/setup/agent` is Claude Code started with
tools and local hooks disabled and session persistence off. It stays off, and `assistant`
in `GET /api/setup` says why, in these cases:

- An organization manages Claude Code on the computer: policy files in `/etc/claude-code`
  (`/Library/Application Support/ClaudeCode` on macOS), a device policy, or settings its
  organization sent to the account. Such a policy can run hooks that no flag switches off, so
  Aeon looks before it starts anything and does not start the helper. Under WSL the Windows
  policy cannot be read, so the helper is off there too.
- Aeon cannot tell an agent's request from the operator's, which today is every system but
  Linux. There the two helper routes answer `403` to everyone, so no agent can reach the helper
  either.

Setup by hand is complete in both cases. Each answer runs under a session id Aeon chose, and
whatever Claude Code kept of it is removed however the run ends: answered, failed, stopped,
timed out or cut off. A run that started a hook, used a tool, ran another session, kept any
history, wrote where it ran or saw a policy arrive turns the helper off until the daemon restarts.

The run is marked as an agent of this home (`AEON_AGENT=setup` and `AEON_HOME`), with no Tau
bus. On operator-only routes the Linux caller check refuses marked processes and their
identifiable descendants. The `aeon` command rejects invocations carrying `AEON_AGENT=setup`.
These checks guard against accidental operator actions. The CLI and any managed hooks that
run share Aeon's same-user trust model. Processes running as the same user can bypass these checks.

| Request | Reply |
|---|---|
| `GET /api/setup[?after=N]` | While the logins are being checked: `{"state", "checking": true, "check": null, "engines": []}`. Then `{"state", "checking": false, "check", "engines", "catalog_error", "advice", "repair", "repair_base", "assistant"}`. `state` is `first_run` (a new home), `offer` (a home in use before setup existed), `completed`, `skipped` or `dismissed`. `engines`, `check` and `after` are as in `GET /api/engines`. `advice` is `{"orchestrator", "card"}`, each `{"engine", "model", "effort", "why"}` on a signed-in engine or `null` when none is. `repair` holds the settings to write so that both agents can run when their engine cannot, and is empty when they can. `repair_base` holds the agents' six settings as they were when `repair` was worked out: write the repair with `PUT /api/settings` `{"set": repair, "base": repair_base}`, so that a setting changed since is not written over. `assistant` is `{"available": true, "engine", "model", "effort"}` or `{"available": false, "reason", "needs_login"}`. |
| `PUT /api/setup` `{"outcome"}` | Records how setup ended and returns `{"state"}`. `completed` always counts. `skipped` and `dismissed` settle only a home still at `first_run` or `offer`, so leaving a later run does not undo a finish. |
| `POST /api/setup/session` | Opens the helper for one page: `{"token", "expires_in_secs"}` (30 minutes). A new session ends the one before it. `400` while the logins are unchecked. |
| `DELETE /api/setup/session` `{"token"}` | Ends that session and stops an answer under way. |
| `POST /api/setup/agent` `{"token", "text", "step", "fields"}` | Asks the helper one thing, at most 600 characters, one question at a time and 40 a session. `step` is `accounts`, `start`, `orchestrator`, `voice`, `inbox`, `profile` or `review`. `fields` are the page's current choices: `orchestrator_engine`, `orchestrator_model`, `orchestrator_effort`, and the two lists `card_lines` and `profile_lines`. A list is at most 8 one-line sentences of plain text (240 characters each, no Markdown, markup or links), or `null` when the text on the page has another shape, in which case the helper is not shown it. The reply is `{"reply", "patch"}`, with `"refused": "why"` and an empty patch when what it proposed did not pass the checks. `patch` holds changed fields only: the orchestrator fields checked against the signed-in engines and their models, a list as a whole under the same limits, and, only for a list sent as `null`, `card_add` or `profile_add` with one sentence to add. `{"unavailable": "why"}` means the helper is off for this daemon, also when it is found so before or during this answer; no patch comes with it. Nothing is saved: the page applies the patch to its draft and saves through `PUT /api/settings`, `/api/profile/document` and `/api/profile/cards` when the operator confirms. |

The helper makes one Claude Code run per question, with tools, local hooks, MCP servers,
skills and session persistence disabled, an empty working directory, a fixed system prompt,
and no Tau bus. The daemon checks each run's report for tools, hooks, MCP servers, commands,
skills and the expected session id. A run that fails these checks is discarded and the helper
turns itself off. The helper requires a Claude Code login. Codex and agy have no supported
adapter for this kind of run. Its answers appear in `GET /api/usage` as `setup` spend.

### Profile packs

A pack is the operator's profile as one plain `.tar` file, to give someone or to take to another
machine. It is a folder of Markdown that can be read, diffed and published like any other:

```text
aeon-profile-2026-12-21/
  README.md             what this is, for whoever opens it
  pack.json             {"format": "aeon-profile", "version": 1, "kind", "exported_at", "aeon", "settings", "engines"}
  profile/global.md
  profile/cards.md
  profile/repos/<repo>.md
  vision/<repo>.md      approved Vision
  memories/0001.md ...  a migration pack only
```

`kind` is `share` (named `aeon-profile-DATE.tar`) or `migration` (`aeon-migration-DATE.tar`),
which adds the memories. `settings` holds the taste-level settings only: `orchestrator_model`,
`orchestrator_effort`, `card_model`, `card_effort`, `merge_method`, `calm` and
`max_session_turns`, of which a pack can set at most 1000. `profile_updates` never travels, since
`auto` lets an agent change the profile unasked. `engines` names the engine each agent's model and
effort were chosen for.
A repository's standing merge authority section is left out of an exported file and dropped
from an imported one; an import that would change the authority the operator gave for a
repository leaves that document as it is.

A pack carries preferences, never permissions. Repository paths, origins, agent and load limits,
time limits, directives, merge authority, items, cards, chat, assets, usage and spend are never
written to one and never read from one. On import, such keys in `pack.json` are listed as
`ignored`, and files outside the layout above as `unread`; neither is read further. A pack is
untrusted text: names are checked, each part is at most 1 MB and the file at most 16 MB.

The preview (`POST /api/profile/pack`) is `{"name", "kind", "exported_at", "aeon", "parts",
"settings", "engines", "visions", "memories", "skipped", "ignored", "unread", "more_unread",
"sums", "seed", "fingerprint"}`. Each of `parts` is one document (`part` `global`, `repo` with
its `repo`, or `cards`) with `lines`, the union of both texts: each `{"tag", "text"}` with `tag`
`same`, `mine` (the operator's line, which an overwrite removes), `add` (the pack's, written by
either mode) or `theirs` (the pack's, written by an overwrite only). `merge` and `overwrite` say
what each mode would change in it: `{"added", "removed", "changes", "problem"}`. `settings` are
`{"key", "yours", "theirs", "problem", "changed"}`, where `changed` is what an overwrite would
change. Each of `visions` is `{"repo", "state"}`, `state` being `proposed` (it would go to the
Inbox), `approved` (it is the approved text already) or `waiting` (the same proposal is open in the
Inbox). `memories` is `{"in_pack", "new", "removed", "invalid"}`, or `null` for a shared pack.
`skipped` names repositories this machine does not have. `sums` has a summary per mode, and
`seed` the pack's `global` and `cards` text for setup.

`mode` is one of:

- `merge`: adds the pack's lines the operator does not have, and nothing else. It never removes
  or rewords a line and leaves every setting as it is.
- `overwrite`: replaces each document and taste setting the pack holds; a part it does not hold
  stays as it is. A model or effort is taken only when the pack chose it for the engine this
  machine uses.
- `setup`: what setup saves at Review: the repository documents as a merge, the taste settings
  other than the agents', the Vision proposals and the memories. The global profile and card
  preferences come with the setup draft instead.

Under every mode a Vision arrives as an Inbox proposal, never as approved text, and a migration
pack's memories are added. An overwrite also removes memories the pack does not hold. `merge`
and `overwrite` need the preview's `fingerprint`: if the profile changed since, the import is
refused with `400` and nothing is written. They keep one restore point, which the next import
or Keep changes ends. Undo refuses to drop a change made since the import, and lists it in
`conflicts` with `undone: false`; sending `force: true` undoes it anyway.

The `POST` and `DELETE` routes, the preview included, are for the operator: requests identified
as agents of this home receive `403`. Nothing here changes how items are queued, how workers run or how the orchestrator behaves.

### Agent files

A second loopback listener serves what agents published, at `GET /{item id or orchestrator}/{path}`
on the `origin` above. It knows no other request, reads only regular files inside the shelf and
follows no link. `?v=` (part of `src`) lets a browser cache that version for good, `&download=1`
asks for a download, and single byte ranges are answered. `&still=1` gives a page with its animations
and transitions ended at once, for showing it in the middle of something else.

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
- Only the app's own origins may read the bytes across origins. They are also the only frame
  parents, except for HTML requested with `&still=talk`. That still permits only the local or
  remote Talk origin paired by the running launcher on the corresponding route. It runs no
  scripts and is never cached. Talk gets no cross-origin read access.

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

### Dictation

- Nothing of it runs or downloads until the operator asks. On Linux x86_64 and arm64, setup
  downloads whisper.cpp's release b5907 from GitHub and its `base.en` model (quantized `q5_1`)
  from a pinned Hugging Face commit with `curl` over HTTPS, with none of the operator's curl
  settings. A download that stops goes on from where it was. Each file is checked against its
  SHA-256, unpacked and run once on a second of silence where it arrived, and only then put in
  `voice/` in Aeon's home. Elsewhere setup downloads the model and uses a `whisper-cli` found on
  Aeon's PATH, `/opt/homebrew/bin` or `/usr/local/bin`.
- A recording is written down by one `whisper-cli` at `nice` 10 with half of the processor's
  threads (2 to 4), one recording at a time, for at most a minute. The sound reaches it on stdin
  and the words come back on stdout: neither is written to disk or logged. It gets only `HOME`,
  `TMPDIR` and `LANG` of the daemon's environment.
- Under a tenth of a second is no speech and gets `""` without running Whisper. What Whisper
  writes about sounds, such as `[BLANK_AUDIO]`, or a lone `(keyboard clicking)` or `*explosion*`,
  is left out.
- Agents may read `GET /api/dictation`; setup and recordings are the operator's (`403`).

### Chat commands

Answered by the harness with a `system` message, without a model turn; the orchestrator
never sees them.

- `/calm`, `/calm on`, `/calm off`: toggles or sets calm mode. While it is on, the
  orchestrator reports only outcomes, blockers and decisions, one line each. A turn without an
  operator message may answer a worker's progress note with `[silent]`, which Aeon does not post.
- `/status`: the queue at a glance.
- `/usage`: subscription usage for Claude, Codex and agy, as `GET /api/usage` checks it.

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
| `{"type": "cards", "cards": [Card, ...]}` | When other work changed what open cards block, or made them stale: those cards. Not replayed: read `GET /api/cards` after each `hello`. |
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
2. Load `/api/chat`, `/api/items?all=true` and `/api/agents`, and for the inbox
   `/api/cards?all=true`.
3. Connect to `/api/ws?after=ID` using the saved cursor to replay events that arrived
   while the snapshots were loading. Deduplicate replayed events by event ID and
   upsert items, cards and chat messages by their IDs since they can already be in the snapshots.
