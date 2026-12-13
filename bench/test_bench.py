"""No provider, network, checkout, or Docker access required."""

import base64
import gzip
import io
import json
import re
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import agent
import run
import trial
from report import render
from usage import Meter, codex_tokens


def options(*extra):
    with patch.object(sys, "argv", ["run.py", "--dataset", "fixtures", *extra]):
        return run.arguments()


class PlanTests(unittest.TestCase):
    def test_full_default_matrix(self):
        tasks = json.loads(run.TASKS.read_text())
        rows = run.matrix(run.settings(options(), tasks))
        self.assertEqual(len(tasks), 15)
        self.assertEqual(len(rows), 120)
        self.assertEqual(len({row["id"] for row in rows}), 120)
        for task in tasks:
            for rep in (1, 2):
                group = [row for row in rows if row["task"] == task and row["rep"] == rep]
                self.assertCountEqual([row["arm"] for row in group], run.ARMS)
                self.assertEqual([row["model"] for row in group].count("claude-haiku-5-5"), 3)
                self.assertEqual([row["model"] for row in group].count("gpt-6-luna"), 1)

    def test_engine_switch_and_baseline_compatibility(self):
        args = options("--engine", "codex", "--reps", "1")
        config = run.settings(args, ["task"])
        rows = run.matrix(config)
        self.assertEqual(
            [row["engine"] for row in rows], ["codex", "codex", "claude-code", "codex"]
        )
        with tempfile.TemporaryDirectory() as tmp:
            args.baseline = Path(tmp) / "baseline.json"
            args.baseline.write_text(
                json.dumps(
                    {
                        "config": config,
                        "trials": rows,
                        "versions": {"task manifest SHA256": run.fingerprint(run.TASKS)},
                    }
                )
            )
            self.assertEqual(run.previous(args, config), rows)
            with self.assertRaisesRegex(ValueError, "conditions differ"):
                run.previous(args, dict(config, limit=900))

    def test_prices_are_specific_to_the_selected_model(self):
        with self.assertRaisesRegex(ValueError, "claude-rates"):
            run.settings(options("--claude-model", "new"), ["fixture"])
        args = options("--claude-model", "new", "--claude-rates", "2", "4", "1", "3")
        prices = run.settings(args, ["fixture"])["prices"]
        self.assertEqual(prices["claude-code"], [2, 4, 1, 3])
        self.assertEqual(prices["codex"], [0.1, 0.5, 0.01, 0.125])

    def test_changed_task_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            args = options("--task", "session-window-debug")
            args.dataset = Path(tmp)
            task = args.dataset / args.task[0]
            task.mkdir()
            (task / "task.toml").write_text("changed")
            (task / "instruction.md").write_text("changed")
            with self.assertRaisesRegex(ValueError, "does not match"):
                run.tasks(args)
            self.assertFalse((task / "results.json").exists())


class MeterTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        (self.home / "logs").mkdir()
        self.meter = Meter([0.1, 0.5, 0.01, 0.2])

    def test_claude_repeated_blocks_and_child_usage(self):
        raw = {"input_tokens": 80, "output_tokens": 50}
        event = {"type": "assistant", "message": {"id": "same", "usage": raw}}
        path = self.home / "logs/claude.first.jsonl"
        path.write_text((json.dumps(event) + "\n") * 2)
        self.assertEqual(self.meter.sample(self.home)["tokens"], 130)
        self.assertIsNone(self.meter.sample(self.home)["cost"])
        result = {
            "type": "result",
            "total_cost_usd": 0.009,
            "modelUsage": {"model": {"inputTokens": 80, "outputTokens": 65}},
        }
        with path.open("a") as stream:
            stream.write(json.dumps(result) + "\n")
        (path.parent / "claude.child.jsonl").write_text(json.dumps(result) + "\n")
        self.assertEqual(self.meter.sample(self.home)["tokens"], 290)
        self.assertAlmostEqual(self.meter.sample(self.home)["cost"], 0.018)

    def test_codex_rollout_resumes_and_partial_writes(self):
        sessions = self.home / ".codex/sessions"
        sessions.mkdir(parents=True)
        path = sessions / "rollout-thread.jsonl"
        raw = {
            "input_tokens": 100,
            "output_tokens": 15,
            "cached_input_tokens": 80,
            "total_tokens": 115,
        }
        event = {"payload": {"type": "token_count", "info": {"total_token_usage": raw}}}
        path.write_text(json.dumps(event) + "\n")
        raw.update(input_tokens=200, total_tokens=215)
        with path.open("a") as stream:
            stream.write(json.dumps(event))
        self.assertEqual(self.meter.sample(self.home)["tokens"], 115)
        with path.open("a") as stream:
            stream.write("\n")
        usage = self.meter.sample(self.home)
        self.assertEqual(usage["tokens"], 215)
        self.assertIsNone(usage["cost"])
        self.assertAlmostEqual(usage["estimated_usd"], (12 + 7.5 + 0.8) / 1e6)
        with self.assertRaises(ValueError):
            codex_tokens({"input_tokens": 10, "cached_input_tokens": 11})


class BoundaryTests(unittest.TestCase):
    def test_status_poll_timeout_keeps_the_original_deadline(self):
        config = {"arm": "Agora", "limit": 4, "spend": 0.05}
        process = Mock()
        process.poll.return_value = None
        meter = Mock()
        meter.sample.return_value = {"estimated_usd": 0.01}
        with (
            patch.object(agent, "settled", side_effect=TimeoutError) as poll,
            patch.object(agent.time, "monotonic", side_effect=[1, 4]),
            patch.object(agent.sys, "stderr", io.StringIO()) as stderr,
        ):
            status, _ = agent.monitor(process, config, meter, 0)
        self.assertEqual(status, "timeout")
        poll.assert_called_once()
        self.assertIn("status poll timed out", stderr.getvalue())

    def test_shipped_tip_is_isolated_from_untracked_operator_files(self):
        item = {"state": "succeeded", "commit_sha": "a" * 40, "worktree": None}
        with patch.object(agent, "execute", return_value=item["commit_sha"]) as git:
            work = agent.delivery([item], "finished")
        self.assertEqual(work, Path("/trial/delivered"))
        git.assert_any_call("git", "worktree", "add", "--detach", work, item["commit_sha"])
        git.assert_called_with("git", "rev-parse", "HEAD", cwd=work)

    def test_check_counts_match_verifier_records(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            summary = {"passed": 1, "tests": 2}
            tests = [{"status": "passed"}, {"status": "failed"}]
            data = {"results": {"summary": summary, "tests": tests}}
            path = directory / "grader-ctrf.json"
            path.write_text(json.dumps(data))
            checks = trial.verifier_checks(directory)
            self.assertEqual(checks, {"checks_passed": 1, "checks_total": 2})
            summary["passed"] = 2
            path.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError, "pass count"):
                trial.verifier_checks(directory)

    def test_reused_bus_names_wait_for_the_current_turn(self):
        with tempfile.TemporaryDirectory() as tmp:
            journal = Path(tmp) / "bus.jsonl"
            register = '{"type":"register","job":{"id":"orchestrator"}}\n'
            finish = '{"type":"finished","id":"orchestrator"}\n'
            journal.write_text(register + finish + register)
            self.assertTrue(agent.pending_runs(journal))
            journal.write_text(register + finish + register + finish)
            self.assertFalse(agent.pending_runs(journal))

    def test_only_declared_artifacts_cross_the_boundary(self):
        def copy_archive(command, *, stdout, **kwargs):
            self.assertIn("fixture:/app/.", command)
            with tarfile.open(fileobj=stdout, mode="w") as archive:
                for name in ("result/data", "result/.git/index", "other", "result-copy/data"):
                    member = tarfile.TarInfo(name)
                    member.size = 2
                    archive.addfile(member, io.BytesIO(b"ok"))

        with patch.object(trial.subprocess, "run", copy_archive):
            stream = io.BytesIO()
            trial.transfer("fixture", "/app", ["/app/result"], stream)
            with tarfile.open(fileobj=stream) as files:
                self.assertEqual(files.getnames(), ["result/data"])
                self.assertEqual(files.extractfile("result/data").read(), b"ok")
            with self.assertRaisesRegex(ValueError, "worktree"):
                trial.transfer("fixture", "/trial/agora/worktrees/task/../../", ["/app"], stream)

    def test_error_is_retained_and_report_data_cannot_end_the_script(self):
        config = run.settings(options(), ["fixture"])
        row = run.matrix(config)[0]
        prompt = "</script><script>unexpected()</script>"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.object(trial, "agent", side_effect=RuntimeError(prompt)) as invoke:
                result = trial.trial(row, {}, {"prompt": prompt, "arm": row["arm"]}, None, root)
                invoke.assert_called_once()
            self.assertEqual(result["status"], "infra")
            self.assertIsNone(result["seconds"])
            self.assertIn(prompt, result["error"])
            render(
                {"trials": [result], "baseline": [], "config": {}, "versions": {}, "seconds": 1},
                root,
            )
            html = (root / "report.html").read_text()
            self.assertNotIn(prompt, html)
            blocks = re.findall(r'id="artifact-\d+">([^<]+)</script>', html)
            self.assertIn(prompt.encode(), [gzip.decompress(base64.b64decode(b)) for b in blocks])
