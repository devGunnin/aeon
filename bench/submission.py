"""One whole Terminal-Bench submission, independent of branch delivery."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

APP = Path("/app")
TRIAL = Path("/trial")


def capture(work, target, roots):
    """Save declared bytes before Aeon can remove a finished worker's checkout."""

    def ignore(directory, names):
        parent = Path(directory).relative_to(work)
        omitted = set()
        for name in names:
            path = parent / name
            if name == ".git" or not any(
                path.is_relative_to(root) or root.is_relative_to(path) for root in roots
            ):
                omitted.add(name)
            if path == Path(".aeon/assets") and (work / path).is_symlink():
                omitted.add(name)
            if (
                path == Path(".aeon/.gitignore")
                and not (work / path).is_symlink()
                and (work / path).is_file()
                and (work / path).read_bytes() == b"# Aeon asset shelf\n/assets\n/.gitignore\n"
            ):
                omitted.add(name)
        return omitted

    if target.exists():
        shutil.rmtree(target)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        shutil.copytree(work, Path(tmp) / "files", symlinks=True, ignore=ignore)
        (Path(tmp) / "files").rename(target)


def git(*args, **kwargs):
    return subprocess.check_output(["git", *args], cwd=APP, timeout=30, **kwargs)


def tree(work):
    # A private index makes ignored and unstaged files visible without touching any index.
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, GIT_INDEX_FILE=f"{tmp}/index")
        git("--work-tree", work, "add", "-f", "-A", "--", ".", env=env)
        return git("write-tree", env=env).decode().strip()


def changes(start, end, roots):
    names = git("diff", "--no-renames", "--name-only", "-z", start, end, "--", *roots)
    return os.fsdecode(names).split("\0")[:-1]


def select(items, base, roots, logs):
    """Prefer the sole writing worker. Only an inherited result can supersede a writer."""
    source = TRIAL / "source"
    capture(APP, source, roots)
    if not items:
        # No worker can own the submission. A broken Git checkout mustn't lose the files.
        try:
            diff(logs / "final.diff", base, tree(source), roots)
        except subprocess.SubprocessError as exc:
            print(f"Diagnostic diff unavailable: {exc}", file=sys.stderr)
        source.rename(TRIAL / "delivered")
        return {"selected": "source"}
    original = tree(source)
    report = {"source_changes": changes(base, original, roots), "writers": {}}
    writers = {}
    for item in items:
        number, start, tip = item["id"], item["start_sha"], item["commit_sha"]
        if not start or item["repo"] != "task":
            continue
        work = TRIAL / f"output-{number}"
        live = TRIAL / "aeon/worktrees/task" / str(number)
        if live.is_dir():
            capture(live, work, roots)
        elif not work.exists():
            if not tip:
                continue
            git("worktree", "add", "--detach", work, tip)
        final = tree(work)
        paths = changes(start, final, roots)
        if paths:
            report["writers"][number] = paths
            writers[number] = (work, final, start)

    # Inheritance requires the entire output, including any uncommitted changes.
    candidates = dict(writers)
    for number, (_, final, _) in writers.items():
        if any(not changes(final, start, roots) for _, _, start in writers.values()):
            del candidates[number]
    chosen, work, final = "source", source, original
    if len(candidates) == 1:
        number, (worker, output, _) = next(iter(candidates.items()))
        source_paths = report["source_changes"]
        if source_paths:
            report["source_conflicts"] = changes(original, output, roots)
        # Absolute-path output in /app must survive unrelated worker scratch files.
        if not source_paths or set(source_paths).intersection(changes(base, output, roots)):
            chosen, work, final = number, worker, output
    elif writers:
        report["ambiguous_workers"] = sorted(writers)
    report["selected"] = chosen
    (logs / "submission.json").write_text(json.dumps(report, indent=2))
    diff(logs / "final.diff", base, final, roots)
    if chosen == "source":
        for number, (_, output, _) in writers.items():
            diff(logs / f"worker-{number}.diff", base, output, roots)
    elif report["source_changes"]:
        diff(logs / "source.diff", base, original, roots)
    work.rename(TRIAL / "delivered")
    return report


def diff(path, start, end, roots):
    with path.open("wb") as output:
        subprocess.run(
            ["git", "diff", "--binary", start, end, "--", *roots],
            cwd=APP,
            stdout=output,
            check=True,
        )


def delivery(items, workers, roots, logs):
    """Record only worker branch evidence. Directory contents need human review."""
    result = "no"
    for item in items:
        number = item["id"]
        tip, branch = item["commit_sha"], item["branch"]
        if not tip or not branch or item["repo"] != "task" or f"item-{number}" not in workers:
            continue
        try:
            start = item["start_sha"]
            paths = changes(start, tip, roots)
            if not paths:
                continue
            diff(logs / f"branch-{number}.diff", start, tip, roots)
            git("merge-base", "--is-ancestor", tip, f"refs/heads/{branch}")
            if any(Path(p) in roots for p in paths):
                return "yes"
        except (OSError, subprocess.SubprocessError) as exc:
            print(f"Cannot confirm delivery for item {number}: {exc}", file=sys.stderr)
        result = "unknown"
    return result


if __name__ == "__main__":
    roots = [Path(p) for p in json.loads((TRIAL / "roots.json").read_text())]
    work = Path.cwd()
    capture(work, TRIAL / f"output-{work.name}", roots)
