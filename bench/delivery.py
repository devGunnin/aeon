"""Offline smoke preparation and delivery reports. No verifier or model calls."""

import contextlib
import json
import sqlite3
import subprocess
import sys
from pathlib import Path

from journal import registered_workers


def rate(n, total):
    return f"{n}/{total} ({n / total:.1%})" if total else "0/0 (n/a)"


def summary(rows):
    delegated = sum(row.get("delegated", False) for row in rows)
    delivered = sum(row.get("delivery") == "yes" for row in rows)
    unknown = [row["id"] for row in rows if row.get("delivery", "unknown") == "unknown"]
    return (
        f"delegated {rate(delegated, len(rows))}, branch delivery {rate(delivered, len(rows))}, "
        f"unknown {len(unknown)}" + (f" ({', '.join(unknown)})" if unknown else "")
    )


def panels(rows):
    for arm in ("Aeon", "Aeon-noprompt"):
        for panel in ("scored", "exploratory"):
            attempts = [r for r in rows if r["arm"] == arm and r.get("panel") == panel]
            if attempts:
                completed = [r for r in attempts if r.get("agent_status") == "finished"]
                yield f"{arm} {panel} completed {len(completed)} | {summary(completed)}"


def staged(case):
    """Compare the actual index against HEAD, including mode changes and deletions."""
    return subprocess.check_output(
        ["git", "diff", "--cached", "--raw", "--no-abbrev", "--no-renames", "-z"],
        cwd=case / "repo",
    )


def smoke(case):
    """One settled ordinary Aeon home per request, with independent expected files."""
    intent = (case / "intent").read_text().strip()
    if intent not in ("deliver", "draft", "report"):
        raise ValueError(f"Invalid smoke intent in {case}")
    home, repo = case / "home", case / "repo"
    workers = registered_workers(home / "bus.jsonl")
    with contextlib.closing(
        sqlite3.connect((home / "aeon.db").resolve().as_uri() + "?mode=ro", uri=True)
    ) as db:
        items = db.execute(
            "SELECT id, branch, commit_sha, start_sha FROM items WHERE repo='task'"
        ).fetchall()
    row = {"id": case.name, "intent": intent, "delegated": bool(workers)}
    row["commits"] = [tip for _, _, tip, _ in items if tip]
    if intent != "deliver":
        return row

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo)

    def files(folder):
        return {p.relative_to(folder): p.read_bytes() for p in folder.rglob("*") if p.is_file()}

    expected, preserved = files(case / "expected"), files(case / "preserve")
    if not expected or not preserved:
        raise ValueError(f"Missing expected changes or user edits in {case}")
    row["delivery"] = "no"
    saved = case / "staged"
    row["staged_preserved"] = saved.read_bytes() == staged(case) if saved.is_file() else None
    row["preserved"] = all(
        (repo / p).is_file() and (repo / p).read_bytes() == data for p, data in preserved.items()
    )
    row["preserved"] = row["preserved"] and row["staged_preserved"]
    for number, branch, tip, start in items:
        if tip and branch and f"item-{number}" in workers:
            head = git("for-each-ref", "--format=%(objectname)", f"refs/heads/{branch}")
            if head.decode().strip() != tip:
                continue
            changed = git(
                "diff", "--no-renames", "--diff-filter=AMT", "--name-only", "-z", start, tip
            ).split(b"\0")
            if all(
                bytes(p) in changed and git("show", f"{tip}:{p}") == data
                for p, data in expected.items()
            ):
                row["delivery"] = {True: "yes", False: "no", None: "unknown"}[row["preserved"]]
    return row


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "prepare":
        for case in map(Path, sys.argv[2:]):
            state = staged(case)
            with (case / "staged").open("xb") as output:
                output.write(state)
    elif len(sys.argv) >= 3 and sys.argv[1] == "smoke":
        cases = [smoke(Path(path)) for path in sys.argv[2:]]
        for case in cases:
            print(json.dumps(case))
        print("Ordinary Aeon |", summary([r for r in cases if r["intent"] == "deliver"]))
    elif len(sys.argv) == 4 and sys.argv[1] == "review":
        rows = json.loads(Path(sys.argv[2]).read_text())["trials"]
        decisions = json.loads(Path(sys.argv[3]).read_text())
        for row in rows:
            if row.get("delivery") == "unknown" and row["id"] in decisions:
                answer = decisions.pop(row["id"])
                if answer not in ("yes", "no"):
                    raise ValueError("Expected yes or no")
                row["delivery"] = answer
        if decisions:
            raise ValueError(f"Unmatched review decisions: {list(decisions)}")
        print(*panels(rows), sep="\n")
    else:
        sys.exit(
            "Usage: delivery.py prepare CASE... | smoke CASE... | review results.json decisions.json"
        )
