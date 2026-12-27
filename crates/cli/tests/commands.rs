use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_jira"));
    c.env_clear()
        .env(
            "JIRA_CONFIG_DIR",
            std::env::temp_dir().join(format!("jira-cli-test-{}", std::process::id())),
        )
        .arg("--json");
    c
}
fn exec(c: &mut Command, code: i32) -> Value {
    let r = c.output().unwrap();
    assert_eq!(
        r.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&r.stderr)
    );
    let bytes = if code == 0 {
        assert!(r.stderr.is_empty());
        r.stdout
    } else {
        assert!(r.stdout.is_empty());
        r.stderr
    };
    serde_json::from_slice(&bytes).unwrap()
}
#[test]
fn cloud_issue_supports_positional_and_named_keys() {
    for arg in [vec!["QA-1"], vec!["--key", "QA-1"], vec!["--id", "123"]] {
        let v = exec(
            cli()
                .args(["api", "cloud", "issues", "get"])
                .args(&arg)
                .args(["--dry-run", "--fields", "summary,status"]),
            0,
        );
        assert_eq!(
            v["path"],
            format!("/rest/api/3/issue/{}", arg.last().unwrap())
        );
        assert_eq!(v["query"]["fields"], json!(["summary", "status"]));
    }
}
#[test]
fn all_writes_require_confirmation_and_read_only_wins() {
    for cmd in [
        "api cloud issues delete QA-1",
        "issue edit QA-1 --summary Change",
    ] {
        let mut c = cli();
        c.env("JIRA_HOST", "https://example.invalid")
            .args(cmd.split_whitespace());
        assert_eq!(exec(&mut c, 13)["error"]["code"], "CONFIRMATION_REQUIRED");
        assert_eq!(
            exec(c.args(["--read-only", "--yes"]), 4)["error"]["code"],
            "READ_ONLY"
        );
    }
}
#[test]
fn create_previews_match_both_deployments() {
    for (deployment, version) in [("dc", "2"), ("cloud", "3")] {
        let result = exec(
            cli().env("JIRA_TYPE", deployment).args([
                "issue",
                "create",
                "--type",
                "Task",
                "--project",
                "DEMO",
                "--summary",
                "Test",
                "--dry-run",
            ]),
            0,
        );
        assert_eq!(result["path"], format!("/rest/api/{version}/issue"));
        assert_eq!(result["body"]["fields"]["summary"], "Test");
    }
}
#[test]
fn data_center_pagination_passes_the_native_offset() {
    let result = exec(
        cli()
            .env("JIRA_TYPE", "dc")
            .args(["i", "ls", "--paginate", "50:25", "--dry-run"]),
        0,
    );
    assert_eq!(result["query"]["startAt"], "50");
    assert_eq!(result["query"]["maxResults"], "25");
}
#[test]
fn cloud_walks_cursors_for_offset_and_stops_at_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for i in 1..=2 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /rest/api/3/search/jql?"));
            assert_eq!(line.contains("nextPageToken=step2"), i == 2);
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            let payload=json!({"issues":[{"key":format!("C-{i}"),"fields":{"summary":"demo"}}],"nextPageToken":format!("step{}",i+1)}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
        }
    });
    let rows = exec(
        cli().env("JIRA_HOST", host).args([
            "issue",
            "list",
            "--offset",
            "1",
            "--limit",
            "1",
            "--page-size",
            "1",
        ]),
        0,
    );
    server.join().unwrap();
    assert_eq!(rows[0]["key"], "C-2");
    assert_eq!(rows.as_array().unwrap().len(), 1);
}

#[test]
fn profiles_are_isolated_and_auth_previews_never_save_tokens() {
    let root = std::env::temp_dir().join(format!("jira-profile-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let run = |args: &[&str], code: i32| {
        exec(
            cli()
                .env("JIRA_CONFIG_DIR", &root)
                .env("JIRA_API_TOKEN", "redaction-fixture")
                .args(args),
            code,
        )
    };
    run(
        &[
            "init",
            "--profile",
            "dc",
            "--type",
            "dc",
            "--host",
            "https://example.invalid",
            "--read-only",
        ],
        0,
    );
    run(&["auth", "login", "--dry-run"], 0);
    assert_eq!(run(&["auth", "list"], 0)["active"], "dc");
    assert_eq!(
        run(&["api", "dc", "issues", "delete", "TEST-1", "--yes"], 4)["error"]["code"],
        "READ_ONLY"
    );
    let file = root.join("config.toml");
    let cfg = std::fs::read_to_string(&file).unwrap();
    assert!(!cfg.contains("redaction-fixture"));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn rejects_bad_limits_and_conflicting_identifiers() {
    assert_eq!(
        exec(
            cli().args(["issue", "list", "--limit", "0", "--dry-run"]),
            2
        )["error"]["code"],
        "INVALID_ARGUMENTS"
    );
    assert_eq!(
        exec(
            cli().args([
                "api",
                "cloud",
                "issues",
                "get",
                "TEST-1",
                "--id",
                "1",
                "--dry-run"
            ]),
            2
        )["error"]["code"],
        "INVALID_ARGUMENTS"
    );
}

#[test]
fn dynamic_completions_follow_the_local_api_catalog() {
    for (input, expected) in [
        ("api cl", "cloud"),
        ("api cloud iss", "issues"),
        ("api cloud issues ge", "get"),
        ("api cloud issues get --fi", "--fields"),
    ] {
        let words = input.split_whitespace().collect::<Vec<_>>();
        let output = Command::new(env!("CARGO_BIN_EXE_jira"))
            .env_clear()
            .env("JIRA_COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
            .args(["--", "jira"])
            .args(words)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|s| s == expected),
            "{input}"
        );
    }
}

#[test]
fn repository_settings_compose_and_aliases_preserve_explicit_arguments() {
    let root = std::env::temp_dir().join(format!("jira-settings-{}", std::process::id()));
    let sub = root.join("web");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        root.join(".jira.toml"),
        r#"
project="ROOT"
[issue]
default_type="Task"
[aliases]
bugs="issue list --type Bug --project CORE --limit 50"
mine="bugs --assignee @me $@"
show="issue view $1"
a="b"
b="a"
unsafe="issue edit J-1 --yes"
reset="auth logout"
nested="reset"
tofile="api /example --output-file=example"
switch="issue checkout J-1"
[fields.aliases]
points="customfield_10"
[fields.presets]
sprint=["summary","points"]
"#,
    )
    .unwrap();
    std::fs::write(sub.join(".jira.toml"), "project='WEB'").unwrap();
    let run = |cmd: &str, code| exec(cli().current_dir(&sub).args(cmd.split_whitespace()), code);
    let r = run("issue create --summary Demo --dry-run", 0);
    assert_eq!(r["body"]["fields"]["project"]["key"], "WEB");
    assert_eq!(r["body"]["fields"]["issuetype"]["name"], "Task");
    let r = run("mine --project APP --limit 10 --dry-run", 0);
    assert!(r.to_string().contains("APP"));
    assert!(!r.to_string().contains("CORE"));
    let r = run(
        "show A-1 --fields @sprint --add-fields priority --exclude-fields summary --dry-run",
        0,
    );
    assert_eq!(r["query"]["fields"], json!(["customfield_10", "priority"]));
    for alias in ["unsafe", "nested", "tofile", "switch"] {
        assert_eq!(run(alias, 12)["error"]["code"], "CONFIGURATION");
    }
    assert_eq!(run("a", 12)["error"]["code"], "CONFIGURATION");
    assert_eq!(
        run("--no-config show A-1", 2)["error"]["code"],
        "INVALID_ARGUMENTS"
    );
    std::fs::write(sub.join(".jira.toml"), "host='https://example.invalid'").unwrap();
    assert_eq!(
        run("issue list --dry-run", 12)["error"]["code"],
        "CONFIGURATION"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn filters_stream_or_aggregate_before_formatting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for _ in 0..7 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            loop {
                let mut s = String::new();
                if reader.read_line(&mut s).unwrap() == 0 || s == "\r\n" {
                    break;
                }
            }
            let payload = r#"{"issues":[{"key":"T-1","fields":{"summary":"demo"}},{"key":"T-2","fields":{"summary":"next"}}],"isLast":true}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
        }
    });
    let run = |args: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_jira"))
            .env_clear()
            .env("JIRA_HOST", &host)
            .args(["--no-config", "issue", "list"])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap()
    };
    assert_eq!(run(&["--jq-each", ".key", "-r"]), "T-1\nT-2\n");
    assert_eq!(run(&["--jq", "length"]), "2\n");
    assert_eq!(
        run(&[
            "--jq-each",
            "{key, summary: .fields.summary}",
            "--csv",
            "--columns",
            "summary,key"
        ]),
        "summary,key\ndemo,T-1\nnext,T-2\n"
    );
    let yaml: Value = serde_saphyr::from_str(&run(&["--yaml", "--with-meta"])).unwrap();
    assert_eq!(yaml["meta"]["count"], 2);
    assert_eq!(yaml["data"][0]["key"], "T-1");
    let api = |args: &[&str]| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .args(["api", "cloud"])
                .args(args),
            0,
        )
    };
    assert_eq!(
        api(&["issue-search", "search-issues", "--jq", ".issues | length"]),
        2
    );
    assert_eq!(
        api(&["issues", "get", "T-1", "--jq", ".issues[0].key"]),
        "T-1"
    );
    assert_eq!(api(&["issue-search", "search-issues"])["isLast"], true);
    server.join().unwrap();
}

#[test]
fn jsm_participant_pagination_sends_only_one_change() {
    for (action, method) in [
        ("add-request-participants", "POST"),
        ("remove-request-participants", "DELETE"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(
                    line.starts_with(if i == 0 { method } else { "GET " }),
                    "{line}"
                );
                assert!(line.contains("/rest/servicedeskapi/request/T-1/participant?"));
                assert!(line.contains("limit=1"));
                if i == 1 {
                    assert!(line.contains("start=1"));
                }
                let mut length = 0;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(size) = line.to_lowercase().strip_prefix("content-length: ") {
                        length = size.trim().parse::<usize>().unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                std::io::Read::read_exact(&mut reader, &mut bytes).unwrap();
                assert_eq!(length > 0, i == 0);
                let payload =
                    json!({"start":i,"isLastPage":i==1,"values":[{"name":format!("u{i}")}]})
                        .to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
            }
        });
        let result = exec(
            cli().env("JIRA_HOST", &host).env("JIRA_TYPE", "dc").args([
                "api",
                "jsm-dc",
                "customer-requests",
                action,
                "T-1",
                "--request-participant-update",
                r#"{"usernames":["u0"]}"#,
                "--page-size",
                "1",
                "--all",
                "--with-meta",
                "--yes",
            ]),
            0,
        );
        server.join().unwrap();
        assert_eq!(result["data"], json!([{"name":"u0"},{"name":"u1"}]));
        assert_eq!(result["meta"]["requests"], 2);
        assert_eq!(result["meta"]["hasMore"], false);
    }
}

#[test]
fn native_paging_arguments_are_distinct_from_cli_bounds() {
    let schema = exec(cli().args(["schema", "cloud", "audit-records", "list"]), 0);
    for name in ["limit", "offset"] {
        let field = schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap();
        assert_eq!(field["flag"], format!("--api-{name}"));
    }
    let result = exec(
        cli().args([
            "api",
            "cloud",
            "audit-records",
            "list",
            "--api-limit",
            "5",
            "--api-offset",
            "12",
            "--dry-run",
        ]),
        0,
    );
    assert_eq!(result["query"]["offset"], "12");
    assert_eq!(result["query"]["limit"], "5");
    let result = exec(
        cli().args([
            "api",
            "cloud",
            "audit-records",
            "list",
            "--limit",
            "17",
            "--page-size",
            "3",
            "--dry-run",
        ]),
        0,
    );
    assert_eq!(result["query"]["limit"], "3");
}

#[test]
fn manual_requests_validate_destination_fields_and_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("issue.json");
    std::fs::write(&file, r#"{"fields":{"summary":"old","labels":["a"]}}"#).unwrap();
    let value = exec(
        cli()
            .args(["api", "/rest/api/3/issue", "-X", "POST", "--input"])
            .arg(file)
            .args([
                "-f",
                "fields.summary=demo",
                "-f",
                "fields.labels[]=b",
                "-F",
                "fields.points=5",
                "-q",
                "notify=false",
                "--dry-run",
            ]),
        0,
    );
    assert_eq!(
        value["body"],
        json!({"fields":{"summary":"demo","labels":["a","b"],"points":5}})
    );
    assert_eq!(value["query"], json!([["notify", "false"]]));
    for args in [
        vec!["//example.invalid/x"],
        vec!["/test", "-H", "Authorization: abc"],
        vec!["/test", "--input", "missing"],
        vec!["/test", "-X", "PUT", "-f", "a=1", "-f", "a.b=2"],
    ] {
        assert_eq!(
            exec(cli().arg("api").args(args).arg("--dry-run"), 2)["error"]["code"],
            "INVALID_ARGUMENTS"
        );
    }
    assert_eq!(
        exec(
            cli()
                .env("JIRA_HOST", "https://example.invalid")
                .args(["api", "/test", "-X", "DELETE"]),
            13
        )["error"]["code"],
        "CONFIRMATION_REQUIRED"
    );
}

#[test]
fn field_edits_preserve_native_operations_for_both_deployments() {
    for deployment in ["dc", "cloud"] {
        let r = exec(
            cli().env("JIRA_TYPE", deployment).args([
                "issue",
                "edit",
                "T-1",
                "--add",
                "labels=backend",
                "--remove",
                "labels=legacy",
                "--add",
                "components=API",
                "--clear",
                "assignee",
                "--field-json",
                r#"customfield_10={"id":"42"}"#,
                "--dry-run",
                "--offline",
            ]),
            0,
        );
        assert_eq!(
            r["body"]["update"]["labels"],
            json!([{"add":"backend"},{"remove":"legacy"}])
        );
        assert_eq!(
            r["body"]["update"]["components"],
            json!([{"add":{"name":"API"}}])
        );
        assert_eq!(r["body"]["fields"]["customfield_10"], json!({"id":"42"}));
        assert!(r["body"]["fields"].get("assignee").unwrap().is_null());
    }
    let fail = exec(
        cli().args([
            "issue",
            "edit",
            "T-1",
            "--add",
            "labels=bug",
            "--clear",
            "labels",
            "--dry-run",
        ]),
        2,
    );
    assert_eq!(fail["error"]["code"], "INVALID_ARGUMENTS");
}

#[test]
fn move_limits_implicit_subtasks_and_blocks_dc() {
    let args = [
        "issue",
        "move",
        "QA-1",
        "--project",
        "OPS",
        "--type",
        "10002",
        "--parent",
        "OPS-3",
    ];
    for include in [false, true] {
        let mut c = cli();
        c.args(args).args(["--dry-run", "--offline"]);
        if include {
            c.arg("--include-subtasks");
        }
        let result = exec(&mut c, 0);
        let mapping = &result["body"]["targetToSourcesMapping"]["OPS,10002,OPS-3"];
        assert_eq!(mapping["issueIdsOrKeys"], json!(["QA-1"]));
        assert_eq!(mapping["inferSubtaskTypeDefault"], include);
    }
    let dc = exec(
        cli()
            .env("JIRA_HOST", "https://example.invalid/jira")
            .env("JIRA_TYPE", "dc")
            .args(args)
            .arg("--yes"),
        14,
    );
    assert_eq!(dc["error"]["code"], "UNSUPPORTED");
    assert!(
        dc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("https://example.invalid/jira/browse/QA-1")
    );
    exec(
        cli().env("JIRA_HOST", "https://example.invalid").args(args),
        13,
    );
}

#[test]
fn move_submits_once_and_tracks_the_same_task() {
    for (status, code) in [
        (json!({"status":"COMPLETE"}), 0),
        (
            json!({"status":"COMPLETE","failedAccessibleIssues":{"QA-1":["test"]}}),
            10,
        ),
        (json!({"status":"FAILED"}), 15),
        (
            json!({"status":"COMPLETE","invalidOrInaccessibleIssueCount":1}),
            10,
        ),
        (json!(null), 0),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let no_wait = status.is_null();
        let server = std::thread::spawn(move || {
            let mut replies = vec![json!({"taskId":"321"})];
            if !no_wait {
                if code == 0 {
                    replies.push(json!({"status":"RUNNING"}));
                }
                replies.push(status);
            }
            for (i, payload) in replies.into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&socket).lines();
                let line = lines.next().unwrap().unwrap();
                assert!(line.starts_with(if i == 0 {
                    "POST /rest/api/3/bulk/issues/move "
                } else {
                    "GET /rest/api/3/bulk/queue/321 "
                }));
                while !lines.next().unwrap().unwrap().is_empty() {}
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.to_string().len(),payload).unwrap();
            }
        });
        let mut c = cli();
        c.env("JIRA_HOST", host).args([
            "issue",
            "move",
            "QA-1",
            "--project",
            "OPS",
            "--type",
            "10002",
            "--yes",
        ]);
        if no_wait {
            c.arg("--no-wait");
        }
        let result = exec(&mut c, code);
        if code == 0 {
            assert_eq!(result["taskId"], "321");
        } else {
            assert!(result["error"]["message"].as_str().unwrap().contains("321"));
        }
        server.join().unwrap();
    }
}

#[test]
fn branch_context_requires_opt_in_for_changes() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q", "-b", "feature/OPS-42-login"]);
    let run = |cmd: &str, code| {
        exec(
            cli()
                .current_dir(dir.path())
                .args(["--no-config", "--dry-run"])
                .args(cmd.split_whitespace()),
            code,
        )
    };
    assert_eq!(run("issue view", 0)["path"], "/rest/api/3/issue/OPS-42");
    run("issue edit --summary demo --yes", 2);
    assert_eq!(
        run("issue edit --from-branch --summary demo", 0)["path"],
        "/rest/api/3/issue/OPS-42"
    );
    git(&["symbolic-ref", "HEAD", "refs/heads/OPS-42-and-DEV-7"]);
    let res = run("issue view --no-input", 2);
    assert!(res.to_string().contains("OPS-42, DEV-7"));
    assert_eq!(
        run("issue view QA-77", 0)["path"],
        "/rest/api/3/issue/QA-77"
    );
}

#[test]
fn start_reads_summary_then_switches_before_transition() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let root = dir.path().to_path_buf();
    let server = std::thread::spawn(move || {
        for (request, status, payload) in [
            (
                "GET /rest/api/3/issue/OPS-42?",
                "200 OK",
                r#"{"fields":{"summary":"Login   Form!"}}"#,
            ),
            (
                "POST /rest/api/3/issue/OPS-42/transitions ",
                "403 Forbidden",
                "{}",
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert!(lines.next().unwrap().unwrap().starts_with(request));
            while !lines.next().unwrap().unwrap().is_empty() {}
            if request.starts_with("POST") {
                assert_eq!(
                    std::fs::read_to_string(root.join(".git/HEAD"))
                        .unwrap()
                        .trim(),
                    "ref: refs/heads/feature/OPS-42-login-form"
                );
            }
            write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
        }
    });
    let run = |cmd: &str, code| {
        exec(
            cli()
                .current_dir(dir.path())
                .env("JIRA_HOST", &host)
                .args(cmd.split_whitespace()),
            code,
        )
    };
    run("issue start OPS-42 --transition 11", 13);
    run(
        "issue start OPS-42 --branch bad..OPS-42 --transition 11 --yes",
        2,
    );
    let preview = run(
        "issue start OPS-42 --branch feature/OPS-42 --transition 11 --dry-run",
        0,
    );
    assert_eq!(preview["transition"]["body"]["transition"]["id"], "11");
    assert_eq!(run("status", 0)["branch"], "main");
    assert_eq!(
        run("issue start OPS-42 --transition 11 --yes", 10)["error"]["code"],
        "PARTIAL_FAILURE"
    );
    server.join().unwrap();
    assert_eq!(run("status", 0)["issues"], json!(["OPS-42"]));
}

#[test]
fn move_plan_resumes_tracking_without_repeating_search_or_submission() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let ids = (1..=1001)
            .map(|id| json!({"id":id.to_string()}))
            .collect::<Vec<_>>();
        let me = json!({"accountId":"fixture"});
        let myself = "GET /rest/api/3/myself ";
        let submit = "POST /rest/api/3/bulk/issues/move ";
        let progress = "GET /rest/api/3/bulk/queue/321 ";
        for (request, payload) in [
            (myself, me.clone()),
            (
                "GET /rest/api/3/search/jql?",
                json!({"issues":ids,"isLast":true}),
            ),
            (myself, json!({"accountId":"different"})),
            (myself, me.clone()),
            (submit, json!({"taskId":"321"})),
            (progress, Value::Null),
            (myself, me.clone()),
            (
                progress,
                json!({"status":"COMPLETE","processedAccessibleIssues":(1..=1000).collect::<Vec<_>>()}),
            ),
            (submit, json!({"taskId":"322"})),
            (
                "GET /rest/api/3/bulk/queue/322 ",
                json!({"status":"COMPLETE","processedAccessibleIssues":[1001]}),
            ),
            (myself, me),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == submit {
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                let mapping = &parsed["targetToSourcesMapping"]["OPS,10002"];
                assert_eq!(mapping["inferSubtaskTypeDefault"], false);
                let ids = &mapping["issueIdsOrKeys"];
                if payload["taskId"] == "321" {
                    assert_eq!(ids.as_array().unwrap().len(), 1000);
                } else {
                    assert_eq!(ids, &json!(["1001"]));
                }
            }
            if payload.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.to_string().len(),payload).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(args),
            code,
        )
    };
    let plan = run(
        &[
            "issue",
            "move",
            "--project",
            "OPS",
            "--type",
            "10002",
            "--jql",
            "project = QA",
            "--all",
        ],
        0,
    );
    assert_eq!(plan["count"], 1001);
    let id = plan["planId"].as_str().unwrap();
    let apply = ["issue", "move", "--apply-plan", id, "--yes"];
    run(&apply[..4], 13);
    run(&apply, 5);
    run(&apply, 9);
    assert_eq!(run(&["plan"], 0)[0]["taskId"], "321");
    assert_eq!(run(&apply, 0)["done"], 1001);
    assert_eq!(run(&apply, 0)["status"], "complete");
    assert_eq!(run(&["plan", "--clear", id, "--yes"], 0)["removed"], 1);
    server.join().unwrap();
}

#[test]
fn issue_actions_select_native_routes_and_require_confirmation() {
    for (deployment, version, user) in [("cloud", 3, "accountId"), ("dc", 2, "name")] {
        let run = |cmd: &str, code| {
            exec(
                cli()
                    .env("JIRA_HOST", "https://example.invalid")
                    .env("JIRA_TYPE", deployment)
                    .arg("issue")
                    .args(cmd.split_whitespace()),
                code,
            )
        };
        let path = format!("/rest/api/{version}/issue/OPS-42/transitions");
        let transitions = run("transitions OPS-42 --dry-run", 0);
        assert_eq!(transitions["path"], path);
        assert_eq!(transitions["method"], "GET");
        let change = run("transition OPS-42 --id 31 --dry-run", 0);
        assert_eq!(change["path"], path);
        assert_eq!(change["body"]["transition"]["id"], "31");
        let assign = run("assign OPS-42 --user tester --dry-run", 0);
        assert_eq!(assign["body"][user], "tester");
        assert_eq!(run("delete OPS-42 --dry-run", 0)["query"], json!({}));
        for cmd in [
            "delete OPS-42",
            "transition OPS-42 --id 31",
            "assign OPS-42 --user tester",
        ] {
            run(cmd, 13);
        }
    }
}

#[test]
fn lost_move_response_requires_a_new_confirmation_and_rechecks_late_changes() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/3/myself ";
        let account = json!({"accountId":"fixture"});
        let submit = "POST /rest/api/3/bulk/issues/move ";
        let fetch = "POST /rest/api/3/issue/bulkfetch ";
        let issue = |id: &str, parent: &str| json!({"id":id,"fields":{"project":{"key":"OPS"},"issuetype":{"id":"3"},"parent":{"key":parent}}});
        let partial = json!({"issues":[issue("2","OPS-1"),issue("1","OPS-8")]});
        for (request, payload) in [
            (me, account.clone()),
            (
                "GET /rest/api/3/search/jql?",
                json!({"issues":[{"id":"1"},{"id":"2"}],"isLast":true}),
            ),
            (me, account.clone()),
            (submit, Value::Null),
            (me, account.clone()),
            (fetch, json!({"issues":[]})),
            (me, account.clone()),
            (fetch, partial.clone()),
            (me, account.clone()),
            (fetch, partial),
            (me, account.clone()),
            (me, account),
            (fetch, json!({"issues":[issue("2","OPS-8")]})),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&socket, request);
            if payload.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.to_string().len(),payload).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(args),
            code,
        )
    };
    let plan = run(
        &[
            "issue",
            "move",
            "--project",
            "OPS",
            "--type",
            "3",
            "--parent",
            "OPS-8",
            "--jql",
            "project = QA",
            "--all",
        ],
        0,
    );
    let id = plan["planId"].as_str().unwrap();
    let apply = ["issue", "move", "--apply-plan", id, "--yes"];
    run(&apply, 6);
    run(&apply, 6);
    let preview = run(&["issue", "move", "--apply-plan", id, "--dry-run"], 0);
    assert_eq!(preview["issueIds"], json!(["2"]));
    assert!(preview["planId"].is_null());
    let next = run(&apply, 0);
    assert_eq!(next["status"], "confirmation_required");
    assert_eq!(next["issueIds"], json!(["2"]));
    let new_id = next["planId"].as_str().unwrap();
    assert_ne!(id, new_id);
    run(&apply, 6);
    let retry = ["issue", "move", "--apply-plan", new_id, "--yes"];
    run(&retry[..4], 13);
    assert_eq!(run(&retry, 0)["status"], "complete");
    server.join().unwrap();
}

fn read_request(socket: &std::net::TcpStream, request: &str) -> Vec<u8> {
    use std::io::Read;
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with(request), "{line} expected {request}");
    let mut size = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some(len) = line.to_lowercase().strip_prefix("content-length:") {
            size = len.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    body
}

#[test]
fn attachments_check_limits_and_keep_the_created_issue_on_partial_failure() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.txt"), "alpha").unwrap();
    std::fs::write(dir.path().join("two.txt"), "beta").unwrap();
    for (deployment, v) in [("dc", 2), ("cloud", 3)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let meta = format!("GET /rest/api/{v}/attachment/meta ");
            let create = format!("POST /rest/api/{v}/issue ");
            let upload = format!("POST /rest/api/{v}/issue/OPS-8/attachments ");
            for (request, payload) in [
                (&meta, json!({"enabled":true,"uploadLimit":4})),
                (&meta, json!({"enabled":true,"uploadLimit":5})),
                (&create, json!({"key":"OPS-8"})),
                (&upload, json!([{"id":"1"}])),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let bytes = read_request(&socket, request);
                if request == &upload {
                    let data = String::from_utf8(bytes).unwrap();
                    assert_eq!(data.matches("name=\"file\"").count(), 2);
                    assert!(data.contains("alpha") && data.contains("beta"));
                }
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.to_string().len(),payload).unwrap();
            }
        });
        let run = |flag: &str, code| {
            exec(
                cli()
                    .current_dir(dir.path())
                    .env("JIRA_HOST", &host)
                    .env("JIRA_TYPE", deployment)
                    .args([
                        "issue",
                        "create",
                        "--type",
                        "Task",
                        "--project",
                        "OPS",
                        "--summary",
                        "Demo",
                        "--attach",
                        "one.txt",
                        "--attach",
                        "two.txt",
                        flag,
                    ]),
                code,
            )
        };
        assert_eq!(run("--dry-run", 0)["upload"]["files"][0]["size"], 5);
        assert!(
            run("--yes", 2)["error"]["message"]
                .as_str()
                .unwrap()
                .contains("upload limit")
        );
        let partial = run("--yes", 10);
        assert!(
            partial["error"]["message"]
                .as_str()
                .unwrap()
                .contains("OPS-8")
        );
        server.join().unwrap();
    }
}

#[test]
fn descriptions_and_comments_use_the_target_document_format() {
    let comment = |deployment: &str, format: &str, body: &str, code| {
        exec(
            cli().env("JIRA_TYPE", deployment).args([
                "issue",
                "comment",
                "QA-1",
                "--format",
                format,
                "--body",
                body,
                "--offline",
                "--dry-run",
            ]),
            code,
        )
    };
    let doc = comment("cloud", "markdown", "## Test\n\n- **Hello**\n- World", 0);
    assert_eq!(doc["path"], "/rest/api/3/issue/QA-1/comment");
    let body = &doc["body"]["body"];
    assert_eq!(body["content"][0]["attrs"]["level"], 2);
    assert_eq!(
        body["content"][1]["content"][0]["content"][0]["content"][0]["marks"][0]["type"],
        "strong"
    );
    assert_eq!(
        comment("dc", "markdown", "## Test\n\n- **Hello**\n- World", 0)["body"]["body"],
        "h2. Test\n\n* *Hello*\n* World"
    );
    assert_eq!(
        comment("cloud", "plain", "**Hello**", 0)["body"]["body"]["content"][0]["content"][0]["text"],
        "**Hello**"
    );
    assert_eq!(
        comment("dc", "wiki", "{panel}Title{panel}", 0)["body"]["body"],
        "{panel}Title{panel}"
    );
    let native = json!({"version":1,"type":"doc","content":[{"type":"paragraph","content":[{"type":"mention","attrs":{"id":"123"}}]}]});
    assert_eq!(
        comment("cloud", "adf", &native.to_string(), 0)["body"]["body"],
        native
    );
    comment("dc", "adf", &native.to_string(), 2);
    comment("cloud", "markdown", "![file](local.png)", 2);
    let create = exec(
        cli().args([
            "issue",
            "create",
            "--type",
            "Task",
            "--project",
            "QA",
            "--summary",
            "Demo",
            "--description",
            "**Hello**",
            "--offline",
            "--dry-run",
        ]),
        0,
    );
    assert_eq!(create["body"]["fields"]["description"]["type"], "doc");
}

#[test]
fn markdown_assets_are_explicit_local_and_deduplicated() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("images")).unwrap();
    std::fs::write(docs.join("images/a.png"), b"img").unwrap();
    std::fs::write(dir.path().join("outside.png"), b"outside").unwrap();
    let run = |deployment: &str, md: &str, enabled: bool, code| {
        std::fs::write(docs.join("text.md"), md).unwrap();
        let mut c = cli();
        c.current_dir(dir.path())
            .env("JIRA_TYPE", deployment)
            .args([
                "issue",
                "comment",
                "QA-1",
                "--body-file",
                "docs/text.md",
                "--dry-run",
                "--offline",
            ]);
        if enabled {
            c.arg("--upload-assets");
        }
        exec(&mut c, code)
    };
    let md = "![Label](images/a.png) ![](images/a.png)";
    run("cloud", md, false, 2);
    let preview = run("cloud", md, true, 0);
    assert_eq!(
        preview["upload"]["files"],
        json!([{"name":"a.png","size":3}])
    );
    let nodes = &preview["body"]["body"]["content"][0]["content"];
    assert_eq!(nodes[0]["text"], "Label");
    assert_eq!(nodes[0]["marks"][0]["attrs"]["href"], "attachment:a.png");
    assert_eq!(nodes[2]["text"], "a.png");
    assert_eq!(run("dc", md, true, 0)["body"]["body"], "!a.png! !a.png!");
    for src in [
        "../outside.png",
        "https://example.invalid/a.png",
        "/etc/photo.png",
        "images/secret.txt",
    ] {
        run("cloud", &format!("![image]({src})"), true, 2);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("outside.png"), docs.join("link.png")).unwrap();
        run("dc", "![image](link.png)", true, 2);
    }
}

#[test]
fn cloud_asset_links_follow_confirmed_uploads_and_preserve_concurrent_edits() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plot.png"), b"plot").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{host}/rest/api/3/attachment/content/77");
    let server = std::thread::spawn(move || {
        let meta = "GET /rest/api/3/attachment/meta ";
        let create = "POST /rest/api/3/issue ";
        let upload = "POST /rest/api/3/issue/QA-1/attachments ";
        let get = "GET /rest/api/3/issue/QA-1?";
        let update = "PUT /rest/api/3/issue/QA-1 ";
        let comment = "POST /rest/api/3/issue/QA-1/comment ";
        let mut doc = Value::Null;
        for (i, request) in [
            meta, create, upload, get, update, meta, upload, comment, meta, create, upload, get,
        ]
        .into_iter()
        .enumerate()
        {
            let (mut socket, _) = listener.accept().unwrap();
            let bytes = read_request(&socket, request);
            let payload = if request == meta {
                json!({"enabled":true,"uploadLimit":50})
            } else if request == create {
                doc = serde_json::from_slice::<Value>(&bytes).unwrap()["fields"]["description"]
                    .clone();
                assert!(!doc.to_string().contains("attachment:"));
                json!({"key":"QA-1"})
            } else if request == upload {
                json!([{"id":"77","filename":"plot.png"}])
            } else if request == get {
                if i == 11 {
                    doc["content"][0]["content"][0]["text"] = json!("Concurrent edit");
                }
                json!({"fields":{"description":doc}})
            } else {
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                let content = if request == update {
                    &body["fields"]["description"]
                } else {
                    &body["body"]
                };
                let link = &content["content"][0]["content"][0];
                assert_eq!(link["text"], "Chart");
                assert_eq!(link["marks"][0]["attrs"]["href"], url);
                json!({"id":"100"})
            };
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.to_string().len(),payload).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .current_dir(dir.path())
                .arg("issue")
                .args(args)
                .args(["![Chart](plot.png)", "--upload-assets", "--yes"]),
            code,
        )
    };
    let create = [
        "create",
        "--type",
        "Task",
        "--project",
        "QA",
        "--summary",
        "Demo",
        "--description",
    ];
    assert_eq!(run(&create, 0)["key"], "QA-1");
    assert_eq!(
        run(&["comment", "QA-1", "--body"], 0)["comment"]["id"],
        "100"
    );
    assert_eq!(run(&create, 10)["error"]["code"], "PARTIAL_FAILURE");
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn cloud_editor_checks_revisions_and_preserves_markers() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("editor.sh");
    std::fs::write(
        &script,
        r#"set -eu
case "$1" in
  change) sed 's/Hello/Goodbye/' "$2" > "$2.tmp" && mv "$2.tmp" "$2" ;;
  remove) sed '/Hello/d' "$2" > "$2.tmp" && mv "$2.tmp" "$2" ;;
  noop) exit 0 ;;
esac
"#,
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let get = "GET /rest/api/3/issue/QA-1?";
        let put = "PUT /rest/api/3/issue/QA-1 ";
        let mention = json!({"type":"mention","attrs":{"id":"55"}});
        for (i, request) in [get, get, get, put, get, get, get, get]
            .into_iter()
            .enumerate()
        {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            let data = if request == put {
                let value: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(
                    value["fields"]["description"]["content"][0]["content"],
                    json!([{"type":"text","text":"Goodbye "},mention])
                );
                assert!(value["fields"].get("summary").is_none());
                json!({"ok":true})
            } else {
                json!({"id":"100","fields":{"updated":if i==5{"new"}else{"old"},"summary":"test: #1","description":{"type":"doc","version":1,"content":[{"type":"paragraph","content":[{"type":"text","text":"Hello "},mention]}]}}})
            };
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |mode: &str, args: &[&str], code| {
        exec(
            cli()
                .env("TMPDIR", dir.path())
                .env("JIRA_HOST", &host)
                .env("EDITOR", format!("/bin/sh '{}' {mode}", script.display()))
                .args(["issue", "edit", "QA-1", "--editor"])
                .args(args),
            code,
        )
    };
    assert_eq!(run("noop", &["--yes"], 0)["changed"], false);
    assert_eq!(run("change", &["--yes"], 0)["ok"], true);
    let conflict = run("change", &["--yes"], 6);
    let path = conflict["error"]["message"]
        .as_str()
        .unwrap()
        .split_once("Draft saved at ")
        .unwrap()
        .1;
    assert!(std::fs::read_to_string(path).unwrap().contains("Goodbye"));
    assert!(
        run("remove", &["--yes"], 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--allow-lossy")
    );
    let preview = run("remove", &["--allow-lossy", "--dry-run"], 0);
    assert_eq!(preview["body"]["fields"], json!({"description":null}));
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn dc_editor_preserves_wiki_macros_and_supports_native_text() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("editor.sh");
    std::fs::write(
        &script,
        r#"set -eu
case "$1" in
  markdown) grep -q '^## Title' "$2" && grep -q 'jira-wiki:' "$2" || exit 1 ;;
  *) grep -q '^h2. Title' "$2" && grep -q '{panel}' "$2" || exit 1 ;;
esac
sed 's/Title/New/' "$2" > "$2.tmp" && mv "$2.tmp" "$2"
"#,
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let original = "h2. Title\n\n{panel}\n*Body*\n{panel}";
    let server = std::thread::spawn(move || {
        for method in ["GET", "GET", "PUT", "GET", "GET"] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, &format!("{method} /rest/api/2/issue/QA-1"));
            let data = if method == "PUT" {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"fields":{"description":original.replace("Title","New")}})
                );
                json!({"ok":true})
            } else {
                json!({"id":"100","fields":{"updated":"old","summary":"Demo","description":original}})
            };
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |mode: &str, args: &[&str]| {
        exec(
            cli()
                .env("TMPDIR", dir.path())
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", "dc")
                .env("EDITOR", format!("/bin/sh '{}' {mode}", script.display()))
                .args(["issue", "edit", "QA-1", "--editor"])
                .args(args),
            0,
        )
    };
    assert_eq!(run("markdown", &["--yes"])["ok"], true);
    for mode in ["wiki", "plain"] {
        assert_eq!(
            run(mode, &["--description-format", mode, "--dry-run"])["body"]["fields"]["description"],
            original.replace("Title", "New")
        );
    }
    server.join().unwrap();
}

#[test]
fn issue_templates_use_only_allowed_fields_and_respect_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(
        root.join("config.toml"),
        r#"
[issue.templates.bug]
summary="Global"
type="Story"
labels=["global"]
[issue.templates.shared]
summary="Shared"
type="Task"
"#,
    )
    .unwrap();
    let project = root.join(".jira.toml");
    std::fs::write(
        &project,
        r###"
project="OPS"
[issue]
default_type="Task"
[issue.templates.bug]
type="Bug"
summary="Broken {{ component }}"
description="## {{component}}"
priority="High"
labels=["regression","{{component}}"]
"###,
    )
    .unwrap();
    std::fs::write(
        root.join("input.json"),
        r#"{"fields":{"summary":"Input","priority":{"name":"Low"},"labels":["input"]}}"#,
    )
    .unwrap();
    let run = |deployment: &str, args: &[&str], code| {
        exec(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", root)
                .env("JIRA_TYPE", deployment)
                .args(["issue", "create", "--dry-run", "--offline", "--template"])
                .args(args),
            code,
        )
    };
    let args = ["bug", "--var", "component=login"];
    let cloud = run("cloud", &args, 0);
    let fields = &cloud["body"]["fields"];
    assert_eq!(fields["project"]["key"], "OPS");
    assert_eq!(fields["issuetype"]["name"], "Bug");
    assert_eq!(fields["summary"], "Broken login");
    assert_eq!(fields["labels"], json!(["regression", "login"]));
    assert_eq!(
        fields["description"]["content"][0]["content"][0]["text"],
        "login"
    );
    let dc = run(
        "dc",
        &[
            "bug",
            "--var",
            "component=login",
            "--input",
            "input.json",
            "--priority",
            "Highest",
        ],
        0,
    );
    let fields = &dc["body"]["fields"];
    assert_eq!(fields["description"], "h2. login");
    assert_eq!(fields["priority"]["name"], "Highest");
    assert_eq!(fields["summary"], "Input");
    assert_eq!(fields["labels"], json!(["input"]));
    assert_eq!(
        run("dc", &["shared"], 0)["body"]["fields"]["summary"],
        "Shared"
    );
    assert_eq!(
        run(
            "cloud",
            &[
                "bug",
                "--no-config",
                "--summary",
                "Demo",
                "--project",
                "WEB"
            ],
            0
        )["body"]["fields"]["issuetype"]["name"],
        "Bug"
    );
    assert_eq!(
        run("dc", &["bug", "--var", "component=foo={{other}}"], 0)["body"]["fields"]["summary"],
        "Broken foo={{other}}"
    );
    run("cloud", &["unknown"], 2);
    run("dc", &["bug"], 2);
    run(
        "dc",
        &["bug", "--var", "component=a", "--var", "component=b"],
        2,
    );
    for forbidden in [
        "project", "assignee", "command", "attach", "update", "reporter",
    ] {
        std::fs::write(
            &project,
            format!("[issue.templates.bug]\n{forbidden}='bad'"),
        )
        .unwrap();
        assert_eq!(run("cloud", &args, 12)["error"]["code"], "CONFIGURATION");
    }
}

#[cfg(unix)]
#[test]
fn browser_opens_saved_issues_only_after_success() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("opened");
    let launcher = dir.path().join(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    });
    std::fs::write(
        &launcher,
        "#!/bin/sh\n[ \"$#\" = 1 ] || exit 2\nprintf '%s' \"$1\" > opened\nexit \"$STATUS\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}/jira", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let create = "POST /jira/rest/api/2/issue ";
        for (path, code, data) in [
            (create, 400, json!({})),
            (create, 200, json!({"key":"QA-1"})),
            (create, 200, json!({"key":"QA-2"})),
            (create, 200, json!({"id":"99"})),
            (
                "GET /jira/rest/api/2/attachment/meta ",
                200,
                json!({"enabled":true,"uploadLimit":100}),
            ),
            (create, 200, json!({"key":"QA-4"})),
            (
                "POST /jira/rest/api/2/issue/QA-4/attachments ",
                400,
                json!({}),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&socket, path);
            write!(socket,"HTTP/1.1 {code} Response\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], status: &str, code| {
        exec(
            cli()
                .current_dir(dir.path())
                .env("PATH", dir.path())
                .env("STATUS", status)
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", "dc")
                .arg("issue")
                .args(args)
                .arg("--open"),
            code,
        )
    };
    let create = [
        "create",
        "--type",
        "Task",
        "--project",
        "QA",
        "--summary",
        "Demo",
        "--yes",
    ];
    for cmd in ["create", "view", "list"] {
        let error = cli()
            .args(["issue", cmd, "--web", "--dry-run"])
            .output()
            .unwrap();
        assert_eq!(error.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&error.stderr).contains("--web"));
    }
    let mut preview = create;
    preview[7] = "--dry-run";
    assert_eq!(run(&preview, "0", 0)["openInBrowser"], true);
    run(&create, "0", 7);
    assert!(!log.exists());
    assert_eq!(run(&create, "0", 0)["key"], "QA-1");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!("{host}/browse/QA-1")
    );
    let error = run(&create, "1", 10);
    assert!(error["error"]["message"].as_str().unwrap().contains("QA-2"));
    std::fs::remove_file(&log).unwrap();
    run(&create, "0", 10);
    std::fs::write(dir.path().join("sample.txt"), b"test").unwrap();
    let mut upload = create.to_vec();
    upload.extend(["--attach", "sample.txt"]);
    let partial = run(&upload, "0", 10);
    assert!(
        partial["error"]["message"]
            .as_str()
            .unwrap()
            .contains("QA-4")
    );
    assert!(!log.exists());
    server.join().unwrap();
    run(&["view", "QA-3"], "0", 0);
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!("{host}/browse/QA-3")
    );
    let result = run(&["list", "--jql", "summary ~ \"a & b\""], "0", 0);
    let search = std::fs::read_to_string(&log).unwrap();
    assert_eq!(result["url"], search);
    assert!(search.starts_with(&format!("{host}/issues/?jql=")) && search.contains("%26"));
}

#[test]
fn dc_assignment_checks_interrupted_writes_and_replaces_uncertain_plans() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/2/myself ";
        let actor = json!({"name":"tester","key":"u7"});
        let second = "PUT /rest/api/2/issue/2/assignee ";
        let third = "PUT /rest/api/2/issue/3/assignee ";
        let check = "GET /rest/api/2/issue/3?";
        let mismatch = json!({"id":"3","fields":{"assignee":null}});
        for (request, data) in [
            (me, actor.clone()),
            (
                "GET /rest/api/2/search?",
                json!({"startAt":0,"maxResults":100,"total":3,"issues":[{"id":"1"},{"id":"2"},{"id":"3"}]}),
            ),
            (me, actor.clone()),
            ("PUT /rest/api/2/issue/1/assignee ", json!({})),
            (second, Value::Null),
            (me, actor.clone()),
            (
                "GET /rest/api/2/issue/2?",
                json!({"id":"2","fields":{"assignee":{"name":"tester"}}}),
            ),
            (third, Value::Null),
            (me, actor.clone()),
            (check, mismatch.clone()),
            (me, actor.clone()),
            (check, mismatch),
            (third, json!({})),
            (me, actor),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request.starts_with("PUT") {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"name":"tester"})
                );
            }
            if data.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", "dc")
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "assign"])
                .args(args),
            code,
        )
    };
    run(&["--jql", "project = QA", "--user", "@me"], 2);
    let plan = run(&["--jql", "project = QA", "--user", "@me", "--all"], 0);
    assert_eq!(plan["issueIds"], json!(["1", "2", "3"]));
    let id = plan["planId"].as_str().unwrap();
    run(&["--apply-plan", id], 13);
    let apply = ["--apply-plan", id, "--yes"];
    run(&apply, 10);
    run(&apply, 10);
    let next = run(&apply, 0);
    assert_eq!(next["status"], "confirmation_required");
    assert_eq!(next["issueIds"], json!(["3"]));
    let next_id = next["planId"].as_str().unwrap();
    assert_ne!(id, next_id);
    let resume = ["--apply-plan", next_id, "--yes"];
    assert_eq!(run(&resume, 0)["done"], 1);
    assert_eq!(run(&resume, 0)["status"], "complete");
    server.join().unwrap();
}

#[test]
fn cloud_assignment_submits_only_frozen_ids_and_checks_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/3/myself ";
        let actor = json!({"accountId":"actor"});
        let submit = "POST /rest/api/3/bulk/issues/fields ";
        let progress = "GET /rest/api/3/bulk/queue/321 ";
        for (request, data) in [
            (me, actor.clone()),
            (
                "GET /rest/api/3/search/jql?",
                json!({"issues":[{"id":"11"},{"id":"11"},{"id":"12"},{"id":"13"}],"isLast":true}),
            ),
            (me, actor.clone()),
            (me, actor.clone()),
            (submit, json!({"taskId":"321"})),
            (
                progress,
                json!({"status":"COMPLETE","processedAccessibleIssues":[11]}),
            ),
            (me, actor),
            (
                progress,
                json!({"status":"COMPLETE","processedAccessibleIssues":[11,12]}),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == submit {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({
                        "selectedActions":["assignee"],"selectedIssueIdsOrKeys":["11","12"],
                        "editedFieldsInput":{"singleSelectClearableUserPickerFields":[{"fieldId":"assignee","user":{"accountId":"target"}}]}
                    })
                );
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "assign"])
                .args(args),
            code,
        )
    };
    let plan = run(
        &["--jql", "project = QA", "--user", "target", "--limit", "2"],
        0,
    );
    assert_eq!(plan["issueIds"], json!(["11", "12"]));
    let id = plan["planId"].as_str().unwrap();
    assert_eq!(
        run(&["--apply-plan", id, "--dry-run"], 0)["status"],
        "ready"
    );
    let apply = ["--apply-plan", id, "--yes"];
    run(&apply, 6);
    assert_eq!(run(&apply, 0)["done"], 2);
    server.join().unwrap();
}

#[test]
fn cloud_edit_freezes_bulk_options_and_uses_one_strategy_for_all_ids() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/3/myself ";
        let actor = json!({"accountId":"actor"});
        let search = "GET /rest/api/3/search/jql?";
        let ids = json!({"issues":[{"id":"11"},{"id":"12"}],"isLast":true});
        let meta = "GET /rest/api/3/bulk/issues/fields?";
        let submit = "POST /rest/api/3/bulk/issues/fields ";
        let labels = json!({"id":"labels","multiSelectFieldOptions":["ADD"]});
        let options = json!({"id":"priority","fieldOptions":[{"priority":"High","id":"7"}]});
        for (request, data) in [
            (me, actor.clone()),
            (search, ids.clone()),
            (meta, json!({"fields":[labels],"startingAfter":"next"})),
            (meta, json!({"fields":[options]})),
            (me, actor.clone()),
            (submit, json!({"taskId":"22"})),
            (
                "GET /rest/api/3/bulk/queue/22 ",
                json!({"status":"COMPLETE","processedAccessibleIssues":[11,12]}),
            ),
            (me, actor.clone()),
            (search, ids),
            (
                meta,
                json!({"fields":[options,{"id":"labels","multiSelectFieldOptions":["REMOVE"]}]}),
            ),
            (me, actor.clone()),
            (me, actor.clone()),
            ("PUT /rest/api/3/issue/11 ", Value::Null),
            (me, actor),
            (
                "GET /rest/api/3/issue/11?",
                json!({"id":"11","fields":{"priority":{"id":"7","name":"High"},"labels":["other","triage"]}}),
            ),
            ("PUT /rest/api/3/issue/12 ", json!({})),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == submit {
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(parsed["selectedIssueIdsOrKeys"], json!(["11", "12"]));
                assert_eq!(
                    parsed["editedFieldsInput"],
                    json!({"priority":{"priorityId":"7"},"labelsFields":[{"fieldId":"labels","bulkEditMultiSelectFieldOption":"ADD","labels":[{"name":"triage"}]}]})
                );
            }
            if request.starts_with("PUT") {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"fields":{"priority":{"name":"High"}},"update":{"labels":[{"add":"triage"}]}})
                );
            }
            if data.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "edit"])
                .args(args),
            code,
        )
    };
    let args = [
        "--jql",
        "project = QA",
        "--all",
        "--priority",
        "High",
        "--add",
        "labels=triage",
    ];
    let plan = run(&args, 0);
    assert_eq!(plan["changes"]["strategy"], "bulk");
    let id = plan["planId"].as_str().unwrap();
    run(&["--apply-plan", id, "--yes", "--summary", "changed"], 2);
    run(&["--apply-plan", id], 13);
    assert_eq!(run(&["--apply-plan", id, "--yes"], 0)["done"], 2);
    let plan = run(&args, 0);
    assert_eq!(plan["changes"]["strategy"], "sequential");
    assert!(
        plan["changes"]["reason"]
            .as_str()
            .unwrap()
            .contains("labels")
    );
    let id = plan["planId"].as_str().unwrap();
    assert_eq!(
        run(&["--apply-plan", id, "--dry-run"], 0)["changes"],
        plan["changes"]
    );
    let apply = ["--apply-plan", id, "--yes"];
    run(&apply, 10);
    assert_eq!(run(&apply, 0)["done"], 2);
    server.join().unwrap();
}

#[test]
fn dc_issue_edit_preserves_exact_input_and_requires_new_approval_on_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/2/myself ";
        let actor = json!({"name":"actor"});
        let put = "PUT /rest/api/2/issue/55 ";
        for (request, data) in [
            (me, actor.clone()),
            (
                "GET /rest/api/2/search?",
                json!({"issues":[{"id":"55"}],"startAt":0,"total":1,"maxResults":100}),
            ),
            (me, actor.clone()),
            (put, Value::Null),
            (me, actor),
            (
                "GET /rest/api/2/issue/55?",
                json!({"id":"55","fields":{"summary":"Old","customfield_10":2}}),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == put {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"fields":{"summary":"New","customfield_10":3}})
                );
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", "dc")
                .env("JIRA_CONFIG_DIR", dir.path())
                .current_dir(dir.path())
                .args(["issue", "edit"])
                .args(args),
            code,
        )
    };
    std::fs::write(
        dir.path().join("edit.json"),
        r#"{"fields":{"customfield_10":3}}"#,
    )
    .unwrap();
    let plan = run(
        &[
            "--jql",
            "project = QA",
            "--limit",
            "1",
            "--summary",
            "New",
            "--input",
            "edit.json",
        ],
        0,
    );
    assert_eq!(plan["changes"]["strategy"], "sequential");
    std::fs::remove_file(dir.path().join("edit.json")).unwrap();
    let id = plan["planId"].as_str().unwrap();
    let apply = ["--apply-plan", id, "--yes"];
    run(&apply, 10);
    let replacement = run(&apply, 0);
    assert_eq!(replacement["status"], "confirmation_required");
    assert_ne!(replacement["planId"], id);
    assert_eq!(replacement["issueIds"], json!(["55"]));
    server.join().unwrap();
}

#[test]
fn cloud_transition_plan_freezes_workflows_and_rejects_drift() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/3/myself ";
        let actor = json!({"accountId":"actor"});
        let search = "GET /rest/api/3/search/jql?";
        let targets =
            json!({"issues":[{"id":"11","key":"A-1"},{"id":"12","key":"B-1"}],"isLast":true});
        let available = "GET /rest/api/3/bulk/issues/transition?";
        let submit = "POST /rest/api/3/bulk/issues/transition ";
        let group = |key: &str, id: u64, status: u64| json!({"issues":[key],"transitions":[{"transitionId":id,"transitionName":"Resolve","to":{"statusId":status,"statusName":"Done"}}]});
        let first = json!({"availableTransitions":[group("A-1",31,7)],"startingAfter":"page2"});
        let second = json!({"availableTransitions":[group("B-1",41,7)]});
        for (request, data) in [
            (me, actor.clone()),
            (search, targets.clone()),
            (
                available,
                json!({"availableTransitions":[group("A-1",31,7),group("B-1",31,9)]}),
            ),
            (me, actor.clone()),
            (search, targets),
            (available, first.clone()),
            (available, second.clone()),
            (me, actor.clone()),
            (
                available,
                json!({"availableTransitions":[group("A-1",31,7),group("B-1",44,7)]}),
            ),
            (me, actor),
            (available, first),
            (available, second),
            (submit, json!({"taskId":"55"})),
            (
                "GET /rest/api/3/bulk/queue/55 ",
                json!({"status":"COMPLETE","processedAccessibleIssues":[11,12]}),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == submit {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"bulkTransitionInputs":[
                        {"selectedIssueIdsOrKeys":["11"],"transitionId":"31"},
                        {"selectedIssueIdsOrKeys":["12"],"transitionId":"41"}
                    ]})
                );
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "transition"])
                .args(args),
            code,
        )
    };
    let error = run(&["--jql", "project in (A,B)", "--all", "--id", "31"], 6);
    let msg = error["error"]["message"].as_str().unwrap();
    assert!(msg.contains("A-1") && msg.contains("B-1"));
    let plan = run(&["--jql", "project in (A,B)", "--all", "--to", "done"], 0);
    assert_eq!(plan["changes"]["transitions"]["12"]["statusId"], "7");
    let id = plan["planId"].as_str().unwrap();
    run(&["--apply-plan", id], 13);
    let apply = ["--apply-plan", id, "--yes"];
    let conflict = run(&apply, 6);
    assert!(
        conflict["error"]["message"]
            .as_str()
            .unwrap()
            .contains("B-1")
    );
    assert_eq!(run(&apply, 0)["done"], 2);
    server.join().unwrap();
}

#[test]
fn dc_transition_checks_every_destination_and_recovers_without_repeating_post() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/2/myself ";
        let actor = json!({"name":"tester"});
        let search = "GET /rest/api/2/search?";
        let targets = json!({"startAt":0,"maxResults":100,"total":2,"issues":[{"id":"11","key":"QA-1"},{"id":"12","key":"QA-2"}]});
        let one = "GET /rest/api/2/issue/11/transitions?";
        let two = "GET /rest/api/2/issue/12/transitions?";
        let row = json!({"id":"31","name":"Resolve","to":{"id":"7","name":"Done"}});
        let options = json!({"transitions":[row]});
        for (request, data) in [
            (one, options.clone()),
            (me, actor.clone()),
            (search, targets.clone()),
            (one, json!({"transitions":[row,row]})),
            (
                two,
                json!({"transitions":[{"id":"32","fields":{"resolution":{"required":true}},"to":{"name":"Done","id":"7"}}]}),
            ),
            (me, actor.clone()),
            (search, targets),
            (one, options.clone()),
            (two, options.clone()),
            (me, actor.clone()),
            (one, options.clone()),
            (two, options.clone()),
            ("POST /rest/api/2/issue/11/transitions ", Value::Null),
            (me, actor),
            (
                "GET /rest/api/2/issue/11?",
                json!({"id":"11","fields":{"status":{"id":"7"}}}),
            ),
            (two, options),
            ("POST /rest/api/2/issue/12/transitions ", json!({})),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request.starts_with("POST") {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"transition":{"id":"31"}})
                );
            }
            if data.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", "dc")
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "transition"])
                .args(args),
            code,
        )
    };
    assert_eq!(
        run(&["11", "--to", "Done", "--dry-run"], 0)["body"]["transition"]["id"],
        "31"
    );
    let args = ["--jql", "project = QA", "--all", "--to", "Done"];
    let errors = run(&args, 6);
    let message = errors["error"]["message"].as_str().unwrap();
    assert!(message.contains("QA-1: ambiguous") && message.contains("QA-2: transition requires"));
    let plan = run(&args, 0);
    let apply = ["--apply-plan", plan["planId"].as_str().unwrap(), "--yes"];
    run(&apply, 10);
    assert_eq!(run(&apply, 0)["done"], 2);
    server.join().unwrap();
}

#[test]
fn cloud_delete_rejects_missing_children_and_checks_again_before_deleting() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/3/myself ";
        let actor = json!({"accountId":"actor"});
        let search = "GET /rest/api/3/search/jql?";
        let targets =
            json!({"issues":[{"id":"11","key":"A-1"},{"id":"12","key":"A-2"}],"isLast":true});
        let fetch = "POST /rest/api/3/issue/bulkfetch ";
        let parent = json!({"id":"11","fields":{"subtasks":[{"id":"12","key":"A-2"}]}});
        let other = json!({"id":"11","fields":{"subtasks":[{"id":"12","key":"A-2"},{"id":"13","key":"A-3"}]}});
        let child = json!({"id":"12","fields":{"subtasks":[]}});
        let good = json!({"issues":[parent,child]});
        for (request, data) in [
            (me, actor.clone()),
            (search, targets.clone()),
            (fetch, json!({"issues":[other,child]})),
            (me, actor.clone()),
            (search, targets.clone()),
            (fetch, json!({"issues":[parent]})),
            (me, actor.clone()),
            (search, targets),
            (fetch, good.clone()),
            (me, actor.clone()),
            (me, actor.clone()),
            (fetch, json!({"issues":[other,child]})),
            (me, actor.clone()),
            (fetch, good),
            (
                "DELETE /rest/api/3/issue/12?deleteSubtasks=false ",
                Value::Null,
            ),
            (
                "DELETE /rest/api/3/issue/11?deleteSubtasks=false ",
                Value::Null,
            ),
            (me, actor),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&socket, request);
            if request == fetch {
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(parsed["fields"], json!(["subtasks"]));
            }
            if data.is_null() {
                write!(
                    socket,
                    "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            } else {
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
            }
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["issue", "delete"])
                .args(args),
            code,
        )
    };
    let args = ["--jql", "project = A", "--all"];
    run(&["--jql", "project = A"], 2);
    assert!(
        run(&args, 6)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("A-3")
    );
    run(&args, 6);
    let plan = run(&args, 0);
    assert_eq!(plan["issueIds"], json!(["12", "11"]));
    assert_eq!(plan["changes"]["deleteSubtasks"], false);
    let id = plan["planId"].as_str().unwrap();
    run(&["--apply-plan", id], 13);
    assert_eq!(
        run(&["--apply-plan", id, "--dry-run"], 0)["status"],
        "ready"
    );
    let apply = ["--apply-plan", id, "--yes"];
    assert!(
        run(&apply, 6)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("A-3")
    );
    assert_eq!(run(&apply, 0)["done"], 2);
    assert_eq!(run(&apply, 0)["status"], "complete");
    server.join().unwrap();
}

#[test]
fn dc_delete_does_not_repeat_an_unconfirmed_request() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let me = "GET /rest/api/2/myself ";
        let actor = json!({"name":"tester"});
        let a = "GET /rest/api/2/issue/11?";
        let b = "GET /rest/api/2/issue/12?";
        let parent = json!({"id":"11","fields":{"subtasks":[{"id":"12","key":"A-2"}]}});
        let child = json!({"id":"12","fields":{"subtasks":[]}});
        for (request, data) in [
            (me, actor.clone()),
            (
                "GET /rest/api/2/search?",
                json!({"issues":[{"id":"11"},{"id":"12"}],"startAt":0,"total":2,"maxResults":100}),
            ),
            (a, parent.clone()),
            (b, child.clone()),
            (me, actor.clone()),
            (b, child),
            (a, parent),
            (
                "DELETE /rest/api/2/issue/12?deleteSubtasks=false ",
                Value::Null,
            ),
            (me, actor.clone()),
            (me, actor),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&socket, request);
            if data.is_null() {
                continue;
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.to_string().len(),data).unwrap();
        }
    });
    let run = |args: &[&str], code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_CONFIG_DIR", dir.path())
                .env("JIRA_TYPE", "dc")
                .args(["issue", "delete"])
                .args(args),
            code,
        )
    };
    let plan = run(&["--jql", "project = A", "--limit", "2"], 0);
    let id = plan["planId"].as_str().unwrap();
    let apply = ["--apply-plan", id, "--yes"];
    run(&apply, 10);
    run(&apply, 6);
    let stopped = run(&["--apply-plan", id, "--dry-run"], 0);
    assert_eq!(stopped["status"], "unconfirmed");
    assert_eq!(stopped["unconfirmedIssueId"], "12");
    server.join().unwrap();
}

#[test]
fn deletion_plans_never_allow_cascading_flags() {
    for args in [
        vec!["--jql", "project = A", "--all"],
        vec!["--apply-plan", "example"],
    ] {
        let result = cli()
            .args(["issue", "delete", "--delete-subtasks"])
            .args(args)
            .arg("--dry-run")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("--delete-subtasks"));
    }
}

#[test]
fn local_queries_and_filter_ids_are_offline_and_replace_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(
        root.join("config.toml"),
        "[issue.queries]\nmine='project = A'\nshared='project = B'",
    )
    .unwrap();
    std::fs::write(root.join(".jira.toml"), "project='OPS'\n[issue]\njql='project = OTHER'\n[issue.queries]\nmine='project = C OR project = D'").unwrap();
    let run = |args: &[&str]| {
        cli()
            .current_dir(root)
            .env("JIRA_CONFIG_DIR", root)
            .args(["issue", "list", "--print-jql", "--offline"])
            .args(args)
            .output()
            .unwrap()
    };
    for (args, expected) in [
        (
            vec!["--query", "mine", "--unresolved"],
            "(project = C OR project = D) AND resolution IS EMPTY",
        ),
        (vec!["--query", "shared"], "project = B"),
        (vec!["--filter", "123"], "filter = 123"),
        (vec!["-q", "project = X"], "project = X"),
    ] {
        let r = run(&args);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(String::from_utf8(r.stdout).unwrap().trim(), expected);
    }
    for args in [
        vec!["--query", "missing"],
        vec!["--query", "mine", "--no-config"],
        vec!["--query", "mine", "--filter", "123"],
        vec!["--filter", "123", "-q", "x"],
        vec!["--query", "mine", "-q", "x"],
        vec!["--filter", "mine"],
        vec!["--filter", "0"],
    ] {
        let r = run(&args);
        assert!(!r.status.success() && r.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn named_filters_resolve_exact_matches_across_pages_before_selecting_an_id() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (request, payload) in [
            (
                "GET /rest/api/3/filter/search?filterName=Mine&startAt=0",
                json!({"values":[{"name":"Mine","id":"22"}],"startAt":0,"maxResults":1,"total":2,"isLast":false}),
            ),
            (
                "GET /rest/api/3/filter/search?filterName=Mine&startAt=1",
                json!({"values":[{"name":"Mine","id":"11"}],"startAt":1,"maxResults":1,"total":2,"isLast":true}),
            ),
            (
                "GET /rest/api/3/filter/search?filterName=Mine",
                json!({"values":[{"name":"Mine too","id":"22"},{"name":"Mine","id":"11"}],"startAt":0,"maxResults":2,"total":2,"isLast":true}),
            ),
            (
                "GET /rest/api/2/filter/favourite ",
                json!([{"name":"Mine","id":"13"}]),
            ),
            ("GET /rest/api/2/filter/favourite ", json!([])),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&socket, request);
            let payload = payload.to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
        }
    });
    let run = |deployment, code| {
        exec(
            cli()
                .env("JIRA_HOST", &host)
                .env("JIRA_TYPE", deployment)
                .args([
                    "--no-config",
                    "issue",
                    "list",
                    "--filter",
                    "Mine",
                    "--open",
                    "--dry-run",
                ]),
            code,
        )
    };
    let error = run("cloud", 2).to_string();
    assert!(error.contains("11") && error.contains("22"), "{error}");
    for (deployment, id) in [("cloud", 11), ("dc", 13)] {
        assert_eq!(
            run(deployment, 0)["url"],
            format!("{host}/issues/?jql=filter+%3D+{id}")
        );
    }
    assert!(run("dc", 2).to_string().contains("favourite"));
    server.join().unwrap();
}

#[test]
fn query_commands_write_only_user_settings_and_read_effective_queries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let user = root.join("config.toml");
    let project = root.join(".jira.toml");
    let run = |args: &[&str], code| {
        exec(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", root)
                .args(args),
            code,
        )
    };
    let set = ["query", "set", "mine", "project = OPS"];
    run(&["query", "set", "mine", "project = OPS", "--dry-run"], 0);
    assert!(!user.exists());
    run(&set, 0);
    assert_eq!(run(&["query", "view", "mine"], 0), "project = OPS");
    let local = "[issue.queries]\nmine='project = LOCAL'\n[aliases]\nwipe='query remove mine'";
    std::fs::write(&project, local).unwrap();
    assert_eq!(
        run(&["query", "list"], 0),
        json!({"mine":"project = LOCAL"})
    );
    run(&["wipe"], 12);
    run(&["query", "remove", "mine", "--no-config"], 2);
    run(&["query", "remove", "mine", "--dry-run"], 0);
    assert!(
        std::fs::read_to_string(&user)
            .unwrap()
            .contains("project = OPS")
    );
    run(&["query", "remove", "mine"], 0);
    assert_eq!(run(&["query", "view", "mine"], 0), "project = LOCAL");
    assert_eq!(std::fs::read_to_string(project).unwrap(), local);
    assert!(
        !std::fs::read_to_string(user)
            .unwrap()
            .contains("project = OPS")
    );
}

#[test]
fn filter_writes_require_confirmation_and_allow_offline_previews() {
    for (deployment, v) in [("cloud", 3), ("dc", 2)] {
        let run = |args: &[&str], flags: &[&str], code| {
            exec(
                cli()
                    .env("JIRA_TYPE", deployment)
                    .env("JIRA_HOST", "http://127.0.0.1:1")
                    .args(["--no-config", "filter"])
                    .args(args)
                    .args(flags),
                code,
            )
        };
        for (args, method, path) in [
            (
                vec!["create", "--name", "Mine", "-q", "project = OPS"],
                "POST",
                "",
            ),
            (vec!["edit", "12", "--name", "Mine"], "PUT", "/12"),
            (vec!["delete", "12"], "DELETE", "/12"),
        ] {
            let preview = run(&args, &["--offline", "--dry-run"], 0);
            assert_eq!(preview["method"], method);
            assert_eq!(preview["path"], format!("/rest/api/{v}/filter{path}"));
            run(&args, &[], 13);
            run(&args, &["--yes", "--read-only"], 4);
            run(&args, &["--offline", "--yes"], 2);
        }
        run(&["edit", "12"], &["--dry-run"], 2);
        run(&["edit", "12", "--description", "new"], &[], 13);
        if deployment == "cloud" {
            run(
                &["edit", "12", "--description", "new"],
                &["--offline", "--dry-run"],
                2,
            );
        }
    }
}

#[test]
fn filter_commands_use_the_sdk_and_preserve_unedited_fields() {
    for (deployment, v) in [("cloud", 3), ("dc", 2)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let base = format!("/rest/api/{v}/filter");
            let item = json!({"id":"12","name":"Mine","jql":"project = OPS","description":"old"});
            let mut requests = vec![];
            if v == 3 {
                for (offset, id) in [(0, "12"), (1, "13")] {
                    requests.push((format!("GET {base}/search?startAt={offset}&maxResults=1"),None,json!({"values":[{"name":"Mine","id":id}],"startAt":offset,"total":2,"maxResults":1,"isLast":offset==1})));
                }
            } else {
                requests.push((
                    format!("GET {base}/favourite "),
                    None,
                    json!([item,{"id":"13","name":"Other"}]),
                ));
            }
            requests.push((
                format!("POST {base} "),
                Some(json!({"name":"Mine","jql":"project = OPS"})),
                item.clone(),
            ));
            requests.push((format!("GET {base}/12 "), None, item.clone()));
            let mut edit = json!({"description":"new"});
            if v == 3 {
                requests.push((format!("GET {base}/12 "), None, item.clone()));
                edit["name"] = json!("Mine");
            }
            requests.push((format!("PUT {base}/12 "), Some(edit), item));
            requests.push((format!("DELETE {base}/12 "), None, Value::Null));
            for (request, body, response) in requests {
                let (mut socket, _) = listener.accept().unwrap();
                let bytes = read_request(&socket, &request);
                if let Some(body) = body {
                    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), body);
                } else {
                    assert!(bytes.is_empty());
                }
                if response.is_null() {
                    write!(
                        socket,
                        "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                } else {
                    let data = response.to_string();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.len(),data).unwrap();
                }
            }
        });
        let run = |args: &[&str]| {
            exec(
                cli()
                    .env("JIRA_HOST", &host)
                    .env("JIRA_TYPE", deployment)
                    .args(["--no-config", "filter"])
                    .args(args),
                0,
            )
        };
        assert_eq!(run(&["list", "--page-size", "1", "--all"])[1]["id"], "13");
        run(&[
            "create",
            "--name",
            "Mine",
            "--jql",
            "project = OPS",
            "--yes",
        ]);
        assert_eq!(run(&["view", "12"])["name"], "Mine");
        run(&["edit", "12", "--description", "new", "--yes"]);
        run(&["delete", "12", "--yes"]);
        server.join().unwrap();
    }
}

fn doctor_report(c: &mut Command, code: i32) -> Value {
    let output = c.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if code == 0 {
        assert!(output.stderr.is_empty());
    } else {
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["exitCode"], code);
        assert!(!error.to_string().contains("PRIVATE"));
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], code == 0);
    assert!(!report.to_string().contains("PRIVATE"));
    report
}

#[test]
fn doctor_validates_local_files_offline_and_promotes_warnings_only_in_strict_mode() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let user = root.join("config.toml");
    let project = root.join(".jira.toml");
    let run = |args: &[&str], code| {
        doctor_report(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", root)
                .env("JIRA_CACHE_DIR", root)
                .args(["doctor", "--offline"])
                .args(args),
            code,
        )
    };
    std::fs::write(&user,"active_profile='work'\n[profiles.work]\nhost='https://example.invalid'\ntype='dc'\nuse_keyring=true\n[profiles.other]\nhost='PRIVATE'\ntype='cloud'").unwrap();
    for (flags, code) in [(vec![], 0), (vec!["--strict"], 12)] {
        let r = run(&flags, code);
        assert_eq!(r["deployment"], "dc");
        assert_eq!(r["checks"][3]["status"], "warning");
        assert!(
            r["checks"]
                .as_array()
                .unwrap()
                .iter()
                .skip(4)
                .all(|c| c["status"] == "skipped")
        );
    }
    std::fs::write(&project, "host='PRIVATE'").unwrap();
    assert_eq!(run(&[], 12)["checks"][1]["status"], "error");
    std::fs::write(&user, "PRIVATE = [").unwrap();
    let r = run(&[], 12);
    assert_eq!(r["checks"][0]["status"], "error");
    assert_eq!(r["checks"][5]["status"], "skipped");
}

#[test]
fn doctor_runs_independent_checks_and_redacts_shared_reports() {
    for (deployment, v) in [("cloud", 3), ("dc", 2)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let info = json!({"version":"1.0"});
            let user = json!({"accountId":"1","name":"me","displayName":"Example"});
            for (endpoint, status, data) in [
                (
                    "serverInfo",
                    "503 Unavailable",
                    json!({"message":"PRIVATE"}),
                ),
                ("myself", "401 Unauthorized", json!({"message":"PRIVATE"})),
                ("serverInfo", "200 OK", info.clone()),
                ("myself", "200 OK", user.clone()),
                ("serverInfo", "200 OK", info),
                ("myself", "200 OK", user),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                read_request(&socket, &format!("GET /rest/api/{v}/{endpoint} "));
                let body = data.to_string();
                write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let cache = tempfile::tempdir().unwrap();
        let run = |args: &[&str], code| {
            doctor_report(
                cli()
                    .env("JIRA_HOST", &host)
                    .env("JIRA_TYPE", deployment)
                    .env("JIRA_CACHE_DIR", cache.path())
                    .args(["--no-config", "doctor"])
                    .args(args),
                code,
            )
        };
        let failed = run(&[], 15);
        assert_eq!(failed["checks"][4]["code"], "SERVER");
        assert_eq!(failed["checks"][5]["code"], "AUTHENTICATION");
        let shared = run(&["--report", "--strict"], 0);
        assert!(shared.get("version").is_none() && shared.get("user").is_none());
        assert_eq!(run(&["--check", "server"], 0)["version"], "1.0");
        assert_eq!(run(&["--check", "authentication"], 0)["user"], "Example");
        server.join().unwrap();
    }
}

#[test]
fn doctor_rebuilds_only_a_confirmed_corrupt_field_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache.db");
    let run = |args: &[&str], code| {
        doctor_report(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", root)
                .env("JIRA_CACHE_DIR", root)
                .args(["doctor", "--fix"])
                .args(args),
            code,
        )
    };
    assert_eq!(run(&["--yes"], 0)["checks"][0]["status"], "skipped");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    for file in ["cache.db", "state.db", "config.toml"] {
        std::fs::write(root.join(file), b"PRIVATE damaged").unwrap();
    }
    for flags in [vec![], vec!["--dry-run", "--yes"]] {
        assert_eq!(
            run(&flags, 0)["checks"][0]["plan"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 3);
    }
    let report = run(&["--yes"], 0);
    let backup = report["checks"][0]["backup"].as_str().unwrap();
    assert_eq!(std::fs::read(backup).unwrap(), b"PRIVATE damaged");
    for file in ["config.toml", "state.db"] {
        assert_eq!(std::fs::read(root.join(file)).unwrap(), b"PRIVATE damaged");
    }
    let fresh = std::fs::read(&cache).unwrap();
    assert!(fresh.starts_with(b"SQLite format 3"));
    let healthy = run(&["--yes"], 0);
    assert_eq!(healthy["checks"][0]["status"], "ok");
    assert!(healthy["checks"][0].get("rebuilt").is_none());
    assert_eq!(std::fs::read(&cache).unwrap(), fresh);
    assert_eq!(
        exec(
            cli().current_dir(root).env("JIRA_CACHE_DIR", root).args([
                "--no-config",
                "cache",
                "status"
            ]),
            0
        )["fieldCatalogs"],
        0
    );
}

#[test]
fn doctor_does_not_replace_busy_caches_or_follow_project_repair_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache.db");
    std::fs::write(&cache, b"PRIVATE damaged").unwrap();
    let run = || {
        doctor_report(
            cli()
                .current_dir(root)
                .env("JIRA_CACHE_DIR", root)
                .args(["doctor", "--fix", "--yes"]),
            12,
        )
    };
    let journal = root.join("cache.db-wal");
    std::fs::write(&journal, b"PRIVATE").unwrap();
    run();
    std::fs::remove_file(journal).unwrap();
    let lock = std::fs::File::create(root.join("cache.db.lock")).unwrap();
    lock.try_lock().unwrap();
    run();
    drop(lock);
    std::fs::write(root.join(".jira.toml"), "[aliases]\nrepair='doctor --fix'").unwrap();
    exec(
        cli()
            .current_dir(root)
            .env("JIRA_CACHE_DIR", root)
            .args(["--yes", "repair"]),
        12,
    );
    assert_eq!(std::fs::read(cache).unwrap(), b"PRIVATE damaged");
}

#[test]
fn issue_schemas_are_static_without_live_and_do_not_need_a_profile() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "bad = [").unwrap();
    for action in ["create", "edit"] {
        let schema = exec(
            cli()
                .env("JIRA_CONFIG_DIR", dir.path())
                .args(["schema", "issue", action, "--offline"]),
            0,
        );
        assert_eq!(schema["command"], format!("issue {action}"));
        assert!(schema.get("jiraFields").is_none());
        let fields = schema["fields"].as_array().unwrap();
        assert!(
            fields
                .iter()
                .any(|f| f["flag"] == "--field" && f["repeatable"] == true)
        );
        assert!(
            fields
                .iter()
                .any(|f| f["flag"] == "--summary" && f["takesValue"] == true)
        );
        assert!(
            fields
                .iter()
                .any(|f| f["flag"] == "--editor" && f["takesValue"] == false)
        );
        assert_eq!(fields.iter().any(|f| f["name"] == "key"), action == "edit");
    }
    let conflict = cli()
        .args(["schema", "issue", "edit", "OPS-1", "--live", "--offline"])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
    assert!(conflict.stdout.is_empty());
    exec(
        cli().args(["schema", "cloud", "issues", "get", "--live"]),
        2,
    );
}

#[test]
fn live_issue_schemas_page_creation_fields_and_use_issue_specific_edit_metadata() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".jira.toml"),
        "project='OPS'\n[issue]\ndefault_type='Bug'",
    )
    .unwrap();
    for (deployment, v) in [("cloud", 3), ("dc", 2)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let path = format!("/rest/api/{v}/issue");
            let types = format!("{path}/createmeta/OPS/issuetypes");
            let type_rows = if v == 3 { "issueTypes" } else { "values" };
            let field_rows = if v == 3 { "fields" } else { "values" };
            let field = json!({"fieldId":"customfield_10","required":true,"operations":["set"],"allowedValues":[{"id":"7","value":"East"}],"schema":{"type":"option"}});
            for (endpoint, body) in [
                (
                    types.clone(),
                    json!({(type_rows):[{"name":"Story","id":"1"}],"startAt":0,"total":2}),
                ),
                (
                    format!("{types}?startAt=1"),
                    json!({(type_rows):[{"name":"Bug","id":"42"}],"startAt":1,"total":2}),
                ),
                (
                    format!("{types}/42"),
                    json!({(field_rows):[{"key":"summary","required":true}],"startAt":0,"total":2}),
                ),
                (
                    format!("{types}/42?startAt=1"),
                    json!({(field_rows):[field],"startAt":1,"total":2}),
                ),
                (
                    format!("{path}/OPS-42/editmeta"),
                    json!({"fields":{"labels":{"required":false,"operations":["add","remove"]}}}),
                ),
                (
                    format!("{path}/createmeta/NEW/issuetypes/17"),
                    json!({"results":[],"total":0}),
                ),
                (
                    types,
                    json!({(type_rows):[{"id":"4","name":"Bug"},{"id":"5","name":"bug"}],"total":2}),
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                assert!(read_request(&socket, &format!("GET {endpoint} ")).is_empty());
                let data = body.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",data.len(),data).unwrap();
            }
        });
        let run = |args: &[&str], code| {
            exec(
                cli()
                    .current_dir(dir.path())
                    .env("JIRA_HOST", &host)
                    .env("JIRA_TYPE", deployment)
                    .args(["--read-only", "schema", "issue"])
                    .args(args)
                    .arg("--live"),
                code,
            )
        };
        let schema = run(&["create"], 0);
        assert_eq!(schema["issueTypeId"], "42");
        assert_eq!(schema["project"], "OPS");
        assert_eq!(schema["jiraFields"]["summary"]["required"], true);
        assert_eq!(
            schema["jiraFields"]["customfield_10"]["allowedValues"][0]["id"],
            "7"
        );
        let edit = run(&["edit", "OPS-42"], 0);
        assert_eq!(
            edit["jiraFields"]["labels"]["operations"],
            json!(["add", "remove"])
        );
        let by_id = run(&["create", "--type", "17", "--project", "NEW"], 0);
        assert_eq!(by_id["jiraFields"], json!({}));
        assert!(
            run(&["create", "--type", "Bug"], 2)
                .to_string()
                .contains("Ambiguous")
        );
        server.join().unwrap();
    }
}

#[test]
fn init_local_creates_only_explicit_settings_and_preserves_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let project = root.join(".jira.toml");
    let user = root.join("user");
    let run = |args: &[&str], code| {
        exec(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", &user)
                .env("JIRA_API_TOKEN", "PRIVATE")
                .args(args),
            code,
        )
    };
    run(&["init", "--local", "--profile", "missing"], 12);
    run(&["init", "--local", "--project", "OPS", "--dry-run"], 0);
    assert!(!project.exists() && !user.exists());
    run(
        &[
            "init",
            "--host",
            "https://example.invalid",
            "--profile",
            "demo",
            "--email",
            "user@example.invalid",
        ],
        0,
    );
    let global = std::fs::read(user.join("config.toml")).unwrap();
    let local = run(
        &["init", "--local", "--profile", "demo", "--project", "OPS"],
        0,
    );
    assert_eq!(local["saved"], true);
    let text = std::fs::read_to_string(&project).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("profile = \"demo\"") && text.contains("project = \"OPS\""));
    assert_eq!(
        run(
            &[
                "issue",
                "create",
                "--offline",
                "--dry-run",
                "--type",
                "Task",
                "--summary",
                "Example"
            ],
            0
        )["body"]["fields"]["project"]["key"],
        "OPS"
    );
    run(&["init", "--local", "--project", "OTHER"], 12);
    assert_eq!(std::fs::read_to_string(&project).unwrap(), text);
    assert_eq!(std::fs::read(user.join("config.toml")).unwrap(), global);
    let sub = root.join("sub");
    std::fs::create_dir(&sub).unwrap();
    exec(
        cli()
            .current_dir(&sub)
            .env("JIRA_CONFIG_DIR", &user)
            .args(["init", "--local"]),
        0,
    );
    assert_eq!(
        std::fs::read_to_string(sub.join(".jira.toml")).unwrap(),
        "[issue]\n"
    );
}

#[test]
fn init_ci_checks_environment_only_and_never_prints_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("config.toml"), "bad = [").unwrap();
    std::fs::write(root.join(".jira.toml"), "bad = [").unwrap();
    let run = |env: &[(&str, &str)], code| {
        let v = exec(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", root)
                .env("JIRA_CACHE_DIR", root)
                .env("JIRA_HOST", "https://PRIVATE.example.invalid")
                .envs(env.iter().copied())
                .args(["init", "--ci", "--offline"]),
            code,
        );
        assert!(!v.to_string().contains("PRIVATE"));
        v
    };
    let cloud = [
        ("JIRA_EMAIL", "PRIVATE@example.invalid"),
        ("JIRA_API_TOKEN", "PRIVATE"),
    ];
    assert_eq!(
        run(&cloud, 0),
        json!({"deployment":"cloud","authentication":"apiToken","valid":true,"saved":false})
    );
    let dc = ("JIRA_TYPE", "dc");
    let pat = ("JIRA_PAT", "PRIVATE");
    assert_eq!(run(&[dc, pat], 0)["authentication"], "pat");
    assert_eq!(
        run(
            &[
                dc,
                ("JIRA_USERNAME", "PRIVATE"),
                ("JIRA_PASSWORD", "PRIVATE")
            ],
            0
        )["authentication"],
        "basic"
    );
    for invalid in [
        vec![],
        vec![cloud[0]],
        vec![cloud[1]],
        vec![cloud[0], ("JIRA_API_TOKEN", "PRIVATE\n")],
        vec![dc, pat, ("JIRA_USERNAME", "PRIVATE")],
        vec![dc, ("JIRA_PASSWORD", "PRIVATE")],
        vec![dc, pat, ("JIRA_PROFILE", "PRIVATE")],
        vec![dc, pat, ("JIRA_HOST", "https://PRIVATE@example.invalid")],
    ] {
        run(&invalid, 12);
    }
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
    for file in ["config.toml", ".jira.toml"] {
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), "bad = [");
    }
}

#[test]
fn init_modes_reject_conflicting_arguments_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        vec![],
        vec!["--ci", "--local"],
        vec!["--ci", "--profile", "demo"],
        vec!["--local", "--host", "https://example.invalid"],
        vec!["--local", "--email", "user@example.invalid"],
        vec!["--ci", "--type", "dc"],
    ] {
        let r = cli()
            .current_dir(dir.path())
            .env("JIRA_CONFIG_DIR", dir.path())
            .arg("init")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            r.status.code(),
            Some(2),
            "{}",
            String::from_utf8_lossy(&r.stderr)
        );
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn migrate_previews_and_imports_only_profile_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let destination = root.join("destination");
    let target = destination.join("config.toml");
    let yaml = root.join(".jira/.config.yml");
    let toml = root.join("jira/config.toml");
    std::fs::create_dir(root.join(".jira")).unwrap();
    std::fs::create_dir(root.join("jira")).unwrap();
    let a = "installation: Cloud\nserver: https://one.example.invalid\nlogin: me@example.invalid\nproject:\n  key: OPS\n  type: classic\npassword: PRIVATE\nmtls:\n  client_key: PRIVATE\n";
    let b = "active_profile='work'\nhost='fallback.example.invalid'\ntoken='PRIVATE'\n[default]\nemail='demo@example.invalid'\n[profiles.work]\nhost='two.example.invalid/jira'\napi_version=2\nread_only=true\ntoken='PRIVATE'\n";
    std::fs::write(&yaml, a).unwrap();
    std::fs::write(&toml, b).unwrap();
    let run = |args: &[&str], code| {
        let v = exec(
            cli()
                .current_dir(root)
                .env("CI", "1")
                .env("JIRA_CONFIG_DIR", &destination)
                .env("XDG_CONFIG_HOME", root)
                .env("APPDATA", root)
                .arg("migrate")
                .args(args),
            code,
        );
        assert!(!v.to_string().contains("PRIVATE"));
        v
    };
    run(&[], 2);
    assert_eq!(run(&["--from", "ankitpokhrel"], 0)["project"], "OPS");
    assert_eq!(
        run(&["--from", "rvben", "--yes", "--dry-run"], 0)["saved"],
        false
    );
    assert!(!destination.exists());
    std::fs::create_dir(&destination).unwrap();
    std::fs::write(&target,"active_profile='existing'\n[profiles.existing]\nhost='https://existing.example.invalid'\ntype='cloud'").unwrap();
    run(
        &["--from", "ankitpokhrel", "--yes", "--profile", "imported"],
        0,
    );
    let rv = run(&["--from", "rvben", "--yes"], 0);
    assert_eq!(rv["host"], "https://two.example.invalid/jira");
    assert_eq!(rv["deployment"], "dc");
    assert_eq!(rv["readOnly"], true);
    let other = run(
        &[
            "--from",
            "rvben",
            "--from-profile",
            "default",
            "--profile",
            "other",
            "--yes",
        ],
        0,
    );
    assert_eq!(other["host"], "https://fallback.example.invalid");
    assert_eq!(other["hasEmail"], true);
    let saved = std::fs::read_to_string(&target).unwrap();
    assert!(!saved.contains("PRIVATE"));
    let cfg: toml::Value = toml::from_str(&saved).unwrap();
    assert_eq!(cfg["active_profile"].as_str(), Some("existing"));
    assert_eq!(
        cfg["profiles"]["imported"]["email"].as_str(),
        Some("me@example.invalid")
    );
    assert_eq!(
        cfg["profiles"]["imported"]["default_project"].as_str(),
        Some("OPS")
    );
    assert_eq!(cfg["profiles"]["rvben"]["read_only"].as_bool(), Some(true));
    run(&["--from", "rvben", "--yes"], 12);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), saved);
    assert_eq!(std::fs::read_to_string(&yaml).unwrap(), a);
    assert_eq!(std::fs::read_to_string(&toml).unwrap(), b);
}

#[test]
fn migrate_rejects_source_collisions_and_redacts_parse_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("config.toml");
    let run = |from: &str, content: &str, same: bool, code| {
        std::fs::write(&file, content).unwrap();
        let destination = if same {
            root.to_path_buf()
        } else {
            root.join("other")
        };
        let v = exec(
            cli()
                .current_dir(root)
                .env("JIRA_CONFIG_DIR", destination)
                .args(["migrate", "--from", from, "--file", "config.toml", "--yes"]),
            code,
        );
        assert!(!v.to_string().contains("PRIVATE"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
        v
    };
    assert!(
        run("rvben", "host='example.invalid'", true, 12)
            .to_string()
            .contains("same file")
    );
    run("rvben", "token='PRIVATE", false, 12);
    run("ankitpokhrel", "server: [PRIVATE", false, 12);
    run(
        "rvben",
        "host='https://user:PRIVATE@example.invalid'",
        false,
        12,
    );
    let local = run(
        "ankitpokhrel",
        "installation: Local\nserver: https://example.invalid/jira\nlogin: PRIVATE",
        false,
        0,
    );
    assert_eq!(local["deployment"], "dc");
    assert!(
        !std::fs::read_to_string(root.join("other/config.toml"))
            .unwrap()
            .contains("PRIVATE")
    );
}

#[test]
fn migrate_rvben_uses_a_separate_config_directory_after_a_collision() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("jira");
    let destination = root.join("jira-rs-cli");
    std::fs::create_dir(&source).unwrap();
    let original = "[default]\nhost='work.example.invalid'\n";
    std::fs::write(source.join("config.toml"), original).unwrap();
    std::fs::write(source.join("state.db"), b"existing plans").unwrap();

    let command = || {
        let mut c = cli();
        c.current_dir(root)
            .env("XDG_CONFIG_HOME", root)
            .env("APPDATA", root);
        c
    };
    let mut conflicting = command();
    #[cfg(target_os = "linux")]
    conflicting.env_remove("JIRA_CONFIG_DIR");
    #[cfg(not(target_os = "linux"))]
    conflicting.env("JIRA_CONFIG_DIR", &source);
    let args = ["migrate", "--from", "rvben", "--yes"];
    let error = exec(conflicting.args(args), 12);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("JIRA_CONFIG_DIR")
    );

    let run = |args: &[&str]| exec(command().env("JIRA_CONFIG_DIR", &destination).args(args), 0);
    assert_eq!(run(&args)["saved"], true);
    assert_eq!(run(&["auth", "list"])["profiles"], json!(["rvben"]));
    assert_eq!(
        run(&["config", "path"]),
        json!(destination.join("config.toml"))
    );
    assert_eq!(
        std::fs::read_to_string(source.join("config.toml")).unwrap(),
        original
    );
    assert_eq!(
        std::fs::read(source.join("state.db")).unwrap(),
        b"existing plans"
    );
    assert!(!destination.join("state.db").exists());
}

#[test]
fn completion_management_preserves_profiles_and_foreign_scripts() {
    for (shell, file) in [
        ("bash", "jira"),
        ("zsh", "_jira"),
        ("fish", "jira.fish"),
        ("powershell", "jira.ps1"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |action: &str, flags: &[&str], code| {
            exec(
                cli()
                    .current_dir(root)
                    .env("HOME", root)
                    .env("USERPROFILE", root)
                    .env("XDG_DATA_HOME", root.join("data"))
                    .env("XDG_CONFIG_HOME", root.join("config"))
                    .env("ZDOTDIR", root)
                    .args(["completion", action, "--shell", shell])
                    .args(flags),
                code,
            )
        };
        let preview = run("install", &["--dry-run", "--yes"], 0);
        let path = std::path::PathBuf::from(preview["files"][0]["path"].as_str().unwrap());
        assert!(path.starts_with(root) && path.ends_with(file));
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
        let report = run("install", &[], 0);
        assert!(path.is_file());
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("JIRA_COMPLETE")
        );
        if matches!(shell, "powershell" | "zsh") {
            assert_eq!(report["activation"], "pending");
            assert!(!std::path::Path::new(report["profile"].as_str().unwrap()).exists());
        }
        assert_eq!(run("status", &[], 0)["files"][0]["status"], "installed");
        run("uninstall", &[], 0);
        assert!(!path.exists());
        std::fs::write(&path, "user script").unwrap();
        assert_eq!(run("status", &[], 0)["files"][0]["status"], "unmanaged");
        run("install", &["--yes"], 2);
        run("uninstall", &["--yes"], 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "user script");
    }
}

#[cfg(feature = "tui")]
#[test]
fn tui_shares_search_filters_and_rejects_noninteractive_requests() {
    let query = |args: &[&str]| {
        let r = cli()
            .env("JIRA_PROJECT", "DEFAULT")
            .args(args)
            .arg("--print-jql")
            .output()
            .unwrap();
        assert!(
            r.status.success(),
            "{:?}",
            String::from_utf8_lossy(&r.stderr)
        );
        String::from_utf8(r.stdout).unwrap()
    };
    assert_eq!(query(&["tui"]).trim(), "assignee = currentUser()");
    assert_eq!(
        query(&["issue", "list", "--tui"]),
        query(&["issue", "list"])
    );
    assert_eq!(
        query(&["tui", "--project", "OPS", "--unresolved"]),
        query(&["issue", "list", "--project", "OPS", "--unresolved"])
    );
    for args in [vec!["tui"], vec!["issue", "list", "--tui"]] {
        let v = exec(cli().args(args), 2);
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("interactive terminal")
        );
    }
}
