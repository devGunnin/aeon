from collections import Counter, defaultdict
from fractions import Fraction
from math import comb, fsum, isfinite

STATUSES = ("pass", "fail", "timeout", "spend", "error", "infra")
ALPHA = Fraction(1, 20)


def _trial_index(trials):
    return {(trial["arm"], trial["task"], trial["rep"]): trial for trial in trials}


def _trial_issues(label, trials, index):
    assert bool(index) == bool(trials)
    assert len(index) <= len(trials)
    counts = Counter(trial["status"] for trial in trials)
    unexpected = counts.keys() - set(STATUSES)
    if unexpected:
        raise ValueError(f"{label} has unknown trial statuses: {sorted(unexpected)}")

    issues = []
    duplicates = len(trials) - len(index)
    if duplicates:
        issues.append(f"{label} has {duplicates} duplicate trial keys")
    if counts["error"] or counts["infra"]:
        issues.append(f"{label} has {counts['error']} error, {counts['infra']} infra")
    return issues


def _arm_summary(arm, trials):
    assert trials
    assert all(trial["arm"] == arm for trial in trials)
    counts = Counter(trial["status"] for trial in trials)
    total = len(trials)
    graded = [r for r in trials if r["status"] not in ("infra", "error")]
    passed = counts["pass"]
    binary = f"{passed}/{len(graded)} ({passed / len(graded):.1%})" if graded else "unknown"
    checks = "unknown"
    if graded and not _check_issues(graded):
        possible = sum(row["checks_total"] for row in graded)
        earned = sum(_check_score(row) for row in graded)
        checks = f"{earned}/{possible} ({earned / possible:.1%})"
    if len(graded) < total:
        checks += " (incomplete)"
    outcomes = ", ".join(f"{status} {counts[status]}" for status in STATUSES[1:])
    costs = [trial["cost"] for trial in trials if trial["cost"] is not None]
    tokens = [trial["tokens"] for trial in trials if trial["tokens"] is not None]
    cost = f"${fsum(costs):.6f} known, {total - len(costs)} unknown" if costs else "unknown"
    usage = f"{sum(tokens):,} known, {total - len(tokens)} unknown" if tokens else "unknown"
    return f"{arm}: pass {binary}, {outcomes} | checks {checks} | cost {cost} | tokens {usage}"


def _adjusted_p(worse, better, comparisons):
    assert worse >= 0 and better >= 0
    assert comparisons >= 1
    if worse == 0:
        return Fraction(1)

    total = worse + better
    tail = sum(comb(total, k) for k in range(better + 1))
    return min(Fraction(1), Fraction(tail * comparisons, 2**total))


def _check_score(row):
    if row["status"] in ("spend", "timeout"):
        return 0
    return row["checks_passed"]


def require_signal(trials, arms):
    """Even a complete loss of partial credit must be detectable."""
    assert trials and arms
    for arm in arms:
        positive = {r["task"] for r in trials if r["arm"] == arm and _check_score(r) > 0}
        if _adjusted_p(len(positive), 0, 3 * len(arms)) > ALPHA:
            raise ValueError(
                f"{arm} baseline has too few tasks with credit ({len(positive)}) "
                "to detect even a total loss. Use --reference for exploratory runs."
            )


def _task_votes(current, baseline):
    assert current and current.keys() == baseline.keys()
    pairs = defaultdict(list)
    for key, row in current.items():
        arm, task, _ = key
        pairs[arm, task].append((row, baseline[key]))

    quality = defaultdict(Counter)
    checks = defaultdict(Counter)
    latency = defaultdict(Counter)
    for (arm, _), trials in pairs.items():
        change = sum((now["status"] == "pass") - (old["status"] == "pass") for now, old in trials)
        quality[arm][(change > 0) - (change < 0)] += 1
        # Equal denominators are checked before voting. Each task still has one vote.
        delta = sum(_check_score(now) - _check_score(old) for now, old in trials)
        checks[arm][(delta > 0) - (delta < 0)] += 1
        if change or any(row["status"] == "spend" for pair in trials for row in pair):
            continue
        seconds = fsum(now["seconds"] for now, _ in trials)
        previous = fsum(old["seconds"] for _, old in trials)
        assert seconds >= 0 and previous >= 0
        latency[arm][seconds > 1.25 * previous] += 1
    return quality, checks, latency


def _compare(current, baseline, arms):
    assert current.keys() == baseline.keys()
    assert set(arms) == {arm for arm, _, _ in current}
    votes, checks, latency = _task_votes(current, baseline)
    regressions = []
    comparisons = []
    tests = 3 * len(arms)
    for arm in arms:
        worse, better, tied = (votes[arm][sign] for sign in (-1, 1, 0))
        p_value = _adjusted_p(worse, better, tests)
        if p_value <= ALPHA:
            regressions.append(f"{arm} pass rate")
        fewer, more = checks[arm][-1], checks[arm][1]
        checks_p = _adjusted_p(fewer, more, tests)
        if checks_p <= ALPHA:
            regressions.append(f"{arm} verifier checks")
        slower, other = latency[arm][True], latency[arm][False]
        time_p = _adjusted_p(slower, other, tests)
        if time_p <= ALPHA:
            regressions.append(f"{arm} time")
        comparisons.append(
            f"{arm} vs baseline: {worse} worse, {better} better, {tied} tied tasks"
            f" (adjusted p={float(p_value):.6g})"
            f" | {fewer} tasks with fewer checks passed, {more} with more"
            f" (adjusted p={float(checks_p):.6g})"
            f" | >25% slower on {slower}/{slower + other} comparable tasks"
            f" (adjusted p={float(time_p):.6g})"
        )
    return regressions, comparisons


def _two_sided_p(better, worse):
    total = better + worse
    tail = sum(comb(total, k) for k in range(min(better, worse) + 1))
    return min(Fraction(1), Fraction(2 * tail, 2**total))


CAVEAT = (
    "12 tasks: a 10% check loss is flagged in ~41% of runs, identical builds"
    " land on NOT SHOWN ~63%, so this is no clearance"
)
METRICS = {
    "full passes": lambda row: int(row["status"] == "pass"),
    "checks": _check_score,
}


def _paired(trials, arm, control):
    """Return the slots scored in both arms by task, and the number scored in fewer."""
    index = _trial_index(trials)
    pairs = defaultdict(list)
    unscored = 0
    for (name, task, rep), row in index.items():
        other = index.get((control, task, rep))
        if name != arm or other is None:
            continue
        if {row["status"], other["status"]} & {"error", "infra"}:
            unscored += 1
        else:
            pairs[task].append((row, other))
    return pairs, unscored


def _votes(pairs, score):
    """Count the tasks where the first arm did better and worse."""
    deltas = [sum(score(row) - score(other) for row, other in rows) for rows in pairs.values()]
    return sum(delta > 0 for delta in deltas), sum(delta < 0 for delta in deltas)


def compare_arms(trials, arm, control):
    """Compare two arms of one run on the same model. Each task has one vote per metric."""
    pairs, unscored = _paired(trials, arm, control)
    parts = []
    verdicts = set()
    for label, score in METRICS.items():
        better, worse = _votes(pairs, score)
        p_value = min(Fraction(1), len(METRICS) * _two_sided_p(better, worse))
        tied = len(pairs) - better - worse
        parts.append(
            f"{label} {better} better, {worse} worse, {tied} tied (adjusted p={float(p_value):.3g})"
        )
        if p_value <= ALPHA:
            verdicts.add("helps" if better > worse else "hurts")
    verdict = "/".join(sorted(verdicts)) or "no detectable difference"
    return (
        f"{arm} vs {control} on the same model, by task: {' | '.join(parts)}"
        f" | {unscored} unscored pairs | {verdict}"
    )


def standings(trials):
    """Totals per arm over the slots already scored in every arm. Empty before the first."""
    slots = defaultdict(list)
    for row in trials:
        slots[row["task"], row["rep"]].append(row)
    matched = [
        rows for rows in slots.values() if not {row["status"] for row in rows} & {"error", "infra"}
    ]
    if not matched:
        return ""
    totals = defaultdict(Counter)
    for row in (row for rows in matched for row in rows):
        totals[row["arm"]].update(
            passes=int(row["status"] == "pass"),
            checks=_check_score(row),
            total=row["checks_total"],
        )
    arms = [
        f"{arm} {n['passes']}/{len(matched)} passes, {n['checks']}/{n['total']} checks"
        for arm, n in sorted(totals.items())
    ]
    return f"{len(matched)}/{len(slots)} slots scored in every arm | " + " | ".join(arms)


def release_bar(trials):
    """Is Aeon at least as good as the shipped build? Also return whether it clearly regressed."""
    pairs, unscored = _paired(trials, "Aeon", "Shipped")
    if not pairs:
        return "Release bar: no slots scored in both Aeon and Shipped", False
    parts = []
    lower = []
    regressed = []
    for label, score in METRICS.items():
        now = sum(score(row) for rows in pairs.values() for row, _ in rows)
        old = sum(score(other) for rows in pairs.values() for _, other in rows)
        better, worse = _votes(pairs, score)
        p_value = _adjusted_p(worse, better, len(METRICS))
        parts.append(f"{label} {now} vs {old} (worse on {worse} tasks, better on {better})")
        if now < old:
            lower.append(label)
        if p_value <= ALPHA:
            regressed.append(label)
    tasks = {row["task"] for row in trials if row["arm"] == "Aeon"}
    try:
        require_signal(trials, ["Shipped"])
        shipped_scores = True
    except ValueError:
        shipped_scores = False
    if regressed:
        verdict = f"NOT MET, clearly worse on {' and '.join(regressed)}"
    elif unscored or len(pairs) < len(tasks):
        verdict = f"INCOMPLETE, {unscored} unscored pairs and no verdict, rerun them"
    elif not shipped_scores:
        verdict = "NOT SHOWN, the shipped build earned too few checks to be a bar"
    elif lower:
        verdict = f"NOT SHOWN, lower on {' and '.join(lower)} by too little to rule out noise"
    else:
        verdict = "MET, not lower on either measure"
    if verdict.startswith(("MET", "NOT SHOWN")):
        verdict += f" | {CAVEAT}"
    missing = f" | provisional, {unscored} unscored pairs" if unscored and regressed else ""
    return (
        f"Release bar, Aeon vs Shipped: {' | '.join(parts)} | {verdict}{missing}",
        bool(regressed),
    )


def _check_issues(trials):
    sizes = {}
    for row in trials:
        if row["status"] in ("infra", "error"):
            continue
        seconds = row.get("seconds")
        if type(seconds) not in (int, float) or not isfinite(seconds) or seconds <= 0:
            return [f"invalid agent duration for {row['id']}"]
        passed, total = row.get("checks_passed"), row.get("checks_total")
        if (
            type(passed) is not int
            or type(total) is not int
            or not 0 <= passed <= total
            or not total
        ):
            return [f"invalid verifier counts for {row['id']}"]
        if row["status"] in ("pass", "fail") and (
            row.get("reward") != int(row["status"] == "pass") or (row["reward"] and passed != total)
        ):
            return [f"inconsistent reward for {row['id']}"]
        if sizes.setdefault(row["task"], total) != total:
            return [f"verifier checks changed for {row['task']}"]
    return []


def summarize(run) -> tuple[str, int]:
    """Report trial outcomes and gate on one-sided, paired task regressions."""
    seconds = run["seconds"]
    if not isfinite(seconds) or seconds < 0:
        raise ValueError("benchmark wall time must be finite and nonnegative")
    trials = run["trials"]
    baseline = run["baseline"]
    current_index = _trial_index(trials)
    baseline_index = _trial_index(baseline)
    issues = _trial_issues("run", trials, current_index)
    issues.extend(_trial_issues("baseline", baseline, baseline_index))
    issues.extend(_check_issues([*trials, *baseline]))
    if not trials:
        issues.append("no trials")
    if baseline:
        missing = len(baseline_index.keys() - current_index.keys())
        extra = len(current_index.keys() - baseline_index.keys())
        if missing or extra:
            issues.append(f"unpaired trials ({missing} baseline only, {extra} run only)")

    by_arm = defaultdict(list)
    for trial in trials:
        by_arm[trial["arm"]].append(trial)
    assert sum(len(arm_trials) for arm_trials in by_arm.values()) == len(trials)
    assert by_arm.keys() == {arm for arm, _, _ in current_index}
    arms = sorted(by_arm)
    lines = [f"Benchmark wall time: {seconds:.2f}s"]
    lines.extend(_arm_summary(arm, by_arm[arm]) for arm in arms)
    for row in run.get("prior_attempts", []):
        cost = "unknown" if row["cost"] is None else f"${row['cost']:.6f}"
        tokens = "unknown" if row["tokens"] is None else f"{row['tokens']:,}"
        lines.append(
            f"Earlier attempt {row['id']}: {row['status']}, rerun"
            f" | additional cost {cost} | tokens {tokens}"
        )

    for label, rows in (
        ("run", trials),
        ("baseline", baseline),
        ("prior", run.get("prior_attempts", [])),
    ):
        for row in rows:
            if row.get("settings_warning"):
                lines.append(
                    f"Warning: {label} {row['id']} agent settings: {row['settings_warning']}"
                )
    if issues:
        lines.append("Incomplete: " + " | ".join(issues))
        lines.append("Regressions: comparison unavailable")
        return "\n".join(lines), 2
    if not baseline:
        lines.append("Regressions: no stored baseline")
        return "\n".join(lines), 0

    regressions, comparisons = _compare(current_index, baseline_index, arms)
    lines.extend(comparisons)
    lines.append("Regressions at 5%: " + (", ".join(regressions) or "none"))
    return "\n".join(lines), int(bool(regressions))
