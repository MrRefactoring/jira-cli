use crate::Result;
use serde_json::Value;

#[derive(Default, Copy, Clone, clap::ValueEnum)]
pub enum Format {
    #[default]
    Markdown,
    Adf,
    Wiki,
    Plain,
}

impl Format {
    pub fn convert(self, text: &str, dc: bool) -> Result<Value> {
        if text.trim().is_empty() {
            return Err("Specify nonempty text".into());
        }
        Ok(match (self, dc) {
            (Self::Markdown, false) => atlassian_text::markdown_to_adf(text)?,
            (Self::Markdown, true) => atlassian_text::markdown_to_wiki(text)?.into(),
            (Self::Adf, false) => {
                let doc: Value = serde_json::from_str(text)?;
                if doc["type"] != "doc" || doc["version"] != 1 || !doc["content"].is_array() {
                    return Err(
                        "Expected an ADF document with version 1 and a content array".into(),
                    );
                }
                doc
            }
            (Self::Plain, false) => atlassian_text::plain_to_adf(text),
            (Self::Wiki | Self::Plain, true) => text.into(),
            (Self::Wiki, false) => return Err("Use Markdown, plain text or ADF for Cloud".into()),
            (Self::Adf, true) => {
                return Err("Use Markdown, plain text or wiki markup for Data Center".into());
            }
        })
    }
}
