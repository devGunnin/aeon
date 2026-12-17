"""Verify measured prompt pairs from stopped-container journals without saving their text."""

import hashlib
import json
import re
from collections import Counter

from claude_stream import notification_origin, notification_result

BLOCKED_CLAUDE_TOOLS = frozenset({"Task", "Agent", "Workflow", "Skill"})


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
        except (ValueError, RecursionError):
            raise EvidenceError(f"Malformed session record at line {number}") from None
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


def check_claude_init(event):
    require(event["permissionMode"] == "bypassPermissions", "Claude permission mismatch")
    require(BLOCKED_CLAUDE_TOOLS.isdisjoint(event["tools"]), "Unexpected Claude tool available")
    require(
        event["skills"] == [] and event["slash_commands"] == [],
        "Claude skills or slash commands enabled",
    )


def transcript(path, row, phase):
    session = None
    turns = 0
    notification_session = None
    work_results = 0
    with path.open("rb") as stream:
        events = enumerate(records(stream), 1)
        for line, event in events:
            tag = event["type"]
            subtype = event.get("subtype")
            claimed_session = event.get("session_id")
            primary = not event.get("parent_tool_use_id")
            if row["engine"] == "codex":
                if tag == "thread.started":
                    require(session is None, "Multiple thread starts in one launch")
                    session = event["thread_id"]
                if tag == "turn.started":
                    require(session, "Codex turn without thread start")
                    turns += 1
            elif session is None and tag == "system" and subtype == "task_notification" and primary:
                require(phase == "resume", f"Claude notification before fresh init at line {line}")
                require(
                    isinstance(claimed_session, str)
                    and claimed_session
                    and notification_session in (None, claimed_session),
                    f"Invalid Claude pre-init notification session at line {line}",
                )
                notification_session = claimed_session
                continue
            elif tag == "system" and subtype == "init":
                require(session is None, "Multiple Claude initializations")
                session = event["session_id"]
                require(event["model"] == row["model"], "Claude initialization model mismatch")
                check_claude_init(event)
                require(
                    digest(json.dumps(event["tools"]).encode()) == row["probe_available_sha256"],
                    "Claude available tools differ from the staged probe",
                )
                turns += 1
                if notification_session is not None:
                    require(
                        notification_session == session,
                        f"Claude pre-init notification session mismatch at line {line}",
                    )
                    number, result = next(events, (line + 1, {}))
                    require(
                        notification_result(result),
                        f"Expected zero-turn Claude notification result at line {number}",
                    )
                    require(
                        result["session_id"] == session,
                        f"Claude notification result session mismatch at line {number}",
                    )
                    number, replay = next(events, (number + 1, {}))
                    metadata = {"uuid", "written_at"}
                    require(
                        json.dumps(
                            {k: v for k, v in event.items() if k not in metadata}, sort_keys=True
                        )
                        == json.dumps(
                            {k: v for k, v in replay.items() if k not in metadata}, sort_keys=True
                        ),
                        f"Claude init changed after notification result at line {number}",
                    )
            elif tag == "assistant":
                check_assistant_model(event, row["model"])
            elif tag == "result" and primary and claimed_session == session:
                if (
                    not notification_origin(event)
                    and type(event.get("num_turns")) is int
                    and event["num_turns"] > 0
                ):
                    work_results += 1
            if claimed_session and primary:
                require(claimed_session == session, f"Mixed transcript session IDs at line {line}")
    require(isinstance(session, str) and session and turns == 1, "Missing or mixed launch turn")
    if notification_session is not None:
        require(
            work_results == 1,
            f"Claude notification resume has {work_results} work results, expected one",
        )
    return session


def index_launches(row, launches):
    sessions = {}
    observed = Counter()
    counts = Counter()
    for path, job, phase in launches:
        try:
            session = transcript(path, row, phase)
        except EvidenceError as exc:
            fingerprint = digest(path.name.encode())
            raise EvidenceError(f"{exc} ({phase} transcript name SHA-256 {fingerprint})") from None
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


class ToolDiscovery:
    """Only a linked ToolSearch result can expand this session's ordered schema list."""

    def __init__(self, row):
        self.initial = row["probe_tools_sha256"]
        self.catalog = row["probe_tool_catalog"]
        self.deferred = {t["requires"] for t in self.catalog if t["requires"]}
        require(self.initial and self.deferred, "Missing Claude discovery catalog")
        require(len(self.catalog) > len(self.deferred), "Missing initial Claude schemas")
        self.unlocked = set()
        self.pending = {}

    def observe(self, event, session):
        content = event.get("message", {}).get("content")
        if not isinstance(content, list) or event.get("isSidechain"):
            return
        if event.get("isApiErrorMessage") or event.get("is_api_error_message"):
            return
        for block in content:
            if event["type"] == "assistant" and block.get("type") == "tool_use":
                if block["name"] != "ToolSearch":
                    continue
                require(event["sessionId"] == session, "Foreign Claude ToolSearch")
                key = block["id"]
                require(
                    isinstance(key, str) and key and key not in self.pending,
                    "Invalid Claude ToolSearch ID",
                )
                require(event["uuid"], "Missing Claude ToolSearch source")
                self.pending[key] = (event["uuid"], block["input"].get("query"))
            elif event["type"] == "user" and block.get("type") == "tool_result":
                call = self.pending.pop(block["tool_use_id"], None)
                if call and block.get("is_error", False) is False:
                    self.unlock(event, block, call, session)

    def unlock(self, event, block, call, session):
        result = event["toolUseResult"]
        require(event["sessionId"] == session, "Foreign Claude ToolSearch result")
        require(
            isinstance(result["query"], str)
            and (event["sourceToolAssistantUUID"], result["query"]) == call,
            "Unlinked Claude ToolSearch result",
        )
        matches = result["matches"]
        require(isinstance(matches, list), "Invalid Claude ToolSearch matches")
        if not matches:
            return
        references = [{"type": "tool_reference", "tool_name": name} for name in matches]
        require(block["content"] == references, "Contradictory Claude ToolSearch references")
        self.unlocked.update(self.deferred.intersection(digest(n.encode()) for n in matches))

    def check_request(self, details):
        # Discoveries only accumulate. An older count means a cached shape omits a required tool.
        require(details["discovered"] == len(self.unlocked), "Stale Claude tool shape")
        self.pending.clear()

    def verify(self, tools, fingerprint):
        if not self.unlocked:
            require(fingerprint == self.initial, "Claude tools differ from the staged probe")
            return
        expected = [
            t["schema"] for t in self.catalog if not t["requires"] or t["requires"] in self.unlocked
        ]
        actual = [digest(json.dumps(t, sort_keys=True).encode()) for t in tools]
        require(actual == expected, "Claude tools differ from the discovered probe schemas")


def check_shape(shape, row, append, evidence, discovery):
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
        tools and BLOCKED_CLAUDE_TOOLS.isdisjoint(t["name"] for t in tools),
        "Missing or unexpected Claude tools",
    )
    discovery.verify(tools, tools_hash)
    del evidence["rejected_shape"]
    return {
        "base_bytes": len(base),
        "base_sha256": digest(base),
        "middle_bytes": len(middle),
        "tools_sha256": tools_hash,
        "discovered": len(discovery.unlocked),
    }


def check_claude(stream, session, row, sessions, counts, evidence):
    require(session in sessions, "Unmatched or duplicate Claude session")
    evidence["session_sha256"] = digest(session.encode())
    path = sessions[session].with_suffix(".jsonl.append")
    require(path.is_file(), "Missing Claude append fingerprint")
    size, fingerprint = path.read_text().split()
    discovery = ToolDiscovery(row)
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
        elif tag in ("assistant", "user") and requests and not pending:
            discovery.observe(event, session)
        if tag not in ("api-request-shape", "api-request"):
            continue
        require(event["sessionId"] == session, "Mixed Claude session evidence")
        key = event["shapeHash"]
        require(isinstance(key, str) and key, "Missing Claude shape reference")
        if tag == "api-request-shape":
            details = check_shape(
                event["shape"], row, (int(size), fingerprint), evidence, discovery
            )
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
        discovery.check_request(details)
        if requests:
            for field in ("base_sha256", "middle_bytes"):
                require(evidence["shape"][field] == details[field], "Mixed Claude request shapes")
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
