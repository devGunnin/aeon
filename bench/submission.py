"""One whole Terminal-Bench submission, independent of branch delivery."""

import hashlib
import json
import os
import shutil
import stat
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


def committed(revision, roots):
    """Read the starting file identities once, before the agent can edit the repo."""
    files = {}
    for entry in git("ls-tree", "-rz", revision, "--", *roots).split(b"\0")[:-1]:
        meta, name = entry.split(b"\t", 1)
        mode, _, oid = meta.decode().split()
        files[os.fsdecode(name)] = (mode, oid)
    return files


def files(work, base):
    # Match ls-tree's blob IDs directly, without consulting an index, filters or HEAD.
    result = {}
    for path in work.rglob("*"):
        info = path.lstat()
        if stat.S_ISDIR(info.st_mode):
            continue
        name = str(path.relative_to(work))
        digest = hashlib.new("sha256" if len(base) == 64 else "sha1")
        digest.update(f"blob {info.st_size}\0".encode())
        if stat.S_ISLNK(info.st_mode):
            digest.update(os.fsencode(os.readlink(path)))
            result[name] = ("120000", digest.hexdigest())
            continue
        with path.open("rb") as data:
            for block in iter(lambda: data.read(1024 * 1024), b""):
                digest.update(block)
        result[name] = ("100755" if info.st_mode & stat.S_IXUSR else "100644", digest.hexdigest())
    return result


def changes(left, right):
    return sorted(p for p in left.keys() | right.keys() if left.get(p) != right.get(p))


def select(items, base, initial, roots, logs):
    """Choose a whole snapshot before collecting diagnostic diffs or delivery evidence."""
    source = TRIAL / "source"
    capture(APP, source, roots)
    original = files(source, base)
    source_paths = changes(initial, original)
    report = {"source_changes": source_paths, "writers": {}}
    writers = {}
    starts = {base: initial}
    for item in items:
        number, start, tip = item["id"], item["start_sha"], item["commit_sha"]
        if not start or item["repo"] != "task":
            continue
        work = TRIAL / f"output-{number}"
        live = TRIAL / "aeon/worktrees/task" / str(number)
        if live.is_dir():
            capture(live, work, roots)
        try:
            if not work.exists():
                if not tip:
                    continue
                checkout = TRIAL / f"clean-{number}"
                git("worktree", "add", "--detach", checkout, tip)
                capture(checkout, work, roots)
            if start not in starts:
                starts[start] = committed(start, roots)
        except (OSError, subprocess.SubprocessError) as exc:
            report.setdefault("unavailable", {})[number] = str(exc)
            continue
        final = files(work, base)
        paths = changes(starts[start], final)
        if paths:
            report["writers"][number] = paths
            writers[number] = (work, final, start, tip)

    # Only supersede a worker whose entire output was inherited by another writer.
    inherited = {start for _, _, start, _ in writers.values()}
    candidates = [
        n
        for n, (_, final, _, tip) in writers.items()
        if tip not in inherited or starts[tip] != final
    ]
    chosen, work = "source", source
    if len(candidates) == 1 and not report.get("unavailable"):
        number = candidates[0]
        worker, output, _, _ = writers[number]
        if source_paths:
            report["source_conflicts"] = changes(original, output)
        # Absolute-path output in /app must survive unrelated worker scratch files.
        if not source_paths or set(source_paths).intersection(changes(initial, output)):
            chosen, work = number, worker
    elif writers or report.get("unavailable"):
        report["ambiguous_workers"] = sorted(writers)
    report["selected"] = chosen
    diagnostics = {"final": work}
    if chosen == "source":
        diagnostics.update({f"worker-{n}": w[0] for n, w in writers.items()})
    elif source_paths:
        diagnostics["source"] = source
    for name, directory in diagnostics.items():
        try:
            diff(logs / f"{name}.diff", base, tree(directory), roots)
        except (OSError, subprocess.SubprocessError) as exc:
            report.setdefault("diagnostic_errors", []).append(str(exc))
    work.rename(TRIAL / "delivered")
    return report


def diff(path, start, end, roots):
    with path.open("wb") as output:
        subprocess.run(
            ["git", "diff", "--no-ext-diff", "--binary", start, end, "--", *roots],
            cwd=APP,
            stdout=output,
            timeout=30,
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
            if not start:
                result = "unknown"
                continue
            paths = changes(committed(start, roots), committed(tip, roots))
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
