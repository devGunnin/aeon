"""Tau's HTTP surface for the scripted demo and tests. No engines."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from sys import argv
from threading import Event
from time import time
from urllib.request import Request, urlopen

if argv[1] == "send":
    base, token = os.environ["TAU_BUS"].split("/#")
    sender = os.environ["TAU_NAME"]
    to, text = argv[2:]
    message = json.dumps({"from": sender, "to": to, "text": text, "ts": time()})
    request = Request(base + "/send", message.encode(),
                      {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
    with urlopen(request, timeout=3) as response:
        response.read()
    raise SystemExit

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
            runs = json.loads(peers.read_bytes()) if peers.exists() else []
            if self.server.orchestrator:
                runs.append(self.server.orchestrator)
            self.wfile.write(json.dumps(runs).encode())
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
        reply = []
        if self.path == "/run" and data.get("id") == "orchestrator":
            if self.server.orchestrator or data.get("time_limit") != {"secs": 0, "nanos": 1}:
                self.send_error(400, "expected one address-only registration")
                return
            done = {"status": "timed_out"}
            events = [{"type": "register", "job": data},
                      {"type": "finished", "id": data["id"], "done": done, "ts": time()}]
            with journal.open("a") as f:
                f.writelines(json.dumps(event) + "\n" for event in events)
            self.server.orchestrator = {**data, **done, "parent": None}
            reply = {"type": "done", "id": data["id"], **done}
        elif self.path == "/inbox" and data == {"id": "orchestrator", "timeout": 0}:
            journal.with_suffix(".consumed").touch()
        elif self.path == "/wait" and journal.with_suffix(".result").exists():
            reply = [json.loads(journal.with_suffix(".result").read_bytes())]
            assert data["ids"] == [reply[0]["id"]]
            hold = journal.with_suffix(".hold")
            journal.with_suffix(".waiting").touch()
            for _ in range(300):
                if not hold.exists():
                    break
                Event().wait(0.01)
        elif self.path == "/send" and ready.wait(3):
            if data["to"] == "orchestrator" and not self.server.orchestrator:
                self.send_error(400, "unknown run orchestrator")
                return
            entry = json.dumps({"type": "send", "message": {"ts": time(), **data}}) + "\n"
            with journal.open("a") as f:
                f.write(entry)
            self.server.stream.write(entry.encode())
        else:
            self.send_error(400)
            return
        self.send_response_only(200)
        self.end_headers()
        self.wfile.write(json.dumps(reply).encode())


with ThreadingHTTPServer(("127.0.0.1", 0), Bus) as server:
    server.orchestrator = None
    for event in map(json.loads, journal.read_text().splitlines()):
        if event["type"] == "register" and event["job"]["id"] == "orchestrator":
            server.orchestrator = {**event["job"], "parent": None, "status": "timed_out"}
    url = f"http://127.0.0.1:{server.server_port}/#test-bus"
    journal.with_suffix(".server").write_text(f"{os.getpid()} {url}")
    print(url, flush=True)
    server.serve_forever()
