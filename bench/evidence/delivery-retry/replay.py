"""Replay recorded v0.1.0 orchestrator turns with the old and new system prompt.

Usage: python3 replay.py OLD_REV WORKTREE|NEW_REV SAMPLES, then python3 analyze.py.

Turn 1 is the operator's task (the orchestrator queues item 1). Turn 2 resumes
that session with the recorded worker message while item 1 is still running.
A fake `aeon` reports item 1 as running and rejects `retry --message`.
"""

import concurrent.futures
import json
import os
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
RUNS = REPO / "target" / "delivery-retry-runs"
BENCH = Path(os.environ.get("BENCH_RELEASE", Path.home() / ".local/share/agora-bench/98d54eb-8548c16-YiiNO2/release"))
PREAMBLE = "Work unattended and finish with a short report."
BUS_HELP = (
    "Optional tau commands\n"
    "models | run [--detach [--after ID,ID]] --engine E --model M --effort L 'task'\n"
    "peers | wait ID | cancel ID | send ID|parent 'text' | inbox [--wait]"
)


def rust_const(source: str, name: str) -> str:
    start = source.index(f'pub const {name}: &str = "\\\n') + len(f'pub const {name}: &str = "\\\n')
    end = source.index('";', start)
    raw = re.sub(r"\\\n\s*", "", source[start:end])
    text = raw.replace('\\"', '"').replace("\\\\", "\\")
    assert "\\" not in text.replace("\\n", ""), text
    return text


def prompt_at(rev: str) -> str:
    if rev == "WORKTREE":
        return rust_const((REPO / "src/context.rs").read_text(), "ORCHESTRATOR_PROMPT")
    source = subprocess.run(
        ["git", "-C", str(REPO), "show", f"{rev}:src/context.rs"],
        check=True, capture_output=True, text=True,
    ).stdout
    return rust_const(source, "ORCHESTRATOR_PROMPT")


def turns(trial: str) -> tuple[str, str, str]:
    prompts = []
    for line in (BENCH / trial / "bus.jsonl").open():
        event = json.loads(line)
        if event["type"] == "register" and event["job"]["id"] == "orchestrator":
            prompts.append(event["job"]["prompt"])
    first = prompts[1]
    second = next(p for p in prompts if "[event] item-1:" in p and "#1 running" in p)
    activity = re.search(r"#1 running task \"[^\"]*\" \((.*)\n", second).group(1)
    assert "[operator]" in first, first[:200]
    return first, second, activity[:120].replace('"', "'")


def claude(cwd: Path, env: dict, prompt: str, system: str, resume: str | None) -> list[dict]:
    args = [
        "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp",
        "--bind", str(Path.home() / ".claude"), str(Path.home() / ".claude"),
        "--bind", str(Path.home() / ".claude.json"), str(Path.home() / ".claude.json"),
        "--bind", str(cwd), str(cwd), "--chdir", str(cwd), "--",
        "claude", "-p", "--output-format", "stream-json", "--verbose",
        "--dangerously-skip-permissions", "--disallowedTools", "Task,Agent",
        "--model=claude-haiku-5-5", "--effort=low", f"--append-system-prompt={system}",
    ]
    if resume:
        args.append(f"--resume={resume}")
    out = subprocess.run(args, input=prompt, capture_output=True, text=True, env=env, timeout=900)
    events = [json.loads(l) for l in out.stdout.splitlines() if l.startswith("{")]
    assert events, f"claude produced nothing: {out.stderr[-2000:]}"
    return events


def one(trial: str, arm: str, system: str, sample: int) -> None:
    first, second, activity = turns(trial)
    if arm == "after":
        new = "[event] item-1 says (reply with `tau send item-1 TEXT` while it runs): "
        second = second.replace("[event] item-1: ", new)
        assert new in second
    cwd = RUNS / f"{trial}-{arm}-{sample}"
    cwd.mkdir(parents=True, exist_ok=True)
    log = cwd / "calls.log"
    log.write_text("")
    env = dict(os.environ, PATH=f"{HERE / 'fake'}:{os.environ['PATH']}", REPLAY_LOG=str(log),
               TITLE="task", ACTIVITY=activity)
    for key in ["AEON_AGENT", "AEON_HOME", "TAU_BUS", "TAU_NAME", "TAU_RUN"]:
        env.pop(key, None)
    fresh = f"{PREAMBLE}\n{BUS_HELP}\n\n{system}"
    try:
        events = claude(cwd, env, first, fresh, None)
        session = next(e["session_id"] for e in events if e.get("session_id"))
        events += claude(cwd, env, second, system, session)
    except subprocess.TimeoutExpired:
        return  # No stream.jsonl: analyze.py reports the timeout.
    (cwd / "stream.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))


def main() -> int:
    arms = {"before": prompt_at(sys.argv[1]), "after": prompt_at(sys.argv[2])}
    assert arms["before"] != arms["after"], "the two revisions share one prompt"
    trials = ["layout-config-recreation2-aeon-1", "hof-topology-interpenetration-aeon-2"]
    samples = int(sys.argv[3])
    jobs = [(t, a, arms[a], s) for t in trials for a in arms for s in range(1, samples + 1)]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda job: one(*job), jobs))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
