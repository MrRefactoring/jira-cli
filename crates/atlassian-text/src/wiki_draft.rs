use super::{Result, markdown_to_adf, markdown_to_wiki, wiki};

pub struct WikiDraft {
    markdown: String,
    prefix: String,
    blocks: Vec<String>,
    crlf: bool,
}

impl WikiDraft {
    pub fn new(source: &str) -> Result<Self> {
        let mut prefix = "jira-wiki:".to_owned();
        while source.contains(&prefix) {
            prefix.push(':');
        }
        let normalized = source.replace("\r\n", "\n");
        let crlf = source.contains("\r\n") && normalized.replace('\n', "\r\n") == source;
        let mut draft = Self {
            crlf,
            markdown: String::new(),
            prefix,
            blocks: Vec::new(),
        };
        if source.is_empty() {
            return Ok(draft);
        }
        let mut rest = if crlf { normalized.as_str() } else { source };
        let mut parts = Vec::new();
        while !rest.is_empty() {
            let end = block_end(rest);
            let block = &rest[..end];
            let candidate = render(block);
            if !block.is_empty()
                && !block.contains(['{', '}'])
                && markdown_to_wiki(&candidate).is_ok_and(|s| s == block)
            {
                parts.push(candidate);
            } else {
                parts.push(draft.marker(block));
            }
            rest = rest[end..].strip_prefix("\n\n").unwrap_or("");
        }
        draft.markdown = parts.join("\n\n");
        if draft.restore(&draft.markdown, false).as_deref() != Ok(source) {
            draft.crlf = false;
            draft.blocks.clear();
            draft.markdown = draft.marker(source);
        }
        if draft.restore(&draft.markdown, false)? != source {
            return Err("Cannot represent this wiki description safely");
        }
        Ok(draft)
    }

    fn marker(&mut self, block: &str) -> String {
        self.blocks.push(block.to_owned());
        format!("`{}{}`", self.prefix, self.blocks.len())
    }

    pub fn markdown(&self) -> &str {
        &self.markdown
    }

    pub fn restore(&self, text: &str, allow_lossy: bool) -> Result<String> {
        let doc = markdown_to_adf(text)?;
        let mut used = vec![false; self.blocks.len()];
        let mut pieces = Vec::new();
        for block in doc["content"].as_array().unwrap() {
            let part = wiki(block, "")?;
            if !part.contains(&self.prefix) {
                pieces.push(part);
                continue;
            }
            if block["type"] != "paragraph"
                || block["content"].as_array().is_none_or(|v| v.len() != 1)
                || block["content"][0]["marks"][0]["type"] != "code"
            {
                return Err("Keep wiki markers in separate paragraphs");
            }
            let index = block["content"][0]["text"]
                .as_str()
                .and_then(|v| v.strip_prefix(&self.prefix))
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|id| id.checked_sub(1))
                .filter(|&i| i < used.len())
                .ok_or("Unknown wiki marker or invalid placement")?;
            if used[index] || part != format!("{{{{{}{}}}}}", self.prefix, index + 1) {
                return Err("Invalid or duplicate wiki marker");
            }
            used[index] = true;
            pieces.push(self.blocks[index].clone());
        }
        let count = used.iter().filter(|&&b| b).count();
        if count != text.matches(&self.prefix).count() {
            return Err("Invalid wiki marker placement");
        }
        if !allow_lossy && count != used.len() {
            return Err(
                "Missing wiki markers. Restore them or use --allow-lossy to remove their content",
            );
        }
        let result = pieces.join("\n\n");
        Ok(if self.crlf {
            result.replace('\n', "\r\n")
        } else {
            result
        })
    }
}

fn block_end(text: &str) -> usize {
    let mut pos = 0;
    while pos < text.len() {
        let Some(offset) = text[pos..].find(['{', '\n']) else {
            return text.len();
        };
        pos += offset;
        if text[pos..].starts_with("\n\n") {
            return pos;
        }
        if text[pos..].starts_with('\n') {
            pos += 1;
            continue;
        }
        let Some((tag, after)) = text[pos + 1..].split_once('}') else {
            return text.len();
        };
        let name = tag.split(':').next().unwrap_or_default();
        let close = format!("{{{name}}}");
        let Some(end) = after.find(&close) else {
            return text.len();
        };
        if after[..end].contains(&format!("{{{name}:")) {
            return text.len();
        }
        pos = text.len() - after.len() + end + close.len();
    }
    text.len()
}

fn render(block: &str) -> String {
    let mut out = String::new();
    for (i, line) in block.split('\n').enumerate() {
        if i != 0 {
            out.push('\n');
        }
        let mut rest = line;
        if let Some((prefix, body)) = line.split_once(' ') {
            let marker = match prefix {
                "*" => Some("-".to_owned()),
                "#" => Some("1.".to_owned()),
                _ => prefix
                    .strip_prefix('h')
                    .and_then(|v| v.strip_suffix('.'))
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|v| (1..=6).contains(v))
                    .map(|v| "#".repeat(v)),
            };
            if let Some(marker) = marker {
                out.push_str(&marker);
                out.push(' ');
                rest = body;
            }
        }
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            if c == '['
                && let Some((link, tail)) = rest.split_once(']')
                && let Some((label, url)) = link.split_once('|')
            {
                out.push_str(&format!("[{label}]({url})"));
                rest = tail;
                continue;
            }
            if matches!(c, '*' | '_' | '-')
                && let Some((body, tail)) = rest.split_once(c)
            {
                let delimiter = match c {
                    '*' => "**",
                    '_' => "*",
                    _ => "~~",
                };
                out.push_str(delimiter);
                out.push_str(body);
                out.push_str(delimiter);
                rest = tail;
                continue;
            }
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_windows_line_endings_and_literal_markers() {
        let source = "h1. Title\r\n\r\n{panel}jira-wiki:1{panel}\r\n\r\nText";
        let draft = WikiDraft::new(source).unwrap();
        assert!(draft.markdown().starts_with("# Title"));
        assert_eq!(
            draft
                .restore(&draft.markdown().replace("Title", "New"), false)
                .unwrap(),
            source.replace("Title", "New")
        );
    }

    #[test]
    fn protects_macro_bodies_and_checks_marker_identity() {
        let source = "h2. Report\n\n*Critical* bug in [prod|https://example.com]\n\n{custom:foo}\n\n*never change*\n\n{custom}\n\n# one\n# two";
        let draft = WikiDraft::new(source).unwrap();
        let md = draft.markdown();
        assert!(
            md.starts_with("## Report\n\n**Critical** bug in [prod](https://example.com)"),
            "{md}"
        );
        assert!(!md.contains("never change"));
        assert_eq!(
            draft
                .restore(&md.replace("Critical", "Small"), false)
                .unwrap(),
            source.replace("Critical", "Small")
        );
        assert!(draft.restore("new", false).is_err());
        assert_eq!(draft.restore("new", true).unwrap(), "new");
        for bad in [
            format!("{md}\n\n{md}"),
            md.replace("wiki:1", "wiki:2"),
            md.replace("`jira", "inline `jira"),
        ] {
            assert!(draft.restore(&bad, true).is_err());
        }
    }
}
