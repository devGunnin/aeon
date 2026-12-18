"""Replay saved cherry-pick handoffs through the submission selector, before and after.

Usage: python3 replay.py HOF2_HANDOFF.json RETRO2_EVIDENCE.json [BEFORE_REF]

Each saved handoff gives the item IDs, their shared recorded start, the declared paths
each worker wrote and which tip blobs matched. The script rebuilds that Git shape in a
temporary repository with stand-in bytes, because the graded files stay private. It
runs the selector at BEFORE_REF (default `ac26aa6`, working-copy-v2) and in this checkout.
Two more cases use the same shape: a control whose copied commit changes no declared file, and
a copy that was edited before its first commit.

Nothing here regrades a past trial. It shows what each selector would submit.
"""

import contextlib
import importlib.util
import json
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

BENCH = Path(__file__).resolve().parents[2]


def git(cwd, *args):
    return subprocess.check_output(["git", *args], cwd=cwd, text=True).strip()


def load_selector(ref):
    """The selector at REF, or this checkout's with None, under its own module name."""
    path = BENCH / "submission.py"
    if ref is not None:
        source = git(BENCH, "show", f"{ref}:bench/submission.py")
        path = Path(tempfile.mkdtemp()) / "submission_before.py"
        path.write_text(source + "\n")
    spec = importlib.util.spec_from_file_location(f"selector_{id(path)}", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def cases(hof_path, retro_path):
    hof = json.loads(Path(hof_path).read_text())
    writers = hof["selection"]["writers"]
    assert writers["1"] == writers["2"] and hof["submitted_diff_bytes"] == 0
    assert len({item["start_sha"] for item in hof["items"]}) == 1
    yield {
        "name": "#380 HOF 2",
        "saved": hof["selection"],
        "declared": writers["1"],
        "copied": True,
    }

    retro = json.loads(Path(retro_path).read_text())
    assert len({item["start_sha"] for item in retro["items"]}) == 1
    one, two = retro["diffs"]["branch-1.diff"], retro["diffs"]["branch-2.diff"]
    assert one["paths"] == two["paths"]
    differs = [p for p, a, b in zip(one["paths"], one["tip_blobs"], two["tip_blobs"]) if a != b]
    # The private journal shows the fix as its own commit after `git cherry-pick 8494d35`.
    yield {
        "name": "#360 Retro 2",
        "saved": retro["submission"],
        "declared": one["paths"],
        "copied": True,
        "fixed": differs,
    }
    yield {"name": "Control: copied commit leaves declared files alone", "declared": ["answer"]}
    yield {
        "name": "Boundary: copy edited before its first commit",
        "declared": ["answer"],
        "copied": True,
        "fixed": ["answer"],
        "squash": True,
    }


def replay(selector, case):
    with tempfile.TemporaryDirectory() as tmp:
        trial = Path(tmp)
        app, logs = trial / "app", trial / "logs"
        app.mkdir()
        logs.mkdir()
        (trial / "aeon").mkdir()
        selector.APP, selector.TRIAL = app, trial
        roots = [Path(p) for p in case["declared"]]
        git(app, "init", "-qb", "main")
        git(app, "config", "user.email", "replay@example.org")
        git(app, "config", "user.name", "replay")
        (app / "README").write_text("task input\n")
        git(app, "add", ".")
        git(app, "commit", "-qm", "Task input")
        base = git(app, "rev-parse", "HEAD")
        selector.capture(app, trial / "input", roots)
        initial = selector.files(trial / "input", roots)
        with contextlib.closing(sqlite3.connect(trial / "aeon/aeon.db")) as conn:
            conn.execute("CREATE TABLE items (id INTEGER, attempt INTEGER)")
            conn.executemany("INSERT INTO items VALUES (?, 1)", [(1,), (2,)])
            conn.commit()
        items = []

        def worker(number):
            work = trial / "aeon/worktrees/task" / str(number)
            git(app, "worktree", "add", "-qb", f"aeon/{number}", str(work), base)
            selector.worker_start(work, roots)
            items.append({"id": number, "attempt": 1, "repo": "task", "start_sha": base})
            return work

        first = worker(1)
        written = roots if case.get("copied") else [Path("notes")]
        for path in written:
            (first / path).parent.mkdir(parents=True, exist_ok=True)
            (first / path).write_text(f"answer {path}\n")
        git(first, "add", ".")
        git(first, "commit", "-qm", "Implement")
        items[0]["commit_sha"] = tip = git(first, "rev-parse", "HEAD")
        second = worker(2)
        squash = case.get("squash")
        git(second, "cherry-pick", *(["--no-commit"] if squash else []), tip)
        for path in case.get("fixed", []):
            (second / path).write_text(f"answer {path}, reviewed\n")
        if squash:
            git(second, "commit", "-qam", "Copy and fix")
        elif case.get("fixed"):
            git(second, "commit", "-qam", "Fix found in review")
        items[1]["commit_sha"] = git(second, "rev-parse", "HEAD")
        outputs = {n: selector.files(w, roots) for n, w in ((1, first), (2, second))}
        report = selector.select(items, initial, roots, logs)
        graded = selector.files(trial / "delivered", roots)
        names = [f"item {n} output" for n, files in outputs.items() if files == graded]
        if graded == initial:
            names.append("unchanged input")
        return report, " = ".join(names)


def main(hof_path, retro_path, before_ref="ac26aa6"):
    selectors = {f"before ({before_ref})": load_selector(before_ref), "after": load_selector(None)}
    print("| Case | Selector | Selected | Ambiguous | Identical | Graded bytes |")
    print("|---|---|---|---|---|---|")
    for case in cases(hof_path, retro_path):
        for label, selector in selectors.items():
            report, graded = replay(selector, case)
            if "saved" in case and label.startswith("before"):
                # Fidelity: the rebuilt shape reproduces the saved selection exactly.
                keys = ("selected", "ambiguous_workers", "source_changes")
                seen = {k: report.get(k) for k in keys}
                seen["writers"] = {str(k): v for k, v in report["writers"].items()}
                assert seen == {k: case["saved"].get(k) for k in seen}, (case["name"], seen)
            cells = [
                case["name"],
                label,
                report["selected"],
                report.get("ambiguous_workers"),
                report.get("identical_workers"),
                graded,
            ]
            print("| " + " | ".join("—" if c is None else str(c) for c in cells) + " |")


if __name__ == "__main__":
    main(*sys.argv[1:])
