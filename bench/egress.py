"""A loopback HTTPS proxy for otherwise networkless trial containers."""

import contextlib
import select
import socket
import socketserver
import threading

PROVIDERS = {"api.anthropic.com", "chatgpt.com", "api.openai.com"}


def relay(left, right):
    assert left is not right
    while True:
        ready, _, _ = select.select([left, right], [], [], 120)
        if not ready:
            return
        for source in ready:
            data = source.recv(65536)
            if not data:
                return
            target = right if source is left else left
            target.sendall(data)


class Connect(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(15)
        fields = self.rfile.readline(4096).split()
        allowed = {f"{host}:443".encode() for host in PROVIDERS}
        if len(fields) != 3 or fields[0] != b"CONNECT" or fields[1] not in allowed:
            self.wfile.write(b"HTTP/1.1 403 Forbidden\r\n\r\n")
            return
        for _ in range(100):
            if self.rfile.readline(4096) == b"\r\n":
                break
        else:
            raise ValueError("invalid CONNECT headers")

        host = fields[1].decode().split(":")[0]
        assert host in PROVIDERS
        with socket.create_connection((host, 443), timeout=15) as remote:
            try:
                self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
                relay(self.connection, remote)
            except (BrokenPipeError, ConnectionResetError):
                return  # Either endpoint can close an idle tunnel first.


class Forward(socketserver.BaseRequestHandler):
    def handle(self):
        with socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect("/tools/https.sock")
            relay(self.request, upstream)


@contextlib.contextmanager
def provider_proxy(directory, handler=Connect):
    path = directory / "https.sock"
    with socketserver.ThreadingUnixStreamServer(str(path), handler) as server:
        path.chmod(0o666)  # Only traversable from the private bundle or its container mount.
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield
        finally:
            server.shutdown()
            thread.join()
            path.unlink()


if __name__ == "__main__":
    with socketserver.ThreadingTCPServer(("127.0.0.1", 8090), Forward) as server:
        server.serve_forever()
