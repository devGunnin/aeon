#!/usr/bin/env python3
"""Manual release benchmark. Run from the repository root on a Linux Docker host."""

import argparse
import json
import math
import os
import subprocess
import sys
import tempfile
import time
import tomllib
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

from bundle import HERE, fingerprint, output, stage
from egress import provider_proxy
from gate import summarize
from report import render
from trial import trial

TASKS = HERE / "tasks.json"
BASELINE = HERE / "baseline.json"
DEFAULT_MODELS = {"claude-code": "claude-haiku-5-5", "codex": "gpt-6-luna"}
ARMS = ("Agora", "Pneuma", "Claude", "Codex")


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dataset", type=Path, required=True, help="Harbor's terminal-bench folder"
    )
    parser.add_argument("--out", type=Path, default=HERE / "runs" / time.strftime("%Y%m%d-%H%M%S"))
    parser.add_argument("--pneuma", default="pneuma")
    parser.add_argument("--agora", default="target/release/agora")
    parser.add_argument("--agora-revision", help="Source revision of the supplied Agora binary")
    parser.add_argument("--pneuma-revision", help="Source revision of the supplied Pneuma binary")
    parser.add_argument(
        "--engine",
        choices=DEFAULT_MODELS,
        default="claude-code",
        help="Engine for both Agora and Pneuma",
    )
    for engine, option in (("claude-code", "claude"), ("codex", "codex")):
        parser.add_argument(f"--{option}-model", default=DEFAULT_MODELS[engine])
        parser.add_argument(
            f"--{option}-rates",
            type=float,
            nargs=4,
            metavar=("INPUT", "OUTPUT", "READ", "WRITE"),
            help="USD per million tokens for this model",
        )
    parser.add_argument("--effort", choices=["low", "medium", "high"], default="low")
    parser.add_argument("--limit", type=int, default=240, help="Agent seconds per trial")
    parser.add_argument(
        "--spend", type=float, default=0.05, help="USD stop per trial, estimated live"
    )
    parser.add_argument("--jobs", type=int, default=10)
    parser.add_argument("--reps", type=int, default=2)
    parser.add_argument("--task", action="append", choices=json.loads(TASKS.read_text()))
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--reference", action="store_true", help="Explicitly start a new series")
    parser.add_argument(
        "--plan", action="store_true", help="Check tasks and forecast without running"
    )
    args = parser.parse_args()
    if (
        min(args.limit, args.reps, args.jobs) < 1
        or not math.isfinite(args.spend)
        or args.spend <= 0
    ):
        parser.error("Limits, jobs and reps must be positive and finite")
    for rates in (args.claude_rates, args.codex_rates):
        if rates and not all(math.isfinite(n) and n > 0 for n in rates):
            parser.error("Token prices must be positive and finite")
    if args.baseline and args.reference:
        parser.error("Choose either --baseline or --reference")
    if args.task and len(set(args.task)) != len(args.task):
        parser.error("Task selection contains duplicates")
    return args


def tasks(args):
    lock = json.loads(TASKS.read_text())
    selected = {}
    for name in args.task or lock:
        path = args.dataset / name
        for file, expected in lock[name].items():
            if fingerprint(path / file) != expected:
                raise ValueError(f"{name}/{file} does not match Terminal-Bench 4.1.0")
        spec = tomllib.loads((path / "task.toml").read_text())
        assert spec["task"]["name"] == f"terminal-bench/{name}"
        assert spec["verifier"]["environment_mode"] == "separate"
        prompt = (path / "instruction.md").read_text()
        prompt = prompt.replace("28800 seconds", f"{args.limit} seconds").replace("/app/", "./")
        selected[name] = (
            spec,
            (
                "Complete this task in the repository named task. Treat /app as the root of your "
                "working copy, including when working in a Git worktree. Leave all deliverables "
                "there in a single final working copy. Work unattended. Use only the configured model and effort for any helpers.\n\n"
                + prompt
            ),
        )
    return selected


def settings(args, selected):
    models = {"claude-code": args.claude_model, "codex": args.codex_model}
    prices = {}
    for engine, model in models.items():
        rates = args.claude_rates if engine == "claude-code" else args.codex_rates
        if rates:
            prices[engine] = rates
        elif model == DEFAULT_MODELS[engine]:
            prices[engine] = [0.1, 0.5, 0.01, 0.2 if engine == "claude-code" else 0.125]
        else:
            raise ValueError(f"Supply --{engine.removesuffix('-code')}-rates for {model}")
    assert selected and all(models.values())
    assert args.engine in models
    return {
        "dataset": "Terminal-Bench 4.1.0",
        "tasks": list(selected),
        "engine": args.engine,
        "models": models,
        "prices": prices,
        "effort": args.effort,
        "limit": args.limit,
        "spend": args.spend,
        "reps": args.reps,
        "jobs": args.jobs,
    }


def matrix(config):
    assert config["reps"] >= 1 and config["tasks"]
    rows = []
    for rep in range(1, config["reps"] + 1):
        for index, task in enumerate(config["tasks"]):
            shift = (index + rep - 1) % len(ARMS)
            for arm in ARMS[shift:] + ARMS[:shift]:
                engine = {"Claude": "claude-code", "Codex": "codex"}.get(arm, config["engine"])
                rows.append(
                    {
                        "id": f"{task}-{arm.lower()}-{rep}",
                        "task": task,
                        "arm": arm,
                        "rep": rep,
                        "engine": engine,
                        "model": config["models"][engine],
                        "status": "infra",
                        "tokens": None,
                        "cost": None,
                        "seconds": None,
                        "error": "Trial did not complete",
                    }
                )
    assert len({r["id"] for r in rows}) == len(rows)
    return rows


def previous(args, config):
    if args.reference:
        return []
    stored = json.loads((args.baseline or BASELINE).read_text())
    if stored.get("versions", {}).get("task manifest SHA256") != fingerprint(TASKS):
        raise ValueError("Task manifest changed. Select a matching --baseline or --reference")
    if stored["config"] != config:
        raise ValueError("Baseline conditions differ. Select a matching --baseline or --reference")
    if not stored["trials"]:
        raise ValueError("Empty baseline")
    return stored["trials"]


def schedule(rows, selected, config, tools, root):
    common = {
        "limit": config["limit"],
        "spend": config["spend"],
        "effort": config["effort"],
        "name": output("git", "config", "user.name"),
        "email": output("git", "config", "user.email"),
    }
    assert common["name"] and common["email"]
    assert len(rows) == len(selected) * config["reps"] * len(ARMS)
    with ThreadPoolExecutor(config["jobs"]) as pool:
        pending = {}
        for index, row in enumerate(rows):
            spec, prompt = selected[row["task"]]
            params = dict(
                common,
                arm=row["arm"],
                engine=row["engine"],
                model=row["model"],
                prompt=prompt,
                rates=config["prices"][row["engine"]],
            )
            future = pool.submit(trial, row.copy(), spec, params, tools, root)
            pending[future] = index
        for number, future in enumerate(as_completed(pending), 1):
            row = rows[pending[future]] = future.result()
            print(
                f"{number}/{len(rows)} {row['id']} {row['status']} {row['seconds']}s "
                f"{row['error']}",
                flush=True,
            )


def forecast(rows, config):
    # Planning workload per trial, separate from reported CLI usage.
    counts = (40000, 12000, 500000, 35000)
    expected = (
        sum(sum(n * p for n, p in zip(counts, config["prices"][r["engine"]])) for r in rows) / 1e6
    )
    ceiling = len(rows) * config["spend"]
    print(
        f"{len(rows)} trials, {config['jobs']} concurrent, {config['limit']}s per agent. "
        f"Expected ~${min(expected, ceiling):.2f} list equivalent. "
        f"Estimated stops total ${ceiling:.2f}, in-flight calls can overshoot.",
        flush=True,
    )


def main():
    args = arguments()
    selected = tasks(args)
    config = settings(args, selected)
    rows = matrix(config)
    forecast(rows, config)
    baseline = previous(args, config)
    if args.plan:
        return 0
    for path in (".claude/.credentials.json", ".codex/auth.json"):
        if not (Path.home() / path).is_file():
            raise FileNotFoundError(f"Missing subscription login ~/{path}")
    subprocess.run(["docker", "info"], check=True, stdout=subprocess.DEVNULL)
    os.umask(0o077)
    args.out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as tmp:
        tools = Path(tmp) / "tools"
        tools.mkdir()
        versions = stage(tools, args.agora, args.pneuma)
        for name, revision in (("agora", args.agora_revision), ("pneuma", args.pneuma_revision)):
            if revision:
                versions[name + " revision"] = revision
        versions["task manifest SHA256"] = fingerprint(TASKS)
        versions["started UTC"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        run = {"config": config, "versions": versions, "trials": rows, "baseline": baseline}
        (args.out / "plan.json").write_text(json.dumps(run, indent=2))
        start = time.monotonic()
        with provider_proxy(tools):
            schedule(rows, selected, config, tools, args.out)
        run["seconds"] = round(time.monotonic() - start, 2)
    run["summary"], code = summarize(run)
    (args.out / "results.json").write_text(
        json.dumps({k: v for k, v in run.items() if k != "baseline"}, indent=2) + "\n"
    )
    print(run["summary"], flush=True)
    render(run, args.out)
    print(args.out / "report.html")
    return code


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f"Release benchmark failed: {exc}", file=sys.stderr)
        raise SystemExit(2) from exc
