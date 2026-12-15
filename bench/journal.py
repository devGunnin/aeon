"""Read the same Tau journal during monitoring and after log collection."""

import json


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
    if row["arm"] in ("Aeon", "Tau"):
        runs = []
        for event in events(journal):
            if event is None:
                issues.append("Incomplete bus journal")
                break
            if event["type"] != "register":
                continue
            job = event["job"]
            runs.append({key: job.get(key) for key in ("id", *fields)})
            actual = tuple(job.get(key) for key in fields)
            if actual != expected:
                settings = " ".join(str(value) for value in actual)
                issues.append(f"{job['id']} requested {settings}")
        if not runs:
            issues.append("No agent registrations")
        row["agent_runs"] = runs
    if issues:
        row["settings_warning"] = f"Expected {' '.join(expected)}. " + " | ".join(issues)
