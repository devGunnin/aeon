"""Incremental subscription CLI metering. Estimates drive stops, never measured USD."""

import json
from pathlib import Path


def counts(raw, keys):
    values = tuple(raw.get(key, 0) for key in keys)
    if not all(type(n) is int and n >= 0 for n in values):
        raise ValueError("Invalid CLI token counts")
    if not any(values):
        raise ValueError("Empty CLI usage")
    return values


def claude_tokens(raw):
    return counts(
        raw,
        ("input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"),
    )


def codex_tokens(raw):
    inputs, outputs, cached, written = counts(
        raw, ("input_tokens", "output_tokens", "cached_input_tokens", "cache_write_input_tokens")
    )
    if cached + written > inputs:
        raise ValueError("Invalid Codex cached token count")
    return inputs - cached - written, outputs, cached, written


def updates(path, offsets):
    with path.open("rb") as stream:
        stream.seek(offsets.get(path, 0))
        for line in stream:
            if not line.endswith(b"\n"):
                break
            offsets[path] = stream.tell()
            if path.name.startswith("rollout-") and b'"token_count"' not in line:
                continue
            yield json.loads(line)


class Meter:
    def __init__(self, rates):
        self.rates = rates
        self.offsets = {}
        self.sessions = {}
        self.messages = {}
        self.results = {}

    def read_codex(self, home):
        for path in (home / ".codex/sessions").rglob("rollout-*.jsonl"):
            for event in updates(path, self.offsets):
                payload = event.get("payload", {})
                if payload.get("type") != "token_count" or not payload.get("info"):
                    continue
                raw = payload["info"]["total_token_usage"]
                if raw.get("total_tokens"):
                    self.sessions[path] = codex_tokens(raw)

    def read_claude(self, logs):
        for path in logs.glob("claude.*.jsonl"):
            messages = self.messages.setdefault(path, {})
            for event in updates(path, self.offsets):
                if event["type"] == "assistant":
                    message = event["message"]
                    if message.get("usage") and any(
                        message["usage"].get(k) for k in ("input_tokens", "output_tokens")
                    ):
                        messages[message["id"]] = claude_tokens(message["usage"])
                if event["type"] == "result" and event.get("modelUsage"):
                    models = event["modelUsage"].values()
                    keys = (
                        "inputTokens",
                        "outputTokens",
                        "cacheReadInputTokens",
                        "cacheCreationInputTokens",
                    )
                    total = sum(sum(counts(model, keys)) for model in models)
                    self.results[path] = total, event["total_cost_usd"]

    def sample(self, home=Path("/trial")):
        self.read_codex(home)
        self.read_claude(home / "logs")
        pending = list(self.sessions.values())
        for path, messages in self.messages.items():
            if path not in self.results:
                pending.extend(messages.values())
        tokens = sum(n for n, _ in self.results.values()) + sum(map(sum, pending))
        known = sum(cost for _, cost in self.results.values())
        estimate = (
            known
            + sum(sum(n * rate for n, rate in zip(row, self.rates, strict=True)) for row in pending)
            / 1e6
        )
        complete = self.results and self.results.keys() == self.messages.keys()
        cost = known if complete and not self.sessions else None
        assert estimate >= known >= 0
        assert tokens >= 0
        return {"tokens": tokens or None, "cost": cost, "estimated_usd": estimate}
