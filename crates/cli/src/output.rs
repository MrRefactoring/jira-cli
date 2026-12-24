use crate::{Cli, Result, emit, filter::Filter};
use clap::{Args, ValueEnum};
use serde_json::Value;
use serde_json::json;
use std::io::{IsTerminal, Write};

#[derive(ValueEnum, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Table,
    Json,
    Yaml,
    Ndjson,
    Csv,
    Tsv,
    Plain,
    Markdown,
}

#[derive(Args, Default, PartialEq)]
#[group(skip)]
pub struct Output {
    #[arg(skip)]
    api_json: Option<bool>,
    #[arg(long, conflicts_with = "jq_each")]
    jq: Option<String>,
    #[arg(long)]
    jq_each: Option<String>,
    #[arg(short = 'r', long)]
    raw_output: bool,
    #[arg(long, value_delimiter = ',')]
    columns: Vec<String>,
    #[arg(long)]
    with_meta: bool,
    #[arg(long)]
    meta_file: Option<std::path::PathBuf>,
    #[arg(long)]
    yaml: bool,
    #[arg(long, short = 'o')]
    output: Option<Format>,
    #[arg(long)]
    ndjson: bool,
    #[arg(long)]
    csv: bool,
    #[arg(long)]
    tsv: bool,
    #[arg(long)]
    markdown: bool,
    #[arg(long)]
    plain: bool,
    #[arg(long)]
    table: bool,
    #[arg(long)]
    quiet: bool,
}

impl Output {
    pub fn filtered(&self) -> bool {
        self.jq.is_some() || self.jq_each.is_some()
    }
    pub fn api_defaults(&mut self, json: bool) {
        self.api_json = Some(json);
    }
    fn format(&self, cli: &Cli) -> Result<Format> {
        let mut formats = [
            (cli.json || self.api_json == Some(true), Format::Json),
            (self.yaml, Format::Yaml),
            (self.csv, Format::Csv),
            (self.tsv, Format::Tsv),
            (self.ndjson, Format::Ndjson),
            (self.markdown, Format::Markdown),
            (self.plain, Format::Plain),
            (self.table, Format::Table),
        ]
        .into_iter()
        .filter_map(|(on, f)| on.then_some(f))
        .chain(self.output);
        let explicit = formats.next();
        if formats.next().is_some()
            || self.quiet
                && (explicit.is_some() || self.filtered() || self.raw_output || self.with_meta)
        {
            return Err("Use a single output format".into());
        }
        let format = explicit.unwrap_or_else(|| {
            if self.jq_each.is_some() {
                Format::Ndjson
            } else if self.api_json.is_some()
                || self.filtered()
                || cli.compact
                || !std::io::stdout().is_terminal()
            {
                Format::Json
            } else {
                Format::Table
            }
        });
        if self.raw_output
            && (!self.filtered()
                || self.with_meta
                || !matches!(format, Format::Json | Format::Ndjson))
        {
            return Err("--raw-output requires jq with JSON or NDJSON and no --with-meta".into());
        }
        if self.with_meta && !matches!(format, Format::Json | Format::Ndjson | Format::Yaml) {
            return Err("Use --meta-file with this output format".into());
        }
        Ok(format)
    }
}

pub struct Pipeline<'a> {
    output: &'a Output,
    filter: Option<Filter>,
    rows: Rows,
    input: Vec<Value>,
    requests: usize,
    total: Option<usize>,
    has_more: Option<bool>,
    started: std::time::Instant,
}
impl<'a> Pipeline<'a> {
    pub fn new(cli: &Cli, output: &'a Output, fields: &[String], no_headers: bool) -> Result<Self> {
        let filter = output
            .jq
            .as_deref()
            .or(output.jq_each.as_deref())
            .map(Filter::compile)
            .transpose()?;
        Ok(Self {
            output,
            filter,
            rows: Rows::new(cli, output, fields, no_headers)?,
            input: vec![],
            requests: 0,
            total: None,
            has_more: None,
            started: std::time::Instant::now(),
        })
    }
    pub fn page(&mut self, total: Option<usize>, has_more: Option<bool>) {
        self.requests += 1;
        self.total = total.or(self.total);
        self.has_more = has_more;
    }
    pub fn push(&mut self, row: Value) -> Result<()> {
        if self.output.jq.is_some() {
            self.input.push(row);
            Ok(())
        } else if let Some(filter) = &self.filter {
            filter.apply(row, |item| self.rows.push(item))
        } else {
            self.rows.push(row)
        }
    }
    pub fn finish(self, compact: bool, p: &jira_rs_cli_core::Profile) -> Result<()> {
        self.complete(compact, p, false)
    }
    pub fn single(
        mut self,
        value: Value,
        compact: bool,
        p: &jira_rs_cli_core::Profile,
    ) -> Result<()> {
        self.page(None, None);
        self.push(value)?;
        self.complete(compact, p, true)
    }
    fn complete(
        mut self,
        compact: bool,
        p: &jira_rs_cli_core::Profile,
        single: bool,
    ) -> Result<()> {
        if self.output.jq.is_some()
            && let Some(filter) = self.filter
        {
            let input = if single {
                self.input.remove(0)
            } else {
                Value::Array(self.input)
            };
            filter.apply(input, |item| {
                if !matches!(self.rows.format, Format::Json | Format::Yaml)
                    && let Value::Array(items) = item
                {
                    for row in items {
                        self.rows.push(row)?;
                    }
                    Ok(())
                } else {
                    self.rows.push(item)
                }
            })?;
        }
        let mut meta = json!({"count":self.rows.count,"durationMs":self.started.elapsed().as_millis(),"deployment":p.deployment});
        if self.requests > 0 {
            meta["requests"] = json!(self.requests);
        }
        if let Some(total) = self.total {
            meta["total"] = json!(total);
        }
        if let Some(more) = self.has_more {
            meta["hasMore"] = json!(more);
        }
        if let Some(name) = &p.profile {
            meta["profile"] = json!(name);
        }
        self.rows.finish(compact, self.output, &meta, single)?;
        if let Some(path) = &self.output.meta_file {
            let file = std::fs::File::create_new(path)?;
            serde_json::to_writer_pretty(file, &meta)?;
        }
        Ok(())
    }
}

struct Rows {
    count: usize,
    raw: bool,
    format: Format,
    quiet: bool,
    columns: Vec<String>,
    buffer: Vec<Value>,
    writer: Option<csv::Writer<std::io::Stdout>>,
    header: bool,
}

impl Rows {
    pub fn new(cli: &Cli, output: &Output, fields: &[String], no_headers: bool) -> Result<Self> {
        let format = output.format(cli)?;
        let mut columns = vec![String::from("key")];
        for field in fields {
            let name = if field == "issuetype" { "type" } else { field };
            if !columns.iter().any(|c| c == name) {
                columns.push(name.to_owned())
            }
        }
        if fields.is_empty() || !output.columns.is_empty() || output.filtered() {
            columns = output.columns.clone();
        }
        let writer = matches!(format, Format::Csv | Format::Tsv | Format::Plain).then(|| {
            csv::WriterBuilder::new()
                .delimiter(if format == Format::Csv { b',' } else { b'\t' })
                .from_writer(std::io::stdout())
        });
        Ok(Self {
            count: 0,
            raw: output.raw_output,
            format,
            quiet: output.quiet,
            columns,
            buffer: vec![],
            writer,
            header: !no_headers,
        })
    }
    fn header(&mut self) -> Result<()> {
        if self.header {
            if let Some(writer) = &mut self.writer {
                writer.write_record(&self.columns)?
            } else if self.format == Format::Markdown {
                writeln!(std::io::stdout(), "| {} |", self.columns.join(" | "))?;
                writeln!(
                    std::io::stdout(),
                    "|{}",
                    " --- |".repeat(self.columns.len())
                )?;
            } else if self.format == Format::Table {
                writeln!(
                    std::io::stdout(),
                    "{}",
                    self.columns.join("\t").to_uppercase()
                )?
            }
            self.header = false;
        }
        Ok(())
    }
    pub fn push(&mut self, row: Value) -> Result<()> {
        self.count += 1;
        if self.raw {
            if let Some(text) = row.as_str() {
                writeln!(std::io::stdout(), "{text}")?;
            } else {
                emit(&row, true)?;
            }
            return Ok(());
        }
        if self.quiet {
            writeln!(
                std::io::stdout(),
                "{}",
                row["key"].as_str().ok_or("Missing issue key")?
            )?;
            return Ok(());
        }
        match self.format {
            Format::Json | Format::Yaml => self.buffer.push(row),
            Format::Ndjson => emit(&row, true)?,
            _ => {
                if self.columns.is_empty() {
                    self.columns = row
                        .as_object()
                        .ok_or("Select an object for column output")?
                        .keys()
                        .cloned()
                        .collect();
                }
                self.header()?;
                let cells = self
                    .columns
                    .iter()
                    .map(|name| text(&row[name]))
                    .collect::<Vec<_>>();
                if let Some(w) = &mut self.writer {
                    w.write_record(cells)?
                } else if self.format == Format::Markdown {
                    writeln!(
                        std::io::stdout(),
                        "| {} |",
                        cells
                            .iter()
                            .map(|s| clean(s).replace('|', "\\|"))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    )?
                } else {
                    writeln!(
                        std::io::stdout(),
                        "{}",
                        cells
                            .iter()
                            .map(|s| clean(s))
                            .collect::<Vec<_>>()
                            .join("\t")
                    )?
                }
            }
        }
        Ok(())
    }
    fn finish(mut self, compact: bool, output: &Output, meta: &Value, single: bool) -> Result<()> {
        if self.quiet || self.raw {
            return Ok(());
        }
        if matches!(self.format, Format::Json | Format::Yaml) {
            let mut data = if (single || output.jq.is_some()) && self.buffer.len() == 1 {
                self.buffer.remove(0)
            } else {
                Value::Array(self.buffer)
            };
            if output.with_meta {
                data = json!({"data":data,"meta":meta});
            }
            if self.format == Format::Yaml {
                serde_saphyr::to_io_writer(&mut std::io::stdout(), &data)?;
                return Ok(());
            }
            return emit(&data, compact);
        }
        if self.format == Format::Ndjson && output.with_meta {
            emit(&json!({"meta":meta}), true)?;
        }
        if !self.columns.is_empty() {
            self.header()?;
        }
        if let Some(w) = &mut self.writer {
            w.flush()?
        }
        Ok(())
    }
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(obj) => obj
            .get("displayName")
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}
