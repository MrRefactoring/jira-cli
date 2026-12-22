use jira_rs_cli_api::{Args, Operation, catalog, request};
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn get_requests_follow_catalog_routes() {
    let client = jira::Client::builder()
        .host("https://example.invalid")
        .build()
        .unwrap();
    let mut surfaces = BTreeSet::new();
    for (command, line) in catalog() {
        let op: Operation = serde_json::from_str(line).unwrap();
        if op.method != "GET" {
            continue;
        }
        surfaces.insert(op.surface);
        let mut path = op.path;
        let mut args = Args::default();
        for (index, f) in op.fields.into_iter().filter(|f| !f.optional).enumerate() {
            let id = 100 + index;
            let value = match f.kind.as_str() {
                "i64" => json!(id),
                "bool" => json!(true),
                "Vec<i64>" => json!([123]),
                kind if kind.starts_with("Vec<") => json!(["123"]),
                _ => json!(id.to_string()),
            };
            if f.location == "path" {
                path = path.replace(&format!("{{{}}}", f.wire), &id.to_string());
            }
            args.0.insert(f.name, value);
        }
        let req = request(&client, command, args).unwrap_or_else(|err| panic!("{command}: {err}"));
        assert_eq!(req.method.as_str(), op.method, "{command}");
        assert_eq!(req.url, path, "{command}");
    }
    assert_eq!(surfaces.len(), 11);
}
