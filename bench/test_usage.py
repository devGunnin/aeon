"""Offline accounting fixtures for the two subscription CLIs."""

import json
import os
import tempfile
import unittest
from pathlib import Path

from usage import MODEL, Meter


def append(path, *events):
    with path.open("a") as stream:
        for event in events:
            stream.write(json.dumps(event) + "\n")


def assistant(session, identifier, **usage):
    return {
        "type": "assistant",
        "session_id": session,
        "message": {"id": identifier, "usage": usage},
    }


def result(session, tokens, cost):
    return {
        "type": "result",
        "session_id": session,
        "modelUsage": {"main": {"inputTokens": tokens, "outputTokens": 0}},
        "total_cost_usd": cost,
    }


def snapshot(total, cost, delta, added_cost):
    assert 0 <= sum(delta) <= sum(total)
    assert len(total) == len(delta) == len(MODEL)
    return {
        "type": "result",
        "session_id": "worker",
        "modelUsage": {"main": dict(zip(MODEL, total, strict=True))},
        "model_usage_since_last_result": {
            "main": dict(zip(MODEL, delta, strict=True), costUSD=added_cost)
        },
        "total_cost_usd": cost,
    }


def invocation(path, session, messages, final=None, *, written):
    """One wrapper log: streamed message usage, an optional result, written at `written` ns."""
    for number, tokens in enumerate(messages):
        append(path, assistant(session, f"{path.stem}-{number}", input_tokens=tokens))
    if final is not None:
        event = result(session, final, None)
        event["usage"] = {"input_tokens": sum(messages), "output_tokens": 0}
        append(path, event)
    os.utime(path, ns=(written, written))


class UsageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.logs = self.home / "logs"
        self.logs.mkdir()
        self.meter = Meter([1, 4, 0.1, 2])

    def sample(self, final=False):
        return self.meter.sample(self.home, final=final)

    def test_identical_usage_has_identical_estimate_without_reported_dollars(self):
        rates = [0.1, 0.5, 0.01, 0.2]
        claude = self.logs / "claude.first.jsonl"
        event = result("s", 1_000_000, 0.001)
        event["modelUsage"]["main"].update(
            outputTokens=600_000, cacheReadInputTokens=2_000_000, cacheCreationInputTokens=400_000
        )
        append(claude, event)
        reported = Meter(rates).sample(self.home, final=True)
        self.assertEqual(reported["cost"], 0.001)
        codex_home = self.home / "codex"
        sessions = codex_home / ".codex/sessions"
        sessions.mkdir(parents=True)
        usage = {
            "input_tokens": 3_400_000,
            "output_tokens": 600_000,
            "cached_input_tokens": 2_000_000,
            "cache_write_input_tokens": 400_000,
        }
        append(
            sessions / "rollout-a.jsonl",
            {"payload": {"type": "token_count", "info": {"total_token_usage": usage}}},
        )
        unpriced = Meter(rates).sample(codex_home)
        self.assertIsNone(unpriced["cost"])
        self.assertEqual(unpriced["tokens"], reported["tokens"])
        self.assertEqual(unpriced["estimated_usd"], 0.50)
        self.assertEqual(reported["estimated_usd"], unpriced["estimated_usd"])

    def test_claude_resumed_totals_are_order_independent(self):
        append(self.logs / "claude.new.jsonl", result("parent", 330683, 0.0106476))
        append(self.logs / "claude.old.jsonl", result("parent", 128776, 0.00553901))
        append(self.logs / "claude.child.jsonl", result("child", 25, 0.001))
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 330708)
        self.assertAlmostEqual(totals["cost"], 0.0116476)
        self.assertEqual(totals["estimated_usd"], 0.330708)

    def test_restart_after_result_without_increments(self):
        first = self.logs / "claude.first.jsonl"
        append(first, result("worker", 100, 0.010))
        os.utime(first, ns=(1, 1))
        delta = (40, 0, 0, 0)
        append(self.logs / "claude.restart.jsonl", snapshot(delta, 0.004, delta, 0.004))
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 140)
        self.assertAlmostEqual(totals["cost"], 0.014)

    def test_restart_without_increments_keeps_live_turn_usage(self):
        first = self.logs / "claude.first.jsonl"
        initial = (100, 0, 0, 0)
        append(first, snapshot(initial, 0.010, initial, 0.010))
        os.utime(first, ns=(1, 1))
        restart = self.logs / "claude.restart.jsonl"
        append(restart, assistant("worker", "new", input_tokens=40))
        self.assertEqual(self.sample()["tokens"], 140)
        event = result("worker", 40, 0.004)
        event["usage"] = {"input_tokens": 40, "output_tokens": 0}
        append(restart, event)
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 140)
        self.assertAlmostEqual(totals["cost"], 0.014)
        self.assertAlmostEqual(totals["estimated_usd"], 0.000140)
        self.assertEqual(Meter(self.meter.rates).sample(self.home, final=True), totals)

    def test_saved_interruption_and_restart_in_one_log(self):
        path = self.logs / "claude.worker.jsonl"
        append(path, result("worker", 0, 0), assistant("worker", "saved", input_tokens=10))
        self.assertEqual(self.sample()["tokens"], 10)
        append(path, snapshot((40, 0, 0, 0), 0.004, (30, 0, 0, 0), 0.003))
        self.assertEqual(self.sample()["tokens"], 40)
        delta = (5, 0, 0, 0)
        append(path, snapshot(delta, 0.0005, delta, 0.0005))
        totals = self.sample(final=True)
        self.assertIsNone(totals["tokens"])
        self.assertEqual(totals["observed_tokens"], 45)
        self.assertAlmostEqual(totals["cost"], 0.0045)
        self.assertAlmostEqual(totals["estimated_usd"], 0.000045)
        self.assertEqual(Meter(self.meter.rates).sample(self.home, final=True), totals)

    def test_equal_timestamps_do_not_establish_order_across_logs(self):
        invocation(self.logs / "claude.stopped.jsonl", "worker", [10], written=1)
        self.assertEqual(self.sample()["tokens"], 10)
        resume = self.logs / "claude.resume.jsonl"
        append(resume, snapshot((40, 0, 0, 0), 0.004, (30, 0, 0, 0), 0.003))
        os.utime(resume, ns=(1, 1))
        totals = self.sample(final=True)
        self.assertIsNone(totals["tokens"])
        self.assertEqual(totals["observed_tokens"], 50)
        self.assertEqual(Meter(self.meter.rates).sample(self.home, final=True), totals)

    def test_saved_interruption_before_independent_restart(self):
        invocation(self.logs / "claude.stopped.jsonl", "worker", [10], written=1)
        resume = self.logs / "claude.resume.jsonl"
        append(resume, snapshot((40, 0, 0, 0), 0.004, (30, 0, 0, 0), 0.003))
        os.utime(resume, ns=(2, 2))
        delta = (5, 0, 0, 0)
        append(self.logs / "claude.restart.jsonl", snapshot(delta, 0.0005, delta, 0.0005))
        totals = self.sample(final=True)
        self.assertIsNone(totals["tokens"])
        self.assertIsNone(totals["cost"])
        self.assertEqual(totals["observed_tokens"], 45)

    def test_empty_result_preserves_previous_usage_in_same_log(self):
        path = self.logs / "claude.worker.jsonl"
        delta = (100, 0, 0, 0)
        append(path, snapshot(delta, 0.010, delta, 0.010))
        self.assertEqual(self.sample()["tokens"], 100)
        append(path, result("worker", 0, 0))
        totals = self.sample(final=True)
        self.assertIsNone(totals["tokens"])
        self.assertEqual(totals["observed_tokens"], 100)
        self.assertAlmostEqual(totals["cost"], 0.010)
        self.assertAlmostEqual(totals["estimated_usd"], 0.0001)
        self.assertEqual(Meter(self.meter.rates).sample(self.home, final=True), totals)

    def test_zero_increment_repeat_exported_before_original(self):
        repeat = self.logs / "claude.repeat.jsonl"
        append(repeat, dict(result("worker", 100, 0.010), model_usage_since_last_result={}))
        os.utime(repeat, ns=(1, 1))
        delta = (100, 0, 0, 0)
        append(self.logs / "claude.first.jsonl", snapshot(delta, 0.010, delta, 0.010))
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 100)
        self.assertAlmostEqual(totals["cost"], 0.010)

    def test_layout_worker_counter_restarts_after_empty_resume(self):
        # Layout 1 had four invocations in one session. File order changed on export.
        first = (74, 24258, 1546475, 48494)
        third = (10, 4363, 323440, 5255)
        fourth = (50, 15443, 1821205, 20967)
        last_delta = (40, 11080, 1497765, 15712)
        append(self.logs / "claude.first.jsonl", snapshot(first, 0.03729995, first, 0.03729995))
        empty = self.logs / "claude.empty.jsonl"
        append(
            empty,
            result("worker", 0, 0),
            assistant(
                "worker",
                "partial",
                input_tokens=2,
                output_tokens=3,
                cache_read_input_tokens=61440,
                cache_creation_input_tokens=1171,
            ),
        )
        os.utime(empty, ns=(1, 1))
        append(self.logs / "claude.third.jsonl", snapshot(third, 0.00646790, third, 0.00646790))
        append(
            self.logs / "claude.last.jsonl", snapshot(fourth, 0.03013195, last_delta, 0.02366405)
        )

        totals = self.sample(final=True)
        self.assertIsNone(totals["tokens"])
        self.assertEqual(totals["observed_tokens"], sum(first) + 62616 + sum(fourth))
        self.assertAlmostEqual(totals["cost"], 0.03729995 + 0.03013195)
        self.assertEqual(self.sample(final=True), totals)

    def test_resumes_from_a_shared_checkpoint_count_only_new_usage(self):
        base = (100, 0, 0, 0)
        first = self.logs / "claude.first.jsonl"
        append(first, snapshot(base, 0.01, base, 0.01))
        append(first, snapshot((120, 0, 0, 0), 0.012, (20, 0, 0, 0), 0.002))
        self.assertEqual(self.sample()["tokens"], 120)
        for name, extra in (("second", 30), ("third", 40)):
            append(
                self.logs / f"claude.{name}.jsonl",
                snapshot(
                    (120 + extra, 0, 0, 0), (120 + extra) / 10000, (extra, 0, 0, 0), extra / 10000
                ),
            )
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 190)
        self.assertAlmostEqual(totals["cost"], 0.019)
        self.assertAlmostEqual(totals["estimated_usd"], 0.00019)

    def test_invalid_increment_does_not_change_meter_on_retry(self):
        event = snapshot((100, 0, 0, 0), 0.01, (100, 0, 0, 0), -0.01)
        append(self.logs / "claude.bad.jsonl", event)
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "costUSD"):
                self.sample()
        self.assertEqual(next(iter(self.meter.claude.values())).added_tokens, (0, 0, 0, 0))

    def test_interrupted_resume_then_final_result_with_missing_cost(self):
        append(self.logs / "claude.old.jsonl", result("s", 100, 0.005))
        self.assertEqual(self.sample()["tokens"], 100)
        path = self.logs / "claude.new.jsonl"
        block = assistant("s", "cached", cache_read_input_tokens=50)
        append(path, block, block)
        partial = self.sample(final=True)
        self.assertEqual(partial["observed_tokens"], 150)
        self.assertIsNone(partial["tokens"])
        self.assertIsNone(partial["cost"])
        self.assertAlmostEqual(partial["estimated_usd"], 0.000105)
        append(path, result("s", 170, None))
        total = self.sample(final=True)
        self.assertEqual(total["tokens"], 170)
        self.assertAlmostEqual(total["estimated_usd"], 0.000170)
        self.assertIsNone(total["cost"])

    def test_stopped_claude_run_missing_from_later_counters_is_counted_once(self):
        # The release layout worker: a timed-out run, then two resumes whose counters omit it.
        invocation(self.logs / "claude.original.jsonl", "s", [26_000_000, 303_338], written=1)
        invocation(self.logs / "claude.retry.jsonl", "s", [597_744], 597_744, written=2)
        follow_up = self.logs / "claude.follow.jsonl"
        invocation(follow_up, "s", [5_000_000, 237_074], 5_834_818, written=3)
        totals = self.sample(final=True)
        self.assertEqual(totals["observed_tokens"], 26_303_338 + 597_744 + 5_237_074)
        self.assertIsNone(totals["tokens"])

    def test_stopped_claude_run_saved_in_the_next_counter_is_not_added_again(self):
        invocation(self.logs / "claude.stopped.jsonl", "s", [400], written=1)
        invocation(self.logs / "claude.resumed.jsonl", "s", [50], 450, written=2)
        self.assertEqual(self.sample(final=True)["observed_tokens"], 450)

    def test_claude_cost_without_counts_and_turn_without_cost(self):
        append(self.logs / "claude.one.jsonl", {"type": "result", "total_cost_usd": 0.05})
        missing = self.sample(final=True)
        self.assertIsNone(missing["tokens"])
        self.assertEqual(missing["cost"], 0.05)
        append(
            self.logs / "claude.two.jsonl",
            {"type": "result", "usage": {"output_tokens": 25}},
        )
        combined = self.sample(final=True)
        self.assertEqual(combined["observed_tokens"], 25)
        self.assertIsNone(combined["cost"])
        self.assertAlmostEqual(combined["estimated_usd"], 0.0001)

    def test_codex_wrappers_and_rollout_share_cumulative_thread_counters(self):
        sessions = self.home / ".codex/sessions/retained"
        sessions.mkdir(parents=True)
        path = sessions / "rollout-parent.jsonl"
        append(path, {"type": "session_meta", "payload": {"id": "parent"}})
        raw = {"input_tokens": 100, "cached_input_tokens": 75, "output_tokens": 5}
        append(
            path,
            {"payload": {"type": "token_count", "info": {"total_token_usage": raw}}},
        )
        for name, thread, inputs in (
            ("resume", "parent", 150),
            ("first", "parent", 100),
            ("helper", "child", 80),
        ):
            append(
                self.logs / f"codex.{name}.jsonl",
                {"type": "thread.started", "thread_id": thread},
                {"type": "turn.completed", "usage": dict(raw, input_tokens=inputs)},
            )
        totals = self.sample(final=True)
        self.assertEqual(totals["tokens"], 240)
        self.assertAlmostEqual(totals["estimated_usd"], (80 + 15 + 40) / 1e6)
        self.assertIsNone(totals["cost"])
        self.assertEqual(self.sample(final=True), totals)

    def test_unmetered_child_makes_final_total_unknown(self):
        append(self.logs / "claude.parent.jsonl", result("parent", 20, 0.002))
        append(
            self.logs / "codex.child.jsonl",
            {"type": "thread.started", "thread_id": "child"},
        )
        partial = self.sample(final=True)
        self.assertEqual(partial["observed_tokens"], 20)
        self.assertIsNone(partial["tokens"])
        self.assertIsNone(partial["cost"])
        self.assertEqual(partial["estimated_usd"], 0.000020)

    def test_invalid_cost_remains_an_error_on_retry(self):
        append(self.logs / "claude.invalid.jsonl", result("s", 100, -0.001))
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "total_cost_usd"):
                self.sample()

    def test_interrupted_native_claude_helper_seen_in_two_logs(self):
        wrapper = self.logs / "claude.root.jsonl"
        root = assistant("parent", "root", input_tokens=40)
        child = assistant("child", "nested", output_tokens=7)
        child["parent_tool_use_id"] = "tool"
        append(wrapper, root, child)
        directory = self.home / ".claude/projects/project/parent/subagents"
        directory.mkdir(parents=True)
        append(
            directory / "agent-a.jsonl",
            child,
            assistant("child", "more", output_tokens=3),
        )
        partial = self.sample(final=True)
        self.assertEqual(partial["observed_tokens"], 50)
        self.assertAlmostEqual(partial["estimated_usd"], 80 / 1e6)
        append(wrapper, result("parent", 55, 0.0001))
        self.assertEqual(self.sample(final=True)["tokens"], 55)
        self.assertEqual(self.sample()["cost"], 0.0001)

    def test_streaming_thinking_affects_spend_only_until_result(self):
        path = self.logs / "claude.live.jsonl"
        event = {"type": "system", "subtype": "thinking_tokens", "estimated_tokens_delta": 250}
        append(path, event, event, assistant("s", "a", output_tokens=5))
        pending = self.sample()
        self.assertEqual(pending["tokens"], 5)
        self.assertAlmostEqual(pending["estimated_usd"], 0.002)
        append(path, result("s", 600, 0.0024))
        self.assertEqual(self.sample(final=True)["tokens"], 600)
        self.assertAlmostEqual(self.sample()["estimated_usd"], 0.0006)

    def test_partial_counters_never_become_measured_totals(self):
        partial = result("parent", 20, 0.002)
        del partial["modelUsage"]["main"]["outputTokens"]
        append(self.logs / "claude.parent.jsonl", partial)
        measured = self.sample(final=True)
        self.assertIsNone(measured["tokens"])
        self.assertEqual(measured["cost"], 0.002)
        self.assertEqual(measured["observed_tokens"], 20)
        append(
            self.logs / "codex.child.jsonl",
            {"type": "thread.started", "thread_id": "t"},
            {"type": "turn.completed", "usage": {"input_tokens": 10}},
        )
        self.assertEqual(self.sample(final=True)["observed_tokens"], 30)
        self.assertIsNone(self.sample(final=True)["tokens"])
