import os
import pty
import select
import subprocess
import sys
import tempfile
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
import json


class Jira(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        url = urlsplit(self.path)
        query = parse_qs(url.query)["jql"][0]
        requests.append((url.path, query))
        issues = [{"key": "OPS-1", "fields": {"summary": "First"}},
                  {"key": "OPS-2", "fields": {"summary": "Second"}}]
        if "QA" in query:
            issues = [{"key": "QA-3", "fields": {"summary": "Updated"}}]
        body = json.dumps({"issues": issues, "isLast": True, "startAt": 0,
                           "maxResults": 100, "total": len(issues)}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def until(fd, expected):
    data = b""
    deadline = time.monotonic() + 10
    while expected not in data:
        if not select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
            raise AssertionError((expected, data[-700:]))
        data += os.read(fd, 8192)


def exercise(binary, command, deployment, path):
    env = dict(HOME=home, JIRA_CONFIG_DIR=home, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment,
               TERM="xterm-256color")
    requests.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, 115))
        original = termios.tcgetattr(slave)
        with subprocess.Popen([binary, *command, "--project", "OPS"], env=env, cwd=home,
                              stdin=slave, stdout=slave, stderr=slave) as child:
            try:
                until(master, b"Second")
                os.write(master, b"/missing\r")
                until(master, b"No matching issues")
                assert requests == [(path, 'project = "OPS"')], requests
                os.write(master, b'\x06\x15project = "QA"\r')
                until(master, b"Updated")
                assert requests == [(path, 'project = "OPS"'), (path, 'project = "QA"')], requests
                os.write(master, b"q")
                until(master, b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
                assert termios.tcgetattr(slave) == original
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


requests = []
with tempfile.TemporaryDirectory() as home, HTTPServer(("127.0.0.1", 0), Jira) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    binaries = Path(sys.argv[1]).resolve()
    exercise(binaries / "jira", ["tui"], "cloud", "/rest/api/3/search/jql")
    exercise(binaries / "jrs", ["issue", "list", "--tui"], "dc", "/rest/api/2/search")
    server.shutdown()
