"""Offline fresh and resumed request differential for the staged prompt pair. No provider access."""

import hashlib
import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from threading import Thread

GUIDE = "FIXTURE_PROJECT_GUIDANCE"
EXTRA = "FIXTURE_AEON_EXTRA"
APPEND = "FIXTURE_TAU_PREAMBLE\n\n" + EXTRA
TASK = "FIXTURE_BRIEF\n\nFIXTURE_DELIVERY"


def stage_catalog(tools, model):
    cache = Path.home() / ".codex/models_cache.json"
    data = json.loads(cache.read_bytes())
    models = data.get("models") if isinstance(data, dict) else None
    if not isinstance(models, list) or not all(isinstance(m, dict) for m in models):
        raise ValueError("Invalid Codex model catalog")
    selected = [m for m in models if m.get("slug") == model]
    if len(selected) != 1:
        raise ValueError("Expected exactly one cached entry for the selected Codex model")
    messages = selected[0].get("model_messages")
    template = messages.get("instructions_template") if isinstance(messages, dict) else None
    if not isinstance(template, str) or not template:
        raise ValueError("Missing Codex model instructions in the selected catalog entry")
    selected[0].pop("available_access_programs", None)
    data = json.dumps({"models": selected}, sort_keys=True).encode()
    path = tools / "catalog.json"
    with path.open("xb") as stream:
        stream.write(data)
    path.chmod(0o644)
    return hashlib.sha256(data).hexdigest(), hashlib.sha256(template.encode()).hexdigest()


def probe(tools, engine, model, effort, directory):
    """Run once for the entire series, before starting the proxy or any trial."""
    cli = engine.removesuffix("-code")
    assert cli in ("claude", "codex") and model and effort
    assert directory.is_dir() and tools.is_dir()
    here = Path(__file__).resolve().parent
    extra = []
    if engine == "codex":
        catalog_hash, template_hash = stage_catalog(tools, model)
        for name in ("catalog.json", "codex-code-mode-host", "codex-exec-server"):
            if (tools / name).is_file():
                extra.extend(["--ro-bind", tools / name, f"/tools/{name}"])
    # fmt: off
    command = [
        "bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--clearenv",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
        "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
        "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", *extra,
        "--ro-bind", tools / cli, f"/tools/{cli}",
        "--ro-bind", tools / (cli + ".bin"), f"/tools/{cli}.bin",
        "--ro-bind", here / "session_audit.py", "/session_audit.py",
        "--ro-bind", here / "claude_stream.py", "/claude_stream.py",
        "--ro-bind", here / "probe_server.py", "/probe_server.py",
        "--ro-bind", Path(__file__).resolve(), "/probe.py",
        "--setenv", "HOME", "/trial", "--setenv", "PATH", "/tools:/usr/bin:/bin",
        "--chdir", "/",
        "python3", "-I", "/probe.py", engine, model, effort,
    ]
    # fmt: on
    log = directory / "prompt-probe.log"
    with log.open("x") as errors:
        result = subprocess.run(command, capture_output=True, timeout=90, check=False)
        if result.returncode:
            # Tracebacks and subprocess errors can include arguments and session IDs.
            print(f"Offline probe exit {result.returncode}", file=errors)
            frames = re.findall(
                rb'File "/(probe|probe_server|session_audit|claude_stream)\.py", line (\d+)',
                result.stderr,
            )
            for module, line in frames:
                print(f"{module.decode()}.py line {line.decode()}", file=errors)
    if result.returncode:
        raise ValueError(
            f"Unverified prompt pair. Inspect {log} for namespace, CLI or request drift. "
            "Recheck the pinned build and model before running."
        )
    evidence = json.loads(result.stdout)
    if (
        evidence["pin"] != [engine, model, effort]
        or not evidence["removed_chars"]
        or not evidence["tool_count"]
        or evidence["turns_per_mode"] != (3 if engine == "claude-code" else 2)
    ):
        raise ValueError("Offline probe returned inconsistent evidence")
    if engine == "codex":
        if evidence["removed_sha256"] != template_hash:
            raise ValueError("Codex Default does not match the staged model instructions")
        evidence["catalog_sha256"] = catalog_hash
    return evidence


def request(server, pin, mode, resume=None, discover=()):
    from probe_server import STOP

    guidance = EXTRA if resume else APPEND
    engine, model, effort = pin
    # fmt: off
    if engine == "claude-code":
        hook = {"type": "command", "command": "tau inbox --hook"}
        settings = {"hooks": {"PostToolUse": [{"hooks": [hook]}]}}
        args = [
            "claude", "-p", "--output-format", "stream-json", "--verbose",
            "--dangerously-skip-permissions", "--disallowedTools", "Task,Agent",
            "--settings=" + json.dumps(settings), "--model=" + model, "--effort=" + effort,
            *(["--resume=" + resume] if resume else []), "--append-system-prompt=" + guidance,
        ]
        prompt = TASK
    else:
        args = [
            "codex", "exec", *(["resume"] if resume else []), "--json",
            "--dangerously-bypass-approvals-and-sandbox", "--skip-git-repo-check",
            "-c", 'model_provider="openai"',
            "-c", "features.multi_agent=false", "-c", "features.multi_agent_v2=false",
            "--dangerously-bypass-hook-trust",
            "-c", 'hooks.PostToolUse=[{hooks=[{type="command",command="tau inbox --hook"}]}]',
            "-m", model, "-c", f'model_reasoning_effort="{effort}"',
            *([resume] if resume else []), "-",
        ]
        prompt = guidance + "\n\n" + TASK
    # fmt: on
    env = dict(
        os.environ,
        TRIAL_ENGINE=engine,
        TRIAL_MODEL=model,
        TRIAL_EFFORT=effort,
        TRIAL_PROMPT_MODE=mode,
        TAU_RUN="fixture",
    )
    server.posts = []
    server.discover = discover
    result = subprocess.run(
        args, input=prompt, env=env, text=True, capture_output=True, timeout=30, check=False
    )
    if (
        result.returncode != 1
        or STOP not in result.stdout + result.stderr
        or len(server.posts) != (2 if discover else 1)
    ):
        raise ValueError(f"{mode} failed fixture rejection ({len(server.posts)} requests)")
    for body in server.posts:
        assert body["model"] == model, "Model changed"
        config = body.get("reasoning", body.get("output_config"))
        assert config["effort"] == effort, "Effort changed"
    session, available = launch_info(engine, result.stdout)
    assert session and (not resume or session == resume)
    return server.posts, session, available


def launch_info(engine, output):
    events = [json.loads(line) for line in output.splitlines()]
    if engine == "claude-code":
        from session_audit import check_claude_init

        (init,) = [e for e in events if e.get("subtype") == "init"]
        check_claude_init(init)
        assert "WebSearch" in init["tools"] and "ToolSearch" in init["tools"]
        return init["session_id"], init["tools"]
    assert engine == "codex"
    (session,) = [e["thread_id"] for e in events if e["type"] == "thread.started"]
    return session, None


def claude_delta(default, empty):
    from session_audit import BLOCKED_CLAUDE_TOOLS

    for body in (default, empty):
        metadata = json.loads(body["metadata"]["user_id"])
        del metadata["session_id"], metadata["device_id"]
        body["metadata"]["user_id"] = metadata
        billing = body["system"].pop(0)
        assert billing["text"].startswith("x-anthropic-billing-header:")
        row = body["messages"][0]
        assert row["role"] == "user" and row["content"][-1]["text"] == TASK
        assert any(GUIDE in t["text"] for t in row["content"])
        assert BLOCKED_CLAUDE_TOOLS.isdisjoint(t["name"] for t in body["tools"])
    if len(default["system"]) == 3:
        middle = default["system"].pop(1)
        assert middle["type"] == "text" and middle["text"]
        assert "cache_control" not in default["system"][0]
        # Bare moves the shared prefix cache boundary to the identity and loses global scope.
        default["system"][0]["cache_control"] = middle.pop("cache_control")
        scope = default["system"][0]["cache_control"].pop("scope")
        assert scope == "global"
        assert set(middle) == {"type", "text"}
        default["system"][-1]["text"] = middle["text"] + "\n\n" + default["system"][-1]["text"]
    base = default["system"][-1]["text"]
    assert len(default["system"]) == 2 and base.endswith("\n\n" + APPEND)
    removed = base.removesuffix("\n\n" + APPEND)
    assert "denied call" in removed and "confirm first" in removed, "Unknown Claude base"
    assert removed.count("`/trial/.claude/projects/-app/memory/`") == 1, (
        "Unknown Claude memory path"
    )
    assert len(empty["system"]) == 2 and empty["system"][-1]["text"] == APPEND, (
        "Claude fallback or append drift"
    )
    default["system"][-1]["text"] = APPEND
    reminder = default["messages"][0]["content"].pop(1)["text"]
    assert "# gitStatus" in reminder and "Current branch" in reminder, "Unknown Git context"
    return removed, len(reminder), empty["tools"]


def codex_delta(default, empty, resume):
    for body in (default, empty):
        assert "instructions" not in body and body["input"][0]["type"] == "additional_tools"
        for item in body["input"]:
            item.pop("id", None)
            metadata = item.get("internal_chat_message_metadata_passthrough", {})
            metadata.pop("create_time", None)
            metadata.pop("turn_id", None)
        meta = body["client_metadata"]
        details = json.loads(meta["x-codex-turn-metadata"])
        assert details["model"] == body["model"] and "sandbox_mode" in details
        for key in ("session_id", "thread_id", "root_turn_id", "turn_id"):
            del meta[key], details[key]
        for key in ("window_id", "context_window_id", "turn_started_at_unix_ms"):
            del details[key]
        del meta["x-codex-window-id"], body["prompt_cache_key"]
        del (
            details["installation_id"],
            meta["x-codex-installation-id"],
            meta["x-codex-ws-stream-request-start-ms"],
        )
        meta["x-codex-turn-metadata"] = details
    message = default["input"].pop(1)
    assert message["type"] == "message" and message["role"] == "developer"
    (part,) = message["content"]
    removed = part["text"]
    assert "explicit authorization" in removed and "irreversible" in removed, "Unknown Codex base"
    rows = [item for item in empty["input"] if item["type"] == "message"]
    users = [r for r in rows if r["role"] == "user"]
    assert GUIDE in users[0]["content"][0]["text"]
    guidance = [APPEND, EXTRA] if resume else [APPEND]
    assert [[t["text"] for t in row["content"]] for row in users[1:]] == [
        [text + "\n\n" + TASK] for text in guidance
    ], "Codex guidance or task drift"
    assert any("<permissions instructions>" in t["text"] for r in rows for t in r["content"])
    return removed, 0, empty["input"][0]["tools"]


def compare(pin, default, empty, *, resume=False):
    if pin[0] == "claude-code":
        removed, git_chars, tools = claude_delta(default, empty)
    else:
        removed, git_chars, tools = codex_delta(default, empty, resume)
    if default != empty:
        changed = [k for k in default.keys() | empty.keys() if default.get(k) != empty.get(k)]
        raise ValueError(f"Vendor fallback or unexpected request differences in {changed}")
    assert removed and tools
    if pin[0] == "codex":
        assert not any(t.get("name") == "collaboration" for t in tools), "Native Codex subagents"
    schemas = json.dumps(tools, sort_keys=True).encode()
    result = {
        "pin": pin,
        "removed_chars": len(removed),
        "removed_bytes": len(removed.encode()),
        "tool_count": len(tools),
        "git_context_chars_removed": git_chars,
        "removed_sha256": hashlib.sha256(removed.encode()).hexdigest(),
        "tools_sha256": hashlib.sha256(schemas).hexdigest(),
        "scope": "Synthetic request comparison and local session checks only. Provider processing unverified.",
    }
    if pin[0] == "claude-code":
        result["tools_bytes"] = len(schemas)
        identity = empty["system"][0]["text"]
        result["identity_sha256"] = hashlib.sha256(identity.encode()).hexdigest()
    return result


def capture(server, pin, mode):
    home = Path.home()
    assert home == Path("/trial") and Path.cwd() == Path("/")
    assert mode in ("default", "noprompt")
    home.mkdir()
    (home / "logs").mkdir()
    if pin[0] == "claude-code":
        (home / ".claude").mkdir()
        (home / ".claude/bench-token").write_text("synthetic")
    else:
        (home / ".codex").mkdir()
        auth = {
            "auth_mode": "chatgpt",
            "tokens": {
                "id_token": "e30.e30.fixture",
                "access_token": "fixture",
                "refresh_token": "fixture",
            },
            "last_refresh": datetime.now(timezone.utc).isoformat(),
        }
        (home / ".codex/auth.json").write_text(json.dumps(auth))
    repo = Path("/app")
    repo.mkdir()
    os.chdir(repo)
    subprocess.run(["git", "init", "-q", "-b", "main"], check=True)
    for name in ("CLAUDE.md", "AGENTS.md"):
        Path(name).write_text(GUIDE + "\n")
    bodies, session, tools = request(server, pin, mode)
    deferred = []
    if pin[0] == "claude-code":
        initial = {tool["name"] for tool in bodies[0]["tools"]}
        deferred = sorted(set(tools) - initial)
        assert "ToolSearch" in initial and deferred, "Missing Claude tool discovery"
    resumed, _, resumed_tools = request(server, pin, mode, session, deferred)
    assert tools == resumed_tools, "CLI tools changed on resume"
    bodies.extend(resumed)
    if deferred:
        final, _, final_tools = request(server, pin, mode, session)
        assert tools == final_tools, "CLI tools changed after discovery"
        bodies.extend(final)
    os.chdir("/")
    repo.rename("/" + mode + "-repo")
    home.rename("/" + mode + "-home")
    return bodies, tools


def verify_journal(pin, mode, evidence):
    from session_audit import audit_sessions

    engine, model, effort = pin
    home = Path("/" + mode + "-home")
    row = {
        "engine": engine,
        "model": model,
        "effort": effort,
        "prompt_mode": mode,
        "agent_runs": [],
        "probe_base_sha256": evidence["removed_sha256"],
        "probe_tools_sha256": evidence["tools_sha256"],
    }
    if engine == "claude-code":
        row["probe_identity_sha256"] = evidence["identity_sha256"]
        row["probe_available_sha256"] = evidence["available_sha256"]
        row["probe_tool_catalog"] = evidence["tool_catalog"]
    launches = []
    for path in (home / "logs").glob("*.jsonl"):
        label, phase, job = path.with_suffix(".jsonl.launch").read_text().splitlines()
        assert label == mode and job == "fixture"
        launches.append((path, job, phase))
    turns = evidence["turns_per_mode"]
    assert sorted(phase for _, _, phase in launches) == ["fresh"] + ["resume"] * (turns - 1)
    folder = ".codex/sessions" if engine == "codex" else ".claude/projects"
    (journal,) = (home / folder).rglob("*.jsonl")
    with journal.open("rb") as stream:
        audit_sessions(row, launches, [(journal, None, stream)])
    session = row["session_evidence"][0]
    assert session["turns"] == turns
    if engine == "claude-code":
        assert session["requests"] == 4
        assert session["shape"]["tools_sha256"] == evidence["catalog_sha256"]


def tool_catalog(initial, full, available):
    from session_audit import digest

    names = {t["name"] for t in initial}
    all_names = {t["name"] for t in full}
    assert len(names) == len(initial) and len(all_names) == len(full)
    assert all_names == names | set(available) and all_names > names
    assert [t for t in full if t["name"] in names] == initial, "Initial Claude schemas changed"
    return [
        {
            "requires": None if t["name"] in names else digest(t["name"].encode()),
            "schema": digest(json.dumps(t, sort_keys=True).encode()),
        }
        for t in full
    ]


def fixture(pin):
    sys.path.insert(0, "/")
    from probe_server import loopback

    assert len(pin) == 3 and pin[0] in ("codex", "claude-code")
    with loopback(pin[0]) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            default, tools = capture(server, pin, "default")
            empty, bare_tools = capture(server, pin, "noprompt")
        finally:
            server.shutdown()
    evidence = compare(pin, default[0], empty[0])
    resumed = compare(pin, default[1], empty[1], resume=True)
    assert resumed == evidence, "Resume drift"
    assert tools == bare_tools, "CLI tools differ between variants"
    if pin[0] == "claude-code":
        expanded = compare(pin, default[2], empty[2])
        final = compare(pin, default[3], empty[3])
        assert expanded == final, "Discovered tools changed on resume"
        for key in ("identity_sha256", "removed_sha256", "git_context_chars_removed"):
            assert expanded[key] == evidence[key], "Prompt changed after discovery"
        evidence["tool_catalog"] = tool_catalog(default[0]["tools"], default[2]["tools"], tools)
        evidence["catalog_sha256"] = expanded["tools_sha256"]
        evidence["available_sha256"] = hashlib.sha256(json.dumps(tools).encode()).hexdigest()
        evidence["available_count"] = len(tools)
    evidence["turns_per_mode"] = 3 if pin[0] == "claude-code" else 2
    for mode in ("default", "noprompt"):
        verify_journal(pin, mode, evidence)
    print(json.dumps(evidence))


if __name__ == "__main__":
    fixture(sys.argv[1:])
