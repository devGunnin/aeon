"""Incremental subscription CLI metering. Estimates drive stops, never measured USD."""

import json
import math
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

CLAUDE = (
    "input_tokens",
    "output_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
)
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
    turn: tuple = (0, 0, 0, 0)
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
        self.cost = event.get("total_cost_usd")
        if self.cost is not None and (
            type(self.cost) not in (float, int) or not math.isfinite(self.cost) or self.cost < 0
        ):
            raise ValueError("Invalid Claude total_cost_usd")
        self.finished = True

    def observe(self, message, helper):
        row = counts(message.get("usage") or {}, CLAUDE)
        if any(row):
            messages = self.helpers if helper else self.messages
            messages[message["id"]] = row


def claude_session(runs, rates):
    # Each result's modelUsage and dollars include prior invocations of the same session.
    snapshots = [(path, run) for path, run in runs if run.lifetime]
    latest = max(snapshots, key=lambda item: sum(item[1].lifetime), default=None)
    rows = [latest[1].lifetime] if latest else []
    checkpoint_time = (
        latest[0].stat().st_mtime_ns if latest and len(snapshots) < len(runs) else None
    )
    complete = all(run.counts_complete for _, run in runs)
    messages = {}
    pending_thinking = 0
    for path, run in runs:
        if run.lifetime:
            continue
        complete &= run.finished and any(run.turn) and not run.helpers
        # On the trial filesystem an earlier interrupted writer is covered by the later snapshot.
        if checkpoint_time is not None and path.stat().st_mtime_ns < checkpoint_time:
            continue
        messages.update(run.helpers)
        if any(run.turn):
            rows.append(run.turn)
        else:
            messages.update(run.messages)
            pending_thinking += run.estimated_thinking
    rows.extend(messages.values())
    known = max((run.cost for _, run in runs if run.cost is not None), default=None)
    covered = latest and latest[1].cost is not None
    exact_cost = (
        known
        if all(run.cost is not None or (covered and run.lifetime) for _, run in runs)
        else None
    )
    estimate = sum(price(row, rates) for row in rows)
    # Streaming usage can lag a long reasoning block. Estimates never enter measured tokens.
    reported_output = sum(row[1] for row in messages.values())
    estimate += max(0, pending_thinking - reported_output) * rates[1] / 1e6
    paid = [run for _, run in snapshots if run.cost is not None]
    if paid:
        checkpoint = max(paid, key=lambda run: sum(run.lifetime))
        estimate = checkpoint.cost + max(0, estimate - price(checkpoint.lifetime, rates))
    subtotal = exact_cost if exact_cost is not None else max(estimate, known or 0)
    assert subtotal >= 0
    assert known is None or subtotal >= known
    return sum(map(sum, rows)), complete, exact_cost, subtotal


class Meter:
    def __init__(self, rates):
        if len(rates) != 4 or not all(math.isfinite(r) and r >= 0 for r in rates):
            raise ValueError("Expected four nonnegative finite CLI token rates")
        self.rates = tuple(rates)
        self.offsets = {}
        self.claude = {}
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
                run.accept(event)

    def read_claude_helpers(self, projects):
        active = {
            run.session: run for run in self.claude.values() if run.session and not run.lifetime
        }
        if not active:
            return
        checkpoints = defaultdict(int)
        for wrapper, run in self.claude.items():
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
        tokens = sum(map(sum, codex.values()))
        estimate = sum(price(row, self.rates) for row in codex.values())
        known = 0
        priced = bool(self.claude) and not self.threads
        groups = defaultdict(list)
        for path, run in self.claude.items():
            groups[run.session or path].append((path, run))
        for runs in groups.values():
            count, done, cost, subtotal = claude_session(runs, self.rates)
            tokens += count
            estimate += subtotal
            complete &= done
            priced &= cost is not None
            known += cost or 0
        assert estimate >= 0 and tokens >= 0
        assert not priced or math.isclose(estimate, known)
        result = {
            "tokens": tokens or None,
            "cost": known if priced else None,
            "estimated_usd": estimate,
        }
        if final and not complete:
            result.update(observed_tokens=tokens or None, tokens=None)
        return result
