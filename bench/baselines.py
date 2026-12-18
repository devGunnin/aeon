"""Compare a bench run with the pinned release baselines in baselines.json.

    python3 bench/baselines.py results.json

The unit is the task. For each model and arm in the run, take the mean partial
credit (checks passed / checks total) per task, subtract the baseline's, and ask
whether the average drop is larger than chance. The test is exact: flip the sign
of every nonzero task difference in all ways and count how often the average is
at least as low as the one observed. One-sided, 5%. No random draws, so the
verdict is reproducible. Arms, tasks and trials with nothing to compare against
are left out with a warning, never refused. Exit 1 only for a significant drop,
otherwise 0. run.py runs this after a release bench.
"""

import argparse
import json
import sys
from collections import Counter, defaultdict
from fractions import Fraction
from pathlib import Path

from gate import _check_score

DATA = Path(__file__).with_name("baselines.json")
ALPHA = Fraction(1, 20)
MAX_TASKS = 20


def task_means(rows):
    """Mean partial credit per task, with the verifier's denominator."""
    credit, totals = defaultdict(list), {}
    for row in rows:
        if totals.setdefault(row["task"], row["checks_total"]) != row["checks_total"]:
            raise ValueError(f"verifier checks changed for {row['task']}")
        credit[row["task"]].append(Fraction(_check_score(row), row["checks_total"]))
    return {task: sum(v) / len(v) for task, v in credit.items()}, totals


def sign_flip_p(deltas):
    """Exact one-sided p-values (worse, better) for the mean of paired differences."""
    nonzero = [d for d in deltas if d]
    if len(nonzero) > MAX_TASKS:
        raise ValueError(f"at most {MAX_TASKS} tasks with a difference are supported")
    if not nonzero:
        return Fraction(1), Fraction(1)
    sums = Counter({Fraction(0): 1})
    for d in nonzero:
        step = Counter()
        for total, count in sums.items():
            step[total + d] += count
            step[total - d] += count
        sums = step
    observed, flips = sum(nonzero), 2 ** len(nonzero)
    return (
        Fraction(sum(c for s, c in sums.items() if s <= observed), flips),
        Fraction(sum(c for s, c in sums.items() if s >= observed), flips),
    )


def compare(entry, rows):
    """Compare one arm's trials with its baseline entry. Returns (lines, code).

    Tasks that cannot be compared are left out and named in a warning. The
    comparison never fails for that reason. Only a significant drop returns 1.
    """
    label = entry["id"]
    old, old_total = task_means(entry["trials"])
    # Exploratory tasks are not baselined, so their failures do not matter here.
    rows = [r for r in rows if r["task"] in old]
    # A spend or timeout stop may never reach the verifier. It scores zero checks.
    rows = [dict(r, checks_total=r.get("checks_total") or old_total[r["task"]]) for r in rows]
    warnings = []
    broken = {r["task"] for r in rows if r["status"] in ("error", "infra")}
    if broken:
        warnings.append(f"error or infra trials on {sorted(broken)}")
    changed = {r["task"] for r in rows if r["checks_total"] != old_total[r["task"]]}
    if changed:
        warnings.append(f"verifier check counts differ from the baseline on {sorted(changed)}")
    kept = [r for r in rows if r["task"] not in broken | changed]
    absent = sorted(old.keys() - {r["task"] for r in rows})
    if absent:
        warnings.append(f"the run has no trials for {absent}")
    now, _ = task_means(kept)
    left_out = sorted(old.keys() - now.keys())
    lines = []
    if left_out:
        lines.append(f"{label}: WARNING, {len(left_out)} of {len(old)} baseline tasks left out")
        lines.extend(f"  {w}" for w in warnings)
    if not now:
        return [*lines, f"{label}: no task could be compared with the baseline"], 0
    deltas = [now[t] - old[t] for t in sorted(now)]
    worse, better = sign_flip_p(deltas)
    mean = float(sum(deltas) / len(deltas))
    moved = sum(1 for d in deltas if d)
    old_rows = [r for r in entry["trials"] if r["task"] in now]
    passes = [f"{sum(r['reward'] >= 1 for r in x)}/{len(x)}" for x in (kept, old_rows)]
    cost = [sum(r["cost"] or 0 for r in x) for x in (kept, old_rows)]
    lines.append(
        f"{label} ({entry['model']} {entry['arm']}) vs baseline run #{entry['run']['id']}:"
        f" mean partial credit per task {mean:+.4f} over {len(deltas)} tasks,"
        f" {moved} changed, one-sided p(drop)={float(worse):.4f} p(gain)={float(better):.4f}"
        f" | binary passes {passes[0]} vs {passes[1]} | cost ${cost[0]:.2f} vs ${cost[1]:.2f}"
        " (passes and cost are not tested)"
    )
    if worse <= ALPHA:
        return [*lines, "  DROP: the loss is larger than noise"], 1
    note = "gain beyond noise" if better <= ALPHA else "within noise"
    if moved < 5:
        note += f" (only {moved} tasks changed, so a drop could not be detected yet)"
    return [*lines, f"  {note}"], 0


def check(run, data):
    """Compare every model, arm and effort that has a baseline. Returns (lines, code)."""
    groups = defaultdict(list)
    for row in run["trials"]:
        groups[row["model"], row["arm"], row.get("effort")].append(row)
    entries = {(e["model"], e["arm"], e["effort"]): e for e in data["entries"]}
    lines, code = [], 0
    for key in sorted(groups, key=str):
        entry = entries.get(key)
        if entry is None:
            model, arm, effort = key
            lines.append(
                f"WARNING: no pinned baseline for {model} {arm} at {effort} effort,"
                " left out of the noise comparison"
            )
            continue
        text, arm_code = compare(entry, groups[key])
        lines.extend(text)
        code = max(code, arm_code)
    return lines or ["WARNING: no trials to compare"], code


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("results", type=Path, help="results.json written by run.py")
    parser.add_argument("--data", type=Path, default=DATA)
    args = parser.parse_args()
    lines, code = check(json.loads(args.results.read_text()), json.loads(args.data.read_text()))
    print("\n".join(lines))
    sys.exit(code)


if __name__ == "__main__":
    main()
