"""Docker lifecycle and Terminal-Bench 4.1 separate-environment grading."""

import contextlib
import json
import shutil
import subprocess
import tarfile
import tempfile
import time
import traceback
import uuid
from pathlib import Path, PurePosixPath

from bundle import SHIPPED
from journal import audit_launches, audit_settings
from session_audit import audit_sessions

LOGINS = {"codex": ".codex/auth.json", "claude-code": ".claude/bench-token"}


@contextlib.contextmanager
def container(environment):
    name = "aeon-bench-" + uuid.uuid4().hex
    image = environment["docker_image"]
    assert "@sha256:" in image and environment.get("gpus", 0) == 0
    assert environment["memory_mb"] > 0 and environment["cpus"] > 0
    command = [
        "docker",
        "run",
        "-i",
        "--name",
        name,
        "--network",
        "none",
        "--user",
        "0",
        "--cpus",
        str(environment["cpus"]),
        "--pids-limit",
        "512",
        "--memory",
        f"{environment['memory_mb']}m",
        "--entrypoint",
        "bash",
    ]
    try:
        yield name, command, image
    finally:
        subprocess.run(
            ["docker", "rm", "-fv", name], stdout=subprocess.DEVNULL, check=True, timeout=60
        )


def archive(name, path, roots=None):
    with tempfile.TemporaryFile() as raw:
        subprocess.run(
            ["docker", "cp", f"{name}:{path}/.", "-"], stdout=raw, check=True, timeout=60
        )
        raw.seek(0)
        with tarfile.open(fileobj=raw) as files:
            for member in files:
                relative = PurePosixPath(member.name)
                if relative.is_absolute() or ".." in relative.parts:
                    raise ValueError(f"Invalid container path {relative}")
                if roots is not None:
                    destination = PurePosixPath("/app") / relative
                    if ".git" in relative.parts or not any(
                        destination.is_relative_to(p) for p in roots
                    ):
                        continue
                if member.isfile():
                    yield relative, member, files.extractfile(member)
                elif not member.isdir() and ".git" not in relative.parts:
                    raise ValueError(f"Unsupported link or device in trial output {relative}")


def logs(name, path, target, prefix=""):
    for relative, _, source in archive(name, path):
        filename = prefix + "__".join(relative.parts)
        assert filename and Path(filename).name == filename
        assert target.is_dir()
        with (target / filename).open("xb") as output:
            shutil.copyfileobj(source, output)


def transfer(name, work, selected, stream):
    roots = [PurePosixPath(p) for p in selected]
    assert roots and all(p.is_relative_to("/app") for p in roots)
    if work not in ("/app", "/trial/delivered"):
        raise ValueError(f"Invalid worktree {work!r}")
    with tarfile.open(fileobj=stream, mode="w") as result:
        for path, member, source in archive(name, work, roots):
            info = tarfile.TarInfo(str(path))
            info.size = member.size
            info.mode = member.mode & 0o777
            result.addfile(info, source)
    stream.seek(0)


def verifier_checks(directory):
    results = json.loads((directory / "grader-ctrf.json").read_bytes())["results"]
    tests = results["tests"]
    summary = results["summary"]
    passed = sum(test["status"] == "passed" for test in tests)
    if any(test["status"] not in ("passed", "failed") for test in tests):
        raise ValueError("Verifier checks did not complete")
    if not tests or summary["tests"] != len(tests):
        raise ValueError("Missing or inconsistent verifier checks")
    if summary["passed"] != passed or summary["failed"] != len(tests) - passed:
        raise ValueError("Inconsistent verifier pass count")
    return {"checks_passed": passed, "checks_total": len(tests)}


def grade(spec, submission, directory):
    verifier = spec["verifier"]
    assert verifier["environment_mode"] == "separate"
    assert verifier["timeout_sec"] > 0
    with container(verifier["environment"]) as (name, command, image):
        script = "mkdir -p /app /logs/verifier && tar -xf - -C /app && bash /tests/test.sh"
        with (directory / "grader.log").open("wb") as output:
            result = subprocess.run(
                [*command, "-e", "LITELLM_LOCAL_MODEL_COST_MAP=True", image, "-ec", script],
                stdin=submission,
                stdout=output,
                stderr=subprocess.STDOUT,
                timeout=verifier["timeout_sec"],
                check=False,
            )
        logs(name, "/logs/verifier", directory, "grader-")
        (directory / "grader-exit.txt").write_text(str(result.returncode))
    reward = (directory / "grader-reward.txt").read_text().strip()
    if reward not in {"0", "1", "0.0", "1.0"} or result.returncode not in (0, 1):
        raise RuntimeError(f"Invalid verifier output {reward!r}, exit {result.returncode}")
    if float(reward) and result.returncode:
        raise RuntimeError("Verifier exited unsuccessfully with a positive reward")
    return float(reward)


def agent(row, config, tools, spec, directory, submission, token=None) -> bool:
    """Record the adapter result and return whether there is a submission to grade."""
    assert directory.is_dir()
    assert submission.tell() == 0
    login = LOGINS[config["engine"]]
    source = token if token and config["engine"] == "claude-code" else Path.home() / login
    # The shipped arm is the Aeon arm with only its binary replaced.
    swap = ["-v", f"{tools / SHIPPED}:/tools/aeon:ro"] if row["arm"] == "Shipped" else []
    with container(spec["environment"]) as (name, command, image):
        args = [
            *command,
            "-v",
            f"{tools}:/tools:ro",
            *swap,
            "-v",
            f"{source}:/login:ro",
            "-w",
            "/app",
            image,
            "/tools/start.sh",
            login,
        ]
        with (directory / "process.log").open("wb") as output:
            result = subprocess.run(
                args,
                input=json.dumps(config).encode(),
                stdout=output,
                stderr=subprocess.STDOUT,
                check=False,
            )
        logs(name, "/trial/logs", directory)
        audit_settings(row, directory)
        if result.returncode:
            raise RuntimeError(f"Adapter exited {result.returncode}. See process.log")
        data = json.loads((directory / "agent.json").read_text())
        if data["status"] not in ("finished", "timeout", "spend", "error"):
            raise ValueError("Unknown adapter result")
        row.update(data)
        row["agent_status"] = data["status"]
        if data.get("auth_error"):
            row["status"] = "infra"
            if data["auth_error"] not in row["error"]:
                row["error"] = f"{data['auth_error']}. {row['error']}".strip()
            return False
        if "prompt_mode" in config:
            launches = audit_launches(row, directory)
            folder = ".codex/sessions" if row["engine"] == "codex" else ".claude/projects"
            audit_sessions(row, launches, archive(name, f"/trial/{folder}"))
        if data["work"] is None:
            if config["arm"] != "Aeon" or data["status"] != "error" or not data["error"]:
                raise ValueError("Missing trial submission without an Aeon delivery error")
            return False
        transfer(name, data["work"], spec["artifacts"], submission)
        return True


def trial(row, spec, config, tools, root, token=None):
    if "prompt_mode" in config:
        assert config["arm"] in ("Aeon", "Tau") and row["prompt_mode"] == config["prompt_mode"]
        suffix = {"default": "", "noprompt": "-noprompt"}[row["prompt_mode"]]
        assert row["arm"] == config["arm"] + suffix
        row["prompt_audit"] = "unverified"
    else:
        assert config["arm"] == ("Aeon" if row["arm"] == "Shipped" else row["arm"])
    assert Path(row["id"]).name == row["id"]
    directory = root / row["id"]
    start = time.monotonic()
    try:
        directory.mkdir()
    except OSError as exc:
        row.update(status="infra", error=str(exc), traceback=traceback.format_exc())
        return row
    try:
        (directory / "prompt.txt").write_text(config["prompt"])
        with tempfile.TemporaryFile() as submission:
            submitted = agent(row, config, tools, spec, directory, submission, token)
            if submitted:
                row["reward"] = grade(spec, submission, directory)
                row.update(verifier_checks(directory))
                if row["reward"] and row["checks_passed"] != row["checks_total"]:
                    raise ValueError("Positive reward with failed verifier checks")
                if row["status"] == "finished":
                    row["status"] = "pass" if row["reward"] else "fail"
    except Exception as exc:  # noqa: BLE001 — each job must return its own failure and traceback.
        trace = traceback.format_exc()
        row.update(status="infra", error=f"{row['error']} {type(exc).__name__}: {exc}".strip())
        (directory / "exception.txt").write_text(trace)
    row["wall_seconds"] = round(time.monotonic() - start, 3)
    (directory / "result.json").write_text(json.dumps(row, indent=2))
    return row
