"""Offline checks for the opt-in pair. No CLIs or credentials required."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import run
from bundle import HERE, executable
from journal import audit_launches, audit_settings
from test_bench import options


@unittest.skipUnless(os.getenv("TEST_PROMPT_PROBE") == "1", "Requires Bubblewrap and native CLIs")
class ProbeTests(unittest.TestCase):
    def test_claude_probe_matches_subscription_tools(self):
        with tempfile.TemporaryDirectory() as tmp:
            tools = Path(tmp)
            wrapper = tools / "claude"
            shutil.copy2(HERE / "record.sh", wrapper)
            (tools / "claude.bin").symlink_to(executable("claude"))
            pin = ["claude-code", "gpt-6.3-astra", "high"]
            staged = run.probe(tools, *pin, tools)

            control = tools / "subscription"
            control.mkdir()
            wrapper.write_text(
                "#!/bin/bash\nset -e\nunset ANTHROPIC_API_KEY\n"
                "echo synthetic > /trial/.claude/bench-token\n" + wrapper.read_text()
            )
            subscription = run.probe(tools, *pin, control)
            self.assertEqual(staged["removed_sha256"], subscription["removed_sha256"])
            self.assertEqual(staged["tools_sha256"], subscription["tools_sha256"])

    def test_real_cli_first_request_and_noop_rejection(self):
        for engine in ("claude-code", "codex"):
            with self.subTest(engine=engine), tempfile.TemporaryDirectory() as tmp:
                tools = Path(tmp)
                cli = engine.removesuffix("-code")
                wrapper = tools / cli
                shutil.copy2(HERE / "record.sh", wrapper)
                (tools / (cli + ".bin")).symlink_to(executable(cli))
                pin = [engine, "gpt-6.3-astra", "high"]
                result = run.probe(tools, *pin, tools)
                self.assertGreater(result["removed_chars"], 0)
                self.assertEqual(result["git_context_chars_removed"] > 0, cli == "claude")

                control = tools / "control"
                control.mkdir()
                wrapper.write_text('#!/bin/bash\nexec "$0.bin" "$@"\n')
                with self.assertRaisesRegex(ValueError, "Unverified prompt pair"):
                    run.probe(tools, *pin, control)
                self.assertIn("fallback", (control / "prompt-probe.log").read_text())


class PairTests(unittest.TestCase):
    def test_paired_schedule_changes_only_mode_and_alternates_order(self):
        for engine in ("claude-code", "codex"):
            args = options("--engine", engine, "--prompt-pair", "--jobs", "1")
            selected = {"fixture": ({}, "unchanged")}
            config = run.settings(args, selected)
            rows = run.matrix(config)
            self.assertEqual(run.previous(args, config), [])
            self.assertEqual(
                [r["prompt_mode"] for r in rows], ["default", "noprompt", "noprompt", "default"]
            )
            with (
                tempfile.TemporaryDirectory() as tmp,
                patch.object(run, "trial", side_effect=lambda row, *_: row) as launch,
                patch.object(run, "output", return_value="runner"),
                patch.object(run, "provider_proxy"),
                patch.object(
                    run,
                    "probe",
                    return_value={
                        "removed_sha256": "base",
                        "identity_sha256": "identity",
                        "tools_sha256": "tools",
                    },
                ) as probe,
                patch("builtins.print"),
            ):
                args.out = Path(tmp)
                series = {"config": config, "trials": rows}
                run.run_series(args, series, None, selected)
                probe.assert_called_once_with(
                    None, engine, config["models"][engine], "low", args.out
                )
                self.assertIn("prompt_probe", json.loads((args.out / "plan.json").read_text()))
            self.assertEqual(launch.call_count, 4)
            baseline = launch.call_args_list[0].args[2]
            for row, call in zip(rows, launch.call_args_list, strict=True):
                self.assertEqual(call.args[0]["probe_base_sha256"], "base")
                params = call.args[2]
                self.assertEqual(params["prompt_mode"], row["prompt_mode"])
                self.assertEqual(params["arm"], "Aeon")
                self.assertEqual(params["engine"], engine)
                self.assertEqual(params, dict(baseline, prompt_mode=row["prompt_mode"]))

    def test_inconclusive_probe_preserves_plan_without_starting_trials(self):
        args = options("--prompt-pair")
        selected = {"fixture": ({}, "task")}
        config = run.settings(args, selected)
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(run, "probe", side_effect=ValueError("fallback")),
            patch.object(run, "provider_proxy") as proxy,
        ):
            args.out = Path(tmp)
            series = {"config": config, "trials": run.matrix(config)}
            with self.assertRaisesRegex(ValueError, "fallback"):
                run.run_series(args, series, None, selected)
            proxy.assert_not_called()
            self.assertEqual(json.loads((args.out / "plan.json").read_text()), series)

    def test_release_series_cannot_mix_in_prompt_pairs(self):
        with patch("sys.stderr"):
            for flags in (("--baseline", "fixture"), ("--reference",)):
                with self.assertRaises(SystemExit) as error:
                    options("--prompt-pair", *flags)
                self.assertEqual(error.exception.code, 2)


class LaunchTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        wrapper = (
            (HERE / "record.sh").read_text().replace("/trial/.claude/bench-token", "/dev/null")
        )
        for cli in ("codex", "claude"):
            path = self.root / cli
            path.write_text(wrapper)
            path.chmod(0o755)
            fake = self.root / (cli + ".bin")
            fake.write_text("#!/bin/bash\nprintf '%s\\0' \"$@\"\ncat\n")
            fake.chmod(0o755)

    def launch(self, engine, job_id, mode, args):
        env = {
            "PATH": os.defpath,
            "TRIAL_LOG": str(self.root),
            "TAU_RUN": job_id,
            "TRIAL_ENGINE": engine,
            "TRIAL_MODEL": "gpt-6.3-astra",
            "TRIAL_EFFORT": "high",
        }
        if mode:
            env["TRIAL_PROMPT_MODE"] = mode
        cli = self.root / engine.removesuffix("-code")
        result = subprocess.run(
            [cli, *args],
            env=env,
            text=True,
            input="task\n",
            capture_output=True,
            timeout=5,
            check=True,
        )
        return result.stdout.split("\0")

    def test_fresh_and_resumed_launches_preserve_every_argument_and_stdin(self):
        for job_id in ("orchestrator", "item-1", "child"):
            for resume in (False, True):
                codex = ["exec", *(["resume"] if resume else [])]
                flags = [
                    "--json",
                    "-m",
                    "gpt-6.3-astra",
                    "-c",
                    'model_reasoning_effort="high"',
                    "-c",
                    "features.multi_agent=false",
                    *(["id"] if resume else []),
                    "-",
                ]
                claude = [
                    "-p",
                    "--disallowedTools",
                    "Task,Agent",
                    "--model=gpt-6.3-astra",
                    "--effort=high",
                    *(["--resume=id"] if resume else []),
                ]
                if not resume or job_id != "child":
                    claude.append("--append-system-prompt=Tau\n\nAeon")
                for engine, args, expected in (
                    ("codex", codex + flags, codex + ["-c", 'instructions=""'] + flags),
                    ("claude-code", claude, claude + ["--system-prompt="]),
                ):
                    for mode in (None, "default", "noprompt"):
                        actual = self.launch(engine, job_id, mode, args)
                        want = expected if mode == "noprompt" else args
                        self.assertEqual(actual, [*want, "task\n"])
        self.assertEqual(len(list(self.root.glob("*.launch"))), 24)

    def test_missing_duplicate_wrong_arm_or_wrong_phase_fails_audit(self):
        pin = {"engine": "codex", "model": "gpt-6.3-astra", "effort": "high"}
        events = [
            {"type": "register", "job": dict(pin, id="orchestrator", prompt="turn", resume=value)}
            for value in (None, "session")
        ]
        (self.root / "bus.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))
        row = dict(pin, arm="Aeon-noprompt", prompt_mode="noprompt", prompt_audit="unverified")
        audit_settings(row, self.root)
        fresh = "noprompt\nfresh\norchestrator\n"
        resume = "noprompt\nresume\norchestrator\n"
        (self.root / "codex.first.jsonl").touch()
        (self.root / "codex.second.jsonl").touch()
        (self.root / "codex.first.jsonl.launch").write_text(fresh)
        second = self.root / "codex.second.jsonl.launch"
        for value in (None, fresh, resume.replace("noprompt", "default")):
            if value:
                second.write_text(value)
            with self.assertRaises(ValueError):
                audit_launches(row, self.root)
            self.assertEqual(row["prompt_audit"], "unverified")
        second.write_text(resume)
        self.assertEqual(len(audit_launches(row, self.root)), 2)
        self.assertEqual(row["prompt_audit"], "unverified")
        (self.root / "codex.third.jsonl").touch()
        (self.root / "codex.third.jsonl.launch").write_text(resume)
        with self.assertRaises(ValueError):
            audit_launches(dict(row, prompt_audit="unverified"), self.root)
