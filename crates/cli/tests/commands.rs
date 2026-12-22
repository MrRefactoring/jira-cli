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
