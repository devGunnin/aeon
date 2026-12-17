"""The scripted provider, the environment login and the arm comparison. No Docker or network."""

import contextlib
import io
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import rehearsal
import run
import trial
from gate import compare_arms, release_bar, standings
from test_bench import options, settings

TOOLS = [{"name": "Bash"}]
MODEL = {"model": "haiku", "output_config": {"effort": "low"}}


def body(text, *, system="You are Claude Code.", tools=TOOLS):
    content = [{"type": "text", "text": text}]
    messages = [{"role": "user", "content": content}]
    return {
        **MODEL,
        "system": [{"type": "text", "text": system}],
        "tools": tools,
        "messages": messages,
    }


def scored(arm, task, passed, checks, status=None):
    status = status or ("pass" if passed else "fail")
    row = {"arm": arm, "task": task, "rep": 1, "status": status}
    return {**row, "checks_passed": checks, "checks_total": 5}


class ScriptTests(unittest.TestCase):
    def test_orchestrator_queues_once_and_never_solves_the_task_itself(self):
        request = body(rehearsal.REQUEST, system="x " + rehearsal.ORCHESTRATOR)
        command = rehearsal.decide(request, "solve")
        self.assertIn("aeon queue --repo task", command)
        self.assertIn("--engine claude-code --model haiku --effort low", command)
        event = body("#1 succeeded", system=rehearsal.ORCHESTRATOR)
        self.assertIsNone(rehearsal.decide(event, "solve"))

    def test_worker_solves_then_stops_after_the_tool_result(self):
        request = body(rehearsal.REQUEST)
        self.assertEqual(rehearsal.decide(request, "solve"), "solve")
        result = {"type": "tool_result", "tool_use_id": "toolu_rehearsal", "content": "ok"}
        request["messages"].append({"role": "user", "content": [result]})
        self.assertIsNone(rehearsal.decide(request, "solve"))
        self.assertIsNone(rehearsal.decide(body("title", tools=[]), "solve"))

    def test_verdict_rejects_failed_trials_and_unauthenticated_requests(self):
        row = {"id": "t", "status": "pass", "error": ""}
        for status, accepted, rejected, broken in (
            ("pass", 2, 0, False),
            ("fail", 2, 0, True),
            ("pass", 2, 1, True),
            ("pass", 1, 0, True),
        ):
            with self.subTest(status=status, accepted=accepted, rejected=rejected):
                script = Mock(accepted=accepted, rejected=rejected)
                summary, failed = rehearsal.verdict([{**row, "status": status}], script)
                self.assertEqual(failed, broken)
                self.assertIn("not a score", summary)

    def test_missing_reference_solution_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp, self.assertRaisesRegex(ValueError, "solution"):
            rehearsal.solution(Path(tmp))


class LoginTests(unittest.TestCase):
    def test_environment_token_replaces_the_login_file(self):
        with patch.dict(run.os.environ, {run.TOKEN: "sk-ant-oat01-x"}):
            token = run.environment_token(["claude-code"])
            self.assertIsNone(run.environment_token(["codex"]))
        self.assertEqual(token, "sk-ant-oat01-x")
        with (
            tempfile.TemporaryDirectory() as home,
            patch.object(Path, "home", return_value=Path(home)),
        ):
            run.check_logins({"claude-code"}, token)
            with self.assertRaisesRegex(FileNotFoundError, run.TOKEN):
                run.check_logins({"claude-code"}, None)
            with self.assertRaisesRegex(FileNotFoundError, "codex"):
                run.check_logins({"claude-code", "codex"}, token)

    def test_api_keys_and_malformed_tokens_are_refused_without_echoing_them(self):
        for value in ("", "sk-ant-api03-secret", "sk-ant-oat01-secret\n"):
            with self.subTest(value=value), patch.dict(run.os.environ, {run.TOKEN: value}):
                with self.assertRaises(ValueError) as caught:
                    run.environment_token(["claude-code"])
                self.assertNotIn("secret", str(caught.exception))

    def test_token_file_is_mounted_for_claude_only(self):
        for engine, source in (
            ("claude-code", "/private/token"),
            ("codex", "/home/x/.codex/auth.json"),
        ):
            container = contextlib.nullcontext(("id", [], "image"))
            with (
                self.subTest(engine=engine),
                tempfile.TemporaryDirectory() as tmp,
                patch.object(Path, "home", return_value=Path("/home/x")),
                patch.object(trial, "container", return_value=container),
                patch.object(trial.subprocess, "run", return_value=Mock(returncode=1)) as launch,
                patch.object(trial, "logs"),
                patch.object(trial, "audit_settings"),
            ):
                config = {"arm": "Tau", "engine": engine, "prompt": "task"}
                row = {**config, "id": "t", "error": ""}
                trial.trial(
                    row, {"environment": {}}, config, None, Path(tmp), Path("/private/token")
                )
                self.assertIn(f"{source}:/login:ro", launch.call_args.args[0])


class ArmTests(unittest.TestCase):
    def test_selected_arms_need_only_their_engine(self):
        args = options("--arm", "Claude", "--arm", "Aeon", "--reps", "1", "--task", "cad-model")
        config = settings(args, args.task)
        self.assertEqual(config["arms"], ["Aeon", "Claude"])
        self.assertEqual(list(config["models"]), ["claude-code"])
        self.assertEqual([row["arm"] for row in run.matrix(config)], ["Aeon", "Claude"])
        self.assertNotIn("arms", settings(options(), ["cad-model"]))

    def test_rehearsal_cannot_be_combined_with_a_scored_series(self):
        config = settings(options("--rehearse"), [rehearsal.TASK])
        self.assertTrue(config["rehearsal"])
        self.assertEqual(len(run.matrix(config)), 3)
        for extra in (
            ["--reference"],
            ["--engine", "codex"],
            ["--arm", "Codex"],
            ["--task", "cad-model"],
        ):
            with (
                self.subTest(extra=extra),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit),
            ):
                options("--rehearse", *extra)

    def test_comparison_needs_seven_one_sided_tasks_and_reports_unscored_pairs(self):
        def panel(wins):
            rows = []
            for n in range(12):
                rows.append(scored("Aeon", f"t{n}", n < wins, 5 if n < wins else 3))
                rows.append(scored("Claude", f"t{n}", False, 3))
            return rows

        self.assertIn("no detectable difference", compare_arms(panel(6), "Aeon", "Claude"))
        self.assertTrue(compare_arms(panel(7), "Aeon", "Claude").endswith("| helps"))
        swapped = compare_arms(panel(7), "Claude", "Aeon")
        self.assertTrue(swapped.endswith("| hurts"))
        rows = panel(7)
        rows[0]["status"] = "error"
        text = compare_arms(rows, "Aeon", "Claude")
        self.assertIn("1 unscored pairs", text)
        self.assertIn("no detectable difference", text)


class ShippedTests(unittest.TestCase):
    def test_shipped_binary_adds_an_arm_next_to_the_selected_ones(self):
        args = options("--shipped", "old", "--arm", "Claude", "--arm", "Aeon", "--reps", "1")
        config = settings(args, ["cad-model"])
        self.assertEqual(config["arms"], ["Aeon", "Claude", "Shipped"])
        self.assertEqual(list(config["models"]), ["claude-code"])
        rows = run.matrix(config)
        self.assertEqual({row["engine"] for row in rows}, {"claude-code"})
        self.assertEqual(settings(options("--shipped", "old"), ["x"])["arms"][-1], "Shipped")
        self.assertEqual(
            len(run.matrix(settings(options("--rehearse", "--shipped", "old"), ["x"]))),
            4,
        )
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            options("--shipped", "old", "--prompt-pair")

    def test_only_the_shipped_trial_swaps_the_aeon_binary(self):
        for arm in ("Aeon", "Shipped"):
            container = contextlib.nullcontext(("id", [], "image"))
            with (
                self.subTest(arm=arm),
                tempfile.TemporaryDirectory() as tmp,
                patch.object(trial, "container", return_value=container),
                patch.object(trial.subprocess, "run", return_value=Mock(returncode=1)) as launch,
                patch.object(trial, "logs"),
                patch.object(trial, "audit_settings"),
            ):
                config = {"arm": "Aeon", "engine": "claude-code", "prompt": "task"}
                row = {**config, "arm": arm, "id": "t", "error": ""}
                trial.trial(row, {"environment": {}}, config, Path("/bundle"), Path(tmp))
                swapped = "/bundle/aeon-shipped:/tools/aeon:ro" in launch.call_args.args[0]
                self.assertEqual(swapped, arm == "Shipped")

    def test_release_bar_blocks_a_clear_loss_and_never_calls_noise_a_pass(self):
        def panel(losses, gains=0):
            rows = []
            for n in range(12):
                now = 2 if n < losses else 4 if n < losses + gains else 3
                rows.append(scored("Aeon", f"t{n}", False, now))
                rows.append(scored("Shipped", f"t{n}", False, 3))
            return rows

        for losses, gains, verdict, regressed in (
            (0, 0, "| MET", False),
            (1, 1, "| MET", False),
            (5, 0, "| NOT SHOWN, lower on checks", False),
            (6, 0, "| NOT MET, clearly worse on checks", True),
        ):
            with self.subTest(losses=losses, gains=gains):
                text, failed = release_bar(panel(losses, gains))
                self.assertIn(verdict, text)
                self.assertEqual("~41%" in text, verdict.startswith(("| MET", "| NOT SHOWN")))
                self.assertEqual(failed, regressed)
        rows = panel(0)
        rows[0]["status"] = "infra"
        self.assertIn("INCOMPLETE, 1 unscored pairs", release_bar(rows)[0])
        self.assertNotIn("| MET", release_bar(rows)[0])
        mostly = panel(0)
        for row in mostly[2:]:
            row["status"] = "infra"
        self.assertNotIn("| MET", release_bar(mostly)[0])
        dead = [scored(arm, f"t{n}", False, 0) for n in range(12) for arm in ("Aeon", "Shipped")]
        text = release_bar(dead)[0]
        self.assertNotIn("| MET", text)
        self.assertIn("NOT SHOWN, the shipped build earned too few", text)
        self.assertIn("no slots scored", release_bar(rows[:2])[0])

    def test_standings_count_only_slots_scored_in_every_arm(self):
        rows = [scored("Aeon", "a", True, 5), scored("Shipped", "a", False, 2)]
        rows += [
            scored("Aeon", "b", True, 5),
            {**scored("Shipped", "b", False, 0), "status": "infra"},
        ]
        text = standings(rows)
        self.assertTrue(text.startswith("1/2 slots"))
        self.assertIn("Aeon 1/1 passes, 5/5 checks | Shipped 0/1 passes, 2/5 checks", text)
        self.assertEqual(standings(rows[2:]), "")


if __name__ == "__main__":
    unittest.main()
