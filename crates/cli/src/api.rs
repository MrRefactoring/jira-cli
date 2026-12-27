use crate::{
    Cli, Result, emit,
    generated::{self, Args, Field, Operation},
    schema,
};
use crate::{
    output::{Output, Pipeline},
    pagination,
};
use clap::{Arg, ArgAction, Args as ClapArgs, Command, FromArgMatches};
use jira::core::{Body, QueryValue, RequestConfig};
use jira_rs_cli_core::guard;
use serde_json::{Value, json};
use std::io::{Read, Write};

fn parser(op: &Operation) -> Command {
    let mut cmd = operation(op).name(format!("jira api {}", op.command));
    for name in ["dry-run", "yes", "read-only", "json", "compact", "offline"] {
        cmd = cmd.arg(Arg::new(name).long(name).action(ArgAction::SetTrue));
    }
    cmd.args_override_self(true)
        .arg(Arg::new("profile").long("profile").short('p'))
}

fn flag(streaming: bool, name: &str) -> &str {
    match (streaming, name) {
        (true, "limit") => "api-limit",
        (true, "offset") => "api-offset",
        (_, name) => name,
    }
}

pub fn schema_flags(mut schema: Value) -> Value {
    let streaming = schema["streaming"] == true;
    if let Some(fields) = schema["fields"].as_array_mut() {
        for field in fields {
            if let Some(name) = field["name"].as_str() {
                let option = format!("--{}", flag(streaming, name));
                field["flag"] = json!(option);
            }
        }
    }
    schema
}

pub fn operation(op: &Operation) -> Command {
    let mut cmd = Command::new(
        op.command
            .split_whitespace()
            .next_back()
            .unwrap()
            .to_owned(),
    )
    .about(format!("{} {} ({})", op.method, op.path, op.stability))
    .arg(Arg::new("raw").long("raw").action(ArgAction::SetTrue));
    if op.streaming {
        cmd = pagination::Options::augment_args(cmd);
    } else if op.sender != "send_bytes" {
        cmd = Output::augment_args(cmd);
    }
    let mut i = 0;
    for field in &op.fields {
        let n = &flag(op.streaming, &field.name).to_owned();
        let mut arg = Arg::new(n).long(n).help(format!(
            "{} · {}{}",
            field.location,
            field.kind,
            if field.optional { "" } else { " · required" }
        ));
        if field.location == "path" {
            if n.ends_with("-id-or-key")
                && op.fields.iter().filter(|x| x.location == "path").count() == 1
            {
                for alias in ["id", "key"] {
                    if !op.fields.iter().any(|f| f.name == alias) {
                        arg = arg.visible_alias(alias);
                    }
                }
            }
            i += 1;
            cmd = cmd.arg(
                Arg::new(format!("pos-{n}"))
                    .index(i)
                    .value_name(n)
                    .conflicts_with(n),
            );
        }
        cmd = cmd.arg(arg);
    }
    if op.fields.iter().any(is_body) {
        cmd = cmd.arg(
            Arg::new("input")
                .long("input")
                .help("JSON file or - for stdin"),
        )
    }
    cmd
}
fn is_body(f: &Field) -> bool {
    matches!(f.location.as_str(), "body" | "extends")
}
fn value(kind: &str, s: &str) -> Result<Value> {
    if let Some(inner) = kind.strip_prefix("Vec<").and_then(|v| v.strip_suffix('>')) {
        if s.starts_with('[') {
            return Ok(serde_json::from_str(s)?);
        }
        return s
            .split(',')
            .map(|x| value(inner, x))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array);
    }
    Ok(match kind {
        "String" | "bytes::Bytes" | "crate::core::Attachment" => json!(s),
        "bool" | "i64" | "f64" => serde_json::from_str(s)?,
        _ if s.starts_with(['{', '[', '"']) || s == "null" => serde_json::from_str(s)?,
        _ => json!(s),
    })
}
pub fn input(path: &str) -> Result<Value> {
    let mut text = String::new();
    if path == "-" {
        std::io::stdin().read_to_string(&mut text)?;
    } else {
        text = std::fs::read_to_string(path)?
    }
    Ok(serde_json::from_str(&text)?)
}
pub fn offline_client() -> Result<jira::Client> {
    Ok(jira::Client::builder()
        .host("https://example.invalid")
        .build()?)
}

pub fn preview(req: &RequestConfig) -> Value {
    let mut query = serde_json::Map::new();
    for (key, val) in &req.query {
        let v = match val {
            QueryValue::Scalar(s) => json!(s),
            QueryValue::List(l) => json!(l),
            QueryValue::Json(v) => v.clone(),
            QueryValue::Skip => continue,
        };
        query.insert(key.clone(), v);
    }
    let body = match &req.body {
        Some(Body::Json(v)) => v.clone(),
        Some(_) => json!("<non-JSON body>"),
        None => Value::Null,
    };
    json!({"method":req.method.as_str(),"path":req.url,"query":query,"body":body})
}
pub async fn send(
    c: &jira::Client,
    req: &RequestConfig,
    dry: bool,
    raw: bool,
    compact: bool,
) -> Result<()> {
    if dry {
        return emit(&preview(req), compact);
    }
    if raw {
        let bytes = c.send_bytes(req).await?;
        std::io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    emit(&c.send_raw(req).await?, compact)
}
pub async fn run(cli: &Cli, args: &[String]) -> Result<()> {
    if args.first().is_some_and(|s| s.starts_with('/')) {
        return crate::manual::run(cli, args).await;
    }
    let path = args
        .iter()
        .take(3)
        .take_while(|v| !v.starts_with('-'))
        .cloned()
        .collect::<Vec<_>>();
    if path.len() < 3 {
        if args.len() != path.len() && args[path.len()..] != ["--help"] {
            return Err("Expected jira api <surface> <resource> <action>".into());
        }
        return emit(&schema(&path, false)?, cli.compact);
    }
    let op = generated::find(&path.join(" "))?;
    let m = match parser(&op)
        .no_binary_name(true)
        .try_get_matches_from(&args[3..])
    {
        Ok(m) => m,
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelp => {
            e.print()?;
            return Ok(());
        }
        Err(e) => return Err(e.to_string().into()),
    };
    let dry = cli.dry_run || m.get_flag("dry-run");
    if !dry && (cli.offline || m.get_flag("offline")) {
        return Err("Offline API calls require --dry-run".into());
    }
    let profile = if dry {
        None
    } else {
        Some(crate::resolve_profile(
            cli,
            m.get_one::<String>("profile").map(String::as_str),
        )?)
    };
    guard(
        cli.read_only || m.get_flag("read-only") || profile.as_ref().is_some_and(|p| p.read_only),
        &op.method,
        cli.yes || m.get_flag("yes"),
        dry,
    )?;
    let mut values = Args::default();
    for f in &op.fields {
        let mut arg = m.get_one::<String>(flag(op.streaming, &f.name));
        if f.location == "path" {
            arg = arg.or_else(|| m.get_one::<String>(&format!("pos-{}", f.name)))
        }
        if is_body(f)
            && let Some(file) = m.get_one::<String>("input")
        {
            if arg.is_some() {
                return Err("Use either --input or the body argument".into());
            }
            values.0.insert(f.name.clone(), input(file)?);
        } else if let Some(v) = arg {
            if f.location == "path" && matches!(v.as_str(), "" | "." | "..") {
                return Err("Invalid path parameter".into());
            }
            values.0.insert(f.name.clone(), value(&f.kind, v)?);
        } else if !f.optional {
            return Err(format!("Missing --{}", f.name).into());
        }
    }
    let c = if let Some(p) = &profile {
        p.client(&op.surface)?
    } else {
        offline_client()?
    };
    let mut req = generated::request(&c, &op.command, values)?;
    if let Some(plan) = &op.pagination {
        let mut options = pagination::Options::from_arg_matches(&m)?;
        options.output.api_defaults(m.get_flag("json"));
        pagination::prepare(&mut req, plan, &options)?;
        if options.window.enabled() || options.pages {
            if m.get_flag("raw") {
                return Err("Use --pages to preserve page envelopes".into());
            }
            if let Some(profile) = &profile {
                return options
                    .run(cli, &c, req, &op, profile, m.get_flag("compact"))
                    .await;
            }
        }
    }
    if let Some(profile) = &profile
        && op.sender != "send_bytes"
    {
        let mut output = Output::from_arg_matches(&m)?;
        if !m.get_flag("raw") {
            output.api_defaults(m.get_flag("json"));
            let pipeline =
                Pipeline::new(cli, &output, &[], op.streaming && m.get_flag("no_headers"))?;
            return pipeline.single(
                c.send_raw(&req).await?,
                cli.compact || m.get_flag("compact"),
                profile,
            );
        }
        if output.filtered() {
            return Err("Use --jq without --raw".into());
        }
    }
    send(
        &c,
        &req,
        dry,
        m.get_flag("raw") || op.sender == "send_bytes",
        cli.compact || m.get_flag("compact"),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_operation_has_a_valid_command_and_distinct_route() {
        let mut keys = std::collections::BTreeSet::new();
        let mut routes = std::collections::BTreeSet::new();
        let mut surfaces = std::collections::BTreeSet::new();
        for (command, line) in generated::catalog() {
            let op: Operation = serde_json::from_str(line).unwrap();
            assert_eq!(command, op.command);
            assert!(keys.insert(command));
            let parser = parser(&op);
            let mut names = std::collections::BTreeSet::new();
            for arg in parser.get_arguments() {
                if let Some(flags) = arg.get_long_and_visible_aliases() {
                    for flag in flags {
                        assert!(names.insert(flag), "{command} duplicates --{flag}");
                    }
                }
            }
            parser.debug_assert();
            surfaces.insert(op.surface.clone());
            assert!(routes.insert((op.surface, op.method, op.path, op.operation)));
        }
        assert_eq!(surfaces.len(), 11);
        assert_eq!(keys.len(), 1533);
    }
}
