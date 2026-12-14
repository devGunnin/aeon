"""Runs inside the task image. No grader or host checkout is present."""

import contextlib
import json
import os
import select
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, "/tools")
from usage import Meter

LOG = Path("/trial/logs")
AEON = Path("/trial/aeon")
APP = Path("/app")
NO_OPERATOR = (
    "No operator is available during this run. "
    "Decide judgment calls yourself and never wait for an answer."
)


def execute(*args, cwd=APP):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=20).strip()


def save(name, data):
    (LOG / name).write_text(json.dumps(data, indent=2))


def api(path):
    with urllib.request.urlopen("http://127.0.0.1:7420/api/" + path, timeout=15) as response:
        if response.status != 200:
            raise RuntimeError(f"Aeon API {path}: {response.status}")
        return json.load(response)


def history(path, key):
    rows = []
    while True:
        after = rows[-1]["id"] if rows else 0
        page = api(f"{path}?after={after}&limit=1000")[key]
        if not page:
            return rows
        assert page[0]["id"] > after
        assert len(page) <= 1000
        rows.extend(page)


def snapshot():
    chat = history("chat", "messages")
    items = api("items?all=true")["items"]
    save("chat.json", chat)
    save("items.json", items)
    for item in items:
        number = item["id"]
        save(f"item-{number}.json", history(f"items/{number}/log", "log"))
    return chat, items


def start_aeon(config, output):
    execute("aeon", "repo", "add", "task", "/app", "--base", "main", "--delivery", "local")
    for key in ("model", "engine", "effort"):
        execute("aeon", "config", "orchestrator_" + key, config[key])
    choice = " ".join(config[k] for k in ("engine", "model", "effort"))
    execute("aeon", "directive", "set", f"Use {choice} for all work, including helpers.")
    execute("aeon", "directive", "set", NO_OPERATOR)
    process = subprocess.Popen(["aeon", "serve"], stdout=output)
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError("aeon serve exited before receiving chat")
        try:
            api("status")
            execute("aeon", "chat", config["prompt"])
            return process
        except urllib.error.URLError as exc:
            if not isinstance(exc.reason, ConnectionRefusedError):
                raise
            time.sleep(0.05)
    raise TimeoutError("aeon serve did not become ready")


def start_bus():
    bus = subprocess.Popen(
        ["tau", "serve", "--state", LOG / "bus.jsonl"], stdout=subprocess.PIPE, text=True
    )
    if not select.select([bus.stdout], [], [], 15)[0]:
        raise TimeoutError("Tau bus did not announce its address")
    address = bus.stdout.readline().strip()
    if not address.startswith("http://127.0.0.1:"):
        raise RuntimeError("tau serve did not return its loopback address")
    os.environ["TAU_BUS"] = address
    return bus


def launch(config, output):
    prompt, arm = config["prompt"], config["arm"]
    os.environ["TRIAL_ENGINE"] = config["engine"]
    os.environ["TRIAL_MODEL"] = config["model"]
    os.environ["TRIAL_EFFORT"] = config["effort"]
    model, effort = config["model"], config["effort"]
    if arm == "Aeon":
        return start_aeon(config, output), None
    bus = None
    if arm == "Tau":
        bus = start_bus()
        args = [
            "tau",
            "run",
            "--engine",
            config["engine"],
            "--model",
            model,
            "--effort",
            effort,
            "--",
            prompt,
        ]
    elif arm == "Claude":
        args = [
            "claude",
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--dangerously-skip-permissions",
            "--model",
            model,
            "--effort",
            effort,
            prompt,
        ]
    elif arm == "Codex":
        args = [
            "codex",
            "exec",
            "--json",
            "--dangerously-bypass-approvals-and-sandbox",
            "-m",
            model,
            "-c",
            f'model_reasoning_effort="{effort}"',
            prompt,
        ]
    else:
        raise ValueError(f"Unsupported arm {arm}")
    return subprocess.Popen(args, stdout=output, stdin=subprocess.DEVNULL), bus


def bus_status(journal):
    active = set()
    failures = []
    if not journal.exists():
        return False, failures
    with journal.open("rb") as stream:
        for line in stream:
            if not line.endswith(b"\n"):
                return True, failures
            event = json.loads(line)
            if event["type"] == "register":
                job = event["job"]
                # Aeon reserves the inbox with a deliberately expired placeholder.
                if (
                    job["id"] == "orchestrator"
                    and job["prompt"] == "Reserve the orchestrator inbox."
                ):
                    continue
                active.add(job["id"])
            if event["type"] == "finished" and event["id"] in active:
                active.remove(event["id"])
                status = event["done"]["status"]
                if status != "ok":
                    failures.append(f"{event['id']} {status}")
    return bool(active), failures


def chat_state(db):
    if not db.exists():
        return None
    with contextlib.closing(
        sqlite3.connect(f"{db.resolve().as_uri()}?mode=ro", uri=True, timeout=5)
    ) as conn:
        row = conn.execute(
            """
            SELECT
                EXISTS(SELECT 1 FROM chat),
                EXISTS(
                    SELECT 1 FROM chat
                    WHERE delivered = 0 AND role IN ('operator', 'event')
                ) AND COALESCE((
                    SELECT delay_secs > 0 OR EXISTS(
                        SELECT 1 FROM chat
                        WHERE delivered = 0
                          AND role IN ('operator', 'event')
                          AND id > chat_retry.seen_through
                    )
                    FROM chat_retry
                ), 1),
                EXISTS(
                    SELECT 1 FROM chat
                    WHERE (delivered = 0 AND role IN ('operator', 'event'))
                       OR (delivered = 2 AND role = 'operator')
                )
            """
        ).fetchone()
    return tuple(map(bool, row))


def settled():
    items = api("items?all=true")["items"]
    if any(i["state"] in ("running", "queued", "shipping") for i in items):
        return False
    if api("agents")["agents"][0]["state"] != "idle":
        return False
    if bus_status(AEON / "bus.jsonl")[0]:
        return False
    state = chat_state(AEON / "aeon.db")
    if state is not None:
        has_chat, pending_turn, _ = state
        return has_chat and not pending_turn
    messages = api("chat")["messages"]
    return bool(messages and messages[-1]["role"] in ("orchestrator", "system"))


def meter_stop(meter, limit):
    usage = meter.sample()
    if "auth_error" in usage:
        return "error", usage["auth_error"]
    estimate = usage["estimated_usd"]
    assert limit > 0 and estimate >= 0
    if estimate < limit:
        return None
    amounts = f"${estimate:.6f} of ${limit:g}"
    return "spend", f"Reached the estimated spend limit ({amounts})."


def monitor(process, bus, config, meter):
    idle_since = None
    aeon = config["arm"] == "Aeon"
    limit = config["spend"]
    assert config["arm"] in ("Aeon", "Tau", "Claude", "Codex")
    assert bus is None or config["arm"] == "Tau"
    while True:
        if (LOG / "mismatch.txt").exists():
            return "error", "Worker requested a different engine, model or effort"
        if bus is not None and bus.poll() is not None:
            return "error", f"Tau bus exited with code {bus.returncode}"
        code = process.poll()
        if code is not None and (code != 0 or aeon):
            return "error", f"Agent process exited with code {code}"
        stop = meter_stop(meter, limit)
        if stop:
            return stop
        if aeon:
            if settled():
                idle_since = idle_since or time.monotonic()
            else:
                idle_since = None
            finished = idle_since is not None and time.monotonic() - idle_since >= 1
        else:
            finished = code is not None and (bus is None or not bus_status(LOG / "bus.jsonl")[0])
        if finished:
            # Include usage flushed while checking for completion.
            return meter_stop(meter, limit) or ("finished", "")
        time.sleep(0.25)


def stop_agents(keep):
    # PID 1 owns a private Docker PID namespace. Keep the API alive for the snapshot.
    if os.getpid() != 1 or not Path("/.dockerenv").exists():
        raise RuntimeError("Refusing to signal processes outside the trial namespace")
    assert os.getuid() == 1000
    for entry in Path("/proc").glob("[0-9]*"):
        pid = int(entry.name)
        if pid in (1, keep):
            continue
        try:
            if entry.stat().st_uid == os.getuid():
                os.kill(pid, signal.SIGSTOP)
        except (ProcessLookupError, FileNotFoundError):
            continue


class IndependentDeliveries(RuntimeError):
    """Aeon shipped multiple tips and no commit contains them all."""


def delivery(items, base):
    # Aeon records commit_sha on shipment and retains it through later attempts.
    commits = [i["commit_sha"] for i in items if i["commit_sha"]]
    tip = commits[0] if commits else base
    if len(commits) > 1:
        tips = execute("git", "merge-base", "--independent", *commits).splitlines()
        if not tips or not set(tips).issubset(commits):
            raise RuntimeError("Unexpected Git output for shipped commits")
        if len(tips) > 1:
            raise IndependentDeliveries(
                f"Independent deliveries, no single submission: {', '.join(tips)}"
            )
        tip = tips[0]
    assert not commits or tip in commits
    # Even an empty delivery must be isolated from changes to the source checkout.
    work = Path("/trial/delivered")
    execute("git", "worktree", "add", "--detach", work, tip)
    assert execute("git", "rev-parse", "HEAD", cwd=work) == tip
    return work, tip


def aeon_failures(chat, items):
    failures = [f"system {m['id']}" for m in chat if m["role"] == "system"]
    for item in items:
        if item["error"] or item["state"] in ("failed", "cancelled", "blocked"):
            failures.append(
                f"item {item['id']} {item['state']}: {item['error'] or 'see items.json'}"
            )
    return failures


def collect(process, arm, status, error, base):
    assert status in ("finished", "spend", "error", "timeout")
    assert arm != "Aeon" or base
    items = []
    if status != "finished":
        stop_agents(process.pid if arm == "Aeon" else None)
    if arm == "Aeon" and process.poll() is None:
        chat, items = snapshot()
        failures = aeon_failures(chat, items)
        if failures:
            error += " Aeon: " + " | ".join(failures)
        state = chat_state(AEON / "aeon.db")
        if status == "finished" and state is not None and state[2]:
            status = "error"
            if not failures:
                error += " Aeon: orchestrator did not finish pending chat"
    if arm == "Aeon" and process.poll() is not None and status == "finished":
        status, error = "error", "Aeon exited before delivery collection"
    if process.poll() is None:
        if status != "finished":
            process.kill()
        else:
            process.terminate()
        try:
            process.wait(timeout=6)
        except subprocess.TimeoutExpired as exc:
            process.kill()
            process.wait()
            raise RuntimeError(f"{error} Agent shutdown required SIGKILL") from exc
    journal = AEON / "bus.jsonl" if arm == "Aeon" else LOG / "bus.jsonl"
    if arm in ("Tau", "Aeon"):
        pending, failures = bus_status(journal)
        if failures:
            error += " Bus failures: " + ", ".join(failures)
        if status == "finished" and (pending or not journal.is_file()):
            raise RuntimeError("Incomplete bus journal")
    work = APP
    if arm == "Aeon":
        try:
            work, tip = delivery(items, base)
        except IndependentDeliveries as exc:
            return "error", f"{error} {exc}".strip(), None
        if tip == base:
            error += " No shipped commit. Graded the unchanged input."
        elif status != "finished":
            error += f" Grading shipped commit {tip} for diagnostics."
    return status, error.strip(), work


def run(config):
    assert Path.cwd() == APP and os.getuid() == 1000
    assert config["prompt"] and config["spend"] > 0
    execute("git", "config", "--global", "user.name", config["name"])
    execute("git", "config", "--global", "user.email", config["email"])
    execute("git", "init", "-b", "main")
    execute("git", "add", "-f", ".")
    execute("git", "commit", "-qm", "Task input", "--allow-empty")
    base = execute("git", "rev-parse", "HEAD")
    meter = Meter(config["rates"])
    start = time.monotonic()
    with (LOG / "stdout.jsonl").open("w") as output:
        process, bus = launch(config, output)
        try:
            status, error = monitor(process, bus, config, meter)
            seconds = time.monotonic() - start
            status, error, work = collect(process, config["arm"], status, error, base)
        finally:
            journal = AEON / "bus.jsonl"
            if config["arm"] == "Aeon" and journal.exists():
                shutil.copyfile(journal, LOG / "bus.jsonl")
    usage = meter.sample(final=status == "finished")
    if status != "finished":
        usage["observed_tokens"] = usage["tokens"]
        usage["tokens"] = None
        usage["cost"] = None
    assert work is not None or status == "error"
    if work is not None:
        if not work.is_dir():
            raise RuntimeError("Final working copy disappeared")
        execute("git", "add", "-A", cwd=work)
        with (LOG / "final.diff").open("wb") as diff:
            subprocess.run(["git", "diff", "--binary", base], cwd=work, stdout=diff, check=True)
    path = str(work) if work is not None else None
    save(
        "agent.json",
        dict(status=status, error=error, seconds=round(seconds, 3), work=path, **usage),
    )


if __name__ == "__main__":
    if not Path("/.dockerenv").exists() or not LOG.is_dir():
        sys.exit("This adapter runs inside the trial container only")
    os.setgroups([])
    os.setgid(1000)
    os.setuid(1000)
    run(json.load(sys.stdin))
