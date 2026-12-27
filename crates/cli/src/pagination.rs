use crate::{
    Cli, Result,
    generated::Pagination,
    output::{Output, Pipeline},
};
use clap::Args;
use jira::core::{Body, QueryValue, RequestConfig};
use serde_json::{Value, json};
use std::{collections::HashSet, num::NonZeroU32};

#[derive(Args, Default)]
#[group(skip)]
pub struct Window {
    #[arg(long,conflicts_with_all=["paginate","all"])]
    limit: Option<usize>,
    #[arg(long, conflicts_with = "paginate")]
    offset: Option<usize>,
    #[arg(long, conflicts_with = "all")]
    paginate: Option<String>,
    #[arg(long)]
    pub page_size: Option<NonZeroU32>,
    #[arg(long)]
    all: bool,
}

impl Window {
    pub fn bounds(&self, default: usize) -> Result<(usize, usize)> {
        let (offset, limit) = if let Some(spec) = &self.paginate {
            let (o, l) = spec.split_once(':').unwrap_or(("0", spec));
            (o.parse()?, l.parse()?)
        } else {
            (
                self.offset.unwrap_or_default(),
                if self.all {
                    usize::MAX
                } else {
                    self.limit.unwrap_or(default)
                },
            )
        };
        if limit == 0 {
            return Err("Limit must be positive".into());
        }
        Ok((offset, limit))
    }

    pub fn enabled(&self) -> bool {
        self.all || self.limit.is_some() || self.offset.is_some() || self.paginate.is_some()
    }
}

#[derive(Args)]
#[group(skip)]
pub struct Options {
    #[command(flatten)]
    pub window: Window,
    #[arg(long)]
    pub pages: bool,
    #[command(flatten)]
    pub output: Output,
    #[arg(long)]
    pub no_headers: bool,
}

fn set(req: &mut RequestConfig, key: &str, body: bool, v: Value) -> Result<()> {
    if body {
        let Body::Json(obj) = req.body.get_or_insert_with(|| Body::Json(json!({}))) else {
            return Err("Expected JSON pagination body".into());
        };
        obj.as_object_mut()
            .ok_or("Expected a JSON object")?
            .insert(key.to_owned(), v);
    } else {
        req.query.retain(|(name, _)| name != key);
        let value = if let Value::String(s) = v {
            s
        } else {
            v.to_string()
        };
        req.query.push((key.to_owned(), QueryValue::Scalar(value)));
    }
    Ok(())
}

fn get(req: &RequestConfig, key: &str, body: bool) -> Option<String> {
    if body {
        let Body::Json(obj) = req.body.as_ref()? else {
            return None;
        };
        let v = obj.get(key).filter(|v| !v.is_null())?;
        return Some(
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string()),
        );
    }
    req.query.iter().find_map(|(k, v)| match v {
        QueryValue::Scalar(s) if k == key => Some(s.clone()),
        _ => None,
    })
}

pub fn prepare(req: &mut RequestConfig, plan: &Pagination, options: &Options) -> Result<()> {
    if let Some(size) = options.window.page_size {
        let key = plan
            .size
            .as_deref()
            .ok_or("This API has no page size parameter")?;
        if get(req, key, plan.size_in_body).is_some() {
            return Err("Specify only one page size".into());
        }
        set(req, key, plan.size_in_body, json!(size))?;
    }
    if options.pages && (options.window.offset.is_some() || options.window.paginate.is_some()) {
        return Err("Use a native starting position with --pages".into());
    }
    options.window.bounds(usize::MAX)?;
    Ok(())
}

fn number(page: &Value, path: &Option<String>) -> Option<usize> {
    let v = page.pointer(path.as_deref()?)?;
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| v.as_str()?.parse().ok())
}

fn cursor(page: &Value, plan: &Pagination) -> Result<Option<Value>> {
    let Some(value) = plan
        .next
        .as_ref()
        .and_then(|path| page.pointer(path))
        .filter(|v| !v.is_null() && v.as_str() != Some(""))
    else {
        return Ok(None);
    };
    if !plan.url {
        return Ok(Some(value.clone()));
    }
    let base = jira::reqwest::Url::parse("https://example.invalid/")?;
    let link = base.join(value.as_str().ok_or("Invalid pagination link")?)?;
    Ok(link
        .query_pairs()
        .find(|(k, _)| k == "cursor")
        .map(|(_, v)| json!(v))
        .filter(|v| v != ""))
}

impl Options {
    pub async fn run(
        self,
        cli: &Cli,
        client: &jira::Client,
        mut req: RequestConfig,
        op: &crate::generated::Operation,
        profile: &jira_rs_cli_core::Profile,
        compact: bool,
    ) -> Result<()> {
        let plan = op
            .pagination
            .as_ref()
            .ok_or("Missing pagination metadata")?;
        let (mut skip, mut remaining) = self.window.bounds(usize::MAX)?;
        let mut rows = Pipeline::new(cli, &self.output, &[], self.no_headers)?;
        let key = plan.position.as_deref().unwrap_or_default();
        let base = usize::from(key == "startIndex");
        let initial = get(&req, key, plan.in_body);
        let mut at = initial
            .as_ref()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(if plan.kind == "page" { 1 } else { base });
        let mut visited = HashSet::new();
        if let Some(first) = initial {
            visited.insert(first);
        }
        let mut fetched = 0usize;
        loop {
            let mut page = client.send_raw(&req).await?;
            let items = page
                .pointer(&plan.items)
                .and_then(Value::as_array)
                .ok_or("Missing collection in Jira response")?;
            let count = items.len();
            fetched += count;
            let explicit_last = plan.last.as_deref().and_then(|path| {
                page.pointer(path).and_then(Value::as_bool).map(|v| {
                    if path == "/pageInfo/hasNextPage" {
                        !v
                    } else {
                        v
                    }
                })
            });
            let last = explicit_last == Some(true);
            let total = number(&page, &plan.total);
            let next = if last {
                None
            } else {
                match plan.kind.as_str() {
                    "cursor" => cursor(&page, plan)?,
                    "offset" if count > 0 => {
                        let start = number(&page, &plan.start).unwrap_or(at);
                        let end = start.saturating_add(count);
                        let pos = start.saturating_add(
                            number(&page, &plan.stride)
                                .filter(|n| *n > 0)
                                .unwrap_or(count),
                        );
                        let short = plan.items.is_empty()
                            && plan
                                .size
                                .as_deref()
                                .and_then(|key| get(&req, key, plan.size_in_body))
                                .and_then(|v| v.parse::<usize>().ok())
                                .is_some_and(|size| count < size);
                        (pos > at && !short && total.is_none_or(|n| end.saturating_sub(base) < n))
                            .then(|| json!(pos))
                    }
                    "page" if count > 0 && total.is_none_or(|n| fetched < n) => {
                        Some(json!(at.saturating_add(1)))
                    }
                    _ => None,
                }
            };
            let has_more = if !self.pages && count.saturating_sub(skip) > remaining {
                Some(true)
            } else if let Some(last) = explicit_last {
                Some(!last)
            } else if plan.kind == "cursor" {
                Some(next.is_some())
            } else if plan.kind == "offset" {
                total.map(|n| {
                    number(&page, &plan.start)
                        .unwrap_or(at)
                        .saturating_add(count)
                        .saturating_sub(base)
                        < n
                })
            } else {
                None
            };
            rows.page(total, has_more);
            if self.pages {
                rows.push(page)?;
                remaining = remaining.saturating_sub(count);
            } else {
                let Value::Array(values) = page.pointer_mut(&plan.items).unwrap().take() else {
                    unreachable!()
                };
                for row in values {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    rows.push(row)?;
                    remaining -= 1;
                    if remaining == 0 {
                        break;
                    }
                }
            }
            if remaining == 0 {
                break;
            }
            let Some(v) = next else {
                break;
            };
            let position = v
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string());
            if !visited.insert(position.clone()) {
                return Err("Jira returned a repeated pagination position".into());
            }
            at = position.parse().unwrap_or_default();
            if matches!(
                op.command.as_str(),
                "jsm-dc customer-requests add-request-participants"
                    | "jsm-dc customer-requests remove-request-participants"
            ) {
                req.method = jira::reqwest::Method::GET;
                req.body = None;
                req.content_type = None;
            }
            set(&mut req, key, plan.in_body, v)?;
        }
        rows.finish(cli.compact || compact, profile)
    }
}
