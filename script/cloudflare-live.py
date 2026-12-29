#!/usr/bin/env python3
"""`drt p2p --cloudflare` over Cloudflare's real edge.

A web server on this machine, a match server, a parked drt with the real
plugin, and a caller. The caller is handed a https://*.trycloudflare.com
URL, and that URL is fetched from the public internet.

    script/cloudflare-live.py <drt> <cloudflare plugin>

It opens one anonymous quick tunnel and closes it. It needs outbound UDP
7844 and DNS, so .github/workflows/cloudflare-live.yml runs it by hand
only; what needs no Cloudflare is tested by crates/drt/tests/p2p_cloudflare.rs
and plugins/cloudflare/tests/.

Surface

Entry point: the command line above. Exits 0 when every row of CHECKS passed.
"""

import base64
import hashlib
import http.client
import http.server
import json
import os
import pathlib
import secrets
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

# Seconds a drt has to say it is ready, and a caller to be answered.
READY = 60
# Seconds a new hostname has to answer from the internet, and a closed one
# to stop answering.
REACHABLE = 120
GONE = 60
# Bytes posted through the tunnel and back.
BODY = 1_000_000
# Resolves the hostname. The machine's own resolver would remember a "no such
# name" from before the name existed.
RESOLVER = "https://1.1.1.1/dns-query"
# What the web server answers GET / with: new each run, so nothing else can.
TOKEN = secrets.token_hex(16)

# Run in order; the last one stops the park.
CHECKS = [
    ("a caller is handed a trycloudflare.com URL", lambda t: t.is_handed_a_url()),
    ("the URL reaches the parked side's port", lambda t: t.reaches_the_port()),
    ("a large body goes there and back", lambda t: t.echoes_a_body()),
    ("a WebSocket opens and carries a message", lambda t: t.carries_a_websocket()),
    ("a second caller is handed the same URL", lambda t: t.shares_the_url()),
    ("the URL stops working once the park stops", lambda t: t.closes_with_the_park()),
]


# depth: the web server the tunnel leads to


class Local(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.headers.get("Upgrade", "").lower() == "websocket":
            return self.websocket()
        self.reply(TOKEN.encode())

    def do_POST(self):
        self.reply(self.rfile.read(int(self.headers["Content-Length"])))

    def reply(self, body):
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def websocket(self):
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept(self.headers["Sec-WebSocket-Key"]))
        self.end_headers()
        self.close_connection = True
        text = read_frame(self.rfile)
        self.wfile.write(bytes([0x81, len(text)]) + text)

    def log_message(self, *_):
        pass


# depth: as much WebSocket as one short text message each way takes


def accept(key):
    guid = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    return base64.b64encode(hashlib.sha1((key + guid).encode()).digest()).decode()


def read_frame(stream):
    head = stream.read(2)
    if len(head) < 2 or head[0] != 0x81:
        raise OSError(f"not a text frame: {head!r}")
    mask = stream.read(4) if head[1] & 0x80 else bytes(4)
    return bytes(b ^ mask[i % 4] for i, b in enumerate(stream.read(head[1] & 0x7F)))


# depth: reaching a hostname by an address looked up over HTTPS


# Found once and kept. The resolver is many machines, and for the first
# minutes one can still say "no such name" after another gave the address.
ADDRESSES = {}


def address(host):
    if host in ADDRESSES:
        return ADDRESSES[host]
    ask = urllib.request.Request(
        f"{RESOLVER}?name={host}&type=A", headers={"accept": "application/dns-json"}
    )
    with urllib.request.urlopen(ask, timeout=10) as answer:
        found = [a["data"] for a in json.load(answer).get("Answer", []) if a["type"] == 1]
    if not found:
        raise OSError(f"{host} has no address yet")
    ADDRESSES[host] = found[0]
    return found[0]


def dial(host):
    raw = socket.create_connection((address(host), 443), timeout=20)
    return ssl.create_default_context().wrap_socket(raw, server_hostname=host)


def fetch(host, method="GET", body=None):
    conn = http.client.HTTPSConnection(host, timeout=20)
    conn.sock = dial(host)
    try:
        conn.request(method, "/", body=body)
        answer = conn.getresponse()
        return answer.status, answer.read()
    finally:
        conn.close()


def until(seconds, what, test):
    """Run `test` until it returns something true. An OSError is a "not yet"."""
    deadline = time.monotonic() + seconds
    while True:
        try:
            last = test()
            if last:
                return last
        except (OSError, http.client.HTTPException) as e:
            last = e
        if time.monotonic() > deadline:
            raise AssertionError(f"{what}: not within {seconds}s (last: {last!r})")
        time.sleep(2)


# depth: the processes


class Tunnel:
    def __init__(self, drt, plugin, home):
        self.drt, self.home, self.logs, self.running = drt, home, [], []
        self.plugin = plugin
        self.web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Local)

    def open(self):
        threading.Thread(target=self.web.serve_forever, daemon=True).start()

        manifest = subprocess.run([self.plugin, "--manifest"], check=True, capture_output=True)
        (self.home / "cloudflare.plugin.json").write_bytes(manifest.stdout)
        wired = {"plugins": {"cloudflare": {"manifest": str(self.home / "cloudflare.plugin.json")}}}
        (self.home / "pc.json").write_text(json.dumps(wired))

        with socket.create_server(("127.0.0.1", 0)) as s:
            port = s.getsockname()[1]
        self.name = f"http://127.0.0.1:{port}/v1/pc"
        self.start("match", "listening on", "p2p", "--match", str(port))
        self.park = self.start(
            "park", "present at", "--config", "pc.json", "p2p", "--park", self.name,
            "--H", "auth=answerer-token",
            "--forward", f"127.0.0.1:{self.web.server_port}", "--cloudflare",
        )

    def start(self, label, ready, *args):
        log = self.home / f"{label}.log"
        self.logs.append(log)
        with log.open("wb") as out:
            child = subprocess.Popen([self.drt, *args], cwd=self.home, stdout=out, stderr=out)
        self.running.append(child)

        def said():
            if child.poll() is not None:
                raise AssertionError(f"{label} exited {child.returncode}")
            return ready in log.read_text(errors="replace")

        until(READY, f"{label} saying '{ready}'", said)
        return child

    def stop(self):
        for child in self.running:
            child.kill()
            child.wait()
        self.web.server_close()

    def ask(self):
        asked = [self.drt, "p2p", self.name, "--cloudflare"]
        out = subprocess.run(asked, cwd=self.home, capture_output=True, text=True, timeout=READY)
        assert out.returncode == 0, f"the caller failed: {out.stderr}"
        return out.stdout.strip()

    # depth: the checks

    def is_handed_a_url(self):
        self.url = self.ask()
        self.host = self.url.removeprefix("https://")
        ours = self.url.startswith("https://") and self.host.endswith(".trycloudflare.com")
        assert ours, f"got {self.url!r}"

    def reaches_the_port(self):
        want = (200, TOKEN.encode())
        until(REACHABLE, self.url, lambda: fetch(self.host) == want)

    def echoes_a_body(self):
        body = secrets.token_bytes(BODY)
        status, back = fetch(self.host, "POST", body)
        assert status == 200 and back == body, f"status {status}, {len(back)} bytes back"

    def carries_a_websocket(self):
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        with dial(self.host) as conn, conn.makefile("rb") as stream:
            conn.sendall(
                f"GET / HTTP/1.1\r\nHost: {self.host}\r\nUpgrade: websocket\r\n"
                f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n\r\n".encode()
            )
            status = stream.readline()
            headers = http.client.parse_headers(stream)
            assert b" 101 " in status, f"answered {status!r}"
            assert headers["Sec-WebSocket-Accept"] == accept(key), str(headers)
            text, mask = TOKEN.encode(), secrets.token_bytes(4)
            masked = bytes(b ^ mask[i % 4] for i, b in enumerate(text))
            conn.sendall(bytes([0x81, 0x80 | len(text)]) + mask + masked)
            back = read_frame(stream)
            assert back == text, f"got {back!r} back"

    def shares_the_url(self):
        again = self.ask()
        assert again == self.url, f"got {again}, not {self.url}"

    def closes_with_the_park(self):
        self.park.send_signal(signal.SIGINT)
        self.park.wait(timeout=READY)
        # Cloudflare's own error, from the address that answered until now.
        until(GONE, f"{self.url} failing", lambda: fetch(self.host)[0] >= 500)


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: script/cloudflare-live.py <drt> <cloudflare plugin>")
    drt, plugin = (os.path.abspath(a) for a in sys.argv[1:])
    with tempfile.TemporaryDirectory() as home:
        tunnel = Tunnel(drt, plugin, pathlib.Path(home))
        try:
            tunnel.open()
            for name, check in CHECKS:
                began = time.monotonic()
                check(tunnel)
                print(f"ok    {name} ({time.monotonic() - began:.1f}s)", flush=True)
        except BaseException:
            for log in tunnel.logs:
                print(f"--- {log.name}\n{log.read_text(errors='replace')}", flush=True)
            raise
        finally:
            tunnel.stop()


if __name__ == "__main__":
    main()
