"""No provider, network, checkout, or Docker access required."""

import base64
import contextlib
import gzip
import io
import json
import re
import sqlite3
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


def settings(args, names):
    return run.settings(args, {name: ({}, "test prompt") for name in names})


def options(*extra):
    with patch.object(sys, "argv", ["run.py", "--dataset", "fixtures", *extra]):
        return run.arguments()


class PlanTests(unittest.TestCase):
    def test_all_arms_receive_the_same_runaway_guard(self):
        args = options("--reps", "1")
        tasks = {"fixture": ({}, "prompt")}
        config = run.settings(args, tasks)
        rows = run.matrix(config)
        with (
            patch.object(run, "trial", side_effect=lambda row, *_: row) as launch,
            patch.object(run, "output", return_value="runner"),
            patch("builtins.print"),
        ):
            run.schedule(rows, tasks, config, None, None)
        params = [call.args[2] for call in launch.call_args_list]
        self.assertCountEqual([p["arm"] for p in params], run.ARMS)
        self.assertEqual({p["prompt"] for p in params}, {"prompt"})
        self.assertEqual({row["effort"] for row in rows}, {"low"})
        self.assertEqual({p["spend"] for p in params}, {0.50})
        self.assertEqual({tuple(p["rates"]) for p in params}, {(0.1, 0.5, 0.01, 0.2)})
        for config in params:
            process, meter = Mock(), Mock()
            process.poll.return_value = None
            meter.sample.side_effect = [{"estimated_usd": 0.06}, {"estimated_usd": 0.50}]
            with (
                self.subTest(arm=config["arm"]),
                patch.object(agent, "settled", return_value=False),
                patch.object(agent.time, "sleep") as pause,
            ):
                outcome, _ = agent.monitor(process, None, config, meter)
                pause.assert_called_once()
                self.assertEqual(outcome, "spend")

    def test_delegation_settings_are_separate_from_the_task(self):
        for engine, model, effort in (
            ("codex", "gpt-6.2-sol", "medium"),
            ("claude-code", "claude-haiku-5-5", "low"),
        ):
            config = {"engine": engine, "model": model, "effort": effort, "prompt": "task"}
            with (
                self.subTest(engine=engine),
                patch.dict(agent.os.environ),
                patch.object(agent, "execute") as execute,
                patch.object(agent, "api"),
                patch.object(agent, "start_bus"),
                patch.object(agent.subprocess, "Popen") as launch,
            ):
                launch.return_value.poll.return_value = None
                agent.launch({**config, "arm": "Aeon"}, None)
                rule = agent.delegation_rule(config)
                self.assertIn(f"engine {engine}, model {model}, effort {effort}", rule)
                execute.assert_any_call("aeon", "directive", "set", rule)
                execute.assert_any_call("aeon", "chat", "task")
                agent.launch({**config, "arm": "Tau"}, None)
                self.assertEqual(
                    launch.call_args.args[0][-4:], ["--extra-system", rule, "--", "task"]
                )

    def test_pull_request_and_merge_events_cannot_schedule_trials(self):
        for event in ("pull_request", "pull_request_target", "merge_group", "push"):
            with (
                patch.dict(run.os.environ, GITHUB_EVENT_NAME=event),
                patch.object(run, "arguments", return_value=options("--reference")),
                patch.object(run, "tasks") as load,
                self.assertRaisesRegex(ValueError, "disabled"),
            ):
                run.main()
            load.assert_not_called()

    def test_full_default_matrix(self):
        tasks = options().task
        rows = run.matrix(settings(options(), tasks))
        self.assertEqual(len(tasks), 12)
        self.assertEqual(len(rows), 96)
        self.assertEqual(len({row["id"] for row in rows}), 96)
        for task in tasks:
            for rep in (1, 2):
                group = [row for row in rows if row["task"] == task and row["rep"] == rep]
                self.assertCountEqual([row["arm"] for row in group], run.ARMS)
                self.assertEqual([row["model"] for row in group].count("claude-haiku-5-5"), 3)
                self.assertEqual([row["model"] for row in group].count("gpt-6.2-sol"), 1)

    def test_prompt_is_relative_unattended_and_has_no_deadline(self):
        prompt = run.task_prompt(
            "Work in `/app` on `/app/app/file.py` with -I/app`. "
            "You have 28800 seconds to complete this task. Do not cheat."
        )
        self.assertIn("Work in `.` on `./app/file.py` with -I.`", prompt)
        self.assertIn("Do not ask clarifying questions", prompt)
        self.assertIn("Do not cheat.", prompt)
        self.assertNotIn("seconds", prompt)
        self.assertNotIn("limit", settings(options(), ["fixture"]))

    def test_engine_switch_and_baseline_compatibility(self):
        args = options("--engine", "codex", "--reps", "1")
        config = settings(args, args.task)
        rows = run.matrix(config)
        self.assertEqual(
            [row["engine"] for row in rows[:4]], ["codex", "codex", "claude-code", "codex"]
        )
        for row in rows:
            row.update(status="fail", reward=0, seconds=1, checks_passed=1, checks_total=2)
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(run, "executable", return_value=run.TASKS),
        ):
            args.baseline = Path(tmp) / "baseline.json"
            versions = {
                name + " SHA256": run.fingerprint(run.TASKS)
                for name in ("task manifest", "git", "codex", "claude")
            }
            stored = {"config": config, "trials": rows, "versions": versions, "seconds": 1}
            args.baseline.write_text(json.dumps(stored))
            self.assertEqual(run.previous(args, config), rows)
            legacy = dict(config)
            del legacy["submission"]
            args.baseline.write_text(json.dumps(dict(stored, config=legacy)))
            with self.assertRaisesRegex(ValueError, "conditions differ"):
                run.previous(args, config)
            effort = rows[0].pop("effort")
            args.baseline.write_text(json.dumps(stored))
            self.assertEqual(run.previous(args, config)[0]["effort"], effort)
            rows[0]["effort"] = "high"
            args.baseline.write_text(json.dumps(stored))
            with self.assertRaisesRegex(ValueError, "selected effort"):
                run.previous(args, config)
            rows[0]["effort"] = effort
            with self.assertRaisesRegex(ValueError, "conditions differ"):
                run.previous(args, dict(config, limit=900))
            versions["codex SHA256"] = "changed"
            args.baseline.write_text(json.dumps(stored))
            with self.assertRaisesRegex(ValueError, "codex binary differs"):
                run.previous(args, config)
            versions["codex SHA256"] = run.fingerprint(run.TASKS)
            rows[-1]["status"] = "infra"
            args.baseline.write_text(json.dumps(stored))
            with self.assertRaisesRegex(ValueError, "Invalid baseline"):
                run.previous(args, config)
            rows[-1]["model"] = "wrong"
            args.baseline.write_text(json.dumps(stored))
            with self.assertRaisesRegex(ValueError, "pairs and models"):
                run.previous(args, config)

    def test_prices_are_specific_to_the_selected_model(self):
        with self.assertRaisesRegex(ValueError, "claude-rates"):
            settings(options("--claude-model", "new"), ["fixture"])
        args = options("--claude-model", "new", "--claude-rates", "2", "4", "1", "0.1")
        config = settings(args, ["fixture"])
        self.assertEqual(config["spend_rates"], [2, 4, 1, 0.2])
        prices = config["prices"]
        self.assertEqual(prices["claude-code"], [2, 4, 1, 0.1])
        self.assertEqual(prices["codex"], [0.1, 0.5, 0.01, 0.2])

    def test_codex_defaults_to_sol_and_no_luna_remains(self):
        self.assertEqual(
            run.DEFAULT_MODELS, {"claude-code": "claude-haiku-5-5", "codex": "gpt-6.2-sol"}
        )
        self.assertEqual(settings(options(), ["fixture"])["models"]["codex"], "gpt-6.2-sol")
        self.assertNotIn("luna", (Path(run.__file__)).read_text().lower())

    def test_default_baseline_is_the_pinned_record(self):
        self.assertEqual(run.BASELINE.name, "baselines.json")
        self.assertTrue(run.BASELINE.is_file())

    def planned(self, *flags):
        args = options(*flags)
        return args, settings(args, args.task)

    def test_default_series_compares_with_the_pinned_baselines(self):
        for flags in ((), ("--engine", "codex", "--effort", "medium")):
            args, config = self.planned(*flags)
            self.assertEqual(run.previous(args, config), [])
            pins, notes = run.pinned(args, config)
            self.assertEqual(pins["grader"]["task_manifest_sha256"], run.fingerprint(run.TASKS))
            self.assertEqual([n for n in notes if "Aeon" in n or "Tau" in n], [])
        for flags in (("--reference",), ("--baseline", "stored.json")):
            args, config = self.planned(*flags)
            self.assertEqual(run.pinned(args, config), (None, []))

    def test_what_has_no_pinned_baseline_is_warned_about_and_the_run_proceeds(self):
        # Sol was baselined at medium effort only. Nothing here may raise.
        args, config = self.planned("--engine", "codex")
        pins, notes = run.pinned(args, config)
        self.assertIsNotNone(pins)
        text = "\n".join(notes)
        self.assertIn("WARNING: no pinned baseline for gpt-6.2-sol Aeon at low effort", text)
        self.assertIn("left out of the noise comparison", text)
        args, config = self.planned("--task", "cad-model")
        pins, notes = run.pinned(args, config)
        self.assertIsNotNone(pins)
        self.assertTrue(any("not in this plan" in n and "left out" in n for n in notes), notes)
        args, config = self.planned()
        with patch.object(run, "fingerprint", return_value="changed"):
            pins, notes = run.pinned(args, config)
        self.assertIsNone(pins)
        self.assertIn("manifest differs", notes[0])

    def test_warnings_reach_the_report_without_changing_the_exit_code(self):
        run_ = {"summary": "gate\nRegressions: no stored baseline", "trials": []}
        notes = ["WARNING: the task manifest differs"]
        summary, code = run.with_pinned(run_, None, notes, 0)
        self.assertEqual(code, 0)
        self.assertIn(
            "Pinned baselines (BASELINES.md):\nWARNING: the task manifest differs", summary
        )
        self.assertEqual(run.with_pinned(run_, None, notes, 1)[1], 1)

    def test_missing_or_broken_baseline_data_never_blocks_a_launch_or_loses_results(self):
        args, config = self.planned()
        with tempfile.TemporaryDirectory() as tmp:
            for text in (None, "{not json", "{}"):
                path = Path(tmp) / "baselines.json"
                path.unlink(missing_ok=True)
                if text is not None:
                    path.write_text(text)
                with patch.object(run, "BASELINE", path):
                    pins, notes = run.pinned(args, config)
                self.assertIsNone(pins)
                self.assertIn("pinned baselines unavailable", notes[0])
        pins, _ = run.pinned(*self.planned())
        boom = patch.object(run, "check_pinned", side_effect=KeyError("reward"))
        with boom:
            summary, code = run.with_pinned({"summary": "gate", "trials": []}, pins, [], 0)
            self.assertEqual(code, 0)
            self.assertIn("pinned comparison unavailable", summary)
            self.assertEqual(run.with_pinned({"summary": "gate", "trials": []}, pins, [], 2)[1], 2)

    def test_pinned_verdict_sets_the_exit_code(self):
        data = json.loads(run.BASELINE.read_text())
        entry = next(e for e in data["entries"] if e["id"] == "sol-tau")
        rows = [dict(r, effort=entry["effort"]) for r in entry["trials"]]
        summary, code = run.with_pinned(
            {"summary": "gate\nRegressions: no stored baseline", "trials": rows}, data, [], 0
        )
        self.assertEqual(code, 0)
        self.assertNotIn("no stored baseline", summary)
        self.assertIn("Pinned baselines (BASELINES.md):\n", summary)
        self.assertIn("sol-tau (gpt-6.2-sol Tau) vs baseline run #380", summary)
        lost = [dict(r, status="fail", reward=0, checks_passed=0) for r in rows]
        self.assertEqual(run.with_pinned({"summary": "gate", "trials": lost}, data, [], 0)[1], 1)
        self.assertEqual(run.with_pinned({"summary": "gate", "trials": rows}, data, [], 2)[1], 2)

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

    def test_only_structured_claude_auth_failures_stop_the_trial(self):
        path = self.home / "logs/claude.worker.jsonl"
        event = {"type": "result", "is_error": True, "result": "Example API Error: 401"}
        path.write_text(json.dumps(event) + "\n")
        self.assertNotIn("auth_error", self.meter.sample(self.home))
        with path.open("a") as stream:
            stream.write(json.dumps(dict(event, api_error_status=401)) + "\n")
        failure = self.meter.sample(self.home)["auth_error"]
        self.assertIn(path.name, failure)
        self.assertEqual(self.meter.sample(self.home, final=True)["auth_error"], failure)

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
    def test_snapshot_keeps_the_briefs_and_reports_the_list_leaves_out(self):
        whole = {"id": 1, "state": "succeeded", "brief": "Solve it", "result": "Solved"}
        replies = {
            "items?all=true": {"items": [{"id": 1, "state": "succeeded"}]},
            "items/1": {"item": whole},
        }
        with (
            tempfile.TemporaryDirectory() as log,
            patch.object(agent, "LOG", Path(log)),
            patch.object(agent, "history", return_value=[]),
            patch.object(agent, "api", side_effect=replies.__getitem__),
        ):
            _, items = agent.snapshot()
            self.assertEqual(items, [whole])
            self.assertEqual(json.loads((Path(log) / "items.json").read_text()), [whole])

    def test_final_usage_crossing_the_limit_is_counted_on_exit(self):
        process, meter = Mock(), Mock()
        process.poll.return_value = 0
        meter.sample.side_effect = [{"estimated_usd": 0.49}, {"estimated_usd": 0.50}]
        status, message = agent.monitor(process, None, {"arm": "Codex", "spend": 0.50}, meter)
        self.assertEqual(status, "spend")
        self.assertIn("estimated spend", message)

    def test_spend_stop_precedes_a_blocking_status_poll(self):
        process, meter = Mock(), Mock()
        process.poll.return_value = None
        meter.sample.return_value = {"estimated_usd": 0.50}
        with patch.object(agent, "settled", side_effect=TimeoutError) as poll:
            status, _ = agent.monitor(process, None, {"arm": "Aeon", "spend": 0.50}, meter)
        self.assertEqual(status, "spend")
        poll.assert_not_called()

    def test_status_poll_failure_is_visible_without_a_retry(self):
        process = Mock()
        process.poll.return_value = None
        meter = Mock()
        meter.sample.return_value = {"estimated_usd": 0.01}
        with (
            patch.object(agent, "settled", side_effect=TimeoutError) as poll,
            self.assertRaises(TimeoutError),
        ):
            agent.monitor(process, None, {"arm": "Aeon", "spend": 0.05}, meter)
        poll.assert_called_once()

    def test_tau_waits_for_helpers_and_keeps_metering(self):
        process, bus, meter = Mock(), Mock(), Mock()
        process.poll.return_value = 0
        bus.poll.return_value = None
        meter.sample.side_effect = [{"estimated_usd": 0.01}, {"estimated_usd": 0.05}]
        with (
            patch.object(agent, "bus_status", return_value=(True, [])) as status,
            patch.object(agent.time, "sleep"),
        ):
            outcome, message = agent.monitor(process, bus, {"arm": "Tau", "spend": 0.05}, meter)
        self.assertEqual(outcome, "spend")
        self.assertIn("estimated spend", message)
        status.assert_called_once()

    def test_failed_item_remains_visible_after_a_success_and_spend_stop(self):
        items = [
            {"id": 1, "state": "succeeded", "commit_sha": "a" * 40, "error": None},
            {"id": 2, "state": "failed", "commit_sha": None, "error": "branch already in use"},
            {"id": 3, "state": "running", "commit_sha": None, "error": None},
        ]
        process = Mock()
        process.poll.return_value = None
        with (
            patch.object(agent, "stop_agents"),
            patch.object(agent, "snapshot", return_value=([], items)),
            patch.object(agent, "bus_status", return_value=(True, [])),
        ):
            status, error, recorded = agent.collect(process, "Aeon", "spend", "Stopped")
        self.assertEqual(status, "spend")
        self.assertIn("item 2 failed: branch already in use", error)
        self.assertEqual(recorded, items)

    def test_aeon_waits_for_pending_automatic_retry_and_grades_recovery(self):
        shipped = "b" * 40
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            aeon_dir, log_dir = root / "aeon", root / "logs"
            aeon_dir.mkdir()
            log_dir.mkdir()
            conn = sqlite3.connect(aeon_dir / "aeon.db")
            self.addCleanup(conn.close)
            conn.execute("PRAGMA journal_mode=WAL")
            conn.execute(
                "CREATE TABLE chat (id INTEGER PRIMARY KEY, role TEXT, text TEXT, at INT, delivered INT)"
            )
            conn.execute(
                "CREATE TABLE chat_retry (id INTEGER PRIMARY KEY, seen_through INT, acted_through INT, retry_at INT, delay_secs INT)"
            )
            conn.executemany(
                "INSERT INTO chat VALUES (?, ?, ?, ?, ?)",
                [
                    (1, "operator", "Solve", 100, 1),
                    (2, "orchestrator", "Queued #1", 101, 1),
                    (3, "event", "#1 failed", 102, 0),
                    (4, "system", "Pending events will be retried automatically.", 103, 1),
                ],
            )
            conn.execute("INSERT INTO chat_retry VALUES (1, 3, 0, 106, 3)")
            conn.commit()
            bus = aeon_dir / "bus.jsonl"
            bus.write_text(
                '{"type":"register","job":{"id":"orchestrator","prompt":"turn 2"}}\n'
                '{"type":"finished","id":"orchestrator","done":{"status":"failed"}}\n'
                '{"type":"register","job":{"id":"item-1","prompt":"work"}}\n'
                '{"type":"finished","id":"item-1","done":{"status":"failed"}}\n'
            )
            state = {
                "orchestrator": "idle",
                "retried": False,
                "items": [
                    {"id": 1, "state": "failed", "commit_sha": None, "error": "identity refusal"}
                ],
                "chat": [
                    {"id": 1, "role": "operator", "text": "Solve", "at": 100},
                    {"id": 2, "role": "orchestrator", "text": "Queued #1", "at": 101},
                    {"id": 3, "role": "event", "text": "#1 failed", "at": 102},
                    {
                        "id": 4,
                        "role": "system",
                        "text": "Pending events will be retried automatically.",
                        "at": 103,
                    },
                ],
            }

            def fake_api(path):
                if path == "items?all=true":
                    return {"items": state["items"]}
                if path == "agents":
                    return {"agents": [{"id": "orchestrator", "state": state["orchestrator"]}]}
                if path == "chat":
                    return {"messages": list(state["chat"])}
                raise AssertionError(path)

            clock = [0.0]

            def fake_sleep(dt):
                clock[0] += dt
                if 3.0 <= clock[0] < 3.5 and not state["retried"]:
                    state["orchestrator"] = "working"
                elif clock[0] >= 3.5 and not state["retried"]:
                    state["retried"] = True
                    state["orchestrator"] = "idle"
                    state["items"].append(
                        {"id": 2, "state": "succeeded", "commit_sha": shipped, "error": None}
                    )
                    conn.execute("UPDATE chat SET delivered = 1 WHERE delivered = 0")
                    conn.execute("DELETE FROM chat_retry")
                    conn.execute(
                        "INSERT INTO chat VALUES (5, 'orchestrator', 'Recovered.', 107, 1)"
                    )
                    conn.commit()
                    state["chat"].append(
                        {"id": 5, "role": "orchestrator", "text": "Recovered.", "at": 107}
                    )
                    with bus.open("a") as stream:
                        stream.write(
                            '{"type":"register","job":{"id":"orchestrator","prompt":"retry"}}\n'
                            '{"type":"finished","id":"orchestrator","done":{"status":"ok"}}\n'
                        )

            process, meter = Mock(), Mock()
            process.poll.return_value = None
            meter.sample.return_value = {"estimated_usd": 0.01}
            with (
                patch.object(agent, "AEON", aeon_dir),
                patch.object(agent, "LOG", log_dir),
                patch.object(agent, "api", side_effect=fake_api),
                patch.object(agent.time, "monotonic", side_effect=lambda: clock[0]),
                patch.object(agent.time, "sleep", side_effect=fake_sleep),
            ):
                status, err = agent.monitor(process, None, {"arm": "Aeon", "spend": 0.50}, meter)
            self.assertEqual((status, err), ("finished", ""))
            self.assertTrue(state["retried"])
            self.assertGreaterEqual(clock[0], 4.5)

            with (
                patch.object(agent, "AEON", aeon_dir),
                patch.object(agent, "snapshot", return_value=(state["chat"], state["items"])),
            ):
                status, error, recorded = agent.collect(process, "Aeon", status, err)
            self.assertEqual(status, "finished")
            self.assertEqual(recorded, state["items"])
            self.assertIn("system 4", error)
            self.assertIn("item 1 failed: identity refusal", error)
            self.assertIn("Bus failures: orchestrator failed, item-1 failed", error)

    def test_paused_retries_and_failed_operator_turns_settle_as_aeon_errors(self):
        cases = [
            (
                "paused_retry",
                [
                    (1, "operator", "Solve", 100, 1),
                    (2, "event", "#1 done", 101, 0),
                    (
                        3,
                        "system",
                        "Retries paused until the next event or operator message.",
                        102,
                        1,
                    ),
                ],
                (1, 2, 2, 102, 0),
                3,
            ),
            (
                "paused_retry_after_event_wake",
                [
                    (1, "operator", "Solve", 100, 1),
                    (2, "event", "#1 done", 101, 0),
                    (
                        3,
                        "system",
                        "Retries paused until the next event or operator message.",
                        102,
                        1,
                    ),
                    (4, "event", "#2 done", 103, 0),
                ],
                (1, 4, 2, 104, 0),
                3,
            ),
            (
                "failed_operator",
                [
                    (1, "operator", "Solve", 100, 2),
                    (2, "system", "The orchestrator could not answer (500).", 101, 1),
                ],
                None,
                2,
            ),
        ]
        for label, rows, retry_row, notice_id in cases:
            with self.subTest(case=label), tempfile.TemporaryDirectory() as tmp:
                aeon_dir = Path(tmp)
                (aeon_dir / "bus.jsonl").write_text("")
                conn = sqlite3.connect(aeon_dir / "aeon.db")
                self.addCleanup(conn.close)
                conn.execute(
                    "CREATE TABLE chat (id INTEGER PRIMARY KEY, role TEXT, text TEXT, at INT, delivered INT)"
                )
                conn.execute(
                    "CREATE TABLE chat_retry (id INTEGER PRIMARY KEY, seen_through INT, acted_through INT, retry_at INT, delay_secs INT)"
                )
                conn.executemany("INSERT INTO chat VALUES (?, ?, ?, ?, ?)", rows)
                if retry_row is not None:
                    conn.execute("INSERT INTO chat_retry VALUES (?, ?, ?, ?, ?)", retry_row)
                conn.commit()
                chat = [{"id": r[0], "role": r[1], "text": r[2], "at": r[3]} for r in rows]

                def fake_api(path, messages=chat):
                    if path == "items?all=true":
                        return {"items": []}
                    if path == "agents":
                        return {"agents": [{"id": "orchestrator", "state": "idle"}]}
                    if path == "chat":
                        return {"messages": messages}
                    raise AssertionError(path)

                process = Mock()
                process.poll.return_value = None
                with (
                    patch.object(agent, "AEON", aeon_dir),
                    patch.object(agent, "api", side_effect=fake_api),
                    patch.object(agent, "snapshot", return_value=(chat, [])),
                ):
                    self.assertTrue(agent.settled())
                    status, error, recorded = agent.collect(process, "Aeon", "finished", "")
                self.assertEqual(status, "error")
                self.assertEqual(recorded, [])
                self.assertIn(f"system {notice_id}", error)

    def test_unseen_events_wake_paused_retries_and_silent_event_turns_settle(self):
        shipped = "a" * 40
        with tempfile.TemporaryDirectory() as tmp:
            aeon_dir = Path(tmp)
            (aeon_dir / "bus.jsonl").write_text("")
            conn = sqlite3.connect(aeon_dir / "aeon.db")
            self.addCleanup(conn.close)
            conn.execute(
                "CREATE TABLE chat (id INTEGER PRIMARY KEY, role TEXT, text TEXT, at INT, delivered INT)"
            )
            conn.execute(
                "CREATE TABLE chat_retry (id INTEGER PRIMARY KEY, seen_through INT, acted_through INT, retry_at INT, delay_secs INT)"
            )
            conn.executemany(
                "INSERT INTO chat VALUES (?, ?, ?, ?, ?)",
                [
                    (1, "operator", "Solve", 100, 1),
                    (2, "event", "#1 failed", 101, 0),
                    (3, "event", "#2 shipped", 102, 0),
                    (
                        4,
                        "system",
                        "Retries paused until the next event or operator message.",
                        103,
                        1,
                    ),
                ],
            )
            conn.execute("INSERT INTO chat_retry VALUES (1, 2, 2, 103, 0)")
            conn.commit()
            items = [{"id": 2, "state": "succeeded", "commit_sha": shipped, "error": None}]

            def chat_messages():
                return [
                    {"id": r[0], "role": r[1], "text": r[2], "at": r[3]}
                    for r in conn.execute("SELECT id, role, text, at FROM chat ORDER BY id")
                ]

            def fake_api(path):
                if path == "items?all=true":
                    return {"items": items}
                if path == "agents":
                    return {"agents": [{"id": "orchestrator", "state": "idle"}]}
                if path == "chat":
                    return {"messages": chat_messages()}
                raise AssertionError(path)

            process = Mock()
            process.poll.return_value = None
            with (
                patch.object(agent, "AEON", aeon_dir),
                patch.object(agent, "api", side_effect=fake_api),
            ):
                self.assertFalse(agent.settled())
                conn.execute("UPDATE chat SET delivered = 1 WHERE delivered = 0")
                conn.execute("DELETE FROM chat_retry")
                conn.execute("INSERT INTO chat VALUES (5, 'event', '#2 cleanup', 105, 1)")
                conn.commit()
                self.assertTrue(agent.settled())

            with (
                patch.object(agent, "AEON", aeon_dir),
                patch.object(agent, "snapshot", return_value=(chat_messages(), items)),
            ):
                status, error, recorded = agent.collect(process, "Aeon", "finished", "")
            self.assertEqual(status, "finished")
            self.assertEqual(recorded, items)
            self.assertIn("system 4", error)

    def test_tau_keeps_past_helper_bus_failures_as_diagnostics(self):
        with tempfile.TemporaryDirectory() as tmp:
            log_dir = Path(tmp)
            (log_dir / "bus.jsonl").write_text(
                '{"type":"register","job":{"id":"helper-1","prompt":"check"}}\n'
                '{"type":"finished","id":"helper-1","done":{"status":"timed_out"}}\n'
            )
            process = Mock()
            process.poll.return_value = 0
            with patch.object(agent, "LOG", log_dir):
                status, error, recorded = agent.collect(process, "Tau", "finished", "")
        self.assertEqual(status, "finished")
        self.assertEqual(recorded, [])
        self.assertEqual(error, "Bus failures: helper-1 timed_out")

    def test_auth_failure_skips_grading_in_all_claude_arms(self):
        data = {
            "status": "error",
            "error": "Agent process exited with code 1",
            "auth_error": "Claude authentication failed in claude.worker.jsonl",
            "work": "/app",
        }
        for arm in ("Aeon", "Tau", "Claude"):
            config = {"arm": arm, "engine": "claude-code", "prompt": "test"}
            container = contextlib.nullcontext(("id", [], "image"))
            with (
                self.subTest(arm=arm),
                tempfile.TemporaryDirectory() as tmp,
                patch.object(trial, "container", return_value=container),
                patch.object(trial.subprocess, "run", return_value=Mock(returncode=0)) as launch,
                patch.object(trial, "logs") as logs,
                patch.object(trial, "grade") as grade,
            ):
                logs.side_effect = lambda _, __, dest: (dest / "agent.json").write_text(
                    json.dumps(data)
                )
                row = {**config, "id": "test", "model": "haiku", "effort": "low", "error": ""}
                result = trial.trial(row, {"environment": {}}, config, None, Path(tmp))
                self.assertEqual(launch.call_args.args[0][-1], ".claude/bench-token")
                self.assertEqual(result["status"], "infra")
                self.assertIn(data["auth_error"], result["error"])
                grade.assert_not_called()

    def test_mismatched_tau_child_and_retry_keep_warning_and_grade(self):
        config = {"arm": "Tau", "engine": "codex", "model": "sol", "effort": "medium"}
        row = {**config, "id": "test", "error": ""}
        data = {"status": "finished", "error": "", "work": "/app"}
        child = {**config, "id": "helper", "prompt": "verify", "effort": "high"}

        def logs(name, path, directory):
            (directory / "agent.json").write_text(json.dumps(data))
            jobs = [child, {**child, "effort": "medium"}]
            with (directory / "bus.jsonl").open("w") as stream:
                for job in jobs:
                    print(json.dumps({"type": "register", "job": job}), file=stream)

        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(
                trial, "container", return_value=contextlib.nullcontext(("id", [], "image"))
            ),
            patch.object(trial.subprocess, "run", return_value=Mock(returncode=0)),
            patch.object(trial, "logs", side_effect=logs),
            patch.object(trial, "transfer") as transfer,
            patch.object(trial, "grade", return_value=1) as grade,
            patch.object(
                trial, "verifier_checks", return_value={"checks_passed": 1, "checks_total": 1}
            ),
        ):
            spec = {"environment": {}, "artifacts": []}
            result = trial.trial(row, spec, {**config, "prompt": "task"}, None, Path(tmp))
            transfer.assert_called_once()
            grade.assert_called_once()
            self.assertEqual(result["status"], "pass")
            self.assertEqual(result["reward"], 1)
            self.assertIn("helper requested codex sol high", result["settings_warning"])

    def test_invalid_work_path_reports_infra_and_keeps_agent_evidence(self):
        config = {"arm": "Aeon", "engine": "claude-code", "prompt": "test"}
        row = {**config, "id": "test", "model": "haiku", "effort": "low", "error": ""}
        data = {
            "status": "error",
            "error": "Agent process exited with code 1",
            "work": None,
            "seconds": 40,
            "estimated_usd": 0.08,
        }
        container = contextlib.nullcontext(("id", [], "image"))
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(trial, "container", return_value=container),
            patch.object(trial.subprocess, "run", return_value=Mock(returncode=0)),
            patch.object(trial, "logs") as logs,
            patch.object(trial, "audit_settings"),
            patch.object(trial, "grade") as grade,
        ):
            logs.side_effect = lambda _, __, dest: (dest / "agent.json").write_text(
                json.dumps(data)
            )
            spec = {"environment": {}, "artifacts": ["/app"]}
            result = trial.trial(row, spec, config, None, Path(tmp))
            self.assertEqual(result["status"], "infra")
            self.assertEqual(result["agent_status"], "error")
            self.assertIn(data["error"], result["error"])
            self.assertIn("Invalid worktree None", result["error"])
            self.assertEqual(result["estimated_usd"], 0.08)
            self.assertEqual(result["seconds"], 40)
            self.assertNotIn("reward", result)
            grade.assert_not_called()

    def test_check_counts_match_verifier_records(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            summary = {"passed": 1, "failed": 1, "tests": 2}
            tests = [{"status": "passed"}, {"status": "failed"}]
            data = {"results": {"summary": summary, "tests": tests}}
            path = directory / "grader-ctrf.json"
            path.write_text(json.dumps(data))
            checks = trial.verifier_checks(directory)
            self.assertEqual(checks, {"checks_passed": 1, "checks_total": 2})
            tests[1]["status"] = "skipped"
            path.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError, "did not complete"):
                trial.verifier_checks(directory)
            tests[1]["status"] = "failed"
            summary["passed"] = 2
            path.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError, "pass count"):
                trial.verifier_checks(directory)

    def test_reused_bus_names_wait_for_the_current_turn(self):
        with tempfile.TemporaryDirectory() as tmp:
            journal = Path(tmp) / "bus.jsonl"
            register = '{"type":"register","job":{"id":"orchestrator","prompt":"run"}}\n'
            finish = '{"type":"finished","id":"orchestrator","done":{"status":"ok"}}\n'
            journal.write_text(register + finish + register)
            self.assertEqual(agent.bus_status(journal), (True, []))
            journal.write_text(register + finish + register + finish)
            self.assertEqual(agent.bus_status(journal), (False, []))
            journal.write_text(register + finish.replace('"ok"', '"timed_out"') + register + finish)
            self.assertEqual(agent.bus_status(journal), (False, ["orchestrator timed_out"]))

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
                trial.transfer("fixture", "/trial/aeon/worktrees/task/../../", ["/app"], stream)

    def test_reports_include_requested_effort_for_legacy_rows_and_retries(self):
        run_data = {
            "config": {"effort": "medium"},
            "trials": [{"id": "first", "model": "sol"}, {"id": "second", "effort": "low"}],
            "prior_attempts": [{"id": "earlier", "model": "sol"}],
        }
        with tempfile.TemporaryDirectory() as tmp:
            render(run_data, Path(tmp))
            html = (Path(tmp) / "report.html").read_text()
        data = json.loads(html.split('id="report-data">', 1)[1].split("</script>", 1)[0])
        self.assertEqual([row["effort"] for row in data["trials"]], ["medium", "low"])
        self.assertEqual(data["prior_attempts"][0]["effort"], "medium")
        self.assertNotIn("effort", run_data["trials"][0])

    def test_error_is_retained_and_report_data_cannot_end_the_script(self):
        config = settings(options(), ["fixture"])
        row = run.matrix(config)[0]
        prompt = "</script><script>unexpected()</script>"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.object(trial, "agent", side_effect=RuntimeError(prompt)) as invoke:
                result = trial.trial(row, {}, {"prompt": prompt, "arm": row["arm"]}, None, root)
                invoke.assert_called_once()
            self.assertEqual(result["status"], "infra")
            self.assertIsNone(result["seconds"])
            saved = json.loads((root / row["id"] / "result.json").read_text())
            self.assertEqual(saved["model"], config["models"][row["engine"]])
            self.assertEqual(saved["effort"], config["effort"])
            self.assertIn(prompt, result["error"])
            render(
                {"trials": [result], "baseline": [], "config": {}, "versions": {}, "seconds": 1},
                root,
            )
            html = (root / "report.html").read_text()
            self.assertNotIn(prompt, html)
            blocks = re.findall(r'id="artifact-\d+">([^<]+)</script>', html)
            self.assertIn(prompt.encode(), [gzip.decompress(base64.b64decode(b)) for b in blocks])
