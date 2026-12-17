"""Read the same Tau journal during monitoring and after log collection."""

import hashlib
import json
from collections import Counter


def delegation_rule(config):
    assert config["engine"] in ("claude-code", "codex")
    assert config["model"] and config["effort"]
    return (
        f"Use exactly engine {config['engine']}, model {config['model']}, "
        f"effort {config['effort']} for every run, including workers, retries and "
        "nested sub-agents. Pass these settings explicitly and require every worker "
        "to use the same settings for any helpers. Never substitute other settings."
    )


def events(journal, *, skip_reservation=True):
    if not journal.exists():
        return
    with journal.open("rb") as stream:
        for line in stream:
            if not line.endswith(b"\n"):
                yield None  # A writer may still be appending the last event.
                return
            event = json.loads(line)
            if skip_reservation and event["type"] == "register":
                job = event["job"]
                # Aeon reserves the inbox with an expired placeholder before any turn.
                if (
                    job["id"] == "orchestrator"
                    and job["prompt"] == "Reserve the orchestrator inbox."
                ):
                    continue
            yield event


def registered_workers(journal):
    return {
        event["job"]["id"]
        for event in events(journal)
        if event and event["type"] == "register" and event["job"]["id"].startswith("item-")
    }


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


def tau_registration(job):
    parent = job.get("parent")
    depth = job.get("depth")
    root = "parent" in job and parent is None and depth == 0
    evidence = {"parent": parent, "depth": depth, "root": root}
    if root:
        for key in ("prompt", "extra_system"):
            text = job.get(key)
            if isinstance(text, str):
                evidence[key + "_sha256"] = hashlib.sha256(text.encode()).hexdigest()
    return evidence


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
        for event in events(journal, skip_reservation=not (tau and "prompt_mode" in row)):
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
            run = {key: job.get(key) for key in ("id", *fields)}
            runs.append(run)
            if "prompt_mode" in row:
                if tau:
                    run.update(tau_registration(job))
                active[job["id"]] = run
                run["phase"] = "resume" if job.get("resume") else "fresh"
                if job.get("resume"):
                    run["session_sha256"] = hashlib.sha256(job["resume"].encode()).hexdigest()
            actual = tuple(job.get(key) for key in fields)
            if actual != expected:
                settings = " ".join(str(value) for value in actual)
                issues.append(f"{job['id']} requested {settings}")
        if not runs:
            issues.append("No agent registrations")
        row["agent_runs"] = runs
    if issues:
        row["settings_warning"] = f"Expected {' '.join(expected)}. " + " | ".join(issues)


def audit_tau(row, directory):
    runs = row["agent_runs"]
    if not runs or not runs[0]["root"] or runs[0]["phase"] != "fresh":
        raise ValueError("Expected one fresh Tau root registration first. Check bus.jsonl")
    if any(job["root"] for job in runs[1:]):
        raise ValueError("Expected one fresh Tau root. Multiple roots in bus.jsonl")
    root = runs[0]
    expected = {
        "prompt_sha256": hashlib.sha256((directory / "prompt.txt").read_bytes()).hexdigest(),
        "extra_system_sha256": hashlib.sha256(delegation_rule(row).encode()).hexdigest(),
    }
    row["expected_tau_root"] = expected
    if root.get("prompt_sha256") != expected["prompt_sha256"]:
        raise ValueError("Tau root prompt mismatch. Compare bus.jsonl with prompt.txt")
    if root.get("extra_system_sha256") != expected["extra_system_sha256"]:
        raise ValueError("Tau root extra_system mismatch. Check the delegation rule in bus.jsonl")

    # Tau resolves a parent to the latest earlier registration of that ID.
    depths = {}
    for job in runs:
        name, parent, depth = job["id"], job["parent"], job["depth"]
        if not isinstance(name, str) or not name.strip():
            raise ValueError("Missing Tau run ID in bus.jsonl")
        if type(depth) is not int or depth < 0:
            raise ValueError(f"Invalid Tau depth for {name} in bus.jsonl")
        if not job["root"]:
            if not isinstance(parent, str) or parent == name or parent not in depths:
                raise ValueError(
                    f"Unknown or invalid Tau parent {parent!r} for {name} in bus.jsonl"
                )
            if depth != depths[parent] + 1:
                raise ValueError(f"Tau depth mismatch for {name} under {parent} in bus.jsonl")
        depths[name] = depth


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
        audit_tau(row, directory)
    elif not expected["orchestrator", "fresh"]:
        raise ValueError("No fresh orchestrator registration. Check bus.jsonl")
    launches = []
    actual = Counter()
    transcripts = [*directory.glob("codex.*.jsonl"), *directory.glob("claude.*.jsonl")]
    records = set(directory.glob("*.jsonl.launch"))
    row["launch_evidence"] = {"transcripts": len(transcripts), "records": len(records)}
    orphans = records.difference(path.with_suffix(".jsonl.launch") for path in transcripts)
    if orphans:
        raise ValueError(f"Orphan launch record {min(orphans).name}. Missing CLI transcript")
    for path in transcripts:
        record = path.with_suffix(".jsonl.launch")
        if not record.is_file():
            raise ValueError(f"Missing {record.name}. Check TRIAL_PROMPT_MODE inheritance")
        fields = record.read_text().splitlines()
        if len(fields) != 3:
            raise ValueError(f"Malformed {record.name}. Expected mode, phase and job ID")
        launch_mode, phase, job_id = fields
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
