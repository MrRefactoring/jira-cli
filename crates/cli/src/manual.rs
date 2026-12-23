use crate::{Cli, Failure, Result, api, emit, filter::Filter};
use clap::Parser;
use jira::reqwest::{
    Method,
    header::{HeaderName, HeaderValue},
};
use jira_rs_cli_core::{guard, relative_url};
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "jira api", no_binary_name = true)]
struct Manual {
    path: String,
    #[arg(long,short='X',default_value="GET",value_parser=["GET","POST","PUT","PATCH","DELETE"])]
    method: String,
    #[arg(long, short = 'f')]
    field: Vec<String>,
    #[arg(long, short = 'F')]
    typed_field: Vec<String>,
    #[arg(long, short = 'q')]
    query: Vec<String>,
    #[arg(long, short = 'H')]
    header: Vec<String>,
    #[arg(long)]
    input: Option<String>,
    #[arg(long, short = 'p')]
    profile: Option<String>,
    #[arg(long, short = 'y')]
    yes: bool,
    #[arg(long)]
    read_only: bool,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    json: bool,
    #[arg(long)]
    compact: bool,
    #[arg(long)]
    include: bool,
    #[arg(long,conflicts_with_all=["include","output_file","jq"])]
    silent: bool,
    #[arg(long, conflicts_with = "jq")]
    raw: bool,
    #[arg(long)]
    jq: Option<String>,
    #[arg(long, short = 'r', requires = "jq")]
    raw_output: bool,
    #[arg(long, conflicts_with = "jq")]
    output_file: Option<PathBuf>,
    #[arg(long, requires = "output_file")]
    overwrite: bool,
    #[arg(long)]
    fail_with_body: bool,
}

fn assign(obj: &mut Value, key: &str, value: Value) -> Result<()> {
    let append = key.ends_with("[]");
    let mut parts = vec![String::new()];
    let mut chars = key.trim_end_matches("[]").chars();
    while let Some(c) = chars.next() {
        match c {
            '.' => parts.push(String::new()),
            '\\' => parts
                .last_mut()
                .unwrap()
                .push(chars.next().ok_or("Incomplete escape")?),
            _ => parts.last_mut().unwrap().push(c),
        }
    }
    if parts.iter().any(String::is_empty) {
        return Err("Expected non-empty field names".into());
    }
    let leaf = parts.pop().unwrap();
    let mut node = obj;
    for name in parts {
        node = node
            .as_object_mut()
            .ok_or("Conflicting field types")?
            .entry(name)
            .or_insert(json!({}));
    }
    let map = node
        .as_object_mut()
        .ok_or("Expected an object for field assignment")?;
    if append {
        map.entry(leaf)
            .or_insert(json!([]))
            .as_array_mut()
            .ok_or("Expected an array")?
            .push(value);
    } else {
        map.insert(leaf, value);
    }
    Ok(())
}

fn pair(input: &str) -> Result<(&str, &str)> {
    input
        .split_once('=')
        .filter(|(k, _)| !k.is_empty())
        .ok_or_else(|| "Use key=value".into())
}

fn network(_: jira::reqwest::Error) -> Failure {
    Failure(9, "NETWORK", "Jira request failed".into())
}

pub async fn run(cli: &Cli, args: &[String]) -> Result<()> {
    let m = Manual::try_parse_from(args)?;
    let method = Method::from_bytes(m.method.as_bytes())?;
    let dry = cli.dry_run || m.dry_run;
    if !dry && (cli.offline || m.offline) {
        return Err("Offline API calls require --dry-run".into());
    }
    relative_url("https://example.invalid", &m.path)?;
    let p = if dry {
        None
    } else {
        Some(crate::resolve_profile(cli, m.profile.as_deref())?)
    };
    guard(
        cli.read_only || m.read_only || p.as_ref().is_some_and(|p| p.read_only),
        &m.method,
        cli.yes || m.yes,
        dry,
    )?;
    if method == Method::GET && m.input.is_some() {
        return Err("Specify a write method with --input".into());
    }
    let mut headers = Vec::new();
    for header in &m.header {
        let (key, value) = header.split_once(':').ok_or("Use Header: value")?;
        let key = HeaderName::from_bytes(key.trim().as_bytes())?;
        if matches!(
            key.as_str(),
            "host"
                | "authorization"
                | "proxy-authorization"
                | "cookie"
                | "content-length"
                | "transfer-encoding"
                | "x-http-method-override"
                | "x-method-override"
                | "x-http-method"
        ) {
            return Err("Reserved request header".into());
        }
        headers.push((key, HeaderValue::from_str(value.trim())?));
    }
    let filter = m.jq.as_deref().map(Filter::compile).transpose()?;
    let mut body = m.input.as_deref().map(api::input).transpose()?;
    let mut query = m
        .query
        .iter()
        .map(|arg| pair(arg))
        .collect::<Result<Vec<_>>>()?;
    for (fields, typed) in [(&m.field, false), (&m.typed_field, true)] {
        for field in fields {
            let (key, v) = pair(field)?;
            if method == Method::GET {
                query.push((key, v));
                continue;
            }
            let value = if typed {
                serde_json::from_str(v).unwrap_or_else(|_| json!(v))
            } else {
                json!(v)
            };
            assign(body.get_or_insert(json!({})), key, value)?;
        }
    }
    let compact = cli.compact || m.compact;
    let Some(profile) = p else {
        return emit(
            &json!({"method":m.method,"path":m.path,"query":query,"body":body}),
            compact,
        );
    };
    let mut request = profile.http_request(method, &m.path, &query)?;
    for (key, value) in headers {
        request = request.header(key, value);
    }
    if let Some(data) = body {
        request = request
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&data)?);
    }
    let mut response = request.send().await.map_err(network)?;
    let status = response.status();
    let error = (!status.is_success()).then(|| Failure::http(status.as_u16()));
    if !m.silent && (error.is_none() || m.fail_with_body) {
        if m.include {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{:?} {}", response.version(), status)?;
            for (k, v) in response.headers() {
                if !matches!(
                    k.as_str(),
                    "set-cookie" | "authorization" | "proxy-authorization"
                ) {
                    writeln!(out, "{}: {}", k, v.to_str().unwrap_or("<binary>"))?;
                }
            }
            writeln!(out)?;
        }
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let json = mime == "application/json" || mime.ends_with("+json");
        if let Some(file) = m.output_file {
            crate::download::save(response, &file, m.overwrite).await?;
        } else if json && !m.raw && error.is_none() {
            let bytes = response.bytes().await.map_err(network)?;
            if !bytes.is_empty() {
                let value = serde_json::from_slice(&bytes)?;
                if let Some(filter) = filter {
                    filter.apply(value, |item| {
                        if m.raw_output
                            && let Some(s) = item.as_str()
                        {
                            writeln!(std::io::stdout(), "{s}")?;
                            Ok(())
                        } else {
                            emit(&item, compact)
                        }
                    })?;
                } else {
                    emit(&value, compact)?;
                }
            }
        } else if status.as_u16() != 204 {
            if !json && !mime.starts_with("text/") && std::io::stdout().is_terminal() {
                return Err("Redirect binary output or use --output-file".into());
            }
            while let Some(chunk) = response.chunk().await.map_err(network)? {
                std::io::stdout().write_all(&chunk)?;
            }
        }
    }
    match error {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}
