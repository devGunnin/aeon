"""Offline first-request differential for the staged prompt pair. No provider access."""

import hashlib
import json
import os
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread

GUIDE = "FIXTURE_PROJECT_GUIDANCE"
APPEND = "FIXTURE_TAU_PREAMBLE\n\nFIXTURE_AEON_EXTRA"
TASK = "FIXTURE_BRIEF\n\nFIXTURE_DELIVERY"
STOP = "Offline fixture stop"


def probe(tools, engine, model, effort, directory):
    """Run once for the entire series, before starting the proxy or any trial."""
    cli = engine.removesuffix("-code")
    assert cli in ("claude", "codex") and model and effort
    assert directory.is_dir() and tools.is_dir()
    # fmt: off
    command = [
        "bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--clearenv",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
        "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
        "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/trial",
        "--ro-bind", tools / cli, f"/tools/{cli}",
        "--ro-bind", tools / (cli + ".bin"), f"/tools/{cli}.bin",
        "--ro-bind", Path(__file__).resolve(), "/probe.py",
        "--setenv", "HOME", "/trial", "--setenv", "PATH", "/tools:/usr/bin:/bin",
        "--dir", "/app", "--chdir", "/app",
        "python3", "-I", "/probe.py", engine, model, effort,
    ]
    # fmt: on
    log = directory / "prompt-probe.log"
    with log.open("x") as errors:
        result = subprocess.run(
            command, stdout=subprocess.PIPE, stderr=errors, timeout=90, check=False
        )
    if result.returncode:
        raise ValueError(
            f"Unverified prompt pair. Inspect {log} for namespace, CLI or request drift. "
            "Recheck the pinned build and model before running."
        )
    evidence = json.loads(result.stdout)
    if evidence["pin"] != [engine, model, effort] or not evidence["removed_chars"]:
        raise ValueError("Offline probe returned inconsistent evidence")
    return evidence


class Reject(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers["Content-Length"])
        assert 0 < length < 10_000_000
        data = json.loads(self.rfile.read(length))
        assert isinstance(data, dict)
        if self.path.split("?")[0] == self.server.endpoint and (
            "system" in data or "input" in data
        ):
            self.server.posts.append(data)
        self.send_response(400)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        error = {"type": "invalid_request_error", "message": STOP}
        self.wfile.write(json.dumps({"type": "error", "error": error}).encode())


def request(server, pin, mode):
    engine, model, effort = pin
    # fmt: off
    if engine == "claude-code":
        hook = {"type": "command", "command": "tau inbox --hook"}
        settings = {"hooks": {"PostToolUse": [{"hooks": [hook]}]}}
        args = [
            "claude", "-p", "--output-format", "stream-json", "--verbose",
            "--permission-mode", "manual", "--disallowedTools", "Task,Agent",
            "--settings=" + json.dumps(settings), "--model=" + model, "--effort=" + effort,
            "--append-system-prompt=" + APPEND,
        ]
        prompt = TASK
    else:
        args = [
            "codex", "exec", "--json", "--ephemeral", "--strict-config", "--sandbox",
            "read-only", "-m", model, "-c", f'model_reasoning_effort="{effort}"',
            "-c", "features.multi_agent=false", "-c", "features.multi_agent_v2=false",
            "-c", 'hooks.PostToolUse=[{hooks=[{type="command",command="tau inbox --hook"}]}]',
            "-",
        ]
        prompt = APPEND + "\n\n" + TASK
    # fmt: on
    env = dict(
        os.environ,
        TRIAL_ENGINE=engine,
        TRIAL_MODEL=model,
        TRIAL_EFFORT=effort,
        TRIAL_PROMPT_MODE=mode,
        TAU_RUN="fixture",
    )
    server.posts.clear()
    result = subprocess.run(
        args, input=prompt, env=env, text=True, capture_output=True, timeout=30, check=False
    )
    if result.returncode != 1 or STOP not in result.stdout + result.stderr or not server.posts:
        raise ValueError(f"{mode} did not reach fixture: {result.stderr[-500:]}")
    body = server.posts[0]
    assert body["model"] == model, "Model changed"
    assert body.get("reasoning", body.get("output_config"))["effort"] == effort, "Effort changed"
    return body


def claude_delta(default, empty):
    for body in (default, empty):
        metadata = json.loads(body["metadata"]["user_id"])
        del metadata["session_id"]
        body["metadata"]["user_id"] = metadata
        billing = body["system"].pop(0)
        assert billing["text"].startswith("x-anthropic-billing-header:")
        row = body["messages"][0]
        assert row["role"] == "user" and row["content"][-1]["text"] == TASK
        assert any(GUIDE in t["text"] for t in row["content"])
        assert not any(t["name"] in ("Task", "Agent") for t in body["tools"])
    base = default["system"][-1]["text"]
    assert len(default["system"]) == 2 and base.endswith("\n\n" + APPEND)
    removed = base.removesuffix("\n\n" + APPEND)
    assert "denied call" in removed and "confirm first" in removed, "Unknown Claude base"
    assert removed.count("`/trial/.claude/projects/-app/memory/`") == 1, "Unknown Claude memory path"
    assert empty["system"][-1]["text"] == APPEND, "Claude fallback or append drift"
    default["system"][-1]["text"] = APPEND
    reminder = default["messages"][0]["content"].pop(1)["text"]
    assert "# gitStatus" in reminder and "Current branch" in reminder, "Unknown Git context"
    return removed, len(reminder), empty["tools"]


def codex_delta(default, empty):
    for body in (default, empty):
        assert "instructions" not in body and body["input"][0]["type"] == "additional_tools"
        for item in body["input"]:
            item.pop("id", None)
            metadata = item.get("internal_chat_message_metadata_passthrough", {})
            metadata.pop("create_time", None)
            metadata.pop("turn_id", None)
        meta = body["client_metadata"]
        details = json.loads(meta["x-codex-turn-metadata"])
        assert "sandbox_mode" in details and "model" in details
        for key in ("session_id", "thread_id", "root_turn_id", "turn_id"):
            del meta[key], details[key]
        for key in ("window_id", "context_window_id", "turn_started_at_unix_ms"):
            del details[key]
        del meta["x-codex-window-id"], body["prompt_cache_key"]
        meta["x-codex-turn-metadata"] = details
    message = default["input"].pop(1)
    assert message["type"] == "message" and message["role"] == "developer"
    (part,) = message["content"]
    removed = part["text"]
    assert "explicit authorization" in removed and "irreversible" in removed, "Unknown Codex base"
    rows = [item for item in empty["input"] if item["type"] == "message"]
    assert rows[-1]["role"] == "user" and [t["text"] for t in rows[-1]["content"]] == [
        APPEND + "\n\n" + TASK
    ]
    assert GUIDE in rows[-2]["content"][0]["text"]
    assert any("<permissions instructions>" in t["text"] for r in rows for t in r["content"])
    return removed, 0, empty["input"][0]["tools"]


def compare(pin, default, empty):
    delta = claude_delta if pin[0] == "claude-code" else codex_delta
    removed, git_chars, tools = delta(default, empty)
    if default != empty:
        changed = [k for k in default.keys() | empty.keys() if default.get(k) != empty.get(k)]
        raise ValueError(f"Vendor fallback or unexpected request differences in {changed}")
    assert removed and tools
    result = {
        "pin": pin,
        "removed_chars": len(removed),
        "git_context_chars_removed": git_chars,
        "removed_sha256": hashlib.sha256(removed.encode()).hexdigest(),
        "tools_sha256": hashlib.sha256(json.dumps(tools, sort_keys=True).encode()).hexdigest(),
        "scope": "Synthetic request comparison and local session checks only. Provider processing unverified.",
    }
    if pin[0] == "claude-code":
        identity = empty["system"][0]["text"]
        result["identity_sha256"] = hashlib.sha256(identity.encode()).hexdigest()
    return result


def fixture(pin):
    assert Path.home() == Path("/trial") and Path.cwd() == Path("/app")
    assert len(pin) == 3 and pin[0] in ("codex", "claude-code")
    for name in (".claude", ".codex", "logs"):
        (Path.home() / name).mkdir()
    # The subscription and API-key paths expose different tool definitions.
    Path("/trial/.claude/bench-token").write_text("synthetic")
    subprocess.run(["git", "init", "-q"], check=True)
    for name in ("CLAUDE.md", "AGENTS.md"):
        Path(name).write_text(GUIDE + "\n")
    with HTTPServer(("127.0.0.1", 0), Reject) as server:
        base = f"http://127.0.0.1:{server.server_port}"
        os.environ.update(
            ANTHROPIC_BASE_URL=base, CLAUDE_CODE_OAUTH_TOKEN="synthetic", OPENAI_API_KEY="synthetic"
        )
        Path("/trial/.codex/config.toml").write_text(
            f'openai_base_url = "{base}/v1"\n[projects."/app"]\ntrust_level = "trusted"\n'
        )
        server.posts = []
        server.endpoint = "/v1/messages" if pin[0] == "claude-code" else "/v1/responses"
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            default = request(server, pin, "default")
            empty = request(server, pin, "noprompt")
        finally:
            server.shutdown()
    print(json.dumps(compare(pin, default, empty)))


if __name__ == "__main__":
    fixture(sys.argv[1:])
