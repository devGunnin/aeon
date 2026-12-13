"""Pneuma's HTTP surface for the scripted demo and tests. No engines."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from sys import argv
from threading import Event

journal = Path(argv[1])
journal.touch()
ready = Event()


class Bus(BaseHTTPRequestHandler):
    def authorized(self):
        if self.headers.get("Authorization") == "Bearer test-bus":
            return True
        self.send_error(401)
        return False

    def do_GET(self):
        if not self.authorized():
            return
        if self.path == "/peers":
            self.send_response_only(200)
            self.end_headers()
            peers = journal.with_suffix(".peers")
            self.wfile.write(peers.read_bytes() if peers.exists() else b"[]")
            return
        if self.path != "/events":
            self.send_error(404)
            return
        self.send_response_only(200)
        self.end_headers()
        self.server.stream = self.wfile
        ready.set()
        self.rfile.read()

    def do_POST(self):
        if not self.authorized():
            return
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/inbox" and data == {"id": "orchestrator", "timeout": 0}:
            journal.with_suffix(".consumed").touch()
        elif self.path == "/send" and ready.wait(3):
            entry = json.dumps({"type": "send", "message": data}) + "\n"
            with journal.open("a") as f:
                f.write(entry)
            self.server.stream.write(entry.encode())
        else:
            self.send_error(400)
            return
        self.send_response_only(200)
        self.end_headers()
        self.wfile.write(b"[]")


with ThreadingHTTPServer(("127.0.0.1", 0), Bus) as server:
    url = f"http://127.0.0.1:{server.server_port}/#test-bus"
    journal.with_suffix(".server").write_text(f"{os.getpid()} {url}")
    print(url, flush=True)
    server.serve_forever()
