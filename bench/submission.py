"""One whole Terminal-Bench submission, independent of branch delivery."""

import contextlib
import hashlib
import json
import os
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

APP = Path("/app")
TRIAL = Path("/trial")


def python_cache(path):
    """Whether a file is Python bytecode. A directory merely named `x.pyc` is not."""
    return "__pycache__" in path.parts or path.suffix in (".pyc", ".pyo")


def outputs(work, roots, parent=Path()):
    """Walk declared paths without following links into unrelated directories."""
    for path in (work / parent).iterdir():
        name = path.relative_to(work)
        if path.name in (".git", "__pycache__"):
            continue
        included = any(name.is_relative_to(root) for root in roots)
        if not path.is_symlink() and path.is_dir():
            if included or any(root.is_relative_to(name) for root in roots):
                yield from outputs(work, roots, name)
        elif not included or python_cache(name):
            continue
        elif path.is_symlink():
            if name != Path(".aeon/assets"):
                yield name
        elif not path.is_file():
            raise ValueError(f"Unsupported output {name}")
        elif (
            name != Path(".aeon/.gitignore")
            or path.read_bytes() != b"# Aeon asset shelf\n/assets\n/.gitignore\n"
        ):
            yield name


def capture(work, target, roots):
    """Save declared bytes before Aeon can remove a finished worker's checkout."""
    if target.exists():
        shutil.rmtree(target)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        snapshot = Path(tmp) / "files"
        snapshot.mkdir()
        for name in outputs(work, roots):
            (snapshot / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(work / name, snapshot / name, follow_symlinks=False)
        snapshot.rename(target)


def files(work, roots):
    result = {}
    for name in outputs(work, roots):
        path = work / name
        if path.is_symlink():
            result[str(name)] = ["link", os.readlink(path)]
            continue
        digest = hashlib.sha256()
        with path.open("rb") as data:
            for block in iter(lambda: data.read(1024 * 1024), b""):
                digest.update(block)
        result[str(name)] = [path.stat().st_mode & stat.S_IXUSR, digest.hexdigest()]
    return result


def worker_start(work, roots, resume=False):
    number = work.name
    launch = TRIAL / f"attempt-{number}"
    launch.unlink(missing_ok=True)
    output = TRIAL / f"output-{number}"
    if output.exists():
        shutil.rmtree(output)
    # Once a launch missed the baseline, these bytes may already be an answer.
    # Only a fresh launch on a demonstrably different checkout can start over.
    logs = Path(os.environ.get("TRIAL_LOG", TRIAL / "logs"))
    failed = logs / f"item-{number}.start-failed"
    if failed.exists() and (resume or Path(f"{failed}.checkout").samefile(work / ".git")):
        raise ValueError("Missing original checkout baseline")
    # Pin the linked worktree's .git file so recreation cannot reuse its inode.
    checkout = TRIAL / f"checkout-{number}"
    if not checkout.exists() or not checkout.samefile(work / ".git"):
        checkout.unlink(missing_ok=True)
        if not resume:
            with (TRIAL / f"start-{number}.json").open("w") as out:
                json.dump(files(work, roots), out)
        checkout.hardlink_to(work / ".git")
    # After cleanup only the attempt number can associate a saved exit with a launch.
    db = TRIAL / "aeon/aeon.db"
    with contextlib.closing(sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True)) as conn:
        (attempt,) = conn.execute("SELECT attempt FROM items WHERE id = ?", (number,)).fetchone()
    launch.write_text(str(attempt))


def git(*args):
    return subprocess.check_output(["git", *args], cwd=APP, timeout=30)


def committed(revision, roots):
    files = {}
    for entry in git("ls-tree", "-rz", revision, "--", *roots).split(b"\0")[:-1]:
        meta, name = entry.split(b"\t", 1)
        mode, _, oid = meta.decode().split()
        name = os.fsdecode(name)
        if not python_cache(Path(name)):
            files[name] = (mode, oid)
    return files


def blobs(work, roots):
    """Declared files as unfiltered Git tree entries, to find them in commits."""
    result = {}
    for name in outputs(work, roots):
        path = work / name
        if path.is_symlink():
            target = os.fsencode(os.readlink(path))
            digest = hashlib.sha1(b"blob %d\0%s" % (len(target), target))
            result[str(name)] = ("120000", digest.hexdigest())
            continue
        digest = hashlib.sha1(b"blob %d\0" % path.stat().st_size)
        with path.open("rb") as data:
            for block in iter(lambda: data.read(1024 * 1024), b""):
                digest.update(block)
        mode = "100755" if path.stat().st_mode & stat.S_IXUSR else "100644"
        result[str(name)] = (mode, digest.hexdigest())
    return result


def history(start, tip, roots):
    """Declared tree entries at each commit the worker's own branch held after its start.

    Only first parents count: a merged side branch was never this branch's output.
    """
    if not tip:
        return []
    revisions = git("rev-list", "--first-parent", f"{start}..{tip}").split()
    return [committed(rev.decode(), roots) for rev in revisions]


def changes(left, right):
    return sorted(p for p in left.keys() | right.keys() if left.get(p) != right.get(p))


def commit_diff(out, start, tip, roots):
    subprocess.run(
        ["git", "diff", "--no-ext-diff", "--binary", start, tip, "--", *roots],
        cwd=APP,
        stdout=out,
        timeout=30,
        check=True,
    )


def select(items, initial, roots, logs):
    """Choose a whole snapshot before collecting diagnostic diffs or delivery evidence."""
    source = TRIAL / "source"
    capture(APP, source, roots)
    original = files(source, roots)
    source_paths = changes(initial, original)
    report = {"source_changes": source_paths, "writers": {}}
    if (logs / "snapshot-warnings.txt").is_file():
        report["diagnostic_errors"] = ["See snapshot-warnings.txt"]
    writers, reviews, inherited = {}, {}, {}
    diagnostics = {}
    commits = {}

    def keep_evidence(number, work, start, tip):
        name = f"worker-{number}"
        if work.exists():
            diagnostics[name] = work
            name += "-commit"
        if tip:
            commits[name] = (start, tip)

    for item in items:
        number, start, tip = item["id"], item["start_sha"], item["commit_sha"]
        if not start or item["repo"] != "task":
            continue
        work = TRIAL / f"output-{number}"
        live = TRIAL / "aeon/worktrees/task" / str(number)
        try:
            if live.is_dir():
                capture(live, work, roots)
            if (logs / f"item-{number}.start-failed").exists():
                raise ValueError("Worker launch recording failed")
            if not work.exists() and not tip:
                continue
            pointer = live / ".git"
            has_pointer = pointer.is_file()
            if not has_pointer or not (TRIAL / f"checkout-{number}").samefile(pointer):
                recorded = int((TRIAL / f"attempt-{number}").read_text())
                attempt = item.get("attempt") or 0
                reason = "No launch recorded for this " + ("checkout" if has_pointer else "attempt")
                # A successful launch recording clears the old attempt. A retained
                # checkout can still have edits from that earlier attempt.
                if 0 < recorded < attempt and (has_pointer or not live.is_dir()):
                    report.setdefault("unlaunched", {})[number] = reason
                    keep_evidence(number, work, start, tip)
                    continue
                if has_pointer or recorded <= 0 or recorded != attempt:
                    raise ValueError(reason)
            if not work.exists():
                checkout = TRIAL / f"clean-{number}"
                git("worktree", "add", "--detach", checkout, tip)
                capture(checkout, work, roots)
            before = json.loads((TRIAL / f"start-{number}.json").read_text())
            final = files(work, roots)
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            report.setdefault("unavailable", {})[number] = str(exc)
            keep_evidence(number, work, start, tip)
            continue
        paths = changes(before, final)
        if paths:
            report["writers"][number] = paths
            try:
                carried = blobs(work, roots), history(start, tip, roots)
            except (OSError, ValueError, subprocess.SubprocessError) as exc:
                report.setdefault("diagnostic_errors", []).append(str(exc))
                carried = None, []
            writers[number] = (work, final, tip, start, *carried)
            inherited[start] = before
        elif tip:
            reviews[tip] = start

    # Follow actual starts through reviews that left the declared bytes alone.
    # A predecessor with additional dirty edits is still an independent draft.
    parents = reviews.copy()
    lineage = {}
    for number, writer in writers.items():
        lineage[number] = [start := writer[3]]
        # Resets can link reviews in a cycle. Stop at a commit already visited.
        while parents.get(start) not in (None, *lineage[number]):
            lineage[number].append(start := parents[start])
    for start, before in list(inherited.items()):
        while start in reviews:
            start = reviews.pop(start)
            inherited[start] = before
    # A writer also carries another's complete output once it commits those exact files
    # on its own branch, as a cherry-pick or merge does. Carrier links belong to
    # individual writers. Group identical outputs only among the remaining candidates.
    candidates, carriers = {}, {}
    for number, (_, final, tip, start, entries, _) in writers.items():
        stacked = inherited.get(tip) == final
        if stacked:
            parents[tip] = start
        carriers[number] = {
            other
            for other, w in writers.items()
            if other != number
            and ((stacked and tip in lineage[other]) or (final != w[1] and entries in w[5]))
        }
        if not carriers[number]:
            candidates.setdefault(json.dumps(final, sort_keys=True), []).append(number)
    # Every superseded draft must lead to the result. Drafts that only carry each
    # other, in a cycle, are still competing.
    traced = set(next(iter(candidates.values()), []))
    while more := {n for n, by in carriers.items() if by & traced} - traced:
        traced |= more
    chosen, work = "source", source
    if len(candidates) == 1 and traced == writers.keys() and not report.get("unavailable"):
        (same,) = candidates.values()
        if len(same) > 1:
            report["identical_workers"] = sorted(same)
        number = min(same)
        worker, output, _, start, _, _ = writers[number]
        # Compare the final files to the first checkout in this verified stack.
        while start in parents:
            start = parents.pop(start)
        baseline = inherited[start]
        if source_paths:
            report["source_conflicts"] = changes(original, output)
        # Only explicit file declarations distinguish an answer from directory scratch.
        exact = set(map(str, roots))
        root_file = bool(exact.intersection(source_paths))
        worker_file = any(baseline.get(path) != output.get(path) for path in exact)
        if report.get("source_conflicts") and root_file == worker_file:
            report["ambiguous_source"] = number
        if worker_file or not root_file:
            chosen, work = number, worker
    elif writers or report.get("unavailable"):
        report["ambiguous_workers"] = sorted(writers)
    report["selected"] = chosen
    diagnostics["final"] = work
    if chosen == "source":
        diagnostics.update({f"worker-{n}": w[0] for n, w in writers.items()})
    elif source_paths:
        diagnostics["source"] = source
    for name, directory in diagnostics.items():
        try:
            diff(logs / f"{name}.diff", directory)
        except (OSError, subprocess.SubprocessError) as exc:
            report.setdefault("diagnostic_errors", []).append(str(exc))
    for name, (start, tip) in commits.items():
        try:
            with (logs / f"{name}.diff").open("wb") as out:
                commit_diff(out, start, tip, roots)
        except (OSError, subprocess.SubprocessError) as exc:
            report.setdefault("diagnostic_errors", []).append(str(exc))
    work.rename(TRIAL / "delivered")
    return report


def diff(path, directory):
    # Compare the actual inputs, even if Git normalized them or the agent removed .git.
    with path.open("wb") as output:
        result = subprocess.run(
            ["git", "diff", "--no-index", "--no-ext-diff", "--binary", "input", directory.name],
            cwd=TRIAL,
            stdout=output,
            timeout=30,
            check=False,
        )
        if result.returncode != 1:
            result.check_returncode()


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
            if not start:
                result = "unknown"
                continue
            head = git("rev-parse", "--verify", f"refs/heads/{branch}").decode().strip()
            git("merge-base", "--is-ancestor", tip, head)
            initial = committed(start, roots)
            recorded = committed(tip, roots)
            current = recorded if head == tip else committed(head, roots)
            paths = set(changes(initial, recorded))
            if not paths:
                continue
            with (logs / f"branch-{number}.diff").open("wb") as out:
                if head != tip:
                    out.write(f"Recorded {tip}\nCurrent {head}\n".encode())
                    out.flush()
                commit_diff(out, start, head, roots)
            paths.intersection_update(changes(initial, current))
            if not paths:
                continue
            if any(Path(p) in roots and recorded.get(p) == current.get(p) for p in paths):
                return "yes"
        except (OSError, subprocess.SubprocessError) as exc:
            print(f"Cannot confirm delivery for item {number}: {exc}", file=sys.stderr)
        result = "unknown"
    return result


if __name__ == "__main__":
    roots = [Path(p) for p in json.loads((TRIAL / "roots.json").read_text())]
    work = Path.cwd()
    if sys.argv[1:] == ["finish"]:
        capture(work, TRIAL / f"output-{work.name}", roots)
    else:
        worker_start(work, roots, resume=sys.argv[1] == "resume")
