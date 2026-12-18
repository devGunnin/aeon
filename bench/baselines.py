"""Compare a bench run with the pinned release baselines in baselines.json.

    python3 bench/baselines.py results.json

The unit is the task. For each model and arm in the run, take the mean partial
credit (checks passed / checks total) per task, subtract the baseline's, and ask
whether the average drop is larger than chance. The test is exact: flip the sign
of every nonzero task difference in all ways and count how often the average is
at least as low as the one observed. One-sided, 5%. No random draws, so the
verdict is reproducible. The p-values are nominal: the baseline is the best of
several runs, so a later run tends to land below it, and testing it again against
the same baseline does not remove that. A p <= 5% flags a drop to investigate, not a
confirmed regression. Arms, tasks and trials with nothing to compare against, missing
repetitions and protocol differences are warnings, and the result is then labeled
exploratory. Exit 1 only for a flag, otherwise 0. run.py runs this after a release bench.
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


def protocol(run, entry):
    """Differences between how the run and the baseline were made, as warnings."""
    seen, notes = run.get("versions") or {}, []
    native = entry["native"]["cli"].split()[0].removesuffix("-cli")
    wanted = [(f"{native} CLI sha256", seen.get(f"{native} SHA256"), entry["native"]["sha256"])]
    for name in ("aeon", "tau"):
        if entry["arm"].lower() in ("aeon", "tau") and (entry.get(name) or {}).get("commit"):
            wanted.append((f"{name} revision", seen.get(f"{name} revision"), entry[name]["commit"]))
    for label, got, want in wanted:
        if got is None:
            notes.append(f"{label} not recorded in the run")
        elif not (got.startswith(want) or want.startswith(got)):
            notes.append(f"{label} differs ({got[:12]} vs baseline {want[:12]})")
    return notes


def compare(entry, rows, notes=()):
    """Compare one arm's trials with its baseline entry. Returns (lines, code).

    Whatever cannot be compared is left out and named in a warning, and the result is
    then labeled exploratory. The p-values are nominal: the baseline is the best of
    several runs, so they are optimistic against any later run. Only a nominal
    p <= 5% returns 1, as a reason to investigate.
    """
    label = entry["id"]
    old, old_total = task_means(entry["trials"])
    old_reps = Counter(r["task"] for r in entry["trials"])
    # Exploratory tasks are not baselined, so their failures do not matter here.
    rows = [r for r in rows if r.get("task") in old]
    stopped = ("spend", "timeout")  # they may never reach the verifier and score zero checks
    kept, broken, changed = [], set(), set()
    for r in rows:
        total = r.get("checks_total") or old_total[r["task"]]
        if r.get("status") in ("error", "infra") or (
            r.get("status") not in stopped and not isinstance(r.get("checks_passed"), int)
        ):
            broken.add(r["task"])
        elif total != old_total[r["task"]]:
            changed.add(r["task"])
        else:
            kept.append(dict(r, checks_total=total, checks_passed=r.get("checks_passed") or 0))
    kept = [r for r in kept if r["task"] not in broken | changed]
    warnings = list(notes)
    if broken:
        warnings.append(f"error, infra or unscored trials on {sorted(broken)}")
    if changed:
        warnings.append(f"verifier check counts differ from the baseline on {sorted(changed)}")
    now, _ = task_means(kept)
    absent = sorted(old.keys() - now.keys() - broken - changed)
    if absent:
        warnings.append(f"the run has no trials for {absent}")
    reps = Counter(r["task"] for r in kept)
    short = {t: f"{reps[t]} vs {old_reps[t]}" for t in sorted(now) if reps[t] != old_reps[t]}
    if short:
        warnings.append(f"repetitions per task, run vs baseline: {short}")
    lines = [f"{label}: WARNING, {w}" for w in warnings]
    if not now:
        return [*lines, f"{label}: no task could be compared with the baseline"], 0
    deltas = [now[t] - old[t] for t in sorted(now)]
    worse, better = sign_flip_p(deltas)
    mean = float(sum(deltas) / len(deltas))
    moved = sum(1 for d in deltas if d)
    old_rows = [r for r in entry["trials"] if r["task"] in now]
    passes = [f"{sum(r['status'] == 'pass' for r in x)}/{len(x)}" for x in (kept, old_rows)]
    cost = [sum(r.get("cost") or 0 for r in x) for x in (kept, old_rows)]
    exploratory = " EXPLORATORY: partial or mismatched comparison." if warnings else ""
    lines.append(
        f"{label} ({entry['model']} {entry['arm']}) vs baseline run #{entry['run']['id']}:"
        f" mean partial credit per task {mean:+.4f} over {len(deltas)} of {len(old)} tasks,"
        f" {moved} changed, nominal one-sided p(drop)={float(worse):.4f} p(gain)={float(better):.4f}"
        f" | binary passes {passes[0]} vs {passes[1]} | cost ${cost[0]:.2f} vs ${cost[1]:.2f}"
        " (passes and cost are not tested)"
    )
    if worse <= ALPHA:
        verdict = (
            "FLAG: nominal p<=0.05 against a best-of-N baseline. A reason to investigate,"
            " not a confirmed regression."
        )
        return [*lines, f"  {verdict}{exploratory}"], 1
    note = "nominal gain" if better <= ALPHA else "no flag"
    if moved < 5:
        note += f" (only {moved} tasks changed, too few to flag a drop)"
    return [*lines, f"  {note}.{exploratory}"], 0


def check(run, data):
    """Compare every model, arm and effort that has a baseline. Returns (lines, code).

    A problem in one arm's comparison becomes a warning. It never hides the others.
    """
    lines, code = [], 0
    manifest = (run.get("versions") or {}).get("task manifest SHA256")
    if manifest not in (None, data["grader"]["task_manifest_sha256"]):
        return [
            "WARNING: the task manifest differs from the baselines', so nothing was compared"
        ], 0
    if manifest is None:
        lines.append("WARNING: the run does not record its task manifest, so it was not verified")
    submission = (run.get("config") or {}).get("submission")
    if submission and submission != data["grader"]["selector"]:
        lines.append(
            f"WARNING: submission selector {submission} differs from the baselines'"
            f" {data['grader']['selector']} (see BASELINES.md)"
        )
    groups = defaultdict(list)
    for row in run["trials"]:
        groups[row.get("model"), row.get("arm"), row.get("effort")].append(row)
    entries = {(e["model"], e["arm"], e["effort"]): e for e in data["entries"]}
    for key in sorted(groups, key=str):
        entry = entries.get(key)
        if entry is None:
            model, arm, effort = key
            lines.append(
                f"WARNING: no pinned baseline for {model} {arm} at {effort} effort,"
                " left out of the noise comparison"
            )
            continue
        try:
            text, arm_code = compare(entry, groups[key], protocol(run, entry))
        except Exception as exc:  # noqa: BLE001 - an optional comparison must not stop a run
            text, arm_code = [f"{entry['id']}: WARNING, comparison unavailable ({exc!r})"], 0
        lines.extend(text)
        code = max(code, arm_code)
    return (lines if groups else [*lines, "WARNING: no trials to compare"]), code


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
