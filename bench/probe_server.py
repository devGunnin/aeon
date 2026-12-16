"""Reject stock CLI requests on loopback inside the probe's private network."""

import base64
import hashlib
import json
import os
import ssl
import subprocess
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STOP = "Offline fixture stop"
ERROR = {"type": "invalid_request_error", "message": STOP}


class Reject(BaseHTTPRequestHandler):
    def log_message(self, *args):
        # Request paths can contain identifiers.
        return

    def do_CONNECT(self):
        if self.path != self.server.host + ":443":
            self.send_error(403)
            return
        self.send_response_only(200)
        self.end_headers()
        with self.server.context.wrap_socket(self.connection, server_side=True) as tls:
            Reject(tls, self.client_address, self.server)

    def do_POST(self):
        if self.path.split("?")[0] != "/v1/messages":
            self.send_error(404)
            return
        assert isinstance(self.connection, ssl.SSLSocket)
        assert (
            self.headers.get("Authorization") == "Bearer synthetic"
            and "x-api-key" not in self.headers
        )
        length = int(self.headers["Content-Length"])
        assert 0 < length < 10_000_000
        data = json.loads(self.rfile.read(length))
        assert "system" in data and "messages" in data
        self.server.posts.append(data)
        self.send_response(400)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"type": "error", "error": ERROR}).encode())

    def do_GET(self):
        if (
            self.path != "/backend-api/codex/responses"
            or self.headers.get("Upgrade") != "websocket"
        ):
            self.send_error(404)
            return
        assert isinstance(self.connection, ssl.SSLSocket)
        assert self.headers.get("Authorization") == "Bearer fixture"
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
        self.protocol_version = "HTTP/1.1"
        self.send_response_only(101)
        self.send_header("Connection", "Upgrade")
        self.send_header("Upgrade", "websocket")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.end_headers()
        self.server.posts.append(self.codex_request())
        reply = json.dumps({"type": "error", "status": 400, "error": ERROR}).encode()
        assert len(reply) < 126
        self.wfile.write(bytes([0x81, len(reply)]) + reply)

    def codex_request(self):
        # The pinned client sends one final, masked WebSocket text frame.
        opcode, size = self.rfile.read(2)
        assert opcode == 0x81 and size & 0x80
        length = size & 0x7F
        if length >= 126:
            length = int.from_bytes(self.rfile.read(2 if length == 126 else 8), "big")
        assert 0 < length < 10_000_000
        mask = self.rfile.read(4)
        data = self.rfile.read(length)
        assert len(data) == length
        request = json.loads(bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
        assert request["type"] == "response.create" and request["input"]
        return request


def loopback(engine):
    assert engine in ("codex", "claude-code")
    host = "chatgpt.com" if engine == "codex" else "api.anthropic.com"
    # fmt: off
    subprocess.run([
        "openssl", "req", "-config", "/dev/null", "-x509", "-newkey", "rsa:2048",
        "-nodes", "-days", "1", "-subj", f"/CN={host}", "-addext", f"subjectAltName=DNS:{host}",
        "-keyout", "/tmp/key", "-out", "/tmp/cert",
    ], check=True, capture_output=True, timeout=10)
    # fmt: on
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("/tmp/cert", "/tmp/key")
    os.environ.update(
        HTTPS_PROXY="http://127.0.0.1:8090",
        NO_PROXY="localhost,127.0.0.1",
        SSL_CERT_FILE="/tmp/cert",
        NODE_EXTRA_CA_CERTS="/tmp/cert",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 8090), Reject)
    server.host = host
    server.context = context
    server.posts = []
    return server
