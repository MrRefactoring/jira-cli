use crate::{Cli, Result, emit};
use clap::{Args, ValueEnum};
use serde_json::Value;
use std::io::{IsTerminal, Write};

#[derive(ValueEnum, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Table,
    Json,
    Ndjson,
    Csv,
    Tsv,
    Plain,
    Markdown,
}

#[derive(Args, Default)]
#[group(multiple = false)]
pub struct Output {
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
    fn format(&self, cli: &Cli) -> Result<Format> {
        let explicit = self.output.or_else(|| {
            [
                (self.csv, Format::Csv),
                (self.tsv, Format::Tsv),
                (self.plain, Format::Plain),
                (self.markdown, Format::Markdown),
                (self.ndjson, Format::Ndjson),
                (self.table, Format::Table),
            ]
            .into_iter()
            .find(|p| p.0)
            .map(|p| p.1)
        });
        if cli.json && (explicit.is_some_and(|f| f != Format::Json) || self.quiet) {
            return Err("Use a single output format".into());
        }
        Ok(explicit.unwrap_or_else(|| {
            if cli.json || cli.compact || !std::io::stdout().is_terminal() {
                Format::Json
            } else {
                Format::Table
            }
        }))
    }
}

pub struct Rows {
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
        let writer = matches!(format, Format::Csv | Format::Tsv | Format::Plain).then(|| {
            csv::WriterBuilder::new()
                .delimiter(if format == Format::Csv { b',' } else { b'\t' })
                .from_writer(std::io::stdout())
        });
        Ok(Self {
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
        if self.quiet {
            writeln!(
                std::io::stdout(),
                "{}",
                row["key"].as_str().ok_or("Missing issue key")?
            )?;
            return Ok(());
        }
        match self.format {
            Format::Json => self.buffer.push(row),
            Format::Ndjson => emit(&row, true)?,
            _ => {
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
    pub fn finish(mut self, compact: bool) -> Result<()> {
        if self.quiet {
            return Ok(());
        }
        if self.format == Format::Json {
            return emit(&Value::Array(self.buffer), compact);
        }
        self.header()?;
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
