"""Runs inside the task image. No grader or host checkout is present."""

import json
import os
import shutil
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, "/tools")
from usage import Meter

LOG = Path("/trial/logs")
AGORA = Path("/trial/agora")
APP = Path("/app")


def execute(*args, cwd=APP):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=20).strip()


def save(name, data):
    (LOG / name).write_text(json.dumps(data, indent=2))


def api(path):
    with urllib.request.urlopen("http://127.0.0.1:7420/api/" + path, timeout=3) as response:
        if response.status != 200:
            raise RuntimeError(f"Agora API {path}: {response.status}")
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


def start_agora(config, output):
    execute("agora", "repo", "add", "task", "/app", "--base", "main", "--delivery", "local")
    for key in ("model", "engine", "effort"):
        execute("agora", "config", "orchestrator_" + key, config[key])
    choice = " ".join(config[k] for k in ("engine", "model", "effort"))
    execute("agora", "directive", "set", f"Use {choice} for all work, including helpers.")
    process = subprocess.Popen(["agora", "serve"], stdout=output)
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError("agora serve exited before receiving chat")
        try:
            api("status")
            execute("agora", "chat", config["prompt"])
            return process
        except urllib.error.URLError as exc:
            if not isinstance(exc.reason, ConnectionRefusedError):
                raise
            time.sleep(0.05)
    raise TimeoutError("agora serve did not become ready")


def launch(config, output):
    prompt, arm = config["prompt"], config["arm"]
    os.environ["TRIAL_ENGINE"] = config["engine"]
    os.environ["TRIAL_MODEL"] = config["model"]
    os.environ["TRIAL_EFFORT"] = config["effort"]
    model, effort = config["model"], config["effort"]
    if arm == "Agora":
        return start_agora(config, output)
    if arm == "Pneuma":
        bus = subprocess.Popen(
            ["pneuma", "serve", "--state", LOG / "bus.jsonl"], stdout=subprocess.PIPE, text=True
        )
        address = bus.stdout.readline().strip()
        if not address.startswith("http://127.0.0.1:"):
            raise RuntimeError("pneuma serve did not return its loopback address")
        os.environ["PNEUMA_BUS"] = address
        args = [
            "pneuma",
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
    return subprocess.Popen(args, stdout=output)


def pending_runs(journal):
    active = set()
    if not journal.exists():
        return False
    for line in journal.read_bytes().splitlines(keepends=True):
        if not line.endswith(b"\n"):
            return True
        event = json.loads(line)
        if event["type"] == "register":
            active.add(event["job"]["id"])
        if event["type"] == "finished":
            active.discard(event["id"])
    return bool(active)


def settled():
    items = api("items?all=true")["items"]
    if any(i["state"] in ("running", "queued", "shipping") for i in items):
        return False
    if api("agents")["agents"][0]["state"] != "idle":
        return False
    if pending_runs(AGORA / "bus.jsonl"):
        return False
    messages = api("chat")["messages"]
    return messages and messages[-1]["role"] in ("orchestrator", "system")


def monitor(process, config, meter, start):
    idle_since = None
    agora = config["arm"] == "Agora"
    while True:
        usage = meter.sample()
        if usage["estimated_usd"] >= config["spend"]:
            return "spend", "Reached the estimated spend limit"
        if time.monotonic() - start >= config["limit"]:
            return "timeout", "Agent wall-time limit reached"
        if (LOG / "mismatch.txt").exists():
            return "error", "Worker requested a different engine, model or effort"
        code = process.poll()
        if code is not None:
            if code != 0 or agora:
                return "error", f"Agent process exited with code {code}"
            return "finished", ""
        try:
            done = agora and settled()
        except TimeoutError:
            print("Agora status poll timed out. Checking the trial limits again.", file=sys.stderr)
            idle_since = None
            continue
        if done:
            idle_since = idle_since or time.monotonic()
            if time.monotonic() - idle_since >= 1:
                return "finished", ""
        else:
            idle_since = None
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


def delivery(items, status):
    shipped = [i for i in items if i["commit_sha"] and i["state"] == "succeeded"]
    active = [i for i in items if i["worktree"] and Path(i["worktree"]).is_dir()]
    if status != "finished" and active:
        return Path(max(active, key=lambda item: item["id"])["worktree"])
    if shipped:
        commits = [i["commit_sha"] for i in shipped]
        tip = commits[0]
        if len(commits) > 1:
            bases = execute("git", "merge-base", "--independent", *commits).splitlines()
            if len(bases) != 1:
                raise RuntimeError("Independent deliveries without a single final commit")
            tip = bases[0]
        # The orchestrator can also have written untracked files in /app.
        work = Path("/trial/delivered")
        execute("git", "worktree", "add", "--detach", work, tip)
        assert execute("git", "rev-parse", "HEAD", cwd=work) == tip
        return work
    return APP


def collect(process, config, status, error):
    items = []
    if status != "finished":
        stop_agents(process.pid if config["arm"] == "Agora" else None)
    if config["arm"] == "Agora" and process.poll() is None:
        chat, items = snapshot()
        if status == "finished" and (
            chat[-1]["role"] == "system"
            or (items and not any(i["state"] == "succeeded" for i in items))
        ):
            status, error = "error", "Agora turn or delivery failed. See chat and items."
    if process.poll() is None:
        if status != "finished":
            process.kill()
        else:
            process.terminate()
        try:
            process.wait(timeout=6)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            error += " Process required SIGKILL."
    return status, error, delivery(items, status)


def run(config):
    assert Path.cwd() == APP and os.getuid() == 1000
    assert config["prompt"] and config["limit"] > 0 and config["spend"] > 0
    execute("git", "config", "--global", "user.name", config["name"])
    execute("git", "config", "--global", "user.email", config["email"])
    execute("git", "init", "-b", "main")
    execute("git", "add", "-f", ".")
    execute("git", "commit", "-qm", "Task input", "--allow-empty")
    base = execute("git", "rev-parse", "HEAD")
    meter = Meter(config["rates"])
    start = time.monotonic()
    with (LOG / "stdout.jsonl").open("w") as output:
        process = launch(config, output)
        try:
            status, error = monitor(process, config, meter, start)
            seconds = time.monotonic() - start
            status, error, work = collect(process, config, status, error)
        finally:
            journal = AGORA / "bus.jsonl"
            if config["arm"] == "Agora" and journal.exists():
                shutil.copyfile(journal, LOG / "bus.jsonl")
    usage = meter.sample()
    if status != "finished":
        usage["observed_tokens"] = usage["tokens"]
        usage["tokens"] = None
        usage["cost"] = None
    if not work.is_dir():
        raise RuntimeError("Final working copy disappeared")
    execute("git", "add", "-A", cwd=work)
    with (LOG / "final.diff").open("wb") as diff:
        subprocess.run(["git", "diff", "--binary", base], cwd=work, stdout=diff, check=True)
    save(
        "agent.json",
        dict(status=status, error=error, seconds=round(seconds, 3), work=str(work), **usage),
    )


if __name__ == "__main__":
    if not Path("/.dockerenv").exists() or not LOG.is_dir():
        sys.exit("This adapter runs inside the trial container only")
    os.setgroups([])
    os.setgid(1000)
    os.setuid(1000)
    run(json.load(sys.stdin))
