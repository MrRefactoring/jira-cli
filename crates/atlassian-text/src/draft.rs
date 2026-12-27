use super::{Result, markdown_to_adf};
use serde_json::{Value, json};
use std::collections::HashSet;

pub struct Draft {
    original: Value,
    markdown: String,
    prefix: String,
    nodes: Vec<(String, Value, Option<bool>)>,
}

impl Draft {
    pub fn new(doc: &Value) -> Result<Self> {
        if doc["type"] != "doc" || doc["version"] != 1 {
            return Err("Expected an ADF document");
        }
        let blocks = doc["content"].as_array().ok_or("Missing ADF content")?;
        let source = doc.to_string();
        let mut prefix = "jira-adf:".to_owned();
        while source.contains(&prefix) {
            prefix.push(':');
        }
        let mut draft = Self {
            original: doc.clone(),
            markdown: String::new(),
            prefix,
            nodes: Vec::new(),
        };
        let mut lines = vec![];
        for block in blocks {
            let start = draft.nodes.len();
            let line = draft.render(block);
            let mut used = HashSet::new();
            if draft
                .parse(&line, &mut used)
                .is_ok_and(|d| d["content"] == json!([block]))
            {
                lines.push(line);
            } else {
                draft.nodes.truncate(start);
                lines.push(draft.marker(block, None));
            }
        }
        draft.markdown = lines.join("\n\n");
        if draft.restore(&draft.markdown, false)? != *doc {
            return Err("Cannot represent this document safely");
        }
        Ok(draft)
    }

    pub fn markdown(&self) -> &str {
        &self.markdown
    }

    fn marker(&mut self, node: &Value, paragraph: Option<bool>) -> String {
        let kind = node["type"]
            .as_str()
            .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("node");
        let key = format!("{}{}:{kind}", self.prefix, self.nodes.len() + 1);
        self.nodes.push((key.clone(), node.clone(), paragraph));
        format!("`{key}`")
    }

    fn render(&mut self, block: &Value) -> String {
        let mut line = match block["type"].as_str() {
            Some("paragraph") => String::new(),
            Some("heading") => format!(
                "{} ",
                "#".repeat(block["attrs"]["level"].as_u64().unwrap_or(1).min(6) as usize)
            ),
            _ => return self.marker(block, None),
        };
        for node in block["content"].as_array().into_iter().flatten() {
            if node == &json!({"type":"hardBreak"}) {
                line.push_str("  \n");
                continue;
            }
            if node["type"] == "text"
                && let Some(text) = node["text"].as_str()
            {
                let delimiter = match node["marks"][0]["type"].as_str() {
                    None => Some(""),
                    Some("strong") => Some("**"),
                    Some("em") => Some("*"),
                    Some("strike") => Some("~~"),
                    _ => None,
                };
                if let Some(d) = delimiter
                    && node["marks"].as_array().is_none_or(|m| m.len() == 1)
                {
                    line.push_str(d);
                    for c in text.chars() {
                        if "\\`*_~[]<>&#!|".contains(c) {
                            line.push('\\');
                        }
                        line.push(c);
                    }
                    line.push_str(d);
                    continue;
                }
            }
            line.push_str(&self.marker(node, Some(block["type"] == "paragraph")));
        }
        line
    }

    pub fn restore(&self, text: &str, allow_lossy: bool) -> Result<Value> {
        let mut used = HashSet::new();
        let mut doc = self.original.clone();
        doc["content"] = self.parse(text, &mut used)?["content"].take();
        if used.len() != text.matches(&self.prefix).count() {
            return Err("Invalid ADF marker placement");
        }
        if !allow_lossy && used.len() != self.nodes.len() {
            return Err(
                "Missing ADF markers. Restore them or use --allow-lossy to remove their content",
            );
        }
        Ok(doc)
    }

    fn parse(&self, text: &str, used: &mut HashSet<String>) -> Result<Value> {
        let mut doc = markdown_to_adf(text)?;
        for block in doc["content"].as_array_mut().unwrap() {
            let paragraph = block["type"] == "paragraph";
            if !paragraph && block["type"] != "heading" {
                continue;
            }
            let Some(items) = block["content"].as_array_mut() else {
                continue;
            };
            let single = items.len() == 1;
            let mut merged: Vec<Value> = vec![];
            for mut item in std::mem::take(items) {
                if let Some(key) = item["text"].as_str().filter(|v| v.contains(&self.prefix)) {
                    let (_, original, parent) = key
                        .strip_prefix(&self.prefix)
                        .and_then(|s| s.split_once(':'))
                        .and_then(|(id, _)| id.parse::<usize>().ok())
                        .and_then(|id| self.nodes.get(id.checked_sub(1)?))
                        .filter(|(k, _, _)| k == key)
                        .ok_or("Unknown ADF marker")?;
                    if item["marks"] != json!([{"type":"code"}]) || !used.insert(key.to_owned()) {
                        return Err("Invalid or duplicate ADF marker");
                    }
                    if parent.is_none() {
                        if !single || !paragraph {
                            return Err("Keep block markers on separate lines");
                        }
                        *block = original.clone();
                        break;
                    }
                    if *parent != Some(paragraph) {
                        return Err("Keep inline markers in the original type of block");
                    }
                    item = original.clone();
                } else if item["type"] == "text"
                    && let Some(prev) = merged.last_mut()
                    && prev["type"] == "text"
                    && item.get("marks").is_none()
                    && prev.get("marks").is_none()
                    && let Value::String(previous) = &mut prev["text"]
                    && let Some(next) = item["text"].as_str()
                {
                    previous.push_str(next);
                    continue;
                }
                merged.push(item);
            }
            if !merged.is_empty() {
                block["content"] = Value::Array(merged);
            }
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_around_opaque_nodes() {
        let mut doc = json!({"type":"doc","version":1,"content":[
            {"type":"paragraph","content":[{"type":"text","text":"Hello * "},{"type":"mention","attrs":{"id":"55"}}]},
            {"type":"panel","attrs":{"panelType":"info"},"content":[{"type":"paragraph"}]},
            {"type":"paragraph","content":[{"type":"text","text":"jira-adf:1:mention"}]}
        ]});
        let draft = Draft::new(&doc).unwrap();
        assert!(draft.markdown().contains("Hello"));
        let edited = draft.markdown().replace("Hello", "Bye");
        doc["content"][0]["content"][0]["text"] = json!("Bye * ");
        assert_eq!(draft.restore(&edited, false).unwrap(), doc);
        assert!(draft.restore("", false).is_err());
        assert_eq!(draft.restore("", true).unwrap()["content"], json!([]));
        for bad in [
            edited.repeat(2),
            edited.replace("1:mention", "5:mention"),
            edited.replace("2:panel", "2:foo"),
            edited.replace("`jira-adf::2", "text `jira-adf::2"),
            edited.replace("`jira-adf::1", "jira-adf::1"),
        ] {
            assert!(draft.restore(&bad, true).is_err(), "{bad}");
        }
    }
}
