"""Read the same Tau journal during monitoring and after log collection."""

import hashlib
import json
from collections import Counter


def events(journal):
    if not journal.exists():
        return
    with journal.open("rb") as stream:
        for line in stream:
            if not line.endswith(b"\n"):
                yield None  # A writer may still be appending the last event.
                return
            event = json.loads(line)
            if event["type"] == "register":
                job = event["job"]
                # Aeon reserves the inbox with an expired placeholder before any turn.
                if (
                    job["id"] == "orchestrator"
                    and job["prompt"] == "Reserve the orchestrator inbox."
                ):
                    continue
            yield event


def bus_status(journal):
    active = set()
    failures = []
    for event in events(journal):
        if event is None:
            return True, failures
        if event["type"] == "register":
            active.add(event["job"]["id"])
        if event["type"] == "finished" and event["id"] in active:
            active.remove(event["id"])
            status = event["done"]["status"]
            if status != "ok":
                failures.append(f"{event['id']} {status}")
    return bool(active), failures


def audit_settings(row, directory):
    fields = ("engine", "model", "effort")
    expected = tuple(row[key] for key in fields)
    assert all(expected)
    assert directory.is_dir()
    mismatches = directory / "mismatch.txt"
    issues = []
    if mismatches.exists():
        issues = mismatches.read_text(encoding="utf-8", errors="backslashreplace").splitlines()
    journal = directory / "bus.jsonl"
    tau = row["arm"] in ("Tau", "Tau-noprompt")
    if tau or row["arm"] in ("Aeon", "Aeon-noprompt"):
        runs = []
        active = {}
        for event in events(journal):
            if event is None:
                issues.append("Incomplete bus journal")
                if "prompt_mode" in row:
                    row["prompt_audit"] = "incomplete journal"
                break
            if active and event["type"] == "finished" and event["id"] in active:
                run = active.pop(event["id"])
                session = event["done"].get("session")
                if session:
                    fingerprint = hashlib.sha256(session.encode()).hexdigest()
                    if run.setdefault("session_sha256", fingerprint) != fingerprint:
                        row["prompt_audit"] = "contradictory resume"
            if event["type"] != "register":
                continue
            job = event["job"]
            runs.append({key: job.get(key) for key in ("id", *fields)})
            if "prompt_mode" in row:
                if tau:
                    runs[-1]["root"] = job["parent"] is None and job["depth"] == 0
                active[job["id"]] = runs[-1]
                runs[-1]["phase"] = "resume" if job.get("resume") else "fresh"
                if job.get("resume"):
                    runs[-1]["session_sha256"] = hashlib.sha256(job["resume"].encode()).hexdigest()
            actual = tuple(job.get(key) for key in fields)
            if actual != expected:
                settings = " ".join(str(value) for value in actual)
                issues.append(f"{job['id']} requested {settings}")
        if not runs:
            issues.append("No agent registrations")
        row["agent_runs"] = runs
    if issues:
        row["settings_warning"] = f"Expected {' '.join(expected)}. " + " | ".join(issues)


def audit_launches(row, directory):
    """Match each Tau registration to a wrapped CLI invocation before grading."""
    mode = row["prompt_mode"]
    cli = row["engine"].removesuffix("-code")
    assert mode in ("default", "noprompt") and cli in ("claude", "codex")
    assert directory.is_dir()
    if row["prompt_audit"] == "incomplete journal":
        raise ValueError("Incomplete bus.jsonl. Cannot verify all launches")
    if row["prompt_audit"] == "contradictory resume":
        raise ValueError("Bus session changed during resume")
    expected = Counter()
    for job in row["agent_runs"]:
        if any(job[key] != row[key] for key in ("engine", "model", "effort")):
            raise ValueError(f"Unexpected settings for {job['id']}. Check bus.jsonl")
        expected[job["id"], job["phase"]] += 1
    if row["arm"] in ("Tau", "Tau-noprompt"):
        roots = [job for job in row["agent_runs"] if job["root"]]
        if len(roots) != 1 or roots[0]["phase"] != "fresh" or not roots[0]["id"]:
            raise ValueError("Expected one fresh Tau root registration. Check bus.jsonl")
    elif not expected["orchestrator", "fresh"]:
        raise ValueError("No fresh orchestrator registration. Check bus.jsonl")
    launches = []
    actual = Counter()
    transcripts = [*directory.glob("codex.*.jsonl"), *directory.glob("claude.*.jsonl")]
    for path in transcripts:
        record = path.with_suffix(".jsonl.launch")
        if not record.is_file():
            raise ValueError(f"Missing {record.name}. Check TRIAL_PROMPT_MODE inheritance")
        launch_mode, phase, job_id = record.read_text().splitlines()
        if launch_mode != mode or not path.name.startswith(cli + "."):
            raise ValueError(f"Unexpected prompt mode or CLI in {path.name}")
        launches.append((path, job_id, phase))
        actual[job_id, phase] += 1
    if actual != expected:
        raise ValueError(
            f"Unverified prompt launches. Compare bus.jsonl and *.launch. "
            f"Missing {expected - actual}, extra {actual - expected}"
        )
    return launches
