"""Offline checks for the opt-in pair. Only the opt-in probes use native CLIs."""

import hashlib
import json
import os
import subprocess
import tempfile
import unittest
from itertools import product
from pathlib import Path
from unittest.mock import patch

import run
from bundle import HERE, executable
from journal import audit_launches, audit_settings
from prompt_probe import stage_catalog
from test_bench import options


class CatalogTests(unittest.TestCase):
    def test_stages_only_one_model_without_cache_metadata(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(Path, "home", return_value=Path(tmp)),
        ):
            root = Path(tmp)
            (root / ".codex").mkdir()
            cache = root / ".codex/models_cache.json"
            model = {
                "slug": "selected",
                "model_messages": {"instructions_template": "base"},
            }
            models = [
                dict(model, available_access_programs="private"),
                {"slug": "other"},
            ]
            cache.write_text(json.dumps({"identity": "private", "models": models}))
            fingerprint, base = stage_catalog(root, "selected")
            data = (root / "catalog.json").read_bytes()
            self.assertEqual(json.loads(data), {"models": [model]})
            self.assertEqual(fingerprint, hashlib.sha256(data).hexdigest())
            self.assertEqual(base, hashlib.sha256(b"base").hexdigest())
            self.assertEqual(json.loads(cache.read_bytes())["models"], models)

    def test_rejects_missing_duplicate_and_incomplete_models(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(Path, "home", return_value=Path(tmp)),
        ):
            root = Path(tmp)
            (root / ".codex").mkdir()
            model = {
                "slug": "selected",
                "model_messages": {"instructions_template": "base"},
            }
            for models in ([], [model, model], [{"slug": "selected"}], [None]):
                (root / ".codex/models_cache.json").write_text(json.dumps({"models": models}))
                with self.assertRaises(ValueError):
                    stage_catalog(root, "selected")
                self.assertFalse((root / "catalog.json").exists())


@unittest.skipUnless(os.getenv("TEST_PROMPT_PROBE") == "1", "Requires Bubblewrap and native CLIs")
class ProbeTests(unittest.TestCase):
    def probe(self, engine, wrapper):
        with tempfile.TemporaryDirectory() as tmp:
            tools = Path(tmp)
            cli = engine.removesuffix("-code")
            binary = executable(cli)
            (tools / cli).write_text(wrapper)
            (tools / cli).chmod(0o755)
            (tools / (cli + ".bin")).symlink_to(binary)
            if cli == "codex":
                for name in ("codex-code-mode-host", "codex-exec-server"):
                    if (binary.parent / name).is_file():
                        (tools / name).symlink_to(binary.parent / name)
            return run.probe(tools, engine, run.DEFAULT_MODELS[engine], "low", tools)

    def test_real_pins_fresh_resume_and_noop_rejection(self):
        for engine in run.DEFAULT_MODELS:
            with self.subTest(engine=engine):
                wrapper = (HERE / "record.sh").read_text()
                result = self.probe(engine, wrapper)
                self.assertGreater(result["removed_chars"], 0)
                self.assertEqual(result["turns_per_mode"], 3 if engine == "claude-code" else 2)
                self.assertGreater(result["tool_count"], 0)
                if engine == "claude-code":
                    self.assertGreater(result["git_context_chars_removed"], 0)
                    self.assertEqual(result["available_count"], 20)
                    self.assertEqual(result["tool_count"], 9)
                    self.assertEqual(len(result["tool_catalog"]), 21)
                    deferred = [entry["requires"] for entry in result["tool_catalog"]]
                    self.assertIn(hashlib.sha256(b"WebFetch").hexdigest(), deferred)
                    self.assertNotIn("WebSearch", json.dumps(result))
                    self.assertGreater(result["tools_bytes"], 0)
                else:
                    self.assertEqual(len(result["catalog_sha256"]), 64)
                noop = wrapper.replace('set -- "$@" --system-prompt=', ":").replace(
                    """settings+=(-c 'instructions=""')""", ":"
                )
                with self.assertRaisesRegex(ValueError, "Unverified prompt pair"):
                    self.probe(engine, noop)

    def test_claude_rejects_eager_tools_even_when_both_variants_agree(self):
        wrapper = (HERE / "record.sh").read_text()
        eager = wrapper.replace(
            "set -eo pipefail", "set -eo pipefail\nexport ENABLE_TOOL_SEARCH=false"
        )
        with self.assertRaisesRegex(ValueError, "Unverified prompt pair"):
            self.probe("claude-code", eager)

    def test_claude_rejects_workflow_even_when_both_variants_agree(self):
        wrapper = (HERE / "record.sh").read_text()
        with self.assertRaisesRegex(ValueError, "Unverified prompt pair"):
            self.probe("claude-code", wrapper.replace("Task,Agent,Workflow", "Task,Agent"))

    def test_claude_rejects_skills_even_when_the_skill_tool_is_hidden(self):
        wrapper = (HERE / "record.sh").read_text()
        for replacement in ("", ",Skill"):
            changed = wrapper.replace(" --disable-slash-commands", replacement)
            with (
                self.subTest(replacement=replacement),
                self.assertRaisesRegex(ValueError, "Unverified prompt pair"),
            ):
                self.probe("claude-code", changed)

    def test_codex_catalog_drift_even_when_both_variants_use_it(self):
        wrapper = (HERE / "record.sh").read_text()
        drift = """python3 - <<'PYTHON'
import json
from pathlib import Path
catalog = json.loads(Path("/tools/catalog.json").read_bytes())
catalog["models"][0]["model_messages"]["instructions_template"] += " drift"
Path("/tmp/changed.json").write_text(json.dumps(catalog))
PYTHON
"""
        wrapper = wrapper.replace("/tools/catalog.json", "/tmp/changed.json")
        wrapper = wrapper.replace('record_settings "$@"', drift + 'record_settings "$@"')
        with self.assertRaisesRegex(ValueError, "staged model instructions"):
            self.probe("codex", wrapper)


class PairTests(unittest.TestCase):
    def test_paired_schedule_changes_only_mode_and_alternates_order(self):
        for engine, arm in product(("claude-code", "codex"), ("Aeon", "Tau")):
            flags = ["--engine", engine, "--jobs", "1", "--prompt-pair"]
            if arm == "Tau":
                flags.append("tau")
            if engine == "codex":
                flags += ["--codex-model", "gpt-6.2-sol", "--effort", "medium"]
                flags += ["--codex-rates", "0.1", "0.5", "0.01", "0.2"]
            args = options(*flags)
            selected = {"fixture": ({}, "unchanged")}
            config = run.settings(args, selected)
            self.assertEqual(config["pair_arm"], arm)
            rows = run.matrix(config)
            self.assertEqual(
                [r["arm"] for r in rows], [arm, arm + "-noprompt", arm + "-noprompt", arm]
            )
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
                        "available_sha256": "inventory",
                        "tool_catalog": ["schema"],
                    },
                ) as probe,
                patch("builtins.print"),
            ):
                args.out = Path(tmp)
                series = {"config": config, "trials": rows}
                run.run_series(args, series, None, selected)
                probe.assert_called_once_with(
                    None, engine, config["models"][engine], args.effort, args.out
                )
                self.assertIn("prompt_probe", json.loads((args.out / "plan.json").read_text()))
            self.assertEqual(launch.call_count, 4)
            baseline = launch.call_args_list[0].args[2]
            for row, call in zip(rows, launch.call_args_list, strict=True):
                self.assertEqual(call.args[0]["probe_base_sha256"], "base")
                if engine == "claude-code":
                    self.assertEqual(call.args[0]["probe_available_sha256"], "inventory")
                    self.assertEqual(call.args[0]["probe_tool_catalog"], ["schema"])
                params = call.args[2]
                self.assertEqual(params["prompt_mode"], row["prompt_mode"])
                self.assertEqual(params["arm"], arm)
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
            for wrapper in ([], ["tau"]):
                for flags in (("--baseline", "fixture"), ("--reference",)):
                    with self.assertRaises(SystemExit) as error:
                        options("--prompt-pair", *wrapper, *flags)
                    self.assertEqual(error.exception.code, 2)


CLAUDE_LIMITS = ["--disallowedTools=Task,Agent,Workflow", "--disable-slash-commands"]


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
            fake.write_text("""#!/bin/bash
printf '%s\\0' "${CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC:-off}" "${ENABLE_TOOL_SEARCH-unset}" "$@"
cat
""")
            fake.chmod(0o755)

    def launch(self, engine, job_id, mode, args):
        env = {
            "PATH": os.defpath,
            "TRIAL_LOG": str(self.root),
            "TAU_RUN": job_id,
            "TRIAL_ENGINE": engine,
            "TRIAL_MODEL": "claude-haiku-5-5" if engine == "claude-code" else "gpt-6.3-astra",
            "TRIAL_EFFORT": "low" if engine == "claude-code" else "high",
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
        feature, search, *output = result.stdout.split("\0")
        paired_claude = mode and engine == "claude-code"
        self.assertEqual(feature, "1" if paired_claude else "off")
        self.assertEqual(search, "unset")
        return output

    def test_fresh_and_resumed_launches_preserve_every_argument_and_stdin(self):
        disable_agents = ["-c", "agents.enabled=false", "-c", "features.multi_agent_v2=false"]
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
                    "--model=claude-haiku-5-5",
                    "--effort=low",
                    *(["--resume=id"] if resume else []),
                ]
                if not resume or job_id != "child":
                    claude.append("--append-system-prompt=Tau\n\nAeon")
                for mode in (None, "default", "noprompt"):
                    settings = ["-c", 'model_catalog_json="/tools/catalog.json"'] if mode else []
                    bare = mode == "noprompt"
                    if bare:
                        settings += ["-c", 'instructions=""']
                    actual = self.launch("codex", job_id, mode, codex + flags)
                    self.assertEqual(actual, [*disable_agents, *codex, *settings, *flags, "task\n"])
                    actual = self.launch("claude-code", job_id, mode, claude)
                    expected = claude + (["--system-prompt="] if bare else [])
                    self.assertEqual(actual, [*expected, *CLAUDE_LIMITS, "task\n"])
        self.assertEqual(len(list(self.root.glob("*.launch"))), 24)

    def test_native_claude_blocks_untracked_delegation_only_on_measured_calls(self):
        args = ["-p", "--model", "claude-haiku-5-5", "--effort", "low", "native task"]
        actual = self.launch("claude-code", "", None, args)
        self.assertEqual(actual, [*args, *CLAUDE_LIMITS, "task\n"])
        auth = self.launch("claude-code", "", None, ["auth", "status"])
        self.assertEqual(auth, ["auth", "status", "task\n"])
        self.assertEqual(len(list(self.root.glob("claude.*.jsonl"))), 1)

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
