import json
import os
import pty
import re
import select
import sqlite3
import subprocess
import sys
import tempfile
import termios
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit


class Jira(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, payload, status=200):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def favorite(self, add):
        assert self.path == "/rest/api/3/filter/812/favourite"
        assert not int(self.headers.get("Content-Length", 0))
        writes.append((self.command, self.path))
        if server.wrong_favorite:
            return self.reply({"id": "999", "favourite": add})
        server.saved["favourite"] = add
        server.picker_filters[-1]["favourite"] = add
        return self.reply({"id": 812} if add else {"id": "812", "favourite": False})

    def do_DELETE(self):
        return self.favorite(False)

    def do_PUT(self):
        path = urlsplit(self.path).path
        if path.endswith("/favourite"):
            return self.favorite(True)
        if path.endswith("/filter/812"):
            change = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            writes.append((path, change))
            server.saved.update(change)
            return self.reply(server.saved)
        if path == "/rest/agile/1.0/issue/rank":
            change = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            writes.append((path, change))
            if server.partial:
                return self.reply({"entries": [{"status": 403}]}, 207)
            issue, = change["issues"]
            before = "rankBeforeIssue" in change
            target = change["rankBeforeIssue" if before else "rankAfterIssue"]
            server.order.remove(issue)
            server.order.insert(server.order.index(target) + int(not before), issue)
            self.send_response(204)
            self.end_headers()
            return
        assert path.endswith(("/issue/DEV-1", "/issue/DEV-1/assignee")), path
        writes.append((path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
        self.reply({}, 204)

    def do_POST(self):
        url = urlsplit(self.path)
        if url.path in ("/rest/api/3/filter", "/rest/api/2/filter"):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            writes.append((url.path, body))
            return self.reply(dict(body, id="813"))
        if url.path in ("/rest/api/3/issue", "/rest/api/2/issue"):
            writes.append((url.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            return self.reply({} if server.unknown_create else {"key": "DEV-505", "id": "505"}, 201)
        if url.path.endswith("/issue/DEV-1/comment"):
            writes.append((url.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            return self.reply({"id": "123"}, 201)
        if url.path.endswith("/issue/DEV-1/transitions"):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            writes.append((url.path, payload))
            return self.reply({}, 204)
        if url.path in ("/rest/agile/1.0/sprint/32/issue", "/rest/agile/1.0/sprint/25/issue", "/rest/agile/1.0/backlog/issue"):
            writes.append((url.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            if "backlog" in url.path:
                server.membership = None
            elif "/25/" in url.path:
                server.membership = {"id": 25, "name": "Week 25", "state": "active"}
            else:
                server.membership = {"id": 32, "name": "Planning", "state": "future"}
            self.send_response(204)
            self.end_headers()
            return
        if url.path.startswith("/rest/agile/1.0/sprint"):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            writes.append((url.path, payload))
            if url.path.endswith("/sprint"):
                return self.reply({"id": 40, "state": "future", **payload}, 201)
            return self.reply({"id": int(url.path.split("/")[-1]), **payload})
        assert url.path == "/rest/api/3/jql/parse"
        assert parse_qs(url.query) == {"validation": ["strict"]}
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        query, = payload["queries"]
        requests.append(("validate", query))
        if "FAIL" in query:
            return self.reply({"queries": []})
        parsed = {"query": query, "structure": {}}
        if "BAD" in query:
            parsed = {"query": query, "errors": ["UnknownProject"]}
        if "WARN" in query:
            parsed["warnings"] = ["ArchivedProject"]
        self.reply({"queries": [parsed]})

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path in ("/rest/api/3/user", "/rest/api/2/user"):
            cloud = "/3/" in url.path
            user = parse_qs(url.query)["accountId" if cloud else "username"][0]
            server.labels.append((user, time.monotonic()))
            return self.reply({"accountId" if cloud else "name": user, "displayName": "Morgan"})
        if url.path == "/rest/agile/1.0/sprint/871":
            server.labels.append(("sprint", time.monotonic()))
            return self.reply({"id": 871, "name": "Cyclone"})
        if re.fullmatch(r"/rest/api/[23]/version/87[1234]", url.path):
            version = url.path.split("/")[-1]
            server.labels.append((version, time.monotonic()))
            if version == "874":
                slow_started.set()
                release_slow.wait(timeout=10)
                return
            if version == "872":
                self.send_response(429)
                self.send_header("Retry-After", "1")
                self.end_headers()
                return
            return self.reply({"id": version, "name": "Orchid" if version == "871" else "Violet"})
        if url.path.endswith("/board/7/project"):
            requests.append((url.path, None))
            return self.reply({"values": [{"key": k} for k in server.projects], "total": len(server.projects), "isLast": True})
        if "/issue/createmeta/DEV/issuetypes" in url.path:
            requests.append((url.path, url.query))
            cloud = server.deployment == "cloud"
            if url.path.endswith("/issuetypes"):
                return self.reply({"issueTypes" if cloud else "values": [{"name": "Task", "id": "42"}], "total": 1})
            assert url.path.endswith("/issuetypes/42")
            offset = int(parse_qs(url.query).get("startAt", ["0"])[0])
            fields = [
                {"fieldId": "summary", "name": "Summary", "required": True},
                {"fieldId": "description", "name": "Description"},
                {"fieldId": "customfield_10", "name": "Points", "required": True, "schema": {"type": "number"}},
                {"fieldId": "customfield_11", "name": "Region", "required": True,
                 "allowedValues": [{"id": "7", "value": "East"}, {"id": "8", "value": "West"}]},
                {"fieldId": "customfield_12", "name": "Iteration", "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}},
                {"fieldId": "labels", "name": "Labels", "schema": {"type": "array"}},
                {"fieldId": "priority", "name": "Priority", "required": True, "hasDefaultValue": True},
            ]
            return self.reply({"fields" if cloud else "values": fields[offset:offset+4], "startAt": offset, "total": len(fields)})
        if url.path in ("/rest/api/3/field", "/rest/api/2/field"):
            catalogs.append(url.path)
            return self.reply([
                {"id": "customfield_12", "name": "Iteration", "custom": True,
                 "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}},
                {"id": "customfield_120", "name": "Iteration", "custom": True, "schema": {"type": "number"}},
                {"id": "customfield_10", "name": "Points", "custom": True, "schema": {"type": "number"}},
                {"id": "customfield_11", "name": "Deadline", "custom": True, "schema": {"type": "date"}},
                {"id": "customfield_10234", "name": "Team lead", "custom": True, "schema": {"type": "user"}},
            ])
        if url.path.endswith("/jql/autocompletedata"):
            completions.append((url.path, url.query))
            fields = [{"value": field, "displayName": field, "operators": ["=", "in"], "types": []}
                      for field in ("project", "status", "summary")]
            fields.append({"value": "cf[10234]", "displayName": "Team lead - cf[10234]",
                           "operators": ["="], "types": []})
            functions = [{"value": "currentUser()", "displayName": "currentUser()", "types": []}]
            return self.reply({"visibleFieldNames": fields, "visibleFunctionNames": functions})
        if url.path.endswith("/jql/autocompletedata/suggestions"):
            params = parse_qs(url.query)
            completions.append((url.path, params))
            if params.get("fieldName") in (["sprint"], ["fixVersion"]):
                name = "Planning" if params["fieldName"] == ["sprint"] else "Release"
                return self.reply({"results": [{"value": "42", "displayName": name}]})
            if params.get("fieldName") == ["cf[10234]"]:
                return self.reply({"results": [{"value": "acct:123", "displayName": "<b>Al</b>ice Smith"}]})
            if params.get("fieldValue") == ["Out"]:
                slow_started.set()
                if not release_slow.wait(timeout=8):
                    return
                try:
                    return self.reply({"results": [{"value": "Outdated", "displayName": "Outdated"}]})
                except (BrokenPipeError, ConnectionResetError):
                    return
            return self.reply({"results": [{"value": v, "displayName": v} for v in ("In Progress", "In Review")]})
        if url.path.endswith("/user/assignable/search"):
            cloud = server.deployment == "cloud"
            assert url.path == f"/rest/api/{3 if cloud else 2}/user/assignable/search"
            params = parse_qs(url.query)
            requests.append((url.path, params))
            term = "query" if cloud else "username"
            user = "accountId" if cloud else "name"
            query, = params[term]
            assert params == {"issueKey": ["DEV-1"], "maxResults": ["20"], term: [query]}
            if query == "zz":
                return self.reply({}, 403)
            if query == "sl":
                slow_started.set()
                release_slow.wait(timeout=5)
                try:
                    return self.reply([{user: "stale", "displayName": "Outdated"}])
                except (BrokenPipeError, ConnectionResetError):
                    return
            return self.reply([{user: "disabled", "active": False}, {user: "first", "displayName": "Alex"},
                               {user: "first", "displayName": "Alex"}, {user: "second", "displayName": "Alex"}])
        if url.path.endswith("/myself"):
            return self.reply({"accountId" if "/3/" in url.path else "name": getattr(server, "account", "my-id")})
        if url.path.endswith("/filter/favourite"):
            requests.append((url.path, None))
            if getattr(server, "picker_filters", None):
                return self.reply([item for item in server.picker_filters if item.get("favourite", True)])
            return self.reply([{"name": "Release", "id": "51"}])
        if url.path.endswith("/issue/DEV-1/transitions"):
            assert parse_qs(url.query)["expand"] == ["transitions.fields"]
            requests.append((url.path, None))
            if server.single:
                return self.reply({"transitions": [{"id": "11", "name": "Begin", "to": {"id": "2", "name": "Started"}}]})
            return self.reply({"transitions": [
                {"id": "11", "name": "Begin", "to": {"id": "2", "name": "Started"}},
                {"id": "12", "name": "Accept", "to": {"id": "2", "name": "Started"},
                 "fields": {"customfield_10": {"name": "Points", "required": True, "schema": {"type": "number"}},
                            "customfield_11": {"name": "Reason", "required": True, "schema": {"type": "option"},
                                               "allowedValues": [{"id": "9", "value": "Approved"}]}}},
                {"id": "13", "name": "Finish", "to": {"id": "5", "name": "Closed"}, "isAvailable": False},
            ]})
        if url.path == "/rest/agile/1.0/issue/DEV-1":
            assert parse_qs(url.query)["fields"] == ["sprint"]
            requests.append((url.path, None))
            return self.reply({"id": "1", "key": "DEV-1", "fields": {"sprint": server.membership}})
        if url.path.endswith("/issue/DEV-1/editmeta"):
            requests.append((url.path, None))
            if getattr(server, "typed", False):
                return self.reply({"fields": {
                    "customfield_10": {"name": "Points", "schema": {"type": "number"}},
                    "customfield_11": {"name": "Deadline", "schema": {"type": "date"}},
                    "customfield_13": {"name": "Budget", "schema": {"type": "integer"}},
                }})
            return self.reply({"fields": {
                "components": {"name": "Components", "schema": {"type": "array", "items": "component"},
                               "operations": ["set"], "allowedValues": [{"id": "41", "name": "API"},
                                                                         {"id": "42", "name": "UI"}]},
                "customfield_12": {"name": "Sprint", "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}},
                "fixVersions": {"name": "Release", "schema": {"type": "array", "items": "version"}},
                "priority": {"name": "Priority", "schema": {"type": "priority"}},
                "reporter": {"name": "Reporter", "schema": {"type": "user"}},
            }})
        if url.path.endswith("/project/DEV/versions"):
            return self.reply([{"id": "91", "name": "Milestone"}])
        if url.path.endswith(("/priority/search", "/priority")):
            priorities = [{"id": "4", "name": "Urgent"}]
            return self.reply({"values": priorities} if server.deployment == "cloud" else priorities)
        if url.path.endswith("/user/search"):
            params = parse_qs(url.query)
            cloud = server.deployment == "cloud"
            assert params["query" if cloud else "username"] == ["alex"], params
            return self.reply([{"accountId" if cloud else "name": "alex-id", "displayName": "Alex"}])
        if url.path.endswith("/issue/DEV-1"):
            requests.append((url.path, None))
            return self.reply({"id": "1", "key": "DEV-1", "fields": {"status": {"id": server.source},
                               "components": [{"id": server.component}], "reporter": None,
                               "customfield_10": 3.25, "customfield_11": "2024-02-28", "customfield_13": 42,
                               "customfield_12": None, "fixVersions": [], "priority": None,
                               "summary": server.summary, "assignee": server.assignee, "description": getattr(server, "description", None)}})
        if url.path.endswith("/board/7/configuration"):
            requests.append((url.path, None))
            return self.reply({"filter": {"id": "53"}, "name": "Delivery", "type": server.kind,
                               "ranking": {"rankCustomFieldId": server.rank_id},
                               "columnConfig": {"columns": [
                                   {"name": "Ready", "statuses": [{"id": "1"}, {"id": "3"}]},
                                   {"name": "Doing", "statuses": [{"id": "2"}]},
                                   {"name": "Done", "statuses": [{"id": "5"}, {"id": "6"}]},
                               ]}})
        if url.path in ("/rest/software/1.0/sprint/25/issue", "/rest/agile/1.0/sprint/25/issue"):
            cloud = server.deployment == "cloud"
            assert ("/software/" in url.path) == cloud
            params = parse_qs(url.query)
            assert params["fields"] == ["status"], params
            second = params.get("nextPageToken") == ["more"] if cloud else params.get("startAt") == ["2"]
            requests.append((url.path, second))
            if second and server.last_status is None:
                return self.reply({}, 403)
            statuses = [server.last_status] if second else ["5", "4"]
            issues = [{"id": str(i), "key": f"DEV-{i}", "self": "https://example.invalid",
                       "fields": {"status": {"id": status}}}
                      for i, status in enumerate(statuses, 3 if second else 1)]
            if cloud:
                page = {"isLast": True} if second else {"isLast": False, "nextPageToken": "more"}
            else:
                page = {"startAt": 2 if second else 0, "maxResults": 2, "total": 3}
            return self.reply({"issues": issues, **page})
        if url.path.startswith("/rest/agile/1.0/sprint/"):
            sid = int(url.path.split("/")[-1])
            requests.append((url.path, None))
            if sid == 31:
                return self.reply({"id": sid, "name": server.future_name, "state": "future"})
            assert sid == 25
            return self.reply({"id": sid, "name": "Week 25", "state": "active"})
        if url.path == "/rest/agile/1.0/board/7/sprint":
            state, = parse_qs(url.query)["state"]
            requests.append((url.path, state))
            values = {
                "active,future": [{"id": 31, "name": "Planning", "state": "future"}],
                "active": [{"id": sid, "name": f"Week {sid}", "state": state} for sid in server.sprints],
                "future": [{"id": 31, "name": "Planning", "state": state}],
                "closed": [{"id": 10, "name": "Finished", "state": state}],
            }[state]
            if state == "future" and server.more_sprints:
                offset = int(parse_qs(url.query)["startAt"][0])
                assert offset in (0, 1)
                if offset:
                    values[0]["id"] = 32
                if server.deployment == "dc":
                    values[0].pop("state")
                return self.reply({"values": values, "startAt": offset, "total": 2, "maxResults": 1, "isLast": offset == 1})
            if server.deployment == "dc" and state == "future":
                values[0].pop("state")
            return self.reply({"values": values, "startAt": 0, "total": len(values),
                               "maxResults": 50, "isLast": True})
        if url.path.endswith(("/issue", "/backlog")) and "/board/7/" in url.path:
            requests.append((url.path, parse_qs(url.query).get("jql", [None])[0]))
            issues = [{"id": str(i), "key": f"DEV-{i}", "self": "https://example.invalid",
                       "fields": {"summary": summary, "status": {"id": str(i), "name": "Status"}}}
                      for i, summary in enumerate(["Alpha", "Beta", "Gamma", "Delta"], 1)]
            if server.empty_backlog and url.path.endswith("/backlog"):
                return self.reply({"issues": [], "isLast": True, "startAt": 0, "maxResults": 100, "total": 0})
            issues.sort(key=lambda i: server.order.index(i["key"]))
            return self.reply({"issues": issues, "isLast": True, "startAt": 0,
                               "maxResults": 100, "total": 4})
        if url.path == "/rest/api/2/project":
            requests.append((url.path, None))
            return self.reply([{"key": "SUP", "name": "Support"}])
        pages = {
            "/rest/api/3/project/search": {"key": "SUP", "name": "Support"},
            "/rest/api/3/filter/search": {"id": "52", "name": "Sprint"},
            "/rest/agile/1.0/board": {"id": 7, "name": "Delivery"},
        }
        if url.path == "/rest/api/2/projects/picker":
            params = parse_qs(url.query)
            requests.append((url.path, params))
            if params == {"maxResults": ["100"], "query": ["sup"]}:
                return self.reply({"projects": [{"key": "OTHER", "name": "Other"}], "total": 101})
            assert params == {"maxResults": ["100"], "query": ["needle"]}
            return self.reply({"projects": [{"key": "SUP", "name": "Found"}], "total": 1})
        if url.path in pages:
            params = parse_qs(url.query)
            requests.append((url.path, params))
            offset = int(params["startAt"][0])
            assert params["maxResults"] == ["50"]
            if url.path.endswith("/filter/search") and "expand" in params:
                assert params["expand"] == ["owner,favourite,isWritable"]
                assert params.get("filterName") == ["oper"] and params.get("isSubstringMatch") == ["true"]
                rows = server.picker_filters[1:]
                return self.reply({"values": rows[offset:offset+1], "startAt": offset,
                                   "isLast": offset == 1, "total": 2})
            field = {"/rest/api/3/project/search": "query",
                     "/rest/api/3/filter/search": "filterName",
                     "/rest/agile/1.0/board": "name"}[url.path]
            name = params.get(field, [""])[0]
            item = pages[url.path].copy()
            if name == "slow":
                slow_started.set()
                if not release_slow.wait(timeout=8):
                    return
                item["name"] = "Outdated"
                item["id"] = 99
            elif name:
                assert name == "needle" and offset == 0
                if field == "filterName":
                    assert params["isSubstringMatch"] == ["true"]
                item["name"] = "Found"
            elif offset:
                assert offset == 1
                item["name"] = "Another"
            try:
                return self.reply({"values": [item], "isLast": bool(name or offset),
                                   "startAt": offset, "maxResults": 1, "total": 1 if name else 2})
            except (BrokenPipeError, ConnectionResetError):
                return
        if url.path.endswith("/filter/812"):
            requests.append((url.path, None))
            return self.reply(server.saved)
        if url.path.endswith("/filter/42"):
            requests.append((url.path, None))
            return self.reply({"errorMessages": ["Unavailable"]}, server.filter_error)
        query = parse_qs(url.query)["jql"][0]
        params = parse_qs(url.query)
        if "validateQuery" in params:
            assert url.path == "/rest/api/2/search"
            assert params == {"jql": [query], "validateQuery": ["true"], "fields": ["key"], "maxResults": ["0"]}
            requests.append(("validate", query))
            if "FAIL" in query:
                return self.reply({"errorMessages": ["Forbidden"]}, 403)
            if "BAD" in query:
                self.reply({"errorMessages": ["UnknownProject"]}, 400)
            else:
                warnings = ["ArchivedProject"] if "WARN" in query else []
                self.reply({"issues": [], "total": 0, "warningMessages": warnings})
            return
        requests.append((url.path, query))
        if "filter = 42" in query and server.search_error:
            return self.reply({"errorMessages": ["Invalid search"]}, server.search_error)
        issues = [{"key": "OPS-1", "fields": {"summary": "First"}},
                  {"key": "OPS-2", "fields": {"summary": "Second"}}]
        if query == 'project = "DEV"':
            issues = [{"id": "1", "key": "DEV-1", "fields": {"summary": "Alpha"}}]
        if "QA" in query:
            issues = [{"key": "QA-3", "fields": {"summary": "Updated"}}]
        self.reply({"issues": issues, "isLast": True, "startAt": 0,
                    "maxResults": 100, "total": len(issues)})


def until(fd, expected):
    data = b""
    deadline = time.monotonic() + 10
    while expected not in data:
        if not select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
            raise AssertionError((expected, data[-700:]))
        data += os.read(fd, 8192)
    return data


def exercise(binary, command, deployment, path):
    server.deployment = deployment
    env = dict(HOME=home, JIRA_CONFIG_DIR=home, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment,
               TERM="xterm-256color")
    requests.clear()
    completions.clear()
    catalogs.clear()
    slow_started.clear()
    release_slow.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, 115))
        original = termios.tcgetattr(slave)
        with subprocess.Popen([binary, *command, "--project", "OPS"], env=env, cwd=home,
                              stdin=slave, stdout=slave, stderr=slave) as child:
            try:
                first = until(master, b"\x1b[?25l")
                assert b"Second" in first, first
                os.write(master, b"c")
                form = until(master, b"\x1b[?25l")
                assert b"Setup" in form and b"OPS" in form, form
                os.write(master, b"\x1b")
                until(master, b"\x1b[?25l")
                os.write(master, b"\x1b[<2;30;5M")
                output = until(master, b"\x1b[?25l")
                output = re.sub(rb"\x1b\[\d+;\d+H", b" ", output)
                assert "Issue actions · OPS-2".encode() in output, output
                os.write(master, b"\x1b")
                until(master, b"\x1b[?25l")
                os.write(master, b"/missing\r")
                until(master, b"No matching issues")
                assert requests == [(path, 'project = "OPS"')], requests
                os.write(master, b'\x06\x15project = "BAD"\x1b[15~')
                until(master, b"UnknownProject")
                os.write(master, b'\x15project = "WARN"\x1b[15~')
                until(master, b"ArchivedProject")
                os.write(master, b'\x15project = "FAIL"\x1b[15~')
                until(master, b"Could not validate")
                os.write(master, b'\x15project = "QA"\x1b[13;5u')
                until(master, b"JQL valid")
                expected = [(path, 'project = "OPS"'), ("validate", 'project = "BAD"'),
                            ("validate", 'project = "WARN"'), ("validate", 'project = "FAIL"'),
                            ("validate", 'project = "QA"')]
                assert requests == expected, requests
                os.write(master, b"\r")
                until(master, b"Updated")
                assert requests == expected + [(path, 'project = "QA"')], requests
                os.write(master, b"\x06\x15sta")
                until(master, b"status")
                os.write(master, b"\t = Out")
                deadline = time.monotonic() + 4
                while not slow_started.is_set():
                    assert time.monotonic() < deadline, completions
                    if select.select([master], [], [], 0.05)[0]:
                        os.read(master, 8192)
                os.write(master, b"\x15status = In")
                until(master, b"Review")
                release_slow.set()
                os.write(master, b"\x1b[B\r")
                until(master, b"Ctrl+U")
                assert requests == expected + [(path, 'project = "QA"')], requests
                os.write(master, b"\r")
                until(master, b"Second")
                assert requests[-1] == (path, 'status = "In Review"'), requests
                base = "/rest/api/" + ("3" if deployment == "cloud" else "2") + "/jql/autocompletedata"
                assert completions == [(base, "")] + [
                    (base + "/suggestions", {"fieldName": ["status"], "fieldValue": [value]})
                    for value in ("Out", "In")
                ], completions
                os.write(master, b"\x06\x15Team")
                until(master, b"cf[10234]")
                os.write(master, b"\t = Al")
                until(master, b"acct:123")
                os.write(master, b"\r\x1b[15~")
                until(master, b"JQL valid")
                assert completions[-1] == (base + "/suggestions",
                                           {"fieldName": ["cf[10234]"], "fieldValue": ["Al"]}), completions
                assert requests[-1] == ("validate", 'cf[10234] = "acct:123"'), requests
                os.write(master, b"\x1b")
                until(master, b"Quit")

                def keys(data, cursor=False):
                    for byte in data:
                        os.write(master, bytes([byte]))
                        out = until(master, b"\x1b[?25h" if cursor else b"\x1b[?25l")
                    return out

                def special(data, cursor=False):
                    os.write(master, data)
                    return until(master, b"\x1b[?25h" if cursor else b"\x1b[?25l")

                f2 = b"\x1bOQ"
                keys(b"\x06", True)
                output = special(f2)
                assert b"Visual" in output, output
                until(master, b"\x1b[?25l")
                assert catalogs == [base.split("/jql")[0] + "/field"], catalogs
                requests.clear()
                keys(b"aproject\t\tDEV\r")
                assert not requests
                keys(b"\x13")
                simple = '(status = "In Review" AND project = DEV)'
                assert requests == [(path, simple)], requests
                with sqlite3.connect(Path(home, "state.db")) as db:
                    screens = [json.loads(row[0]) for row in db.execute("SELECT filters FROM tui_screen")]
                    assert any(row["status"] == "In Review" and row["project"] == "DEV" for row in screens), screens
                keys(b"\x06", True)
                special(f2)
                output = keys(b"j\r\t\t\x15In\x00")
                assert b"Review" in output, output
                special(b"\x1b[B")
                keys(b"\r\rjopriority\t\tHigh\rkknsupdated\r screated\r")
                special(b"\x1b[1;2A")
                query = '(status = "In Review" AND NOT (project = DEV OR priority = High)) ORDER BY created ASC, updated DESC'
                assert requests == [(path, simple)], requests
                special(f2, True)
                special(b"\x1b[15~", True)
                assert requests[-1] == ("validate", query), requests
                special(f2)
                keys(b"\x13")
                assert requests[-1] == (path, query), requests
                def select_values(toggle, expected):
                    special(b"\x1bOR")
                    until(master, b"\x1b[?25l")
                    for key in toggle:
                        special(key)
                    keys(b"\r\r")
                    special(b"\x1b[15~")
                    assert requests[-1] == ("validate", expected), requests

                keys(b"\x06\x15", True)
                special(f2)
                keys(b"astatus\t\t")
                select_values([b"\t", b"\x1b[B", b"\t"], 'status IN ("In Progress", "In Review")')
                keys(b"\r\t\t")
                select_values([b"\t"], 'status = "In Review"')
                keys(b"\r\t\x15!=\t")
                select_values([b"\t"], 'status NOT IN ("In Review", "In Progress")')
                keys(b"\r\t\t")
                select_values([b"\t"], 'status != "In Review"')
                keys(b"\r\t\t")
                special(b"\x1bOR")
                keys(b"\x1b\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", 'status != "In Review"'), requests
                keys(b"\x1b")
                keys(b"\x06\x15status CHANGED", True)
                special(f2)
                output = keys(b"\r")
                assert b"FROM" in output and b"TO" in output, output
                keys(b"\t\tIn Review\tDone\tcurrentUser()\t\t\t\tstartOfWeek()")
                output = keys(b"\r")
                assert b"DURING requ" in output and b"dates." in output, output
                keys(b"\tendOfWeek()\r")
                changed = 'status CHANGED FROM "In Review" TO Done BY currentUser() DURING (startOfWeek(), endOfWeek())'
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", changed), requests
                special(f2, True)
                keys(b"\x15", True)
                special(f2)
                keys(b"astatus\t\x15WAS NOT\tIn Review\t\tstartOfMonth()\r")
                keys(b"\r\t\t")
                select_values([b"\t"], 'status WAS NOT IN ("In Review", "In Progress") AFTER startOfMonth()')
                special(f2, True)
                f4 = b"\x1bOS"
                keys(b'\x15created = "2024-02-28 09:30"', True)
                special(f2)
                keys(b"\r\t\t")
                output = special(f4)
                assert b"2024-02" in output and b"Presets" in output, output
                special(b"\x1b[C")
                keys(b"t")
                special(b"\x1b[A")
                keys(b"\r\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", 'created = "2024-02-29 09:31"'), requests
                keys(b"\r\t\t")
                special(f4)
                keys(b"p")
                special(b"\x1b[B")
                keys(b"\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", '(created >= startOfDay("-1d") AND created <= endOfDay("-1d"))'), requests
                special(f2, True)
                keys(b"\x15", True)
                special(f2)
                keys(b"asprint\t\t")
                special(f4)
                keys(b"\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", "sprint IN openSprints()"), requests
                special(f2, True)
                keys(b"\x15", True)
                special(f2)
                keys(b"acf[10]\t\t-0.25")
                special(b"\x1b[5~")
                keys(b"\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", "cf[10] = 0.75"), requests
                keys(b'a"Deadline"\t\t2024-02-28')
                special(f4)
                special(b"\x1b[C")
                keys(b"\r\r")
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", '(cf[10] = 0.75 AND "Deadline" = "2024-02-29")'), requests
                special(f2, True)
                keys(b"\x15", True)
                special(f2)
                keys(b'a"Team lead"\t\t')
                output = special(f4)
                assert b"Users" in output, output
                until(master, b"\x1b[?25l")
                assert completions[-1][1]["fieldName"] == ["cf[10234]"], completions
                output = keys(b"\t\r\r")
                assert b"Alice Smith" in output and b"acct:123" in output, output
                special(b"\x1b[15~")
                assert requests[-1] == ("validate", '"Team lead" = "acct:123"'), requests
                assert len(catalogs) == 1, catalogs
                special(f2, True)
                keys(b"\x15", True)
                special(f2)
                for field, name in [(b"sprint", b"Planning"), (b"fixVersion", b"Release")]:
                    keys(b"a" + field + b"\t\t")
                    special(b"\x1bOR")
                    until(master, b"\x1b[?25l")
                    output = keys(b"\t\r\r")
                    assert name in output and b"(42)" in output, output
                special(f2, True)
                special(b"\x1b[15~", True)
                assert requests[-1] == ("validate", "(sprint = 42 AND fixVersion = 42)"), requests
                keys(b"\x15project = DEV AND issuetype = Task", True)
                special(f2)
                requests.clear()
                output = keys(b'a"Iteration"\t')
                assert all(item in output for item in (b"cf[12]", b"cf[120]", b"sprint", b"number")), output
                output = until(master, b"\x1b[?25l")
                assert b"* cf[12]" in output and b"* cf[120]" not in output, output
                meta = base.split("/jql")[0] + "/issue/createmeta/DEV/issuetypes"
                assert requests == [(meta, ""), (meta + "/42", ""), (meta + "/42", "startAt=4")], requests
                keys(b"\x1b")
                output = keys(b"\t")
                assert b"cf[120]" in output, output
                special(b"\x1b[B")
                keys(b"\r\t2")
                special(b"\x1b[5~")
                keys(b"\r")
                special(b"\x1b[15~")
                assert len(requests) == 4, requests
                assert requests[-1] == ("validate", "(project = DEV AND issuetype = Task AND cf[120] = 3)"), requests
                special(f2, True)
                keys(b"\x15status CHANGED BY Alice BY Bob", True)
                output = special(f2, True)
                assert b"Cannot" in output, output
                special(b"\x1b[15~", True)
                assert requests[-1] == ("validate", "status CHANGED BY Alice BY Bob"), requests
                keys(b"\x1b")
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


def saved_filters(binary, deployment, root):
    server.deployment = deployment
    env = dict(HOME=root, JIRA_CONFIG_DIR=root, JIRA_CACHE_DIR=root, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment, TERM="xterm-256color")
    base = "/rest/api/3/filter" if deployment == "cloud" else "/rest/api/2/filter"
    f7 = b"\x1b[18~"
    for readonly in (False, True):
        writes.clear()
        server.saved = dict(id="812", name="Operations", jql="project = OPS", description="Original", favourite=True)
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (25, 144))
            args = ["--read-only"] if readonly else []
            with subprocess.Popen([binary, "tui", "--no-config", "--filter", "812", *args],
                                  env=env, cwd=root, stdin=slave, stdout=slave, stderr=slave) as child:
                def step(keys, expected):
                    os.write(master, keys)
                    return until(master, expected)

                try:
                    until(master, b"Quit")
                    step(b"\x06", b"\x1b[?25h")
                    step(b"\x1bOQ", b"Visual")
                    step(f7, b"Read-only" if readonly else b"Create filter")
                    if not readonly:
                        step(b"nLaunch\r", b"sharing")
                        assert not writes
                        step(b"y", b"saved.")
                        assert writes == [(base, {"name": "Launch", "jql": "filter = 812"})], writes
                        writes.clear()
                        step(b"\x1b", b"Visual")
                        step(f7, b"Update JQL")
                    step(b"o", b"812")
                    step(b"\r", b"Filter opened")
                    step(b"\x1bOQ", b"\x1b[?25h")
                    step(b"\x15project = DEV" + f7, b"Read-only" if readonly else b"Update JQL")
                    if readonly:
                        step(b"\x1b[19~yu", b"profile.")
                        assert not writes
                    else:
                        step(b"u", b"Replace")
                        assert not writes
                        step(b"y", b"saved.")
                        change = {"jql": "project = DEV"}
                        if deployment == "cloud":
                            change["name"] = "Operations"
                        assert writes == [(base + "/812", change)], writes
                        step(b"\x1b", b"\x1b[?25h")
                        step(b"\x15project = NEW" + f7 + b"u", b"Replace")
                        server.saved["jql"] = "project = OTHER"
                        step(b"y", b"changed")
                        assert len(writes) == 1
                        step(b"c", b"New")
                        step(b"Snapshot\r", b"sharing")
                        step(b"\x1b", b"\x1b[?25h")
                        assert len(writes) == 1
                        step(f7 + b"cSnapshot\r", b"sharing")
                        step(b"y", b"saved.")
                        assert writes[1:] == [(base, {"name": "Snapshot", "jql": "project = NEW"})], writes
                        assert server.saved["jql"] == "project = OTHER"
                    step(b"\x1b", b"\x1b[?25h")
                    step(b"\x1b", b"Quit")
                    os.write(master, b"q")
                    assert child.wait(timeout=5) == 0
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            os.close(master)
            os.close(slave)


def filter_picker(binary, deployment, root):
    server.deployment = deployment
    env = dict(HOME=root, JIRA_CONFIG_DIR=root, JIRA_CACHE_DIR=root, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment, TERM="xterm-256color")
    cloud = deployment == "cloud"
    access = "isWritable" if cloud else "editable"
    server.picker_filters = [
        {"id": "810", "name": "Release"},
        {"id": "811", "name": "Operations", "owner": {"displayName": "Morgan"}, access: True},
        {"id": "812", "name": "Operations", "owner": {"displayName": "Riley"}, access: False, "favourite": True},
    ]
    server.saved = dict(id="812", name="Operations", jql="project = OPS")
    server.wrong_favorite = False
    f8 = b"\x1b[19~"
    writes.clear()
    requests.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, 144))
        with subprocess.Popen([binary, "tui", "--no-config"], env=env, cwd=root,
                              stdin=slave, stdout=slave, stderr=slave) as child:
            def step(keys, expected):
                os.write(master, keys)
                return until(master, expected)

            try:
                until(master, b"Quit")
                step(b"\x06", b"\x1b[?25h")
                step(b"\x1b[18~f", b"unknown")
                step(b"missing", b"matching")
                step(b"\x15OPER", b"Morgan")
                step(b"\x1b", b"Esc Return")
                step(b"/oper", b"Morgan")
                step(b"\x1b[B", b"Riley")
                if cloud:
                    step(f8, b"Confirm")
                    step(b"\x1b", b"\x1b[?25l")
                    assert not writes
                    server.wrong_favorite = True
                    step(f8 + b"y", b"confirmed.")
                    server.wrong_favorite = False
                    step(f8 + b"y", b"favorites.")
                step(b"\r", b"Filter opened")
                step(b"\x15project = NEW\x1b[18~", b"Riley")
                step(b"u", b"instead.")
                if cloud:
                    step(f8 + b"y", b"favorites.")
                    step(b"foper", b"Morgan")
                    step(b"\x1b[B", b"Riley")
                    step(f8 + b"y", b"favorites.")
                    step(b"\x1b", b"Esc Return")
                    step(f8, b"Confirm")
                    step(b"\x1b", b"\x1b[?25l")
                    assert writes == [(method, "/rest/api/3/filter/812/favourite")
                                      for method in ("DELETE", "DELETE", "PUT", "DELETE")], writes
                else:
                    step(f8 + b"yu", b"instead.")
                    assert not writes
                step(b"\x1b", b"\x1b[?25h")
                step(b"\x1b", b"Quit")
                os.write(master, b"q")
                assert child.wait(timeout=5) == 0
                paths = [path for path, _ in requests if "/filter/" in path]
                base = "/rest/api/3/filter/" if cloud else "/rest/api/2/filter/"
                assert paths == [base + suffix for suffix in (
                    ["favourite", "search", "search", "812", "812", "favourite"] if cloud else ["favourite", "favourite", "812"]
                )], paths
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        server.picker_filters = None
        os.close(master)
        os.close(slave)


def cached_labels(binary, deployment, root):
    server.deployment = deployment
    host = f"http://127.0.0.1:{server.server_port}"
    env = dict(HOME=root, JIRA_CONFIG_DIR=root, JIRA_CACHE_DIR=root, JIRA_NO_COMPLETION="1",
               JIRA_HOST=host, JIRA_TYPE=deployment, TERM="xterm-256color")
    Path(root, "config.toml").write_text("".join(
        f'[profiles.{name}]\nhost = "{host}"\ntype = "{deployment}"\n' for name in ("work", "other")))

    def run(query="sprint = 871", expected=b"Cyclone", profile="work"):
        server.labels = []
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (25, 150))
            args = ["-p", profile] if profile else ["--no-config"]
            with subprocess.Popen([binary, "tui", "--jql", query, *args], env=env, cwd=root,
                                  stdin=slave, stdout=slave, stderr=slave) as child:
                try:
                    until(master, b"Quit")
                    os.write(master, b"\x06")
                    until(master, b"\x1b[?25h")
                    os.write(master, b"\x1bOQ")
                    if expected is None:
                        output = until(master, b"\x1b[?25l")
                        assert slow_started.wait(timeout=5), server.labels
                    else:
                        output = until(master, expected)
                    os.write(master, b"\x1b")
                    until(master, b"Quit")
                    os.write(master, b"q")
                    assert child.wait(timeout=5) == 0
                    return output
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            os.close(master)
            os.close(slave)

    def cache(*args):
        return json.loads(subprocess.check_output([binary, "--json", "cache", *args], env=env, cwd=root))

    user = "acct:171" if deployment == "cloud" else "alice171"
    query = f'assignee = "{user}" AND fixVersion = 871 AND sprint = 871'
    for lookups in ([user, "871", "sprint"], []):
        output = run(query)
        assert b"Morgan" in output and b"Orchid" in output, output[-700:]
        assert [label for label, _ in server.labels] == lookups, server.labels
    assert cache("status")["jqlLabels"] == 3
    with sqlite3.connect(Path(root, "cache.db")) as db:
        db.execute("UPDATE jql_labels SET expires=unixepoch()-1 WHERE kind='sprint'")
    run(query)
    assert [label for label, _ in server.labels] == ["sprint"]
    run(profile="other")
    assert len(server.labels) == 1
    server.account = "other-id"
    run()
    assert len(server.labels) == 1
    server.account = "my-id"
    run(profile=None)
    assert len(server.labels) == 1 and cache("status")["jqlLabels"] == 5
    run("fixVersion IN (872, 873)", b"Violet")
    assert server.labels[1][1] - server.labels[0][1] >= 1
    slow_started.clear()
    release_slow.clear()
    try:
        run("fixVersion = 874", None)
    finally:
        release_slow.set()
    assert cache("status")["jqlLabels"] == 6
    for profile in ("work", "other"):
        subprocess.check_output([binary, "field", "list", "-p", profile], env=env, cwd=root)
    assert cache("status") == {"fieldCatalogs": 2, "jqlLabels": 6}
    selection = ["--profile", "work", "--kind", "labels"]
    expected = {"fieldCatalogs": 0, "jqlLabels": 5}
    assert cache("status", *selection) == expected
    assert cache("clear", *selection, "--dry-run") == expected
    assert cache("clear", "-p", "wor%") == {"cleared": 0}
    assert cache("clear", *selection) == {"cleared": 5}
    assert cache("status", "-p", "work") == {"fieldCatalogs": 1, "jqlLabels": 0}
    assert cache("status", "-p", "other") == {"fieldCatalogs": 1, "jqlLabels": 1}
    assert cache("clear", "--kind", "fields") == {"cleared": 2}
    assert cache("status") == {"fieldCatalogs": 0, "jqlLabels": 1}
    assert cache("clear") == {"cleared": 1}
    assert cache("status") == {"fieldCatalogs": 0, "jqlLabels": 0}


def restoration(binary):
    host = f"http://127.0.0.1:{server.server_port}"
    env = dict(HOME=home, JIRA_CONFIG_DIR=home, JIRA_NO_COMPLETION="1",
               JIRA_HOST=host, JIRA_TYPE="cloud", TERM="xterm-256color")
    mine = "assignee = currentUser()"

    def run(expected, *args, profile=None, deployment="cloud", choice=None, failure=False):
        path = "/rest/api/3/search/jql" if deployment == "cloud" else "/rest/api/2/search"
        trace = [(path, expected)]
        if choice:
            trace.extend([(path.split("/search")[0] + "/filter/42", None), (path, mine)])
        requests.clear()
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (25, 115))
            settings = dict(env, JIRA_TYPE=deployment)
            if profile:
                settings["JIRA_PROFILE"] = profile
            with subprocess.Popen([binary, "tui", *args], env=settings, cwd=home,
                                  stdin=slave, stdout=slave, stderr=slave) as child:
                try:
                    if failure:
                        assert child.wait(timeout=5) != 0
                    else:
                        screen = until(master, b"Quit")
                        assert b"Second" in screen
                        if choice:
                            assert b"F2 Reset locally" in screen
                            os.write(master, choice)
                            until(master, b"\x1b[")
                        os.write(master, b"q")
                        assert child.wait(timeout=5) == 0
                    assert requests == trace, requests
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            os.close(master)
            os.close(slave)

    run('project = "DEV" AND status = "In Review"')
    run('summary ~ "private-jql"', "--jql", 'summary ~ "private-jql"')
    run('project = "NEW" AND text ~ "private-text"', "private-text", "--project", "NEW")
    run(mine, "--no-config")
    run('project = "DEV" AND status = "In Review"')
    run('(filter = 42) AND status = "Open"', "--filter", "042", "--status", "Open")
    run('(filter = 42) AND status = "Open"')
    for deployment, status in (("cloud", 404), ("dc", 403)):
        saved = '(filter = 42) AND status = "Open"'
        if deployment == "dc":
            run(saved, "--filter", "42", "--status", "Open", deployment=deployment)
        server.filter_error = status
        server.search_error = 401
        run(saved, deployment=deployment, failure=True)
        server.search_error = 400
        run("filter = 42", "--filter", "42", deployment=deployment, failure=True)
        run(saved, deployment=deployment, choice=b"\x1b")
        run(saved, deployment=deployment, choice=b"\x1bOQ")
        run(mine, deployment=deployment)
        server.search_error = None
    config = Path(home, "config.toml")
    profiles = "".join(f'[profiles.{name}]\nhost = "{host}"\ntype = "cloud"\n' for name in ("work", "other"))
    config.write_text(profiles + '[issue.queries]\nteam = \'project = "PRIVATE"\'\n')
    run(mine, profile="work")
    run('project = "PRIVATE"', "--query", "team", profile="work")
    config.write_text(profiles + '[issue.queries]\nteam = \'project = "CHANGED"\'\n')
    run('project = "CHANGED"', profile="work")
    run(mine, profile="other")
    config.write_text(profiles)
    run(mine, profile="work")
    data = Path(home, "state.db").read_bytes()
    for private in (b"private-text", b"private-jql", b"PRIVATE", b"CHANGED", b"missing", b'project = "QA"'):
        assert private not in data, private


def navigation(binary, deployment, width):
    server.deployment = deployment
    server.empty_backlog = False
    server.projects = ["DEV"]
    server.unknown_create = False
    server.more_sprints = False
    server.membership = None
    server.partial = False
    server.order = ["DEV-1", "DEV-2", "DEV-3", "DEV-4"]
    server.rank_id = 10521 if deployment == "cloud" else None
    server.kind = "kanban" if deployment == "cloud" else "scrum"
    server.sprints = [8]
    board_path = "/rest/software/1.0/board/7" if deployment == "cloud" else "/rest/agile/1.0/board/7"
    env = dict(HOME=home, JIRA_CONFIG_DIR=home, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment,
               TERM="xterm-256color")
    Path(home, "config.toml").write_text('[issue.queries]\nteam = \'project = "TEAM"\'\n'
                                        '[issue.templates.work]\ntype = "Task"\nsummary = "Fix {{name}}"\n'
                                        'description = "Hello {{name}}"\nlabels = ["triage"]\n')
    requests.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, width))
        with subprocess.Popen([binary, "tui", "--project", "OPS"], env=env, cwd=home,
                              stdin=slave, stdout=slave, stderr=slave) as child:
            try:
                first = until(master, b"Second")
                assert (b"Navigate" in first) == (width >= 104)
                assert len(requests) == 1
                for index, (label, query) in enumerate([
                    (b"Assigned", "assignee = currentUser()"),
                    (b"Release", "filter = 51"),
                    (b"team", 'project = "TEAM"'),
                    (b"Open by" if deployment == "dc" else b"Sprint", "filter = 52"),
                    (b"Support", 'project = "SUP"'),
                    (b"Delivery", "filter = 53"),
                ]):
                    os.write(master, b"\t" + (b"hhj" if index else b"") + b"\r")
                    until(master, label)
                    if index == 5 or (deployment == "cloud" and index in (3, 4)):
                        assert requests[-1][1]["startAt"] == ["0"], requests
                        os.write(master, b"j")
                        until(master, b"Another")
                        assert requests[-1][1]["startAt"] == ["1"], requests
                    if index == 5:
                        slow_started.clear()
                        release_slow.clear()
                        os.write(master, b"/slow\r")
                        assert slow_started.wait(timeout=4), requests
                    if index >= 4 or (index == 3 and deployment == "cloud"):
                        os.write(master, b"/needle\r")
                        until(master, b"Found")
                        release_slow.set()
                        if index == 4:
                            if deployment == "dc":
                                os.write(master, b"/sup\r")
                                until(master, b"Support")
                                assert requests[-1] == ("/rest/api/2/project", None), requests
                            else:
                                os.write(master, b"/\r")
                                until(master, b"Support")
                                assert requests[-1][1] == {"startAt": ["0"], "maxResults": ["50"]}
                    os.write(master, b"j\r")
                    if index == 3 and deployment == "dc":
                        until(master, b"Filter ID")
                        os.write(master, b"52\r")
                    output = until(master, b"Menu")
                    if index < 5:
                        assert requests[-1][1] == query, requests
                    else:
                        suffix = "/issue" if server.kind == "kanban" else "/sprint/8/issue"
                        assert requests[-1][0] == board_path + suffix, requests
                        assert b"Alpha" in output and b"Beta" in output, output
                        assert b"Ready" in output and b"Doing" in output, output
                        if deployment == "cloud":
                            assert b"Done" in output and b"Unmapped" in output, output
                        os.write(master, b"l\r")
                        until(master, b"Beta")
                        os.write(master, b"\x1b")
                        until(master, b"Doing")
                os.write(master, b"q")
                until(master, b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)
    saved = subprocess.check_output([binary, "tui", "--print-jql"], cwd=home, env=env)
    assert saved.strip() == b"filter = 53", saved
    server.kind = "kanban"
    server.summary = "Alpha"
    server.assignee = None
    server.component = "41"
    server.future_name = "Planning"
    server.single = False
    server.source = "1"
    endpoint = "/rest/api/" + ("3" if deployment == "cloud" else "2") + "/issue/DEV-1/transitions"
    tools = Path(home, "tools")
    tools.mkdir(exist_ok=True)
    env["PATH"] = str(tools)
    env["VISUAL"] = 'draft-editor "test mode"'
    env["EDITOR"] = "unused"
    editor = tools / "draft-editor"
    editor.write_text("""#!/bin/sh
[ "$1" = "test mode" ] || exit 1
case "$(/bin/cat "$2")" in
  X) printf Edited > "$2" ;;
  Y) printf Lost > "$2"; exit 1 ;;
  *) exit 1 ;;
esac
""")
    editor.chmod(0o700)
    env["TEST_COPY"] = str(tools / "copied")
    env["TEST_OPEN"] = str(tools / "opened")
    for name in ("open", "xdg-open", "pbcopy", "xclip", "wl-copy"):
        stub = tools / name
        command = 'echo "$1" > "$TEST_OPEN"' if name.endswith("open") else '/bin/cat > "$TEST_COPY"'
        stub.write_text("#!/bin/sh\n" + command + "\n")
        stub.chmod(0o700)
    for extra in ([], ["--read-only"]):
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (25, width))
            with subprocess.Popen([binary, "tui", *extra], env=env, cwd=home, stdin=slave,
                                  stdout=slave, stderr=slave) as child, ExitStack() as cleanup:
                cleanup.callback(child.kill)

                def move_key(data):
                    requests.clear()
                    os.write(master, data)
                    return until(master, b"\x1b[?25l")

                until(master, b"\x1b[?25l")
                writes.clear()
                source, target = (30, 65) if width >= 104 else (4, 43)

                def mouse(button, x, y=5, release=False):
                    return f"\x1b[<{button};{x};{y}{'m' if release else 'M'}".encode()

                def palette(name):
                    move_key(b"\x10")
                    for char in name:
                        move_key(bytes([char]))
                    return move_key(b"\r")

                output = move_key(mouse(2, target))
                assert b"DEV-2" in output and b"View" in output, output
                assert (b"Assign" in output) == (not extra), output
                move_key(b"\x1b")
                palette(b"copy key")
                assert Path(env["TEST_COPY"]).read_text() == "DEV-2"
                move_key(b"h")
                palette(b"copy link")
                link = env["JIRA_HOST"] + "/browse/DEV-1"
                assert Path(env["TEST_COPY"]).read_text() == link
                palette(b"browser")
                assert Path(env["TEST_OPEN"]).read_text().strip() == link
                rank_down = b"\x1b[1;2B"
                rank_up = b"\x1b[1;2A"
                if extra:
                    move_key(rank_down)
                    move_key(b"\x13")
                    assert not writes and not requests
                    palette(b"comment")
                    move_key(b"\x13")
                    assert not writes and not requests
                    move_key(b"\x1b")
                else:
                    issue_path = endpoint.removesuffix("/transitions")
                    rank_path = "/rest/agile/1.0/issue/rank"

                    def save_rank(relation, anchor):
                        assert not writes
                        output = move_key(b"\x13")
                        payload = {"issues": ["DEV-1"], relation: anchor}
                        if server.rank_id:
                            payload["rankCustomFieldId"] = server.rank_id
                        assert writes == [(rank_path, payload)], (writes, output)
                        assert len(requests) == 4, requests
                        writes.clear()

                    move_key(rank_up)
                    assert not requests
                    output = move_key(rank_down)
                    assert b"DEV-3" in output and b"Confirm" in output, output
                    move_key(b"\x1b")
                    move_key(rank_down)
                    save_rank("rankAfterIssue", "DEV-3")
                    move_key(rank_up)
                    save_rank("rankBeforeIssue", "DEV-3")
                    move_key(mouse(0, source))
                    move_key(mouse(32, source, 8))
                    output = move_key(mouse(0, source, 8, True))
                    assert b"Confirm" in output and not requests, output
                    move_key(b"\x1b")
                    assert server.order == ["DEV-2", "DEV-1", "DEV-3", "DEV-4"]
                    move_key(b"3")
                    move_key(rank_up)
                    save_rank("rankBeforeIssue", "DEV-2")
                    move_key(mouse(0, source))
                    move_key(mouse(32, source, 6))
                    move_key(mouse(0, source, 6, True))
                    save_rank("rankAfterIssue", "DEV-2")
                    palette(b"move before")
                    for char in b"beta":
                        move_key(bytes([char]))
                    move_key(b"\r")
                    save_rank("rankBeforeIssue", "DEV-2")
                    palette(b"move after")
                    move_key(b"\r")
                    server.order.reverse()
                    output = move_key(b"\x13")
                    assert b"changed" in output and not writes, output
                    server.order.reverse()
                    move_key(b"\x1b")
                    move_key(rank_down)
                    server.partial = True
                    output = move_key(b"\x13")
                    assert b"Partial" in output, output
                    move_key(b"\x13")
                    assert len(writes) == 1 and not requests
                    server.partial = False
                    writes.clear()
                    move_key(b"\x1b")
                    move_key(b"1")
                    palette(b"edit fields")
                    move_key(b"\x00")
                    move_key(b"u")
                    move_key(b"\t")
                    move_key(b"\x1b")
                    move_key(b"\x00")
                    move_key(b"u")
                    move_key(b"\t")
                    move_key(b"\r")
                    server.component = "43"
                    output = move_key(b"\x13")
                    assert not writes and b"changed" in output, output
                    move_key(b"l")
                    assert not writes
                    move_key(b"\x13")
                    assert writes.pop()[1] == {"fields": {"components": [{"id": "41"}, {"id": "42"}]}}
                    server.component = "41"
                    palette(b"edit fields")
                    move_key(b"\x00")
                    move_key(b"u")
                    move_key(b"\t")
                    move_key(b"\r")
                    for name in (b"Planning", b"Milestone", b"Urgent"):
                        move_key(b"\t")
                        move_key(b"\x00")
                        until(master, name)
                        if name == b"Milestone":
                            move_key(b"\t")
                        move_key(b"\r")
                    move_key(b"\t")
                    move_key(b"\x00")
                    for char in b"alex":
                        move_key(bytes([char]))
                    until(master, b"alex-id")
                    move_key(b"\r")
                    assert not writes
                    output = move_key(b"\x13")
                    assert writes == [(endpoint.removesuffix("/transitions"), {"fields": {
                        "components": [{"id": "41"}, {"id": "42"}], "customfield_12": 31,
                        "fixVersions": [{"id": "91"}], "priority": {"id": "4"},
                        "reporter": {"accountId" if deployment == "cloud" else "name": "alex-id"}}})], (writes, requests, output)
                    writes.clear()
                    server.typed = True
                    palette(b"edit fields")
                    move_key(b"\x1b[5~")
                    move_key(b"\t")
                    output = move_key(b"\x1bOS")
                    assert b"2024-02" in output, output
                    move_key(b"\x1b[C")
                    move_key(b"\r")
                    assert not writes
                    move_key(b"\x13")
                    assert writes == [(endpoint.removesuffix("/transitions"), {"fields": {
                        "customfield_10": 4.25, "customfield_11": "2024-02-29"}})], writes
                    server.typed = False
                    writes.clear()
                    palette(b"edit")
                    move_key(b"!")
                    server.summary = "Changed"
                    output = move_key(b"\x13")
                    assert b"changed" in output and not writes, output
                    move_key(b"l")
                    server.summary = "Again"
                    output = move_key(b"\x13")
                    assert b"Again" in output and not writes, output
                    move_key(b"\x1b")
                    move_key(b"\x1b")
                    server.summary = "Alpha"

                    def paragraphs(*lines):
                        if deployment == "dc":
                            return "\n\n".join(lines)
                        return {"type": "doc", "version": 1, "content": [
                            {"type": "paragraph", "content": [{"type": "text", "text": line}]} for line in lines]}

                    server.description = paragraphs("First", "Last")
                    palette(b"edit")
                    for char in b"\t\x15Local\r\rLast":
                        move_key(bytes([char]))
                    server.description = paragraphs("First", "Remote")
                    output = move_key(b"\x13")
                    assert writes and writes.pop()[1] == {"fields": {"description": paragraphs("Local", "Remote")}}, output
                    def protected(label, last):
                        if deployment == "dc":
                            return paragraphs("{panel}" + label + "{panel}", last)
                        doc = paragraphs(last)
                        doc["content"].insert(0, {"type": "panel", "attrs": {"panelType": label},
                                                  "content": paragraphs("Note")["content"]})
                        return doc

                    server.description = protected("info", "Tail")
                    palette(b"edit")
                    move_key(b"\t")
                    move_key(b"!")
                    server.description = protected("warning", "Tail")
                    output = move_key(b"\x13")
                    expected = protected("warning", "Tail!" if deployment == "cloud" else r"Tail\!")
                    assert writes and writes[-1][1] == {"fields": {"description": expected}}, writes
                    writes.clear()
                    server.description = paragraphs("Base")
                    palette(b"edit")
                    for char in b"!\t\x15Mine":
                        move_key(bytes([char]))
                    server.summary = "New"
                    server.description = paragraphs("Theirs")
                    output = move_key(b"\x13")
                    assert not writes and b"Original" in output, output
                    output = move_key(b"l")
                    assert b"Theirs" in output and b"Mine" in output and not writes, output
                    move_key(b"j")
                    assert not writes
                    move_key(b"\x13")
                    assert writes.pop()[1] == {"fields": {"summary": "Alpha!"}}
                    server.summary = "Alpha"
                    server.description = None
                    palette(b"edit")
                    move_key(b"!")
                    move_key(b"\t")
                    move_key(b"X")
                    output = move_key(b"\x05")
                    assert b"Edited" in output and b"\x1b[?1049l" in output, output
                    assert output.count(b"Edited") == (2 if width >= 104 else 1), output
                    assert not writes
                    output = move_key(b"\x13")
                    assert len(writes) == 1 and writes[0][0] == issue_path, (writes, output)
                    fields = writes.pop()[1]["fields"]
                    assert fields["summary"] == "Alpha!"
                    desc = fields["description"]
                    assert (desc["content"][0]["content"][0]["text"] if deployment == "cloud" else desc.strip()) == "Edited", desc
                    palette(b"assign")
                    move_key(b"u")
                    output = move_key(b"\x13")
                    user = "accountId" if deployment == "cloud" else "name"
                    assert writes == [(issue_path + "/assignee", {user: "u"})], (writes, output)
                    writes.clear()
                    palette(b"assign")
                    move_key(b"a")
                    assert not requests
                    move_key(b"l")
                    output = until(master, b"\x1b[?25l")
                    assert b"Alex" in output and b"second" in output and b"disabled" not in output, output
                    assert len(requests) == 1
                    move_key(b"\x1b[B")
                    move_key(b"\r")
                    assert not writes
                    move_key(b"\x13")
                    assert writes == [(issue_path + "/assignee", {user: "second"})], writes
                    writes.clear()
                    palette(b"assign")
                    move_key(b"\x1bOQ")
                    assert not writes
                    move_key(b"\x13")
                    assert writes == [(issue_path + "/assignee", {user: "my-id"})], writes
                    writes.clear()
                    server.assignee = {user: "first"}
                    palette(b"assign")
                    move_key(b"\x1bOR")
                    move_key(b"\x15")
                    move_key(b"\x13")
                    assert not writes
                    move_key(b"\x1bOR")
                    assert not writes
                    server.assignee = {user: "second"}
                    output = move_key(b"\x13")
                    assert b"changed" in output and not writes, output
                    move_key(b"\x1b")
                    palette(b"assign")
                    move_key(b"\x1bOR")
                    move_key(b"\x13")
                    assert writes == [(issue_path + "/assignee", {user: None})], writes
                    writes.clear()
                    server.assignee = None
                    palette(b"assign")
                    slow_started.clear()
                    release_slow.clear()
                    move_key(b"s")
                    move_key(b"l")
                    assert slow_started.wait(timeout=3)
                    move_key(b"\x15")
                    release_slow.set()
                    move_key(b"z")
                    move_key(b"z")
                    output = until(master, b"\x1b[?25l")
                    assert b"Lookup" in output and b"Outdated" not in output, output
                    move_key(b"\x13")
                    assert writes == [(issue_path + "/assignee", {user: "zz"})], writes
                    writes.clear()
                    palette(b"comment")
                    move_key(b"Y")
                    output = move_key(b"\x05")
                    assert b"unchanged" in output and not writes, output
                    for char in b"\x15**Bold**":
                        move_key(bytes([char]))
                    output = move_key(b"\x1bOS")
                    assert b"Bold" in output and b"**Bold**" not in output, output
                    move_key(b"\x13")
                    assert not writes
                    move_key(b"\x1bOS")
                    move_key(b"\x15")
                    move_key(b"Y")
                    output = move_key(b"\x13")
                    assert len(writes) == 1 and writes[0][0] == issue_path + "/comment", (writes, output)
                    body = writes.pop()[1]["body"]
                    assert (body["content"][0]["content"][0]["text"] if deployment == "cloud" else body.strip()) == "Y", body
                    move_key(b"3")
                    output = move_key(b"a")
                    assert b"Assign" in output, output
                    move_key(b"\x1b")
                    output = palette(b"move")
                    assert b"Begin" in output and b"Accept" in output, output
                    move_key(b"\x1b")
                    move_key(b"1")
                down = mouse(0, source)
                drag = mouse(32, target)
                drop = mouse(0, target, release=True)
                move_key(down)
                assert not requests
                if extra:
                    output = move_key(drag + drop + b"m")
                    assert not requests and not writes
                else:
                    move_key(mouse(0, source, release=True))
                    assert not requests
                    move_key(down)
                    output = move_key(drag)
                    assert requests == [(endpoint, None)] and "→".encode() in output, (requests, output)
                    output = move_key(drop)
                    assert b"Begin" in output and b"Accept" in output and not requests and not writes, output
                    move_key(b"\x1b")
                    move_key(down)
                    move_key(drag)
                    move_key(b"\x1b")
                    assert not writes
                    move_key(down)
                    if width < 104:
                        move_key(mouse(32, width))
                        output = until(master, b"\x1b[?25l")
                        assert b"Done" in output and "×".encode() in output, output
                        output = until(master, b"\x1b[?25l")
                        assert b"Unmapped" in output and not requests[1:], output
                        move_key(mouse(32, 1))
                        output = until(master, b"\x1b[?25l")
                        assert b"Doing" in output, output
                        unavailable = target
                    else:
                        unavailable = 95
                        move_key(mouse(32, unavailable))
                    output = move_key(mouse(0, unavailable, release=True))
                    assert b"Confirm" not in output and b"Review" not in output and not writes
                output = move_key(b"m")
                if extra:
                    assert not requests
                    move_key(b"\x1b[1;2C")
                    assert not requests and not writes
                else:
                    assert requests == [(endpoint, None)], requests
                    assert b"Begin" in output and b"Accept" in output and b"unavailable" in output, output
                    move_key(b"\r")
                    move_key(b"\x1b")
                    assert not writes
                    move_key(b"\x1b[1;2D")
                    assert not requests
                    move_key(b"\x1b[1;2C")
                    assert requests == [(endpoint, None)], requests
                    move_key(b"\r")
                    server.source = "3"
                    move_key(b"\x13")
                    assert requests and not writes
                    server.source = "1"
                    move_key(b"\x13")
                    assert not writes and not requests
                    move_key(b"\x1b")
                    move_key(b"\x1b[1;2C")
                    move_key(b"j")
                    output = move_key(b"\r")
                    assert b"Points" in output, output
                    move_key(b"\x13")
                    assert not writes and not requests
                    move_key(b"4")
                    move_key(b"\x1b[5~")
                    move_key(b"\t")
                    move_key(b"\x00")
                    move_key(b"p")
                    move_key(b"\r")
                    output = move_key(b"\x13")
                    assert writes == [(endpoint, {"transition": {"id": "12"}, "fields": {"customfield_10": 5, "customfield_11": {"id": "9"}}})], (writes, requests, output)
                    assert requests[-1][0] == board_path + "/issue", requests
                    writes.clear()
                    move_key(b"m")
                    move_key(b"j")
                    move_key(b"\r")
                    move_key(b"5")
                    move_key(b"\t")
                    move_key(b"9")
                    server.single = True
                    move_key(b"\x13")
                    assert not writes and requests[-1] == (endpoint, None)
                    move_key(b"\x1b")
                    output = move_key(b"\x1b[1;2C")
                    assert b"Confirm" in output and not writes, output
                    move_key(b"\x1b")
                    move_key(down)
                    move_key(drag)
                    output = move_key(drop)
                    assert b"Confirm" in output and not writes, output
                    move_key(b"\x13")
                    assert writes == [(endpoint, {"transition": {"id": "11"}})], writes
                    writes.clear()
                os.write(master, b"q")
                until(master, b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
        finally:
            os.close(master)
            os.close(slave)
    server.kind = "scrum" if deployment == "cloud" else "kanban"
    server.sprints = [9]
    requests.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, width))
        with subprocess.Popen([binary, "tui"], env=env, cwd=home, stdin=slave, stdout=slave,
                              stderr=slave) as child:
            try:
                output = until(master, b"\x1b[?25l")
                assert (b"Week 9" if deployment == "cloud" else b"Kanban") in output, output
                for tab in (b"1 Board", b"List", b"Backlog", b"Sprints"):
                    assert tab in output, (tab, output[:700])
                if deployment == "dc":
                    before = requests.copy()
                    os.write(master, b"4")
                    until(master, b"\x1b[?25l")
                    assert requests == before
                suffix = "/sprint/9/issue" if deployment == "cloud" else "/issue"
                assert requests[-1][0] == board_path + suffix, requests
                if deployment == "cloud":
                    server.sprints = [17]
                    os.write(master, b"r")
                    until(master, b"\x1b[?25l")
                    assert requests[-1][0] == board_path + "/sprint/17/issue", requests
                server.kind = "scrum"

                def check_board(key, sprints, suffix, jql=None):
                    server.sprints = sprints
                    requests.clear()
                    os.write(master, key)
                    output = until(master, b"\x1b[?25l")
                    assert requests[-1] == (board_path + suffix, jql), requests
                    return output

                combined = "sprint in (21, 22)"
                output = check_board(b"r", [21, 22], "/issue", combined)
                assert b"s/S" in output, output
                check_board(b"s", [21, 22], "/sprint/21/issue")
                check_board(b"r", [22, 21], "/sprint/21/issue")
                check_board(b"s", [22, 21], "/issue", "sprint in (22, 21)")
                check_board(b"S", [22, 21], "/sprint/21/issue")
                check_board(b"r", [22, 23], "/issue", "sprint in (22, 23)")
                output = check_board(b"r", [], "/backlog")
                assert b"Backlog" in output and b"Alpha" in output, output
                check_board(b"r", [24], "/sprint/24/issue")
                requests.clear()
                os.write(master, b"2")
                output = until(master, b"\x1b[?25l")
                assert b"Issues" in output and not requests, requests
                os.write(master, b"\x1b[<0;5;3M")
                output = until(master, b"\x1b[?25l")
                assert b"Doing" in output and not requests, requests
                check_board(b"3", [24], "/backlog")
                check_board(b"r", [25], "/backlog")
                server.more_sprints = True

                def command(data):
                    for char in data:
                        requests.clear()
                        os.write(master, bytes([char]))
                        output = until(master, b"\x1b[?25l")
                    return re.sub(rb"\x1b\[\d+;\d+H", b" ", output)

                writes.clear()
                create_path = "/rest/api/" + ("3" if deployment == "cloud" else "2") + "/issue"
                server.empty_backlog = True
                check_board(b"r", [25], "/backlog")
                server.projects = ["DEV", "OTHER"]
                output = command(b"c\r")
                assert b"Project" in output and not requests and not writes, output
                command(b"\x1b")
                server.projects = ["DEV"]
                output = command(b"c")
                assert b"DEV" in output and b"Setup" in output, output
                command(b"\x00needle")
                until(master, b"Found")
                command(b"\x1b\t\x00")
                until(master, b"Task")
                output = command(b"\r\r")
                assert b"Points" in output and b"Priority" not in output and requests[-1][1] == "startAt=4", output
                output = command(b"Demo\x13")
                assert b"Points" in output and not writes
                command(b"6")
                os.write(master, b"\x1b[6~")
                until(master, b"\x1b[?25l")
                command(b"\t\x00wes\r\t# Title")
                os.write(master, b"\x1bOS")
                output = until(master, b"\x1b[?25l")
                assert b"Title" in output and not writes, output
                command(b"\x1b\x15\t")
                os.write(master, b"\x1bOQ")
                output = until(master, b"\x1b[?25l")
                assert b"Priority" in output, output
                output = command(b"\x13")
                assert b"DEV-505" in output, output
                assert writes == [(create_path, {"fields": {"project": {"key": "DEV"}, "issuetype": {"id": "42"},
                                  "summary": "Demo", "customfield_10": 5, "customfield_11": {"id": "8"}}})], writes
                writes.clear()
                server.empty_backlog = False
                check_board(b"1", [25], "/sprint/25/issue")
                output = command(b"c\t\twork\tname=Login\x13")
                assert b"Login" in output and b"Iteration" in output, output
                command(b"\t3\t7\x13")
                assert len(writes) == 1 and writes[0][0] == create_path, writes
                fields = writes.pop()[1]["fields"]
                assert fields["summary"] == "Fix Login" and fields["labels"] == ["triage"], fields
                assert fields["customfield_12"] == 25 and fields["customfield_11"] == {"id": "7"}, fields
                desc = fields["description"]
                assert (desc["content"][0]["content"][0]["text"] if deployment == "cloud" else desc.strip()) == "Hello Login"
                server.unknown_create = True
                output = command(b"c\rTest\t2\tEast\x13")
                assert b"unknown" in output, output
                command(b"\x13")
                assert len(writes) == 1 and not requests
                server.unknown_create = False
                writes.clear()
                command(b"\x1b")
                check_board(b"3", [25], "/backlog")
                output = command(b"\x10sprint\r")
                assert b"#25" in output and b"#31" in output and b"#32" in output, output
                assert [v for _, v in requests] == [None, "active", "future", "future"], requests
                output = command(b"32\r")
                assert b"Backlog" in output and b"Confirm" in output, output
                command(b"\x1b")
                assert not writes
                command(b"\x10sprint\r32\r")
                server.more_sprints = False
                output = command(b"\x13")
                assert b"changed" in output and not writes, output
                command(b"\x1b")
                server.more_sprints = True
                command(b"\x10sprint\r32\r\x13")
                assert writes == [("/rest/agile/1.0/sprint/32/issue", {"issues": ["DEV-1"]})], writes
                assert requests[-1][0].endswith("/backlog"), requests
                writes.clear()
                command(b"2")
                output = command(b"\x10sprint\rweek\r")
                assert b"#32" in output and b"#25" in output and not writes, output
                command(b"\x13")
                assert writes == [("/rest/agile/1.0/sprint/25/issue", {"issues": ["DEV-1"]})], writes
                writes.clear()
                command(b"1")
                output = command(b"\x10backlog\r")
                assert b"#25" in output and b"all active and future" in output, output
                server.membership = {"id": 77, "name": "Other board", "state": "active"}
                output = command(b"\x13")
                assert b"changed" in output and not writes, output
                command(b"\x13\x1b")
                assert not writes
                output = command(b"\x10sprint\rbacklog\r")
                assert b"#77" in output and b"all active and future" in output, output
                command(b"\x13")
                assert writes == [("/rest/agile/1.0/backlog/issue", {"issues": ["DEV-1"]})], writes
                writes.clear()
                server.more_sprints = False
                check_board(b"3", [25], "/backlog")
                requests.clear()
                os.write(master, b"\x1b[<0;46;3M")
                output = until(master, b"\x1b[?25l")
                assert b"Planning" in output and b"Finished" not in output, output
                sprint_path = "/rest/agile/1.0/board/7/sprint"

                def groups(expected):
                    assert [state for path, state in requests if path == sprint_path] == expected, requests

                def press(key):
                    requests.clear()
                    os.write(master, key)
                    return until(master, b"\x1b[?25l")

                groups(["active", "future"])
                press(b"\r")
                assert not requests
                press(b"r")
                groups(["future"])
                press(b"\r")
                groups(["active"])
                press(b"j")
                check_board(b"\r", [25], "/sprint/25/issue")
                press(b"\x1b")
                groups(["active", "future"])
                press(b"j")
                press(b"j")
                check_board(b"\r", [25], "/sprint/31/issue")
                check_board(b"r", [25], "/sprint/31/issue")
                press(b"\x1b")
                groups(["active", "future"])
                press(b"j")
                output = press(b"\r")
                groups(["closed"])
                assert b"Finished" in output, output
                press(b"j")
                check_board(b"\r", [25], "/sprint/10/issue")
                press(b"\x1b")
                groups(["active", "future", "closed"])
                press(b"h")
                press(b"\r")
                assert not requests
                press(b"r")
                groups(["active", "future"])
                writes.clear()
                server.future_name = "Planning"
                endpoint = "/rest/agile/1.0/sprint"

                def keys(data):
                    for key in data:
                        press(bytes([key]))

                press(b"g")
                press(b"j")
                output = press(b"a")
                assert b"Complete" in output and b"Start" not in output, output
                press(b"\x1b")
                server.last_status = "6"
                keys(b"\x10complete")
                output = press(b"\r")
                output = re.sub(rb"\x1b\[\d+;\d+H", b" ", output)
                assert b"Completed: 2" in output and b"Incomplete: 1" in output, output
                assert b"Jira handles unfinished issues" in output, output
                press(b"\r")
                press(b"n")
                assert not writes
                server.last_status = None
                keys(b"\x10complete\ry\x1b")
                assert not writes
                server.last_status = "6"
                keys(b"\x10complete\r")
                server.last_status = "2"
                output = press(b"y")
                assert b"counts changed" in output and not writes, output
                press(b"\x1b")
                keys(b"\x10complete\ry")
                assert writes == [(endpoint + "/25", {"state": "closed"})], writes
                right = f"\x1b[<2;{32 if width > 104 else 4};8M".encode()
                output = press(right)
                assert b"Start" in output and b"Complete" not in output, output
                output = press(f"\x1b[<0;{width // 2};11M".encode())
                assert b"Name" in output, output
                press(b"\x1b")
                server.future_name = "Changed in Jira"
                keys(b"\x10edit\r\x15Release\x13")
                assert len(writes) == 1
                keys(b"l\x13")
                assert writes[-1] == (endpoint + "/31", {"name": "Release"}), writes
                server.future_name = "Planning"
                keys(b"\x10start\r2026-12-24T09:00:00Z\t2027-01-07T09:00:00Z\x13")
                assert len(writes) == 2, writes
                press(b"y")
                assert writes[-1] == (endpoint + "/31", {"state": "active",
                    "startDate": "2026-12-24T09:00:00Z", "endDate": "2027-01-07T09:00:00Z"}), writes
                keys(b"\x10create\rNext\tMilestone\x13")
                assert len(writes) == 4 and writes[-1] == (endpoint,
                    {"name": "Next", "goal": "Milestone", "originBoardId": 7}), writes
                check_board(b"1", [25], "/sprint/25/issue")
                os.write(master, b"q")
                until(master, b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)

    writes.clear()
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (25, width))
        with subprocess.Popen([binary, "tui", "--read-only"], env=env, cwd=home, stdin=slave,
                              stdout=slave, stderr=slave) as child:
            try:
                until(master, b"\x1b[?25l")
                output = press(b"c")
                assert b"Setup" not in output and not requests and not writes
                output = press(b"a")
                assert b"Move" not in output and b"sprint" not in output, output
                press(b"\x1b")
                press(b"4")
                press(b"j")
                output = press(b"a")
                assert b"Open" in output and b"Refresh" in output, output
                for action in (b"Create", b"Edit", b"Complete", b"Start"):
                    assert action not in output, output
                press(b"\x1b")
                keys(b"\x10complete\r\x1b")
                assert not writes
                os.write(master, b"q")
                until(master, b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


def drafts(binary, deployment, root):
    server.deployment = deployment
    server.account = "owner"
    server.source = "1"
    server.summary = "Alpha"
    server.assignee = None
    server.component = "41"
    server.unknown_create = False
    env = dict(HOME=root, JIRA_CONFIG_DIR=root, JIRA_NO_COMPLETION="1",
               JIRA_HOST=f"http://127.0.0.1:{server.server_port}", JIRA_TYPE=deployment, TERM="xterm-256color")
    path = Path(root, "state.db")
    f6 = b"\x1b[17~"
    delete = b"\x1b[3~"

    def run(*steps, crash=False):
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (25, 115))
            with subprocess.Popen([binary, "tui", "--project", "DEV"], env=env, cwd=root,
                                  stdin=slave, stdout=slave, stderr=slave) as child, ExitStack() as cleanup:
                cleanup.callback(child.kill)
                output = until(master, b"\x1b[?25l")
                for step in steps:
                    for data in ([step] if step in (delete, f6) else [bytes([byte]) for byte in step]):
                        os.write(master, data)
                        output = until(master, b"\x1b[?25l")
                if crash:
                    deadline = time.monotonic() + 4
                    while not rows():
                        assert time.monotonic() < deadline, "Draft was not saved while idle"
                        time.sleep(0.05)
                    child.kill()
                    child.wait(timeout=5)
                    return output
                os.write(master, b"\x03")
                assert child.wait(timeout=5) == 0
                return output
        finally:
            os.close(master)
            os.close(slave)

    def rows():
        with sqlite3.connect(path) as db:
            return db.execute("SELECT payload,uncertain FROM tui_drafts").fetchall()

    writes.clear()
    run(b"c\rDraft\t5\t7\tDetails", crash=True)
    assert len(rows()) == 1 and "Details" in rows()[0][0] and "East" not in rows()[0][0]
    with sqlite3.connect(path) as db:
        ttl, = db.execute("SELECT expires-unixepoch() FROM tui_drafts").fetchone()
        assert 604780 < ttl <= 604800
    server.account = "other"
    assert b"No drafts" in run(f6) and len(rows()) == 1
    server.account = "owner"
    assert b"Restore" in run()
    run(f6, b"\r\x13")
    assert not rows() and len(writes) == 1, (rows(), writes)
    fields = writes.pop()[1]["fields"]
    assert fields["summary"] == "Draft" and fields["customfield_10"] == 5 and fields["customfield_11"] == {"id": "7"}
    run(b"\x10comment\rHello")
    assert len(rows()) == 1 and not writes
    run(f6, b"\r\x13")
    assert not rows() and writes.pop()[0].endswith("/comment")
    run(b"\x10edit\r!\tBody")
    server.summary = "Changed"
    output = run(f6, b"\r\x13")
    assert b"changed" in output and not writes and len(rows()) == 1, output
    run(f6, delete, delete)
    assert not rows()
    run(b"\x10edit fields\r\x1542")
    run(f6, b"\r\x13")
    assert not rows() and writes.pop()[1] == {"fields": {"components": [{"id": "42"}]}}
    run(b"c\tTask")
    assert len(rows()) == 1
    run(f6, b"\r\x1b")
    assert not rows()
    run(b"\x10assign\rAlex")
    assert not rows()
    server.unknown_create = True
    run(b"c\rUnknown\t1\t8\x13")
    assert len(writes) == 1 and rows()[0][1] == 1
    run(f6, b"\r\x13")
    assert len(writes) == 1 and len(rows()) == 1
    with sqlite3.connect(path) as db:
        db.execute("UPDATE tui_drafts SET expires=unixepoch()-1")
    run()
    assert not rows()
    Path(root, "config.toml").write_text("[tui]\nautosave = false\n")
    run(b"\x10comment\rPrivate")
    assert not rows()
    writes.clear()
    server.account = "my-id"


writes = []
requests = []
completions = []
catalogs = []
slow_started = threading.Event()
release_slow = threading.Event()
with tempfile.TemporaryDirectory() as home, ThreadingHTTPServer(("127.0.0.1", 0), Jira) as server:
    server.search_error = None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    binaries = Path(sys.argv[1]).resolve()
    exercise(binaries / "jira", ["tui"], "cloud", "/rest/api/3/search/jql")
    exercise(binaries / "jrs", ["issue", "list", "--tui"], "dc", "/rest/api/2/search")
    restoration(binaries / "jira")
    navigation(binaries / "jira", "cloud", 150)
    navigation(binaries / "jrs", "dc", 70)
    for binary, deployment in (("jira", "cloud"), ("jrs", "dc")):
        with tempfile.TemporaryDirectory() as root:
            drafts(binaries / binary, deployment, root)
        with tempfile.TemporaryDirectory() as root:
            cached_labels(binaries / binary, deployment, root)
        with tempfile.TemporaryDirectory() as root:
            saved_filters(binaries / binary, deployment, root)
        with tempfile.TemporaryDirectory() as root:
            filter_picker(binaries / binary, deployment, root)
    server.shutdown()
