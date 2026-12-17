"""Incremental subscription CLI metering. Estimates drive stops, never measured USD."""

import json
import math
from collections import defaultdict
from dataclasses import dataclass, field
from itertools import chain
from operator import add, sub
from pathlib import Path

from claude_stream import CLAUDE, ClaudeReplay, ClaudeReplayError, notification_result

ZERO = (0, 0, 0, 0)

MODEL = (
    "inputTokens",
    "outputTokens",
    "cacheReadInputTokens",
    "cacheCreationInputTokens",
)
CODEX = (
    "input_tokens",
    "output_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
)


def counts(raw, keys):
    if not isinstance(raw, dict):
        raise TypeError("Invalid CLI usage object")
    values = tuple(raw.get(key, 0) for key in keys)
    if not all(type(n) is int and n >= 0 for n in values):
        raise ValueError("Invalid CLI token counts")
    return values


def codex_tokens(raw):
    inputs, outputs, cached, written = counts(raw, CODEX)
    if cached + written > inputs:
        raise ValueError("Invalid Codex cached token count")
    return inputs - cached - written, outputs, cached, written


def updates(path, offsets, markers=()):
    with path.open("rb") as stream:
        stream.seek(offsets.get(path, 0))
        for line in stream:
            if not line.endswith(b"\n"):
                break
            if not markers or any(marker in line for marker in markers):
                yield json.loads(line)
            offsets[path] = stream.tell()


def price(row, rates):
    return sum(n * rate for n, rate in zip(row, rates, strict=True)) / 1e6


@dataclass
class ClaudeRun:
    session: str | None = None
    messages: dict = field(default_factory=dict)
    helpers: dict = field(default_factory=dict)
    lifetime: tuple | None = None
    added_tokens: tuple = ZERO
    added_cost: float = 0.0
    turn: tuple = ZERO
    cost: float | None = None
    finished: bool = False
    counts_complete: bool = False
    estimated_thinking: int = 0

    def accept(self, event):
        if event.get("parent_tool_use_id") is None and event.get("session_id"):
            self.session = event["session_id"]
        if event.get("subtype") == "thinking_tokens":
            delta = event["estimated_tokens_delta"]
            if type(delta) is not int or delta < 0:
                raise ValueError("Invalid estimated thinking tokens")
            self.estimated_thinking += delta
        if event["type"] == "assistant":
            self.observe(event["message"], helper=bool(event.get("parent_tool_use_id")))
        if event["type"] != "result" or event.get("parent_tool_use_id"):
            return
        models = (event.get("modelUsage") or {}).values()
        rows = [counts(model, MODEL) for model in models]
        self.lifetime = tuple(map(sum, zip(*rows))) if rows and any(map(any, rows)) else None
        usage = event.get("usage") or {}
        self.turn = counts(usage, CLAUDE)
        if self.lifetime:
            self.counts_complete = all("inputTokens" in m and "outputTokens" in m for m in models)
        else:
            self.counts_complete = "input_tokens" in usage and "output_tokens" in usage
        self.cost = reported_cost(event.get("total_cost_usd"))
        if self.lifetime:
            self.read_increments(event.get("model_usage_since_last_result"))
        self.finished = True

    def read_increments(self, models):
        if models is None or models == {}:
            # The result can reclassify streamed tokens between cache and input.
            self.added_tokens = tuple(map(min, self.lifetime, streamed(self)))
            return
        if not isinstance(models, dict):
            raise TypeError("Invalid Claude per-model increments")
        rows = [counts(model, MODEL) for model in models.values()]
        costs = [reported_cost(model.get("costUSD")) for model in models.values()]
        self.added_tokens = tuple(map(sum, zip(ZERO, *rows, strict=True)))
        self.added_cost = math.fsum(cost for cost in costs if cost is not None)

    def observe(self, message, helper):
        row = counts(message.get("usage") or {}, CLAUDE)
        if any(row):
            messages = self.helpers if helper else self.messages
            messages[message["id"]] = row


def reported_cost(value):
    if value is None:
        return None
    if type(value) not in (float, int) or not math.isfinite(value) or value < 0:
        raise ValueError("Invalid Claude total_cost_usd or costUSD")
    return value


def streamed(run):
    """An invocation's own usage as its stream showed it, a floor for what it added."""
    total = ZERO
    for row in (*run.messages.values(), *run.helpers.values()):
        total = tuple(a + b for a, b in zip(total, row, strict=True))
    return tuple(map(max, total, run.turn))


def reconcile(runs):
    """Count each result once and match earlier streams to unexplained counter growth."""
    # Export can reorder logs. When another result supplies the base counter,
    # only the delta belongs to this result, even if the base appears later.
    checkpoints = {run.lifetime for _, run in runs if any(run.added_tokens)}
    paths = {path for path, _ in runs}
    written = {path: path.stat().st_mtime_ns for path in paths}
    total = ZERO
    cost = 0.0
    pending = []
    # Stable sorting preserves event order within each log.
    for path, run in sorted(runs, key=lambda entry: written[entry[0]]):
        if not run.lifetime:
            pending.append((path, run))
            cost = max(cost, run.cost or 0)
            continue

        base = tuple(map(sub, run.lifetime, run.added_tokens))
        room = tuple(map(sub, base, total))
        total = tuple(map(add, total, run.added_tokens))
        cost += (run.cost or 0) if base == ZERO else run.added_cost
        if base in checkpoints:
            continue

        total = tuple(map(max, total, run.lifetime))
        cost = max(cost, run.cost or 0)
        unsaved = []
        for source, stopped in pending:
            remaining = tuple(map(sub, room, streamed(stopped)))
            if (source == path or written[source] < written[path]) and min(remaining) >= 0:
                room = remaining
            else:
                unsaved.append((source, stopped))
        pending = unsaved

    total = tuple(map(max, zip(total, *checkpoints, strict=True)))
    cost = max(cost, max(run.cost or 0 for _, run in runs))
    assert len(total) == len(MODEL) and min(total) >= 0
    assert math.isfinite(cost) and cost >= 0
    return total, cost, pending


def claude_session(runs):
    total, known, pending = reconcile(runs)
    rows = [total] if any(total) else []
    complete = all(run.counts_complete for _, run in runs)
    messages = {}
    pending_thinking = 0
    for _, run in pending:
        complete &= run.finished and any(run.turn) and not run.helpers
        messages.update(run.helpers)
        if any(run.turn):
            rows.append(run.turn)
        else:
            messages.update(run.messages)
            pending_thinking += run.estimated_thinking
    rows.extend(messages.values())
    exact_cost = known if all(run.cost is not None for _, run in runs) else None
    # Streaming usage can lag a long reasoning block. Estimates never enter measured tokens.
    reported_output = sum(row[1] for row in messages.values())
    unreported = max(0, pending_thinking - reported_output)
    assert not complete or rows
    assert not complete or unreported == 0
    return rows, complete, exact_cost, unreported


class Meter:
    def __init__(self, rates):
        if len(rates) != 4 or not all(math.isfinite(r) and r >= 0 for r in rates):
            raise ValueError("Expected four nonnegative finite CLI token rates")
        self.rates = tuple(rates)
        self.offsets = {}
        self.claude = {}
        self.claude_streams = {}
        self.snapshots = []
        self.auth_error = None
        self.sessions = {}
        self.threads = {}
        self.completed = set()

    def read_codex(self, home):
        markers = (
            b'"session_meta"',
            b'"token_count"',
            b'"task_complete"',
            b'"task_started"',
        )
        for path in (home / ".codex/sessions").rglob("rollout-*.jsonl"):
            for event in updates(path, self.offsets, markers):
                payload = event.get("payload", {})
                if event.get("type") == "session_meta":
                    self.threads[path] = payload["id"]
                if payload.get("type") == "task_complete":
                    self.completed.add(path)
                elif payload.get("type") == "task_started":
                    self.completed.discard(path)
                if payload.get("type") == "token_count" and payload.get("info"):
                    self.record_codex(path, payload["info"].get("total_token_usage"))
            self.threads.setdefault(path, path)

    def record_codex(self, path, raw):
        row = codex_tokens(raw or {})
        if any(row):
            self.sessions[path] = row
            return "input_tokens" in raw and "output_tokens" in raw
        return False

    def read_codex_logs(self, logs):
        # Both sources report lifetime counters for a thread, including on resume.
        for path in logs.glob("codex.*.jsonl"):
            self.threads.setdefault(path, path)
            markers = (b'"thread.started"', b'"turn.completed"', b'"turn.started"')
            for event in updates(path, self.offsets, markers):
                if event["type"] == "thread.started":
                    self.threads[path] = event["thread_id"]
                elif event["type"] == "turn.started":
                    self.completed.discard(path)
                elif event["type"] == "turn.completed":
                    if self.record_codex(path, event.get("usage")):
                        self.completed.add(path)
                    else:
                        self.completed.discard(path)

    def read_claude(self, logs):
        for path in logs.glob("claude.*.jsonl"):
            run = self.claude.setdefault(path, ClaudeRun())
            for event in updates(path, self.offsets):
                if path not in self.claude_streams:
                    # The wrapper can create an empty transcript before writing its launch record.
                    self.claude_streams[path] = ClaudeReplay(
                        require_init=path.with_suffix(".jsonl.launch").is_file()
                    )
                replay = self.claude_streams[path]
                tag = event["type"]
                streaming = tag == "assistant" or (
                    tag == "system" and event.get("subtype") == "thinking_tokens"
                )
                include = streaming
                if replay is not None:
                    had_work_result = replay.work_result
                    try:
                        include = replay.accept(event) and not notification_result(event)
                    except ClaudeReplayError:
                        # Keep streaming usage available to the spend guard after a sequence failure.
                        self.claude_streams[path] = None
                if include:
                    new_result = tag == "result" and not event.get("parent_tool_use_id")
                    if run.finished and (new_result or (run.lifetime and streaming)):
                        self.snapshots.append((path, run))
                        run = self.claude[path] = ClaudeRun(session=run.session)
                    try:
                        run.accept(event)
                    except (AttributeError, KeyError, TypeError, ValueError):
                        # The stream offset remains at this record if usage parsing fails.
                        if replay is not None:
                            replay.work_result = had_work_result
                        raise
                if tag != "result" or not event.get("is_error"):
                    continue
                if (
                    event.get("api_error_status") == 401
                    or event.get("api_error_type") == "authentication_error"
                    or event.get("api_error") == "token_revoked"
                ):
                    self.auth_error = f"Claude authentication failed in {path.name}"

    def read_claude_helpers(self, projects):
        active = {
            run.session: run for run in self.claude.values() if run.session and not run.lifetime
        }
        if not active:
            return
        checkpoints = defaultdict(int)
        for wrapper, run in chain(self.snapshots, self.claude.items()):
            if run.lifetime and run.session in active:
                checkpoints[run.session] = max(checkpoints[run.session], wrapper.stat().st_mtime_ns)
        for path in projects.glob("*/*/subagents/**/agent-*.jsonl"):
            session = path.relative_to(projects).parts[1]
            run = active.get(session)
            if run is None or path.stat().st_mtime_ns < checkpoints[session]:
                continue
            for event in updates(path, self.offsets, (b'"assistant"',)):
                if event.get("type") == "assistant":
                    run.observe(event["message"], helper=True)

    def sample(self, home=Path("/trial"), *, final=False):
        self.read_codex(home)
        self.read_codex_logs(home / "logs")
        self.read_claude(home / "logs")
        self.read_claude_helpers(home / ".claude/projects")
        codex = {}
        finished_threads = {self.threads[path] for path in self.completed}
        complete = all(thread in finished_threads for thread in self.threads.values())
        for path, thread in self.threads.items():
            row = self.sessions.get(path)
            if row and (thread not in codex or sum(row) > sum(codex[thread])):
                codex[thread] = row
            if path.name.startswith("codex.") and path not in self.completed:
                complete = False
        complete &= all(thread in codex for thread in self.threads.values())
        rows = list(codex.values())
        thinking = 0
        known = 0
        priced = bool(self.claude) and not self.threads
        groups = defaultdict(list)
        for path, run in chain(self.snapshots, self.claude.items()):
            groups[run.session or path].append((path, run))
        for runs in groups.values():
            session_rows, done, cost, unreported = claude_session(runs)
            rows.extend(session_rows)
            thinking += unreported
            complete &= done
            priced &= cost is not None
            known += cost or 0
        totals = tuple(map(sum, zip(*rows, strict=True))) if rows else (0, 0, 0, 0)
        tokens = sum(totals)
        inputs, outputs, reads, writes = totals
        estimate = price((inputs, outputs + thinking, reads, writes), self.rates)
        assert math.isfinite(estimate) and estimate >= 0
        assert not priced or math.isfinite(known)
        result = {
            "tokens": tokens or None,
            "cost": known if priced else None,
            "estimated_usd": estimate,
        }
        if self.auth_error:
            result["auth_error"] = self.auth_error
        if final and not complete:
            result.update(observed_tokens=tokens or None, tokens=None)
        return result
