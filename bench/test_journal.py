import json
import tempfile
import unittest
from pathlib import Path

from gate import summarize
from journal import audit_settings


class SettingsTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.pin = {"engine": "codex", "model": "gpt-6.2-sol", "effort": "medium"}
        self.row = {
            **self.pin,
            "id": "fixture-aeon-1",
            "task": "fixture",
            "arm": "Aeon",
            "rep": 1,
            "status": "pass",
            "seconds": 1,
            "reward": 1,
            "checks_passed": 1,
            "checks_total": 1,
            "cost": None,
            "tokens": None,
        }

    def register(self, name, **overrides):
        job = {**self.pin, "id": name, "prompt": "task", **overrides}
        with (self.root / "bus.jsonl").open("a") as stream:
            stream.write(json.dumps({"type": "register", "job": job}) + "\n")

    def test_repeated_turns_exclude_only_the_inbox_reservation(self):
        self.register("orchestrator", prompt="Reserve the orchestrator inbox.", model="default")
        self.register("orchestrator")
        self.register("item-1")
        self.register("orchestrator")
        audit_settings(self.row, self.root)
        self.assertNotIn("settings_warning", self.row)
        self.assertEqual(
            [job["id"] for job in self.row["agent_runs"]],
            ["orchestrator", "item-1", "orchestrator"],
        )
        self.assertEqual(self.row["agent_runs"][1], {"id": "item-1", **self.pin})

    def test_summary_identifies_every_mismatch_even_after_a_successful_retry(self):
        self.register("item-1", engine="claude-code")
        self.register("child", parent="item-1", model="other")
        self.register("nested", parent="child", effort="high")
        self.register("item-1")
        audit_settings(self.row, self.root)
        report, code = summarize({"trials": [self.row], "seconds": 1, "baseline": []})
        self.assertEqual(code, 0)
        self.assertIn("Warning", report)
        self.assertIn("fixture-aeon-1", report)
        self.assertIn("Expected codex gpt-6.2-sol medium", report)
        self.assertIn("item-1 requested claude-code", report)
        self.assertIn("child requested codex other", report)
        self.assertIn("nested requested codex gpt-6.2-sol high", report)

    def test_mismatch_without_a_bus_entry_and_truncated_tail_are_visible(self):
        self.row["arm"] = "Tau"
        self.register("root")
        (self.root / "mismatch.txt").write_bytes(b"helper launched codex other\xff high\n")
        with (self.root / "bus.jsonl").open("a") as stream:
            stream.write('{"type":')
        audit_settings(self.row, self.root)
        self.assertIn(r"helper launched codex other\xff high", self.row["settings_warning"])
        self.assertIn("Incomplete bus journal", self.row["settings_warning"])
