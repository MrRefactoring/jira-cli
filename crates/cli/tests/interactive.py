import json
import os
import pty
import select
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit


class Jira(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body):
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        requests.append(self.path)
        url = urlsplit(self.path)
        if url.path.endswith(("/filter/search", "/filter/favourite")):
            matches = [{"name": "Mine", "id": "22"}, {"name": "Mine", "id": "11"}]
            self.reply({"values": matches, "startAt": 0, "total": 2, "maxResults": 2,
                        "isLast": True} if cloud else matches)
            return
        if url.path == base:
            key = "issueTypes" if cloud else "values"
            self.reply({key: [{"name": "Bug", "id": "42"}], "total": 1})
            return
        assert url.path == base + "/42"
        key = "fields" if cloud else "values"
        offset = 2 if url.query == "startAt=2" else 0
        fields = [
            {"fieldId": "priority", "required": True, "hasDefaultValue": True},
            {"fieldId": "labels", "required": False},
            {"fieldId": "customfield_10", "required": True, "name": "Points",
             "schema": {"type": "number"}},
            {"fieldId": "customfield_11", "required": True, "name": "Region",
             "allowedValues": [{"id": "9", "value": "East"}, {"id": "8", "value": "West"}]},
        ]
        self.reply({key: fields[offset:offset+2], "startAt": offset, "total": len(fields)})

    def do_POST(self):
        requests.append(self.path)
        submitted.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        self.reply({"key": "OPS-1"})


def run(args, answers="", code=0, action="create", **extra):
    requests.clear()
    submitted.clear()
    command = [action] if action in ("migrate", "version", "completion") else ["issue", action]
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [binary, *command, *args], cwd=directory, env={**env, **extra},
            stdin=slave, stdout=slave, stderr=slave
        ) as process:
            os.write(master, answers.encode())
            try:
                status = process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
            output = ""
            while select.select([master], [], [], 0.1)[0]:
                output += os.read(master, 8192).decode()
            assert status == code, output
            return output
    finally:
        os.close(master)
        os.close(slave)


binary = os.path.abspath(sys.argv[1])
requests, submitted = [], []
with tempfile.TemporaryDirectory() as directory, HTTPServer(("127.0.0.1", 0), Jira) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    for cloud in (True, False):
        version = 3 if cloud else 2
        base = f"/rest/api/{version}/issue/createmeta/OPS/issuetypes"
        env = dict(JIRA_HOST=f"http://127.0.0.1:{server.server_port}",
                   JIRA_CONFIG_DIR=directory, JIRA_TYPE="cloud" if cloud else "dc")
        output = run(["--filter", "Mine", "--print-jql"], "2\n", action="list")
        assert "1. 11" in output and "2. 22" in output and "filter = 22" in output, output
        assert len(requests) == 1 and not submitted
        output = run(["--yes"], "OPS\n1\n5\n2\nDemo\n")
        assert "Points" in output and "West" in output
        assert submitted == [{"fields": {
            "project": {"key": "OPS"}, "issuetype": {"id": "42"}, "summary": "Demo",
            "customfield_10": 5, "customfield_11": {"id": "8"}
        }}], submitted
        args = ["--project", "OPS", "--type", "Bug", "--summary", "Demo", "--dry-run"]
        output = run([*args, "--field-json", "customfield_10=3"], "1\n")
        assert "Points" not in output and "Region" in output and not submitted
        assert len(requests) == 3
        for flag in ["--no-input", "--json", "--compact", "--offline"]:
            run([*args, flag])
            assert not requests
        run(["--offline", "--dry-run"], "OPS\nBug\nDemo\n")
        assert not requests
        run(["--yes", "--project", "OPS", "--type", "Bug"], "5\n3\n", code=2)
        assert not submitted
        run(args, CI="true")
        assert not requests
        run([], code=13)
        assert not requests
        run(["--yes"], "\n", code=2)
        assert not requests
    env = dict(XDG_CONFIG_HOME=directory, JIRA_CONFIG_DIR=os.path.join(directory, "destination"))
    os.mkdir(os.path.join(directory, ".jira"))
    with open(os.path.join(directory, ".jira", ".config.yml"), "w") as config:
        config.write("installation: Cloud\nserver: https://one.example.invalid\n")
    output = run([], action="migrate")
    assert "one.example.invalid" in output and "Source CLI" not in output
    os.mkdir(os.path.join(directory, "jira"))
    with open(os.path.join(directory, "jira", "config.toml"), "w") as config:
        config.write('[default]\nhost="two.example.invalid"\ntoken="PRIVATE"\n')
    output = run([], "2\n", action="migrate")
    assert "1. ankitpokhrel" in output and "2. rvben" in output and "two.example.invalid" in output
    assert "PRIVATE" not in output and not os.path.exists(env["JIRA_CONFIG_DIR"])
    run([], action="migrate", CI="true", code=2)
    server.shutdown()

with tempfile.TemporaryDirectory() as directory:
    home = Path(directory)
    profile = home / ".zshrc"
    script = home / ".local/share/zsh/site-functions/_jira"
    env = dict(HOME=directory, SHELL="/bin/zsh", JIRA_CONFIG_DIR=directory)
    profile.write_text("export EXISTING=1")
    run([], action="version", JIRA_NO_COMPLETION="1")
    run([], action="version", CI="true")
    run(["--no-input"], action="version")
    assert not script.exists()
    output = run([], "n\n", action="version")
    assert ".zshrc" in output and script.is_file()
    assert profile.read_text() == "export EXISTING=1"
    assert ".zshrc" not in run([], action="version")
    run(["install"], "y\n", action="completion")
    activated = profile.read_text()
    assert activated.startswith("export EXISTING=1") and "_jrs" in activated
    run(["install"], action="completion")
    assert profile.read_text() == activated
    run(["uninstall"], "y\n", action="completion")
    assert profile.read_text() == "export EXISTING=1" and not script.exists()
    run([], action="version")
    assert not script.exists()
