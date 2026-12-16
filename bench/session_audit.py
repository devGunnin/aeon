"""Verify measured prompt pairs from stopped-container journals without saving their text."""

import hashlib
import json
import re
from collections import Counter


class EvidenceError(ValueError):
    """Only include fixed labels, counts and digests in session diagnostics."""


def require(condition, message):
    if not condition:
        raise EvidenceError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def records(stream):
    for number, line in enumerate(stream, 1):
        require(line.endswith(b"\n"), f"Truncated session record at line {number}")
        try:
            event = json.loads(line)
        except (ValueError, RecursionError) as exc:
            raise EvidenceError(f"Malformed session record at line {number}") from exc
        require(
            isinstance(event, dict) and isinstance(event.get("type"), str),
            f"Invalid session record at line {number}",
        )
        yield event


def check_assistant_model(event, model):
    message = event["message"]
    require(isinstance(message, dict), "Malformed Claude assistant message")
    api_error = event.get("is_api_error_message") is True or event.get("isApiErrorMessage") is True
    if api_error and message.get("model") == "<synthetic>":
        return
    require(message.get("model") == model, "Claude assistant response model mismatch")


def transcript(path, row):
    session = None
    turns = 0
    with path.open("rb") as stream:
        for event in records(stream):
            if row["engine"] == "codex":
                if event["type"] == "thread.started":
                    require(session is None, "Multiple thread starts in one launch")
                    session = event["thread_id"]
                if event["type"] == "turn.started":
                    require(session, "Codex turn without thread start")
                    turns += 1
            elif event["type"] == "system" and event.get("subtype") == "init":
                require(session is None, "Multiple Claude initializations")
                session = event["session_id"]
                require(event["model"] == row["model"], "Claude initialization model mismatch")
                require(
                    event["permissionMode"] == "bypassPermissions", "Claude permission mismatch"
                )
                require(
                    digest(json.dumps(event["tools"]).encode()) == row["probe_available_sha256"],
                    "Claude available tools differ from the staged probe",
                )
                turns += 1
            elif event["type"] == "assistant":
                check_assistant_model(event, row["model"])
            if event.get("session_id") and not event.get("parent_tool_use_id"):
                require(event["session_id"] == session, "Mixed transcript session IDs")
    require(isinstance(session, str) and session and turns == 1, "Missing or mixed launch turn")
    return session


def index_launches(row, launches):
    sessions = {}
    observed = Counter()
    counts = Counter()
    for path, job, phase in launches:
        session = transcript(path, row)
        observed[job, phase, digest(session.encode())] += 1
        counts[session] += 1
        if phase == "fresh":
            require(session not in sessions, "Session reused by multiple fresh launches")
            sessions[session] = path
    for job in row["agent_runs"]:
        session = job.get("session_sha256")
        if session:
            key = (job["id"], job["phase"], session)
            require(observed[key] > 0, "Transcript contradicts registered session")
            observed[key] -= 1
    require(sessions.keys() == counts.keys(), "Resume lacks a fresh session in this trial")
    return sessions, counts


def check_codex(stream, row, sessions, counts, evidence):
    session = None
    started = []
    contexts = []
    for event in records(stream):
        payload = event.get("payload")
        if event["type"] == "session_meta":
            require(session is None, "Duplicate Codex session metadata")
            session = payload["id"]
            require(session in sessions, "Unmatched or duplicate Codex rollout")
            evidence["session_sha256"] = digest(session.encode())
            text = payload["base_instructions"]["text"]
            require(isinstance(text, str), "Missing Codex base text")
            fingerprint = digest(text.encode())
            evidence.update(base_chars=len(text), base_sha256=fingerprint)
            if row["prompt_mode"] == "noprompt":
                require(text == "", "Codex restored a base in Bare")
            else:
                require(
                    text and fingerprint == row["probe_base_sha256"],
                    "Codex base differs from the staged Default probe",
                )
        elif event["type"] == "turn_context":
            require(session is not None, "Codex context before metadata")
            evidence["turns"] = len(contexts) + 1
            require(payload["model"] == row["model"], "Codex turn model mismatch")
            require(payload["effort"] == row["effort"], "Codex turn effort mismatch")
            contexts.append(payload.get("turn_id"))
        elif event["type"] == "event_msg" and payload.get("type") == "task_started":
            started.append(payload["turn_id"])
    require(session is not None, "Missing Codex session metadata")
    turns = len(contexts)
    require(turns == counts[session], "Missing or extra Codex turn contexts")
    if turns > 1 or started or any(contexts):
        require(all(contexts) and len(set(contexts)) == turns, "Missing or duplicate Codex turn ID")
        require(not started or started == contexts, "Codex turn IDs disagree")
    return session


def check_default_base(base, expected, diagnostic):
    # The staged probe runs in /app. Only the quoted memory directory's project slug varies.
    canonical, paths = re.subn(
        rb"`/trial/\.claude/projects/-[A-Za-z0-9_-]+/memory/`",
        b"`/trial/.claude/projects/-app/memory/`",
        base,
    )
    require(paths == 1, "Missing or ambiguous Claude project memory path")
    fingerprint = digest(canonical)
    diagnostic.update(canonical_bytes=len(canonical), canonical_sha256=fingerprint)
    require(fingerprint == expected, "Claude base differs from the staged Default probe")


def check_shape(shape, row, append, evidence=None):
    system = shape["system"]
    split = len(system) == 3 and row["prompt_mode"] == "default"
    require(len(system) == 2 or split, "Unexpected Claude system blocks")
    require(
        digest(system[0]["text"].encode()) == row["probe_identity_sha256"],
        "Claude identity differs from the staged probe",
    )
    text = system[-1]["text"].encode()
    size, fingerprint = append
    require(
        size > 0 and len(text) >= size and digest(text[-size:]) == fingerprint,
        "Claude system append mismatch",
    )
    # A base failure can mask simultaneous tool drift. Keep diagnostics out of shape equality.
    tools = shape["tools"]
    tools_hash = digest(json.dumps(tools, sort_keys=True).encode())
    diagnostic = {"tools_sha256": tools_hash}
    if evidence is None:
        evidence = {}
    evidence["rejected_shape"] = diagnostic
    base = text[:-size]
    middle = b""
    if row["prompt_mode"] == "noprompt":
        if base:
            payload = base.removesuffix(b"\n\n")
            diagnostic.update(
                prefix_bytes=len(base),
                prefix_sha256=digest(base),
                base_bytes=len(payload),
                base_sha256=digest(payload),
            )
        require(not base, "Claude restored a base in Bare")
    else:
        require(base.endswith(b"\n\n"), "Missing Claude default separator")
        base = base[:-2]
        if split:
            # Claude 2.1.346 can split the staged base at a paragraph boundary.
            require(all(block.get("type") == "text" for block in system), "Non-text Claude block")
            middle = system[1]["text"].encode()
            require(middle and base, "Empty Claude base fragment")
            diagnostic.update(middle_bytes=len(middle), middle_sha256=digest(middle))
            base = middle + b"\n\n" + base
        check_default_base(base, row["probe_base_sha256"], diagnostic)
    require(
        tools and all(t["name"] not in ("Task", "Agent") for t in tools),
        "Missing or unexpected Claude tools",
    )
    require(tools_hash == row["probe_tools_sha256"], "Claude tools differ from the staged probe")
    del evidence["rejected_shape"]
    return {
        "base_bytes": len(base),
        "base_sha256": digest(base),
        "middle_bytes": len(middle),
        "tools_sha256": tools_hash,
    }


def check_claude(stream, session, row, sessions, counts, evidence):
    require(session in sessions, "Unmatched or duplicate Claude session")
    evidence["session_sha256"] = digest(session.encode())
    path = sessions[session].with_suffix(".jsonl.append")
    require(path.is_file(), "Missing Claude append fingerprint")
    size, fingerprint = path.read_text().split()
    shapes = {}
    turns = requests = 0
    pending = False
    for event in records(stream):
        tag = event["type"]
        if tag == "assistant":
            check_assistant_model(event, row["model"])
        if tag == "user" and event.get("promptSource") == "sdk":
            require(event["sessionId"] == session, "Claude turn belongs to another session")
            require(not pending, "Claude turn without request evidence")
            turns += 1
            evidence["turns"] = turns
            pending = True
        if tag not in ("api-request-shape", "api-request"):
            continue
        require(event["sessionId"] == session, "Mixed Claude session evidence")
        key = event["shapeHash"]
        require(isinstance(key, str) and key, "Missing Claude shape reference")
        if tag == "api-request-shape":
            details = check_shape(event["shape"], row, (int(size), fingerprint), evidence)
            require(
                shapes.setdefault(key, details) == details, "Conflicting Claude shape definitions"
            )
            continue
        require(event["querySource"] == "sdk", "Unverified Claude request source")
        require(turns and key in shapes, "Claude request lacks a turn or resolved shape")
        params = event["params"]
        require(params["model"] == row["model"], "Claude request model mismatch")
        require(
            params["output_config"]["effort"] == row["effort"], "Claude request effort mismatch"
        )
        details = shapes[key]
        require(not requests or evidence["shape"] == details, "Mixed Claude request shapes")
        evidence["shape"] = details
        requests += 1
        pending = False
    require(
        not pending and turns == counts[session] and requests >= turns,
        "Missing or extra Claude SDK turn evidence",
    )
    evidence.update(turns=turns, requests=requests)
    return session


def audit_sessions(row, launches, files):
    row["prompt_audit"] = "unverified"
    results = []
    row["session_evidence"] = results
    try:
        sessions, counts = index_launches(row, launches)
        for path, _, stream in files:
            if path.suffix != ".jsonl":
                continue
            evidence = {}
            results.append(evidence)
            if row["engine"] == "codex":
                session = check_codex(stream, row, sessions, counts, evidence)
            else:
                session = check_claude(stream, path.stem, row, sessions, counts, evidence)
            del sessions[session]
        require(not sessions, f"Missing measured journals for {len(sessions)} sessions")
    except EvidenceError:
        raise
    except (KeyError, TypeError, AttributeError, IndexError, ValueError) as exc:
        # Native parser errors can contain raw input. Keep only the failure category.
        raise EvidenceError(f"Malformed or missing session fields ({type(exc).__name__})") from None
    row["prompt_audit"] = "matched local session records"
