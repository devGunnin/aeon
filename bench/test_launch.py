"""Exercise the staged Tau entry point with real Tau and offline provider stubs."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import agent
from bundle import HERE
from journal import audit_settings, bus_status

TAU = shutil.which("tau")
STUB = """#!/bin/bash
set -eu
case "$1" in
    login) echo 'Logged in using ChatGPT' >&2; exit 0 ;;
    auth) echo '{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}'; exit 0 ;;
esac
cat > "$HOME/prompt-$TAU_DEPTH"
printf '%s\\n' "${0##*/}" "$@" > "$HOME/args-$TAU_DEPTH"
if (( TAU_DEPTH < 2 )); then
    child=$(HOME="$HOME/alternate" tau run --detach --engine="$OTHER" --model wrong --effort high -- '--model=task')
    tau wait "$child" >/dev/null
fi
if [[ $1 == exec ]]; then
    echo '{"type":"thread.started","thread_id":"22222222-2222-4222-8222-222222222222"}'
    echo '{"type":"turn.started"}'
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"ok"}}'
    echo '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'
else
    echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"22222222-2222-4222-8222-222222222222"}'
fi
"""


class WarningTests(unittest.TestCase):
    def test_unwritable_warning_file_does_not_block_either_wrapper(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "mismatch.txt").mkdir()
            env = {
                "TRIAL_LOG": tmp,
                "TRIAL_ENGINE": "codex",
                "TRIAL_MODEL": "sol",
                "TRIAL_EFFORT": "medium",
                "TAU_NAME": "helper",
                "TAU_RUN": "helper",
            }
            for cli, script, args, expected in (
                ("tau", "pin_tau.py", ["run", "--model=wrong", "task"], "--model=sol"),
                ("codex", "record.sh", ["exec", "-m", "wrong"], "exec -m wrong"),
            ):
                with self.subTest(cli=cli):
                    shutil.copy2(HERE / script, root / cli)
                    binary = root / f"{cli}.bin"
                    binary.write_text('#!/bin/sh\necho "$@"\n')
                    binary.chmod(0o755)
                    result = subprocess.run(
                        [root / cli, *args],
                        env=env,
                        check=True,
                        text=True,
                        capture_output=True,
                        timeout=5,
                    )
                    self.assertIn(expected, result.stdout)
                    self.assertIn("mismatch.txt", result.stderr)
                    self.assertIn("helper", result.stderr)
                    self.assertIn("wrong", result.stderr)


@unittest.skipUnless(TAU, "Requires the Tau CLI")
class LaunchTests(unittest.TestCase):
    def test_worker_and_detached_helpers_keep_pin_and_warnings_with_another_home(self):
        for arm in ("Aeon", "Tau"):
            for engine, model, effort in (
                ("codex", "gpt-6.2-sol", "medium"),
                ("claude-code", "claude-haiku-5-5", "low"),
            ):
                with self.subTest(arm=arm, engine=engine), tempfile.TemporaryDirectory() as tmp:
                    pin = {"arm": arm, "engine": engine, "model": model, "effort": effort}
                    self.check_launch(Path(tmp), pin)

    def check_launch(self, root, pin):
        shutil.copy2(TAU, root / "tau.bin")
        shutil.copy2(HERE / "pin_tau.py", root / "tau")
        for cli in ("codex", "claude"):
            (root / cli).write_text(STUB)
            (root / cli).chmod(0o755)
        (root / "alternate").mkdir()
        logs = root / "logs"
        logs.mkdir()
        codex = pin["engine"] == "codex"
        env = {
            "PATH": f"{root}:/usr/bin:/bin",
            "HOME": str(root),
            "OTHER": "claude-code" if codex else "codex",
        }
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(agent, "LOG", logs),
            patch.object(agent, "start_aeon", side_effect=self.aeon_worker),
        ):
            process, bus = agent.launch({**pin, "prompt": "task"}, subprocess.DEVNULL)
            if pin["arm"] == "Aeon":
                bus = self.worker_bus
            try:
                self.assertEqual(process.wait(timeout=20), 0)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                bus.terminate()
                bus.wait(timeout=5)
                bus.stdout.close()
        self.assertEqual(bus_status(logs / "bus.jsonl"), (False, []))
        audit_settings(pin, logs)
        self.assertIn("wrong high", pin["settings_warning"])
        self.assertEqual(len(pin["agent_runs"]), 3)
        for job in pin["agent_runs"]:
            self.assertEqual(job["engine"], pin["engine"])
        for child in pin["agent_runs"][1:]:
            self.assertIn(child["id"], pin["settings_warning"])
        self.check_cli_arguments(root, pin)

    def check_cli_arguments(self, root, pin):
        codex = pin["engine"] == "codex"
        for depth in range(3):
            args = (root / f"args-{depth}").read_text().splitlines()
            self.assertEqual(args[0], "codex" if codex else "claude")
            if codex:
                self.assertEqual(args[args.index("-m") + 1], pin["model"])
                self.assertIn('model_reasoning_effort="medium"', args)
            else:
                self.assertIn("--model=claude-haiku-5-5", args)
                self.assertIn("--effort=low", args)
            if depth:
                self.assertTrue((root / f"prompt-{depth}").read_text().endswith("--model=task"))

    def aeon_worker(self, config, output):
        self.worker_bus = agent.start_bus()
        # Mirror src/tau.rs: an item ID, --effort=value and the brief on stdin.
        args = [
            "tau",
            "run",
            "--engine",
            os.environ["OTHER"],
            "--model",
            "wrong",
            "--effort=high",
            "-",
        ]
        process = subprocess.Popen(
            args, env={**os.environ, "TAU_NAME": "item-1"}, stdin=subprocess.PIPE, stdout=output
        )
        process.stdin.write(config["prompt"].encode())
        process.stdin.close()
        return process
