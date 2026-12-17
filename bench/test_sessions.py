"""Exercise the scoring boundary using disposable homes and a passing stub grader."""

import contextlib
import hashlib
import json
import shutil
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import trial
from agent import meter_stop
from journal import delegation_rule
from prompt_probe import tool_catalog
from usage import Meter

MODEL = "gpt-6.3-astra"
BASE = "Private synthetic vendor text"
MEMORY = "`/trial/.claude/projects/-app/memory/`"
CLAUDE_TAIL = f"Use {MEMORY}\nHandle a denied call\nAlways confirm first"
CLAUDE_BASE = f"{BASE}\n\n{CLAUDE_TAIL}"
APPEND = "Synthetic Tau + Aeon guidance π"
INITIAL = [{"name": "Read"}, {"name": "ToolSearch"}]
SEARCH = {"name": "WebSearch", "description": "private schema", "defer_loading": True}
CATALOG = [*INITIAL, SEARCH, {"name": "Write", "defer_loading": True}]
AVAILABLE = [tool["name"] for tool in CATALOG]
PIN = {"engine": "codex", "model": MODEL, "effort": "high"}


def append(path, *events):
    with path.open("a") as stream:
        for event in events:
            print(json.dumps(event), file=stream)


class SessionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.logs = self.root / "logs"
        self.logs.mkdir()
        self.sessions = self.root / ".codex/sessions"
        self.sessions.mkdir(parents=True)
        self.config = dict(PIN, arm="Aeon", prompt="task", prompt_mode="noprompt")

    def launch(self, name, resume=False):
        job = dict(self.config, id=name, resume=name if resume else None)
        if self.config["arm"] == "Tau":
            if name == "grandchild":
                job.update(parent="child", depth=2)
            elif name == "child":
                job.update(parent="root", depth=1)
            else:
                job.update(parent=None, depth=0, extra_system=delegation_rule(self.config))
        append(
            self.logs / "bus.jsonl",
            {"type": "register", "job": job},
            {"type": "finished", "id": name, "done": {"status": "ok", "session": name}},
        )
        phase = "resume" if resume else "fresh"
        cli = self.config["engine"].removesuffix("-code")
        path = self.logs / f"{cli}.{name}-{phase}.jsonl"
        path.with_suffix(".jsonl.launch").write_text(
            f"{self.config['prompt_mode']}\n{phase}\n{name}\n"
        )
        if cli == "claude":
            append(
                path,
                {
                    "type": "system",
                    "subtype": "init",
                    "model": MODEL,
                    "session_id": name,
                    "permissionMode": "bypassPermissions",
                    "tools": AVAILABLE,
                    "skills": [],
                    "slash_commands": [],
                },
            )
            if not resume:
                data = APPEND.encode()
                path.with_suffix(".jsonl.append").write_text(
                    f"{len(data)} {hashlib.sha256(data).hexdigest()}"
                )
            return
        append(
            path,
            {"type": "thread.started", "thread_id": name},
            {"type": "turn.started"},
            {"type": "turn.completed", "usage": {"input_tokens": 1, "output_tokens": 1}},
        )

    def codex(self, name, *, base="", effort="high", resume=False):
        self.launch(name, resume)
        path = self.sessions / f"rollout-{name}.jsonl"
        if not resume:
            append(
                path,
                {
                    "type": "session_meta",
                    "payload": {"id": name, "base_instructions": {"text": base}},
                },
            )
        turn = "resume" if resume else "initial"
        append(
            path,
            {"type": "event_msg", "payload": {"type": "task_started", "turn_id": turn}},
            {
                "type": "turn_context",
                "payload": {"model": self.config["model"], "effort": effort, "turn_id": turn},
            },
            {"type": "event_msg", "payload": {"type": "task_complete"}},
        )
        return path

    def claude(self, name, *, resume=False, base="", middle=(), reference="shape", effort="high"):
        self.config["engine"] = "claude-code"
        self.launch(name, resume)
        folder = self.root / ".claude/projects/project"
        folder.mkdir(parents=True, exist_ok=True)
        path = folder / f"{name}.jsonl"
        append(path, {"type": "user", "promptSource": "sdk", "sessionId": name})
        if not resume:
            shape = {
                "system": [
                    {"type": "text", "text": text} for text in ("identity", *middle, base + APPEND)
                ],
                "tools": INITIAL,
            }
            append(
                path,
                {
                    "type": "api-request-shape",
                    "shapeHash": "shape",
                    "sessionId": name,
                    "shape": shape,
                },
            )
        params = {"model": MODEL, "output_config": {"effort": effort}}
        append(
            path,
            {
                "type": "api-request",
                "querySource": "sdk",
                "sessionId": name,
                "shapeHash": reference,
                "params": params,
            },
        )
        return path

    def logs_copy(self, name, source, directory):
        usage = Meter([1] * 4).sample(self.root, final=True)
        work = "/app" if self.config["arm"] == "Tau" else "/trial/delivered"
        data = dict(status="finished", seconds=1, work=work, error="", **usage)
        (self.logs / "agent.json").write_text(json.dumps(data))
        shutil.copytree(self.logs, directory, dirs_exist_ok=True)

    def archive(self, name, source):
        folder = self.root / Path(source).relative_to("/trial")
        for path in folder.rglob("*.jsonl"):
            with path.open("rb") as stream:
                yield path.relative_to(folder), None, stream

    def score(self, expected, *, case="fixture"):
        arm = self.config["arm"]
        if self.config["prompt_mode"] == "noprompt":
            arm += "-noprompt"
        base = CLAUDE_BASE if self.config["engine"] == "claude-code" else BASE
        row = dict(
            self.config,
            id=case,
            error="",
            arm=arm,
            probe_available_sha256=hashlib.sha256(json.dumps(AVAILABLE).encode()).hexdigest(),
            probe_tool_catalog=tool_catalog(INITIAL, CATALOG, AVAILABLE),
            probe_tools_sha256=hashlib.sha256(json.dumps(INITIAL).encode()).hexdigest(),
            probe_identity_sha256=hashlib.sha256(b"identity").hexdigest(),
            probe_base_sha256=hashlib.sha256(base.encode()).hexdigest(),
        )
        with (
            patch.object(
                trial, "container", return_value=contextlib.nullcontext(("id", [], "image"))
            ),
            patch.object(trial.subprocess, "run", return_value=Mock(returncode=0)),
            patch.object(trial, "logs", side_effect=self.logs_copy),
            patch.object(trial, "archive", side_effect=self.archive),
            patch.object(trial, "transfer") as transfer,
            patch.object(trial, "grade", return_value=1) as grade,
            patch.object(
                trial, "verifier_checks", return_value={"checks_passed": 1, "checks_total": 1}
            ),
        ):
            result = trial.trial(
                row, {"environment": {}, "artifacts": []}, self.config, None, self.root
            )
        self.assertEqual(result["status"], expected, result["error"])
        self.assertEqual(grade.call_count, int(expected == "pass"))
        self.assertEqual(transfer.call_count, grade.call_count)
        self.assertEqual("reward" in result, expected == "pass")
        self.assertNotIn(BASE, json.dumps(result))
        self.assertNotIn(APPEND, json.dumps(result, ensure_ascii=False))
        if expected == "pass":
            self.assertEqual(result["prompt_audit"], "matched local session records")
        else:
            self.assertNotEqual(result["prompt_audit"], "matched local session records")
        self.assertEqual(result["seconds"], 1)
        return result

    def tau_sol(self, mode):
        self.config.update(arm="Tau", prompt_mode=mode, model="gpt-6.2-sol", effort="medium")
        base = BASE if mode == "default" else ""
        self.codex("root", base=base, effort="medium")
        self.codex("child", base=base, effort="medium")
        self.codex("child", resume=True, effort="medium")

    def change_registration(self, name, **changes):
        path = self.logs / "bus.jsonl"
        events = [json.loads(line) for line in path.read_text().splitlines()]
        job = next(e["job"] for e in events if e["type"] == "register" and e["job"]["id"] == name)
        job.update(changes)
        path.write_text("".join(json.dumps(event) + "\n" for event in events))

    def test_tau_default_grades_working_copy_after_checking_helper_resume(self):
        self.tau_sol("default")
        row = self.score("pass")
        self.assertEqual(row["work"], "/app")
        self.assertEqual(sum(item["turns"] for item in row["session_evidence"]), 3)

    def test_tau_bare_preserves_registered_guidance_and_ancestry(self):
        self.tau_sol("noprompt")
        row = self.score("pass")
        root, child, resume = row["agent_runs"]
        for key in ("prompt_sha256", "extra_system_sha256"):
            self.assertEqual(root[key], row["expected_tau_root"][key])
        self.assertEqual([child["parent"], resume["parent"]], [root["id"], root["id"]])
        self.assertEqual(row["launch_evidence"], {"transcripts": 3, "records": 3})

    def test_tau_wrong_task_keeps_evidence_without_grading(self):
        self.tau_sol("default")
        self.change_registration("root", prompt="task\n")
        row = self.score("infra")
        self.assertIn("root prompt", row["error"])
        self.assertNotEqual(
            row["agent_runs"][0]["prompt_sha256"], row["expected_tau_root"]["prompt_sha256"]
        )
        self.assertEqual(row["agent_status"], "finished")
        self.assertGreater(row["tokens"], 0)

    def test_tau_wrong_delegation_keeps_only_fingerprints(self):
        self.tau_sol("noprompt")
        self.change_registration("root", extra_system="private altered rule")
        row = self.score("infra")
        self.assertIn("extra_system", row["error"])
        self.assertNotIn("private altered rule", json.dumps(row))
        self.assertNotEqual(
            row["agent_runs"][0]["extra_system_sha256"],
            row["expected_tau_root"]["extra_system_sha256"],
        )

    def test_tau_unknown_parent(self):
        self.tau_sol("noprompt")
        self.change_registration("child", parent="absent")
        row = self.score("infra")
        self.assertIn("parent 'absent' for child", row["error"])
        self.assertEqual(row["agent_runs"][1]["parent"], "absent")

    def test_tau_wrong_child_depth(self):
        self.tau_sol("default")
        self.change_registration("child", depth=2)
        self.assertIn("depth mismatch for child", self.score("infra")["error"])

    def test_tau_orphan_wrong_mode_launch(self):
        self.tau_sol("noprompt")
        (self.logs / "codex.extra.jsonl.launch").write_text("default\nfresh\nextra\n")
        row = self.score("infra")
        self.assertIn("codex.extra.jsonl.launch", row["error"])
        self.assertEqual(row["launch_evidence"], {"transcripts": 3, "records": 4})

    def test_aeon_orphan_matching_mode_launch(self):
        self.codex("orchestrator")
        (self.logs / "codex.extra.jsonl.launch").write_text("noprompt\nfresh\nextra\n")
        self.assertIn("Orphan launch", self.score("infra")["error"])

    def test_tau_bare_rejects_restored_claude_child_base_before_grading(self):
        self.config["arm"] = "Tau"
        self.claude("root")
        self.claude("child", base=CLAUDE_BASE + "\n\n")
        self.assertIn("restored", self.score("infra")["error"])

    def test_tau_pair_rejects_child_only_journal(self):
        self.config["arm"] = "Tau"
        self.codex("child")
        self.assertIn("fresh Tau root", self.score("infra")["error"])

    def test_tau_pair_rejects_multiple_roots(self):
        self.config["arm"] = "Tau"
        self.codex("root")
        self.codex("second")
        self.assertIn("fresh Tau root", self.score("infra")["error"])

    def test_restored_child_base(self):
        self.codex("orchestrator")
        self.codex("item-1")
        self.codex("child", base=BASE)
        self.assertIn("restored", self.score("infra")["error"])

    def test_wrong_child_effort(self):
        self.codex("orchestrator")
        self.codex("item-1")
        self.codex("child", effort="low")
        self.assertIn("effort mismatch", self.score("infra")["error"])

    def test_valid_control(self):
        self.codex("orchestrator")
        self.codex("item-1")
        self.codex("child")
        self.score("pass")

    def test_codex_default_and_repeated_turns(self):
        self.config["prompt_mode"] = "default"
        self.codex("orchestrator", base=BASE)
        self.codex("orchestrator", resume=True)
        self.assertEqual(self.score("pass")["session_evidence"][0]["turns"], 2)

    def test_default_must_match_probe(self):
        self.config["prompt_mode"] = "default"
        self.codex("orchestrator", base="substitute")
        self.assertIn("probe", self.score("infra")["error"])

    def test_missing_rollout(self):
        self.codex("orchestrator")
        self.codex("child").unlink()
        self.assertIn("Missing measured", self.score("infra")["error"])

    def test_unmatched_rollout(self):
        path = self.codex("orchestrator")
        shutil.copyfile(path, self.sessions / "rollout-unmatched.jsonl")
        self.assertIn("duplicate", self.score("infra")["error"])

    def test_resume_missing_context(self):
        self.codex("orchestrator")
        self.launch("orchestrator", resume=True)
        self.assertIn("turn contexts", self.score("infra")["error"])

    def test_duplicate_context_cannot_cover_a_resume(self):
        path = self.codex("orchestrator")
        self.codex("orchestrator", resume=True)
        path.write_text(path.read_text().replace("resume", "initial"))
        self.assertIn("duplicate Codex turn ID", self.score("infra")["error"])

    def test_resume_wrong_model(self):
        path = self.codex("orchestrator")
        self.launch("orchestrator", resume=True)
        append(path, {"type": "turn_context", "payload": {"model": "other", "effort": "high"}})
        self.assertIn("model mismatch", self.score("infra")["error"])

    def test_mixed_session_metadata(self):
        path = self.codex("orchestrator")
        append(
            path,
            {
                "type": "session_meta",
                "payload": {"id": "orchestrator", "base_instructions": {"text": BASE}},
            },
        )
        self.assertIn("Duplicate", self.score("infra")["error"])

    def test_truncated_rollout(self):
        path = self.codex("orchestrator")
        with path.open("a") as stream:
            stream.write('{"type":')
        self.assertIn("Truncated", self.score("infra")["error"])

    def test_resume_mismatched_thread(self):
        self.codex("orchestrator")
        self.codex("child")
        self.codex("child", resume=True)
        path = self.logs / "codex.child-resume.jsonl"
        path.write_text(path.read_text().replace("child", "orchestrator"))
        self.assertIn("contradicts", self.score("infra")["error"])

    def test_claude_resume_reuses_prior_shape(self):
        self.claude("orchestrator")
        self.claude("child")
        self.claude("child", resume=True)
        evidence = self.score("pass")["session_evidence"]
        self.assertEqual(sum(item["requests"] for item in evidence), 3)

    def claude_notification_resume(self, *, effort="high"):
        self.config["arm"] = "Tau"
        self.claude("root")
        self.claude("child")
        self.claude("grandchild")
        for name in ("root", "child", "grandchild"):
            append(
                self.logs / f"claude.{name}-fresh.jsonl",
                {
                    "type": "result",
                    "session_id": name,
                    "num_turns": 1,
                    "usage": {"input_tokens": 1, "output_tokens": 0},
                    "total_cost_usd": 0,
                },
            )
        self.claude("grandchild", resume=True, effort=effort)
        path = self.logs / "claude.grandchild-resume.jsonl"
        init = json.loads(path.read_text())
        session = {"session_id": "grandchild"}
        events = [
            dict(session, type="system", subtype="task_notification", summary="synthetic notice"),
            dict(init, uuid="first-init", written_at="first-time"),
            dict(
                session,
                type="result",
                subtype="success",
                origin={"kind": "task-notification"},
                num_turns=0,
                is_error=False,
                duration_api_ms=0,
                usage={"input_tokens": 0, "output_tokens": 0},
                modelUsage={MODEL: {"inputTokens": 800, "outputTokens": 1}},
                model_usage_since_last_result={},
                total_cost_usd=0.08,
            ),
            dict(init, uuid="second-init", written_at="second-time"),
            dict(
                session,
                type="result",
                subtype="success",
                num_turns=1,
                usage={"input_tokens": 7, "output_tokens": 3},
                total_cost_usd=0.001,
            ),
        ]
        return path, events

    def test_claude_notification_resume_counts_one_launch_and_one_sdk_turn(self):
        path, events = self.claude_notification_resume()
        path.write_text("".join(json.dumps(event) + "\n" for event in events[:2]))
        meter = Meter([1] * 4)
        prior = meter.sample(self.root, final=True)
        append(path, *events[2:4])
        self.assertEqual(meter.sample(self.root, final=True), prior)
        work = events[-1]
        append(path, dict(work, parent_tool_use_id="synthetic-helper"), work)
        self.assertEqual(meter.sample(self.root, final=True)["tokens"], 13)
        row = self.score("pass")
        self.assertEqual(row["launch_evidence"], {"transcripts": 4, "records": 4})
        session = next(e for e in row["session_evidence"] if e["turns"] == 2)
        self.assertEqual(session["requests"], 2)
        self.assertEqual(row["tokens"], 13)
        self.assertEqual(row["cost"], 0.001)

    def test_claude_notification_resume_rejects_contradictory_transcripts(self):
        path, events = self.claude_notification_resume()
        notice, init, notification, replay, work = events
        cases = {
            "foreign-notice": (
                [dict(notice, session_id="synthetic-secret"), *events[1:]],
                "pre-init notification session mismatch at line 2",
            ),
            "foreign-result": (
                [notice, init, dict(notification, session_id="synthetic-secret"), replay, work],
                "notification result session mismatch at line 3",
            ),
            "real-usage": (
                [notice, init, dict(notification, usage={"input_tokens": 1}), replay, work],
                "Expected zero-turn Claude notification result at line 3",
            ),
            "changed-init": (
                [notice, init, notification, dict(replay, tools=["synthetic-secret"]), work],
                "init changed after notification result at line 4",
            ),
            "foreign-init": (
                [notice, init, notification, dict(replay, session_id="synthetic-secret"), work],
                "init changed after notification result at line 4",
            ),
            "bare-duplicate": ([init, replay, work], "Multiple Claude initializations"),
            "no-work": (events[:-1], "Missing Claude work result after notification replay"),
            "marked-work": (
                [*events[:-1], dict(work, origin=notification["origin"])],
                "Invalid Claude work result after notification replay",
            ),
            "wrong-descendant-model": (
                [
                    *events,
                    {
                        "type": "assistant",
                        "parent_tool_use_id": "synthetic-parent",
                        "message": {"model": "synthetic-secret"},
                    },
                ],
                "assistant response model mismatch",
            ),
        }
        for case, (replacement, reason) in cases.items():
            with self.subTest(case=case):
                path.write_text("".join(json.dumps(event) + "\n" for event in replacement))
                row = self.score("infra", case=case)
                self.assertIn(reason, row["error"])
                self.assertIn(hashlib.sha256(path.name.encode()).hexdigest(), row["error"])
                self.assertNotIn(path.name, row["error"])
                self.assertNotIn("synthetic-secret", json.dumps(row))
                self.assertNotIn("synthetic notice", json.dumps(row))

    def test_claude_notification_resume_rejects_ambiguous_work_results(self):
        path, events = self.claude_notification_resume()
        work = events[-1]
        no_session = dict(work)
        del no_session["session_id"]
        no_turns = dict(work)
        del no_turns["num_turns"]
        for case, duplicate in (
            ("duplicate-work", work),
            ("duplicate-without-session", no_session),
            ("duplicate-without-turns", no_turns),
            ("duplicate-notification", events[2]),
        ):
            with self.subTest(case=case):
                path.write_text("".join(json.dumps(event) + "\n" for event in events))
                meter = Meter([1] * 4)
                original = meter.sample(self.root, final=True)
                append(path, duplicate)
                self.assertEqual(meter.sample(self.root, final=True), original)
                row = self.score("infra", case=case)
                self.assertIn(
                    "Extra Claude primary result after notification replay at line 6", row["error"]
                )
                self.assertEqual(row["tokens"], 13)
                self.assertEqual(row["cost"], 0.001)

        for case, replacement, reason in (
            ("before-notice", [no_session, *events[:-1]], "primary result before init at line 1"),
            (
                "before-init",
                [events[0], no_session, *events[1:-1]],
                "primary result before init at line 2",
            ),
            ("missing-session", [*events[:-1], no_session], "work result session mismatch"),
            ("missing-turns", [*events[:-1], no_turns], "Invalid Claude work result"),
        ):
            with self.subTest(case=case):
                path.write_text("".join(json.dumps(event) + "\n" for event in replacement))
                row = self.score("infra", case=case)
                self.assertIn(reason, row["error"])
                self.assertIsNone(row["tokens"])
                self.assertEqual(row["observed_tokens"], 3)

    def test_claude_meter_keeps_streaming_usage_after_a_rejected_replay(self):
        path, events = self.claude_notification_resume()
        notice, init, notification, replay, work = events
        path.write_text("")
        append(path, notice, init, notification)
        meter = Meter([1] * 4)
        live = Mock(sample=lambda: meter.sample(self.root))
        self.assertIsNone(meter_stop(live, 0.50))

        def assistant(identifier):
            return {
                "type": "assistant",
                "session_id": work["session_id"],
                "message": {"id": identifier, "model": MODEL, "usage": {"input_tokens": 300001}},
            }

        append(path, dict(replay, cwd="/synthetic/changed"), assistant("first"))
        self.assertIsNone(meter_stop(live, 0.50))
        append(path, assistant("second"), assistant("second"))
        self.assertEqual(meter_stop(live, 0.50)[0], "spend")
        self.assertEqual(live.sample()["tokens"], 600005)

        # A later matching init cannot repair the rejected sequence or authorize its result.
        append(path, replay, work)
        final = meter.sample(self.root, final=True)
        self.assertEqual(final, Meter([1] * 4).sample(self.root, final=True))
        self.assertIsNone(final["tokens"])
        self.assertEqual(final["observed_tokens"], 600005)
        self.assertEqual(final["estimated_usd"], 0.600005)
        row = self.score("infra")
        self.assertIn("Claude init changed after notification result at line 4", row["error"])
        self.assertEqual(row["observed_tokens"], 600005)

    def test_claude_meter_waits_for_stream_output_before_checking_launch_record(self):
        path, events = self.claude_notification_resume()
        launch = path.with_suffix(".jsonl.launch")
        record = launch.read_bytes()
        launch.unlink()
        path.write_text("")
        meter = Meter([1] * 4)
        prior = meter.sample(self.root, final=True)
        self.assertEqual(prior["observed_tokens"], 3)

        launch.write_bytes(record)
        sessionless = dict(events[-1])
        del sessionless["session_id"]
        append(path, sessionless, *events[:-1])
        self.assertEqual(meter.sample(self.root)["tokens"], 3)
        self.assertEqual(meter.sample(self.root, final=True), prior)
        self.assertEqual(Meter([1] * 4).sample(self.root, final=True), prior)
        row = self.score("infra")
        self.assertIn("Claude primary result before init at line 1", row["error"])
        self.assertEqual(row["observed_tokens"], 3)

    def test_claude_notification_resume_does_not_consume_a_result_with_invalid_usage(self):
        path, events = self.claude_notification_resume()
        invalid = dict(events[-1], usage={"input_tokens": -1, "output_tokens": 3})
        path.write_text("".join(json.dumps(event) + "\n" for event in [*events[:-1], invalid]))
        meter = Meter([1] * 4)
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "Invalid CLI token counts"):
                meter.sample(self.root, final=True)

    def test_claude_notification_resume_keeps_descendant_effort_check(self):
        path, events = self.claude_notification_resume(effort="low")
        path.write_text("".join(json.dumps(event) + "\n" for event in events))
        self.assertIn("request effort mismatch", self.score("infra")["error"])

    def test_claude_notification_resume_still_needs_a_journal_request(self):
        path, events = self.claude_notification_resume()
        path.write_text("".join(json.dumps(event) + "\n" for event in events))
        journal = self.root / ".claude/projects/project/grandchild.jsonl"
        journal.write_bytes(b"".join(journal.read_bytes().splitlines(keepends=True)[:-1]))
        self.assertIn("Missing or extra Claude SDK turn evidence", self.score("infra")["error"])

    def test_claude_notification_resume_cannot_cover_an_extra_launch(self):
        path, events = self.claude_notification_resume()
        path.write_text("".join(json.dumps(event) + "\n" for event in events))
        extra = self.logs / "claude.extra.jsonl"
        shutil.copyfile(path, extra)
        shutil.copyfile(path.with_suffix(".jsonl.launch"), extra.with_suffix(".jsonl.launch"))
        self.assertIn("Unverified prompt launches", self.score("infra")["error"])

    def claude_default_child(self, base):
        self.config["prompt_mode"] = "default"
        self.claude("orchestrator", base=CLAUDE_BASE + "\n\n")
        self.claude("child", base=base + "\n\n")
        return self.claude("child", resume=True)

    def test_claude_default_project_directory_variation(self):
        path = self.claude_default_child(CLAUDE_BASE.replace("-app", "-trial-aeon-not-git"))
        append(path, {"type": "assistant", "message": {"model": MODEL}})
        self.score("pass")

    def test_claude_default_split_base_on_resume(self):
        self.config["prompt_mode"] = "default"
        self.claude("orchestrator", middle=(BASE,), base=CLAUDE_TAIL + "\n\n")
        self.claude("orchestrator", resume=True)
        (session,) = self.score("pass")["session_evidence"]
        self.assertEqual(session["requests"], 2)
        self.assertNotIn("rejected_shape", session)
        self.assertEqual(session["shape"]["middle_bytes"], len(BASE.encode()))
        self.assertEqual(
            session["shape"]["base_sha256"], hashlib.sha256(CLAUDE_BASE.encode()).hexdigest()
        )

    def test_claude_default_split_cannot_change_on_resume(self):
        self.config["prompt_mode"] = "default"
        path = self.claude("orchestrator", middle=(BASE,), base=CLAUDE_TAIL + "\n\n")
        shape = json.loads(path.read_text().splitlines()[1])
        system = shape["shape"]["system"]
        system.pop(1)
        system[-1]["text"] = CLAUDE_BASE + "\n\n" + APPEND
        append(path, dict(shape, shapeHash="changed"))
        self.claude("orchestrator", resume=True, reference="changed")
        self.assertIn("Mixed Claude request shapes", self.score("infra")["error"])

    def test_claude_default_split_rewrite(self):
        self.config["prompt_mode"] = "default"
        self.claude("orchestrator", middle=(BASE.upper(),), base=CLAUDE_TAIL + "\n\n")
        self.assertIn("Default probe", self.score("infra")["error"])

    def test_claude_rejected_split_keeps_canonical_base_and_concurrent_tool_drift(self):
        self.config["prompt_mode"] = "default"
        middle = BASE + " π"
        tail = CLAUDE_TAIL.replace("-app", "-private-project")
        path = self.claude("orchestrator", middle=(middle,), base=tail + "\n\n")
        path.write_text(path.read_text().replace("Read", "private-tool"))
        row = self.score("infra")
        self.assertIn("Default probe", row["error"])
        self.assertNotIn("private-", json.dumps(row))
        (session,) = row["session_evidence"]
        self.assertNotIn("shape", session)
        rejected = session["rejected_shape"]
        canonical = (middle + "\n\n" + CLAUDE_TAIL).encode()
        self.assertEqual(rejected["canonical_bytes"], len(canonical))
        self.assertEqual(rejected["canonical_sha256"], hashlib.sha256(canonical).hexdigest())
        self.assertEqual(rejected["middle_bytes"], len(middle.encode()))
        self.assertEqual(rejected["middle_sha256"], hashlib.sha256(middle.encode()).hexdigest())
        tools = json.dumps([{"name": "private-tool"}, {"name": "ToolSearch"}]).encode()
        self.assertEqual(rejected["tools_sha256"], hashlib.sha256(tools).hexdigest())

    def test_claude_default_split_extra_block(self):
        self.config["prompt_mode"] = "default"
        self.claude("orchestrator", middle=(BASE, "extra"), base=CLAUDE_TAIL + "\n\n")
        self.assertIn("Unexpected Claude system blocks", self.score("infra")["error"])

    def test_claude_bare_rejects_middle_block(self):
        self.claude("orchestrator", middle=(BASE,))
        self.assertIn("Unexpected Claude system blocks", self.score("infra")["error"])

    def test_claude_bare_rejects_prefix_with_separator(self):
        prefix = "x" * 423
        self.claude("orchestrator", base=prefix + "\n\n")
        row = self.score("infra")
        self.assertIn("restored", row["error"])
        self.assertNotIn(prefix, json.dumps(row))
        rejected = row["session_evidence"][0]["rejected_shape"]
        self.assertEqual(rejected["prefix_bytes"], 425)
        self.assertEqual(
            rejected["prefix_sha256"], hashlib.sha256(b"x" * 423 + b"\n\n").hexdigest()
        )
        self.assertEqual(rejected["base_bytes"], 423)
        self.assertEqual(rejected["base_sha256"], hashlib.sha256(prefix.encode()).hexdigest())
        self.assertEqual(rejected["tools_sha256"], row["probe_tools_sha256"])

    def test_claude_default_marker_lines_only(self):
        self.claude_default_child("\n".join(CLAUDE_BASE.splitlines()[-2:]))
        self.assertIn("memory path", self.score("infra")["error"])

    def test_claude_default_marker_words_only(self):
        self.claude_default_child("denied call confirm first")
        self.assertIn("memory path", self.score("infra")["error"])

    def test_claude_default_extra_text(self):
        self.claude_default_child(CLAUDE_BASE + "\nextra")
        self.assertIn("Default probe", self.score("infra")["error"])

    def test_claude_default_same_length_rewrite(self):
        self.claude_default_child(CLAUDE_BASE.replace("Use", "See"))
        self.assertIn("Default probe", self.score("infra")["error"])

    def test_claude_default_no_nested_memory_path(self):
        self.claude_default_child(CLAUDE_BASE.replace("-app", "-app/extra"))
        self.assertIn("memory path", self.score("infra")["error"])

    def test_claude_default_duplicate_memory_path(self):
        self.claude_default_child(CLAUDE_BASE + MEMORY)
        self.assertIn("memory path", self.score("infra")["error"])

    def test_claude_wrong_response_in_resume_journal(self):
        path = self.claude_default_child(CLAUDE_BASE)
        append(
            path, {"type": "assistant", "message": {"model": "fixture-unexpected-response-model"}}
        )
        self.assertIn("response model mismatch", self.score("infra")["error"])

    def test_claude_wrong_response_in_resume_transcript(self):
        self.claude("orchestrator")
        self.claude("child")
        self.claude("child", resume=True)
        path = self.logs / "claude.child-resume.jsonl"
        append(path, {"type": "assistant", "message": {"model": MODEL + "-other"}})
        self.assertIn("response model mismatch", self.score("infra")["error"])

    def test_claude_synthetic_error_is_not_a_response_model(self):
        journal = self.claude_default_child(CLAUDE_BASE)
        transcript = self.logs / "claude.child-resume.jsonl"
        error = {"type": "assistant", "message": {"model": "<synthetic>"}}
        append(journal, dict(error, isApiErrorMessage=True))
        append(transcript, dict(error, is_api_error_message=True))
        self.score("pass")

    def test_claude_restored_child_base(self):
        self.claude("orchestrator")
        self.claude("child", base=BASE)
        self.assertIn("restored", self.score("infra")["error"])

    def test_claude_missing_resume_reference(self):
        self.claude("orchestrator")
        self.claude("orchestrator", resume=True, reference="missing")
        self.assertIn("resolved shape", self.score("infra")["error"])

    def test_claude_wrong_resume_effort(self):
        self.claude("orchestrator")
        self.claude("orchestrator", resume=True, effort="low")
        self.assertIn("effort mismatch", self.score("infra")["error"])

    def test_claude_missing_resume_request(self):
        self.claude("orchestrator")
        self.launch("orchestrator", resume=True)
        self.assertIn("turn evidence", self.score("infra")["error"])

    def discovery(self, *, tools=None, failed=False, source="reply", reference="expanded"):
        path = self.claude("orchestrator")
        _, shape, request = map(json.loads, path.read_text().splitlines())
        session = {"sessionId": "orchestrator"}
        call = {"type": "tool_use", "name": "ToolSearch", "id": "call", "input": {"query": "web"}}
        result = {
            "type": "tool_result",
            "tool_use_id": "call",
            "is_error": failed,
            "content": [{"type": "tool_reference", "tool_name": "WebSearch"}],
        }
        shape["shape"]["tools"] = tools if tools is not None else [*INITIAL, SEARCH]
        append(
            path,
            dict(
                session, type="assistant", uuid="reply", message={"model": MODEL, "content": [call]}
            ),
            dict(
                session,
                type="user",
                sourceToolAssistantUUID=source,
                message={"content": [result]},
                toolUseResult={"matches": ["WebSearch"], "query": "web"},
            ),
            dict(shape, shapeHash="expanded"),
            dict(request, shapeHash="expanded"),
        )
        self.claude("orchestrator", resume=True, reference=reference)
        return path

    def test_discovery_survives_resume_without_disclosing_schema(self):
        self.discovery()
        row = self.score("pass")
        (session,) = row["session_evidence"]
        self.assertEqual(session["requests"], 3)
        self.assertEqual(session["shape"]["discovered"], 1)
        self.assertNotIn("private schema", json.dumps(row))
        self.assertNotIn("WebSearch", json.dumps(row))

    def test_discovery_cannot_authorize_unreturned_catalog_entry(self):
        self.discovery(tools=CATALOG)
        self.assertIn("tools differ", self.score("infra")["error"])

    def test_discovery_cannot_authorize_changed_schema(self):
        self.discovery(tools=[*INITIAL, dict(SEARCH, description="different")])
        self.assertIn("tools differ", self.score("infra")["error"])

    def test_discovery_cannot_reorder_schemas(self):
        self.discovery(tools=[SEARCH, *INITIAL])
        self.assertIn("tools differ", self.score("infra")["error"])

    def test_failed_search_cannot_authorize_addition(self):
        self.discovery(failed=True)
        self.assertIn("tools differ", self.score("infra")["error"])

    def test_search_result_must_match_assistant(self):
        self.discovery(source="another")
        self.assertIn("Unlinked", self.score("infra")["error"])

    def test_discovery_requires_consistent_result_references(self):
        path = self.discovery()
        path.write_text(
            path.read_text().replace('"tool_name": "WebSearch"', '"tool_name": "Write"')
        )
        self.assertIn("Contradictory", self.score("infra")["error"])

    def test_resume_cannot_reuse_pre_discovery_shape(self):
        self.discovery(reference="shape")
        self.assertIn("Stale", self.score("infra")["error"])

    def test_discovery_is_session_local(self):
        self.discovery()
        path = self.claude("child")
        path.write_text(
            path.read_text().replace(json.dumps(INITIAL), json.dumps([*INITIAL, SEARCH]))
        )
        self.assertIn("tools differ", self.score("infra")["error"])

    def test_claude_resume_rejects_skills_with_unchanged_tools(self):
        self.claude("orchestrator")
        self.claude("orchestrator", resume=True)
        path = self.logs / "claude.orchestrator-resume.jsonl"
        init = json.loads(path.read_text())
        init["slash_commands"] = ["private-skill"]
        path.write_text(json.dumps(init) + "\n")
        result = self.score("infra")
        self.assertIn("slash commands", result["error"])
        self.assertNotIn("private-skill", json.dumps(result))

    def test_claude_resume_loses_deferred_tool(self):
        self.claude("orchestrator")
        self.claude("orchestrator", resume=True)
        path = self.logs / "claude.orchestrator-resume.jsonl"
        path.write_text(path.read_text().replace("WebSearch", "private-tool"))
        result = self.score("infra")
        self.assertIn("available tools", result["error"])
        self.assertNotIn("private-tool", json.dumps(result))

    def test_claude_tool_drift(self):
        path = self.claude("orchestrator")
        shape = json.loads(path.read_text().splitlines()[1])
        shape["shape"]["tools"] = [{"name": "Write"}]
        append(path, dict(shape, shapeHash="changed"))
        self.claude("orchestrator", resume=True, reference="changed")
        row = self.score("infra")
        self.assertIn("tools differ", row["error"])
        (session,) = row["session_evidence"]
        self.assertEqual(session["shape"]["tools_sha256"], row["probe_tools_sha256"])
        tools = json.dumps(shape["shape"]["tools"]).encode()
        self.assertEqual(
            session["rejected_shape"]["tools_sha256"], hashlib.sha256(tools).hexdigest()
        )

    def test_claude_incorrect_append(self):
        path = self.claude("orchestrator")
        path.write_text(path.read_text().replace("Synthetic Tau", "Changed Tau"))
        row = self.score("infra")
        self.assertIn("append mismatch", row["error"])
        self.assertNotIn("rejected_shape", row["session_evidence"][0])

    def test_claude_contradictory_later_request(self):
        path = self.claude("orchestrator")
        event = json.loads(path.read_text().splitlines()[-1])
        event["params"]["model"] = "unexpected"
        append(path, event)
        self.assertIn("model mismatch", self.score("infra")["error"])
