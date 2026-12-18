#!/usr/bin/env python3
"""Manual release benchmark. Run from the repository root on a Linux Docker host."""

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

import tomllib
from baselines import check as check_pinned
from bundle import HERE, executable, fingerprint, output, stage
from egress import provider_proxy
from gate import require_signal, summarize
from prompt_probe import probe
from report import render
from trial import LOGINS, trial

TASKS = HERE / "tasks.json"
BASELINE = HERE / "baselines.json"
DEFAULT_MODELS = {"claude-code": "claude-haiku-5-5", "codex": "gpt-6.2-sol"}
ARMS = ("Aeon", "Tau", "Claude", "Codex")
# Keep the historical tasks selectable. See tasks.md for the untouched controls.
EXPLORATORY = {"risk-scorer-replay", "photonic-waveguide-routing", "wal-recovery-ordering"}


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dataset", type=Path, required=True, help="Harbor's terminal-bench folder"
    )
    parser.add_argument("--out", type=Path, default=HERE / "runs" / time.strftime("%Y%m%d-%H%M%S"))
    parser.add_argument("--tau", default="tau")
    parser.add_argument("--aeon", default="target/release/aeon")
    parser.add_argument("--aeon-revision", help="Source revision of the supplied Aeon binary")
    parser.add_argument("--tau-revision", help="Source revision of the supplied Tau binary")
    parser.add_argument(
        "--engine",
        choices=DEFAULT_MODELS,
        default="claude-code",
        help="Engine for both Aeon and Tau",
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
    parser.add_argument(
        "--spend",
        type=float,
        default=0.50,
        help="Stop each trial at this USD estimate using shared token rates (default %(default)s)",
    )
    parser.add_argument("--jobs", type=int, default=10)
    parser.add_argument("--reps", type=int, default=2)
    names = list(json.loads(TASKS.read_text()))
    parser.add_argument("--task", action="append", choices=names)
    series = parser.add_mutually_exclusive_group()
    series.add_argument("--baseline", type=Path)
    series.add_argument("--reference", action="store_true", help="Explicitly start a new series")
    series.add_argument(
        "--prompt-pair",
        nargs="?",
        choices=("aeon", "tau"),
        const="aeon",
        help="Compare a wrapper with and without the vendor base (default wrapper: aeon)",
    )
    parser.add_argument(
        "--plan", action="store_true", help="Check tasks and forecast without running"
    )
    return validate_args(parser, names)


def validate_args(parser, names):
    args = parser.parse_args()
    if min(args.reps, args.jobs) < 1 or not math.isfinite(args.spend) or args.spend <= 0:
        parser.error("Spend, jobs and reps must be positive and finite")
    for rates in (args.claude_rates, args.codex_rates):
        if rates and not all(math.isfinite(n) and n > 0 for n in rates):
            parser.error("Token prices must be positive and finite")
    if args.task and len(set(args.task)) != len(args.task):
        parser.error("Task selection contains duplicates")
    if not args.task:
        args.task = [name for name in names if name not in EXPLORATORY]
    return args


def task_prompt(instruction):
    allowance = "You have 28800 seconds to complete this task. "
    if instruction.count(allowance) != 1:
        raise ValueError("Unexpected Terminal-Bench time allowance")
    relative = re.sub(r"/app(/|(?=`))", r".\1", instruction.replace(allowance, ""))
    assert relative.strip() and allowance not in relative
    return (
        "Complete the task in repository 'task'. Work unattended. Do not ask clarifying "
        "questions. Make reasonable decisions, implement the solution and verify it. "
        "Resolve repository paths from the root of your own working copy. Leave the deliverables "
        "in that working copy. Use the configured model and effort for any helpers.\n\n" + relative
    )


def tasks(args):
    lock = json.loads(TASKS.read_text())
    selected = {}
    for name in args.task:
        path = args.dataset / name
        for file, expected in lock[name].items():
            if fingerprint(path / file) != expected:
                raise ValueError(f"{name}/{file} does not match Terminal-Bench 4.1.0")
        spec = tomllib.loads((path / "task.toml").read_text())
        assert spec["task"]["name"] == f"terminal-bench/{name}"
        assert spec["verifier"]["environment_mode"] == "separate"
        selected[name] = spec, task_prompt((path / "instruction.md").read_text())
    return selected


def settings(args, selected):
    models = {"claude-code": args.claude_model, "codex": args.codex_model}
    prices = {}
    for engine, model in models.items():
        rates = args.claude_rates if engine == "claude-code" else args.codex_rates
        if rates:
            prices[engine] = rates
        elif model == DEFAULT_MODELS[engine]:
            prices[engine] = [0.1, 0.5, 0.01, 0.2]
        else:
            raise ValueError(f"Supply --{engine.removesuffix('-code')}-rates for {model}")
    assert selected and all(models.values())
    assert args.engine in models
    return {
        **({"prompt_pair": True, "pair_arm": args.prompt_pair.title()} if args.prompt_pair else {}),
        "dataset": "Terminal-Bench 4.1.0",
        "submission": "working-copy-v4",
        "tasks": list(selected),
        "engine": args.engine,
        "models": models,
        "prices": prices,
        "spend_rates": [max(pair) for pair in zip(*prices.values(), strict=True)],
        "effort": args.effort,
        "prompt SHA256": {
            name: hashlib.sha256(prompt.encode()).hexdigest()
            for name, (_, prompt) in selected.items()
        },
        "spend": args.spend,
        "reps": args.reps,
        "jobs": args.jobs,
    }


def matrix(config):
    assert config["reps"] >= 1 and config["tasks"]
    pair = config.get("pair_arm")
    arms = (pair, f"{pair}-noprompt") if pair else ARMS
    rows = []
    for rep in range(1, config["reps"] + 1):
        for index, task in enumerate(config["tasks"]):
            shift = (index + rep - 1) % len(arms)
            for arm in arms[shift:] + arms[:shift]:
                engine = {"Claude": "claude-code", "Codex": "codex"}.get(arm, config["engine"])
                rows.append(
                    {
                        "id": f"{task}-{arm.lower()}-{rep}",
                        "task": task,
                        "panel": "exploratory" if task in EXPLORATORY else "scored",
                        "arm": arm,
                        "rep": rep,
                        "engine": engine,
                        "model": config["models"][engine],
                        "effort": config["effort"],
                        "status": "infra",
                        "tokens": None,
                        "cost": None,
                        "seconds": None,
                        "error": "Trial did not complete",
                    }
                )
                if pair:
                    rows[-1]["prompt_mode"] = "default" if arm == pair else "noprompt"
    assert len({r["id"] for r in rows}) == len(rows)
    return rows


def pinned(args, config):
    """The release baselines in baselines.json and warnings for what they cannot cover.

    Nothing here refuses a run. A focused run, a new model or effort or a changed
    manifest still proceeds, and the report names what was left out of the comparison.
    """
    if args.reference or args.prompt_pair or args.baseline:
        return None, []
    try:
        return load_pinned(config)
    except Exception as exc:  # noqa: BLE001 - the optional comparison must never block a launch
        return None, [f"WARNING: pinned baselines unavailable, nothing is compared: {exc!r}"]


def load_pinned(config):
    data = json.loads(BASELINE.read_text())
    if data["grader"]["task_manifest_sha256"] != fingerprint(TASKS):
        return None, [
            (
                "WARNING: the task manifest differs from the one the baselines were measured on,"
                " so no arm is compared with a pinned baseline"
            )
        ]
    entries = {(e["model"], e["arm"], e["effort"]): e for e in data["entries"]}
    notes = []
    for model, arm, effort in sorted({(r["model"], r["arm"], r["effort"]) for r in matrix(config)}):
        entry = entries.get((model, arm, effort))
        if entry is None:
            notes.append(
                f"WARNING: no pinned baseline for {model} {arm} at {effort} effort,"
                " left out of the noise comparison"
            )
            continue
        missing = {r["task"] for r in entry["trials"]} - set(config["tasks"])
        if missing:
            notes.append(
                f"WARNING: {model} {arm} baseline tasks not in this plan, left out of the"
                f" noise comparison: {sorted(missing)}"
            )
    return data, notes


def with_pinned(run, pins, notes, code):
    """Append the pinned-baseline verdict to the gate's summary and exit code."""
    try:
        lines, pin_code = check_pinned(run, pins) if pins else (notes, 0)
    except Exception as exc:  # noqa: BLE001 - results must be saved even if this fails
        lines, pin_code = [*notes, f"WARNING: pinned comparison unavailable: {exc!r}"], 0
    # The gate has no stored run here. The pinned comparison replaces its verdict line.
    summary = run["summary"].replace("\nRegressions: no stored baseline", "")
    summary += "\nPinned baselines (BASELINES.md):\n" + "\n".join(lines)
    return summary, max(code, pin_code)


def previous(args, config):
    if args.reference or args.prompt_pair or not args.baseline:
        return []
    stored = json.loads(args.baseline.read_text())
    if stored.get("versions", {}).get("task manifest SHA256") != fingerprint(TASKS):
        raise ValueError("Task manifest changed. Select a matching --baseline or --reference")
    if stored["config"] != config:
        raise ValueError("Baseline conditions differ. Select a matching --baseline or --reference")
    # Older references recorded the requested effort only in the run config.
    for row in stored["trials"]:
        row.setdefault("effort", stored["config"]["effort"])
    fields = ("task", "arm", "rep", "engine", "model", "effort")
    expected = [tuple(row[key] for key in fields) for row in matrix(config)]
    actual = [tuple(row[key] for key in fields) for row in stored["trials"]]
    if sorted(actual) != sorted(expected):
        raise ValueError("Baseline differs from planned trial pairs and models or selected effort")
    summary, code = summarize(dict(stored, baseline=[]))
    if code:
        raise ValueError(f"Invalid baseline: {summary}")
    require_signal(stored["trials"], ARMS)
    for name in ("claude", "codex", "git"):
        if stored["versions"].get(name + " SHA256") != fingerprint(executable(name)):
            raise ValueError(f"Baseline {name} binary differs. Start a new reference series")
    return stored["trials"]


def schedule(rows, selected, config, tools, root):
    common = {
        "spend": config["spend"],
        "rates": config["spend_rates"],
        "name": output("git", "config", "user.name"),
        "email": output("git", "config", "user.email"),
    }
    assert common["name"] and common["email"]
    arm_count = 2 if config.get("prompt_pair") else len(ARMS)
    assert len(rows) == len(selected) * config["reps"] * arm_count
    with ThreadPoolExecutor(config["jobs"]) as pool:
        pending = {}
        for index, row in enumerate(rows):
            spec, prompt = selected[row["task"]]
            params = dict(
                common,
                arm=config.get("pair_arm", row["arm"]),
                engine=row["engine"],
                model=row["model"],
                effort=row["effort"],
                prompt=prompt,
            )
            if config.get("prompt_pair"):
                params["prompt_mode"] = row["prompt_mode"]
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
    if not math.isfinite(expected) or not math.isfinite(ceiling):
        raise ValueError("Trial prices or spend exceed the forecast range")
    assert expected > 0 and ceiling > 0
    print(
        f"{len(rows)} trials, {config['jobs']} concurrent, no agent deadline. "
        f"Expected ~${min(expected, ceiling):.2f} list equivalent. "
        f"Shared token-rate stop ${config['spend']:g}/trial (${ceiling:.2f} total), "
        "in-flight calls can overshoot.",
        flush=True,
    )


def run_series(args, run, tools, selected):
    config = run["config"]
    assert run["trials"] and selected
    assert bool(args.prompt_pair) == config.get("prompt_pair", False)
    assert not args.prompt_pair or config["pair_arm"] == args.prompt_pair.title()
    plan = args.out / "plan.json"
    plan.write_text(json.dumps(run, indent=2))
    if args.prompt_pair:
        engine = config["engine"]
        run["prompt_probe"] = probe(
            tools, engine, config["models"][engine], config["effort"], args.out
        )
        for row in run["trials"]:
            row["probe_base_sha256"] = run["prompt_probe"]["removed_sha256"]
            if engine == "claude-code":
                row["probe_identity_sha256"] = run["prompt_probe"]["identity_sha256"]
                row["probe_tools_sha256"] = run["prompt_probe"]["tools_sha256"]
                row["probe_available_sha256"] = run["prompt_probe"]["available_sha256"]
                row["probe_tool_catalog"] = run["prompt_probe"]["tool_catalog"]
        plan.write_text(json.dumps(run, indent=2))
    start = time.monotonic()
    with provider_proxy(tools):
        schedule(run["trials"], selected, config, tools, args.out)
    run["seconds"] = round(time.monotonic() - start, 2)


def main():
    args = arguments()
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    if not args.plan and (event.startswith("pull_request") or event in ("merge_group", "push")):
        raise ValueError("Release benchmark disabled on pull requests, merge queues and pushes")
    selected = tasks(args)
    config = settings(args, selected)
    rows = matrix(config)
    if args.prompt_pair:
        print(
            f"Exploratory {args.prompt_pair.title()} default vs noprompt ({args.engine}). "
            "Live prompts unverified."
        )
    forecast(rows, config)
    pins, notes = pinned(args, config)
    print("\n".join(notes), flush=True)
    if args.plan:
        previous(args, config)
        return 0
    baseline = previous(args, config)
    for engine in {row["engine"] for row in rows}:
        login = Path.home() / LOGINS[engine]
        if not login.is_file() or not login.stat().st_size:
            hint = " (use claude setup-token)" if engine == "claude-code" else ""
            raise FileNotFoundError(f"Missing or empty subscription login {login}{hint}")
    subprocess.run(["docker", "info"], check=True, stdout=subprocess.DEVNULL)
    os.umask(0o077)
    args.out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as tmp:
        tools = Path(tmp) / "tools"
        tools.mkdir()
        versions = stage(tools, args.aeon, args.tau)
        for name, revision in (("aeon", args.aeon_revision), ("tau", args.tau_revision)):
            if revision:
                versions[name + " revision"] = revision
        versions["task manifest SHA256"] = fingerprint(TASKS)
        versions["started UTC"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        run = {"config": config, "versions": versions, "trials": rows, "baseline": baseline}
        run_series(args, run, tools, selected)
    run["summary"], code = summarize(run)
    if pins or notes:
        run["summary"], code = with_pinned(run, pins, notes, code)
    if args.prompt_pair:
        run["summary"] = run["prompt_probe"]["scope"] + "\n" + run["summary"]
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
    except (
        OSError,
        KeyError,
        TypeError,
        ValueError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as exc:
        print(f"Release benchmark failed: {exc}", file=sys.stderr)
        raise SystemExit(2) from exc
