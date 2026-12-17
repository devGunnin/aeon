"""Stand in for the Claude provider so a rehearsal runs everything except a model."""

import base64
import io
import json
import shlex
import ssl
import subprocess
import tarfile
import threading
from http.server import BaseHTTPRequestHandler

HOST = "api.anthropic.com"
TASK = "session-window-debug"
ORCHESTRATOR = "You are Aeon's orchestrator."
REQUEST = "Complete the task in repository 'task'."


def solution(dataset):
    """Shell command that applies the task's reference solution to the working copy."""
    files = sorted((dataset / TASK / "solution/files").glob("*.py"))
    if not files:
        raise ValueError(f"No reference solution for {TASK} in {dataset}")
    packed = io.BytesIO()
    with tarfile.open(fileobj=packed, mode="w:gz") as archive:
        for path in files:
            archive.add(path, path.name)
    data = base64.b64encode(packed.getvalue()).decode()
    return (
        f"echo {data} | base64 -d | tar -xz --no-same-owner -C app"
        " && git add -A && git commit -qm 'Apply the reference solution'"
    )


def queue(model, effort):
    # Aeon v0.1.0 requires a brief.
    item = ["--repo", "task", "--title", "Rehearsal", "--brief", "Rehearsal"]
    settings = ["--engine", "claude-code", "--model", model, "--effort", effort]
    return shlex.join(["aeon", "queue", *item, *settings])


def texts(content):
    if isinstance(content, str):
        return content
    return "\n".join(block.get("text", "") for block in content if block["type"] == "text")


def decide(body, solve):
    """Return the shell command for this turn, or None once there is nothing left to do."""
    if "Bash" not in {tool.get("name") for tool in body.get("tools", [])}:
        return None
    message = [m for m in body["messages"] if m["role"] == "user"][-1]
    content = message["content"]
    if not isinstance(content, str) and any(b["type"] == "tool_result" for b in content):
        return None
    if ORCHESTRATOR not in texts(body["system"]):
        return solve
    # Delivery events also start orchestrator turns. Only the operator's request queues work.
    if REQUEST not in texts(content):
        return None
    return queue(body["model"], body["output_config"]["effort"])


def frames(model, command):
    """Server-sent events for one Bash call, or for a closing message without a command."""
    if command:
        block = {"type": "tool_use", "id": "toolu_rehearsal", "name": "Bash", "input": {}}
        arguments = json.dumps({"command": command, "description": "Rehearsal step"})
        delta = {"type": "input_json_delta", "partial_json": arguments}
    else:
        block = {"type": "text", "text": ""}
        delta = {"type": "text_delta", "text": "Rehearsal step finished."}
    message = {
        "type": "message",
        "id": "msg_rehearsal",
        "role": "assistant",
        "model": model,
        "content": [],
        "usage": {"input_tokens": 1, "output_tokens": 1},
    }
    stop = {"stop_reason": "tool_use" if command else "end_turn"}
    return [
        ("message_start", {"message": message}),
        ("content_block_start", {"index": 0, "content_block": block}),
        ("content_block_delta", {"index": 0, "delta": delta}),
        ("content_block_stop", {"index": 0}),
        ("message_delta", {"delta": stop, "usage": {"output_tokens": 2}}),
        ("message_stop", {}),
    ]


class Script:
    """State shared by every connection of one rehearsal."""

    def __init__(self, directory, token, solve):
        self.token = token
        self.solve = solve
        self.lock = threading.Lock()
        self.accepted = 0
        self.rejected = 0
        self.certificate = directory / "rehearsal.crt"
        key = directory / "rehearsal.key"
        # fmt: off
        subprocess.run([
            "openssl", "req", "-config", "/dev/null", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-days", "1", "-subj", f"/CN={HOST}", "-addext", f"subjectAltName=DNS:{HOST}",
            "-keyout", key, "-out", self.certificate,
        ], check=True, capture_output=True, timeout=10)
        # fmt: on
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(self.certificate, key)

    def authorize(self, headers):
        allowed = headers.get("Authorization") == f"Bearer {self.token}"
        allowed = allowed and "x-api-key" not in headers
        with self.lock:
            if allowed:
                self.accepted += 1
            else:
                self.rejected += 1
        return allowed

    def handler(self):
        return type("Scripted", (Provider,), {"script": self})


class Provider(BaseHTTPRequestHandler):
    """Terminate TLS for the one provider host. Nothing leaves this machine."""

    script: Script

    def log_message(self, *args):
        return  # Request paths can contain identifiers.

    def do_CONNECT(self):
        if self.path != HOST + ":443":
            self.send_error(403)
            return
        self.send_response_only(200)
        self.end_headers()
        with self.script.context.wrap_socket(self.connection, server_side=True) as tls:
            type(self)(tls, self.client_address, self.server)

    def reply(self, status, kind, body):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if not isinstance(self.connection, ssl.SSLSocket) or (
            self.path.split("?")[0] != "/v1/messages"
        ):
            self.send_error(404)
            return
        if not self.script.authorize(self.headers):
            error = {"type": "authentication_error", "message": "Rehearsal token mismatch"}
            data = json.dumps({"type": "error", "error": error}).encode()
            self.reply(401, "application/json", data)
            return
        request = json.loads(body)
        events = frames(request["model"], decide(request, self.script.solve))
        stream = "".join(
            f"event: {kind}\ndata: {json.dumps({'type': kind, **data})}\n\n"
            for kind, data in events
        )
        self.reply(200, "text/event-stream", stream.encode())

    def do_GET(self):
        if self.path == "/api/claude_code/policy_limits":
            self.reply(200, "application/json", b'{"restrictions":{}}')
        else:
            self.send_error(404)


def verdict(trials, script):
    """Every arm must authenticate, deliver and pass. Anything else is broken plumbing."""
    failed = [f"{r['id']} {r['status']} {r['error']}".strip() for r in trials]
    failed = [text for text, r in zip(failed, trials, strict=True) if r["status"] != "pass"]
    if script.rejected:
        failed.append(f"{script.rejected} requests did not carry the configured token")
    if script.accepted < 2 * len(trials):
        failed.append(f"Only {script.accepted} authenticated model requests")
    scope = "REHEARSAL with a scripted model. These results are not a score."
    outcome = "failed: " + " | ".join(failed) if failed else "passed in every arm"
    return f"{scope}\nPlumbing {outcome}. {script.accepted} authenticated requests.", bool(failed)
