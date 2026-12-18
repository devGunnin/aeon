import json
import unittest
from pathlib import Path

from gate import require_signal, summarize


def trial(task, status, *, arm="aeon", rep=0, cost=None, tokens=None):
    return {
        "id": f"{arm}/{task}/{rep}",
        "task": task,
        "arm": arm,
        "rep": rep,
        "status": status,
        "reward": int(status == "pass"),
        "seconds": 4.0,
        "checks_passed": 2 if status == "pass" else 1,
        "checks_total": 2,
        "cost": cost,
        "tokens": tokens,
        "error": "",
    }


def run(trials, baseline=()):
    return {
        "versions": {"aeon": "example"},
        "config": {},
        "seconds": 12.5,
        "trials": trials,
        "baseline": list(baseline),
    }


class GateTests(unittest.TestCase):
    def test_report_counts_limits_and_unknown_usage(self):
        rows = [
            trial("a", "pass", cost=0.125, tokens=1500),
            trial("b", "timeout", cost=0.0),
            trial("c", "spend", tokens=0),
            trial("d", "fail", arm="direct"),
        ]
        report, code = summarize(run(rows))

        self.assertEqual(code, 0)
        self.assertIn("wall time: 12.50s", report)
        self.assertIn("aeon: pass 1/3 (33.3%), fail 0, timeout 1, spend 1", report)
        self.assertIn("cost $0.125000 known, 1 unknown", report)
        self.assertIn("tokens 1,500 known, 1 unknown", report)
        self.assertIn("direct: pass 0/1 (0.0%), fail 1", report)
        self.assertIn("no stored baseline", report)

    def test_limits_can_cause_a_significant_regression(self):
        baseline = [trial(str(i), "pass") for i in range(6)]
        rows = [trial(str(i), "timeout" if i % 2 else "spend") for i in range(6)]
        report, code = summarize(run(rows, baseline))

        self.assertEqual(code, 1)
        self.assertIn("6 worse, 0 better, 0 tied tasks (adjusted p=0.046875)", report)
        self.assertIn("Regressions at 5%: aeon", report)

    def test_repeated_trials_give_each_task_one_vote(self):
        baseline = [trial("a", "pass", rep=i) for i in range(12)]
        rows = [dict(row, status="fail", reward=0, checks_passed=1) for row in baseline]
        report, code = summarize(run(rows, baseline))

        self.assertEqual(code, 0)
        self.assertIn("1 worse, 0 better, 0 tied tasks (adjusted p=1)", report)

    def test_pairs_ignore_ids_and_trial_order(self):
        baseline = [trial(str(i), "pass") for i in range(6)]
        baseline.extend([trial("better", "fail"), trial("tie", "pass")])
        baseline.append(trial("tie", "fail", rep=1))
        statuses = ["fail"] * 6 + ["pass", "fail", "pass"]
        rows = [
            dict(
                row,
                id="new-" + row["id"],
                status=status,
                reward=int(status == "pass"),
                checks_passed=2 if status == "pass" else 1,
            )
            for row, status in zip(baseline, statuses)
        ]
        report, code = summarize(run(list(reversed(rows)), baseline))

        self.assertEqual(code, 0)
        self.assertIn("6 worse, 1 better, 1 tied tasks (adjusted p=0.1875)", report)

    def test_multiple_comparisons_include_an_arm_with_only_ties(self):
        direct = [trial("control", "pass", arm="direct")]
        for count, expected_code, p_value in [(6, 0, "0.09375"), (7, 1, "0.046875")]:
            with self.subTest(count=count):
                baseline = [trial(str(i), "pass") for i in range(count)] + direct
                rows = [trial(str(i), "fail") for i in range(count)] + direct
                report, code = summarize(run(rows, baseline))

                self.assertEqual(code, expected_code)
                self.assertIn(f"adjusted p={p_value})", report)
                self.assertIn("direct vs baseline: 0 worse, 0 better, 1 tied", report)

    def test_engine_and_infra_errors_take_precedence(self):
        baseline = [trial(str(i), "pass") for i in range(8)]
        for status in ("error", "infra"):
            with self.subTest(status=status):
                rows = [trial(str(i), "fail") for i in range(7)]
                rows.append(trial("7", status))
                report, code = summarize(run(rows, baseline))

                self.assertEqual(code, 2)
                self.assertIn(f"{status} 1", report)
                self.assertIn("Incomplete", report)

    def test_baseline_engine_errors_make_comparison_incomplete(self):
        report, code = summarize(run([trial("a", "pass")], [trial("a", "error")]))

        self.assertEqual(code, 2)
        self.assertIn("baseline has 1 error, 0 infra", report)

    def test_missing_and_duplicate_pairs_are_incomplete(self):
        baseline = [trial("a", "pass"), trial("b", "pass")]
        rows = [trial("a", "pass"), trial("a", "pass"), trial("c", "pass")]
        report, code = summarize(run(rows, baseline))

        self.assertEqual(code, 2)
        self.assertIn("1 duplicate trial keys", report)
        self.assertIn("unpaired trials (1 baseline only, 1 run only)", report)

    def test_latency_regression_requires_consistent_material_slowdown(self):
        baseline = [trial(str(i), "fail") for i in range(8)]
        for seconds, expected in [(5, 0), (5.1, 1)]:
            rows = [dict(row, seconds=seconds) for row in baseline]
            report, code = summarize(run(rows, baseline))
            self.assertEqual(code, expected)
            self.assertEqual("aeon time" in report, bool(expected))

    def test_extra_time_for_better_outcomes_is_not_a_slowdown(self):
        baseline = [trial(str(i), "fail") for i in range(10)]
        rows = [dict(row, status="pass", reward=1, checks_passed=2, seconds=50) for row in baseline]
        report, code = summarize(run(rows, baseline))
        self.assertEqual(code, 0)
        self.assertIn("10 better", report)

    def test_empty_run_is_incomplete(self):
        report, code = summarize(run([]))

        self.assertEqual(code, 2)
        self.assertIn("no trials", report)

    def test_checks_preserve_signal_on_failed_tasks(self):
        baseline = [trial(str(i), "fail", arm=arm) for arm in "abcd" for i in range(8)]
        for count in (7, 8):
            rows = [dict(row, checks_passed=0) for row in baseline[:count]] + baseline[count:]
            report, code = summarize(run(rows, baseline))
            self.assertEqual(code, int(count == 8))
            self.assertIn(f"{count} tasks with fewer checks passed", report)
            if count == 8:
                self.assertIn("Regressions at 5%: a verifier checks", report)

    def test_changed_verifier_is_inconclusive(self):
        row = trial("a", "fail")
        report, code = summarize(run([row], [dict(row, checks_total=3)]))
        self.assertEqual(code, 2)
        self.assertIn("verifier checks changed", report)

    def test_partial_credit_reports_stops_and_missing_checks(self):
        rows = [trial("a", "fail"), trial("b", "timeout"), trial("c", "spend")]
        report, code = summarize(run(rows))
        self.assertEqual(code, 0)
        self.assertIn("checks 1/6 (16.7%)", report)
        report, code = summarize(run(rows + [trial("d", "infra")]))
        self.assertEqual(code, 2)
        self.assertIn("checks 1/6 (16.7%) (incomplete)", report)
        self.assertIn("pass 0/3", report)

    def test_invalid_measurements_cannot_clear_the_gate(self):
        row = trial("a", "fail")
        for invalid in ({"seconds": float("nan")}, {"seconds": None}, {"reward": 1}):
            report, code = summarize(run([row], [dict(row, **invalid)]))
            self.assertEqual(code, 2)
            self.assertIn("comparison unavailable", report)

    def test_uninformative_reference_cannot_clear_a_release(self):
        rows = [trial(str(i), "fail", arm=arm) for arm in "abcd" for i in range(8)]
        require_signal(rows, "abcd")
        rows[-1]["status"] = "spend"
        with self.assertRaisesRegex(ValueError, "too few tasks"):
            require_signal(rows, "abcd")

    def test_untouched_submissions_regress_on_the_release_panel(self):
        controls = {
            "session-window-debug": 4,
            "embedding-drift-monitor": 3,
            "layout-config-recreation2": 1,
        }
        excluded = {"risk-scorer-replay", "photonic-waveguide-routing", "wal-recovery-ordering"}
        stored = Path(__file__).parent / "evidence" / "pre-fix" / "baseline.json"
        first = json.loads(stored.read_text())
        baseline = [r for r in first["trials"] if r["task"] not in excluded]
        rows = [
            dict(r, status="fail", reward=0, checks_passed=controls.get(r["task"], 0))
            for r in baseline
        ]
        report, code = summarize(run(rows, baseline))
        self.assertEqual(code, 1)
        for arm in ("Aeon", "Claude", "Codex", "Tau"):
            self.assertIn(arm + " verifier checks", report)
            self.assertNotIn(arm + " pass rate", report)
