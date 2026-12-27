import os
import secrets
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path


binary = Path(sys.argv[1]).resolve()
token = secrets.token_hex(32)
profile = "test-" + secrets.token_hex(10)
requests = []


class Jira(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        valid = self.headers.get("Authorization") == "Bearer " + token
        requests.append(valid)
        self.send_response(200 if valid else 401)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"name":"test","displayName":"Test"}' if valid else b'{}')


with HTTPServer(("127.0.0.1", 0), Jira) as server, tempfile.TemporaryDirectory() as home:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {k: v for k, v in os.environ.items() if not k.startswith("JIRA_")}
    env["JIRA_CONFIG_DIR"] = home
    config = Path(home, "config.toml")
    config.write_text(
        f'active_profile = "{profile}"\n[profiles.{profile}]\n'
        f'host = "http://127.0.0.1:{server.server_port}"\ntype = "dc"\n'
    )

    def auth(*args, expected=0):
        result = subprocess.run(
            [binary, "auth", *args], input=token + "\n" if args[0] == "login" else "",
            cwd=home, env=env, text=True, capture_output=True, timeout=30
        )
        if token in result.stdout + result.stderr + config.read_text():
            raise AssertionError("Credential disclosed")
        if result.returncode != expected:
            raise AssertionError((args, result.returncode, result.stderr))

    try:
        auth("login", "--with-token")
        auth("status")
        assert requests == [True, True]
        saved = config.read_text()
        auth("logout")
        config.write_text(saved)
        auth("status", expected=12)
        assert requests == [True, True]
    finally:
        auth("logout")
        server.shutdown()
    print("Verified credential storage, retrieval and deletion")
