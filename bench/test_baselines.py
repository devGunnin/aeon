import json
import re
import unittest
from fractions import Fraction
from pathlib import Path

from baselines import check, sign_flip_p

HERE = Path(__file__).parent
DATA = json.loads((HERE / "baselines.json").read_text())
SHA = re.compile(r"^[0-9a-f]{40}$")


def run_of(entry, change=lambda row: row):
    return {"trials": [change(dict(row, effort=entry["effort"])) for row in entry["trials"]]}


def lose(tasks):
    def change(row):
        if row["task"] in tasks:
            row.update(checks_passed=0, reward=0, status="fail")
        return row

    return change


class SignFlip(unittest.TestCase):
    def test_exact_p_values(self):
        drop = [Fraction(-1, 10)] * 5
        self.assertEqual(sign_flip_p(drop), (Fraction(1, 32), Fraction(1)))
        self.assertEqual(sign_flip_p(drop[:4])[0], Fraction(1, 16))
        self.assertEqual(sign_flip_p([Fraction(0)] * 3), (Fraction(1), Fraction(1)))

    def test_one_small_gain_does_not_hide_large_losses(self):
        worse, better = sign_flip_p([Fraction(-3, 10)] * 3 + [Fraction(1, 10)] * 3)
        self.assertLess(worse, Fraction(1, 2))
        self.assertGreater(better, Fraction(1, 2))


class Baselines(unittest.TestCase):
    def entries(self):
        return {e["id"]: e for e in DATA["entries"]}

    def test_one_entry_per_model_and_arm(self):
        pairs = {(e["model"], e["arm"]) for e in DATA["entries"]}
        self.assertEqual(
            pairs,
            {
                (m, a)
                for m, arms in (
                    ("claude-haiku-5-5", ("Aeon", "Tau", "Claude")),
                    ("gpt-6.2-sol", ("Aeon", "Tau", "Codex")),
                )
                for a in arms
            },
        )
        self.assertEqual(len(pairs), len(DATA["entries"]))

    def test_every_entry_is_pinned_to_exact_commits(self):
        self.assertRegex(DATA["grader"]["bench_commit"], SHA)
        for entry in DATA["entries"]:
            if entry["arm"] == "Aeon":
                self.assertRegex(entry["aeon"]["commit"], SHA, entry["id"])
            if entry["arm"] in ("Aeon", "Tau"):
                self.assertRegex(entry["tau"]["commit"], SHA, entry["id"])
                self.assertRegex(entry["tau"]["tag_commit"], SHA, entry["id"])
            self.assertTrue(entry["run"]["id"].isdigit() and entry["run"]["date"], entry["id"])

    def test_totals_match_the_trial_rows_and_the_document(self):
        text = (HERE / "BASELINES.md").read_text()
        for entry in DATA["entries"]:
            rows, totals = entry["trials"], entry["totals"]
            self.assertEqual(totals["trials"], len(rows))
            self.assertEqual(totals["checks_passed"], sum(r["checks_passed"] for r in rows))
            self.assertEqual(totals["checks_total"], sum(r["checks_total"] for r in rows))
            self.assertEqual(totals["passes"], sum(r["reward"] for r in rows))
            self.assertTrue(all(r["status"] == ("pass" if r["reward"] else "fail") for r in rows))
            self.assertIn(f"{totals['checks_passed']}/{totals['checks_total']}", text, entry["id"])

    def test_each_baseline_is_within_noise_of_itself(self):
        for entry in DATA["entries"]:
            lines, code = check(run_of(entry), DATA)
            self.assertEqual(code, 0, lines)

    def test_a_broad_loss_is_a_drop_and_a_narrow_one_is_not(self):
        entry = self.entries()["sol-tau"]
        tasks = sorted({r["task"] for r in entry["trials"] if r["checks_passed"]})
        lines, code = check(run_of(entry, lose(tasks[:6])), DATA)
        self.assertEqual(code, 1, lines)
        lines, code = check(run_of(entry, lose(tasks[:2])), DATA)
        self.assertEqual(code, 0, lines)

    def test_a_run_missing_a_task_or_with_errors_is_warned_about_not_refused(self):
        entry = self.entries()["sol-codex"]
        run = run_of(entry)
        run["trials"] = [r for r in run["trials"] if r["task"] != "cad-model"]
        lines, code = check(run, DATA)
        self.assertEqual(code, 0, lines)
        self.assertIn("WARNING", lines[0])
        self.assertIn("no trials for ['cad-model']", "\n".join(lines))
        self.assertIn("over 11 tasks", "\n".join(lines))
        run = run_of(entry)
        bad = run["trials"][0]
        bad["status"] = "infra"
        lines, code = check(run, DATA)
        self.assertEqual(code, 0, lines)
        self.assertIn(f"error or infra trials on ['{bad['task']}']", "\n".join(lines))

    def test_a_drop_on_the_tasks_that_remain_is_still_reported(self):
        entry = self.entries()["sol-tau"]
        tasks = sorted({r["task"] for r in entry["trials"] if r["checks_passed"]})
        run = run_of(entry, lose(tasks[:6]))
        run["trials"] = [r for r in run["trials"] if r["task"] != tasks[-1]]
        lines, code = check(run, DATA)
        self.assertEqual(code, 1, lines)
        self.assertIn("WARNING", lines[0])

    def test_a_changed_check_count_leaves_the_task_out(self):
        entry = self.entries()["sol-codex"]
        run = run_of(entry)
        task = run["trials"][0]["task"]
        for r in run["trials"]:
            if r["task"] == task:
                r["checks_total"] += 1
        lines, code = check(run, DATA)
        self.assertEqual(code, 0, lines)
        self.assertIn(f"check counts differ from the baseline on ['{task}']", "\n".join(lines))

    def test_arms_without_a_baseline_are_left_out_and_nothing_to_compare_is_not_a_failure(self):
        entry = self.entries()["sol-aeon"]
        lines, code = check(run_of(entry, lambda r: dict(r, effort="low")), DATA)
        self.assertEqual(code, 0, lines)
        self.assertIn("WARNING: no pinned baseline", lines[0])
        self.assertIn("left out of the noise comparison", lines[0])
        mixed = run_of(entry)["trials"] + run_of(self.entries()["sol-codex"], lose(set()))["trials"]
        mixed += [dict(r, effort="low") for r in run_of(entry)["trials"]]
        lines, code = check({"trials": mixed}, DATA)
        self.assertEqual(code, 0, lines)
        self.assertEqual(sum("WARNING" in line for line in lines), 1)
        self.assertEqual(check({"trials": []}, DATA), (["WARNING: no trials to compare"], 0))

    def test_a_run_with_only_unbaselined_tasks_compares_nothing_without_failing(self):
        entry = self.entries()["sol-codex"]
        run = run_of(entry)
        run["trials"] = [dict(r, task="somethingnew") for r in run["trials"]]
        lines, code = check(run, DATA)
        self.assertEqual(code, 0, lines)
        self.assertIn("no task could be compared", lines[-1])

    def test_exploratory_failures_and_spend_stops_without_checks_are_handled(self):
        entry = self.entries()["sol-codex"]
        run = run_of(entry)
        run["trials"].append(
            {"id": "x", "task": "risk-scorer-replay", "arm": "Codex", "rep": 1, "status": "infra"}
            | {"model": entry["model"], "effort": entry["effort"]}
        )
        self.assertEqual(check(run, DATA)[1], 0)
        stopped = run_of(entry)
        row = stopped["trials"][0]
        for key in ("checks_passed", "checks_total"):
            del row[key]
        row["status"] = "spend"
        self.assertEqual(check(stopped, DATA)[1], 0)


if __name__ == "__main__":
    unittest.main()
