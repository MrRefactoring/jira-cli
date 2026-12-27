use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, &'static str>;

fn document(content: Vec<Value>) -> Value {
    json!({"type":"doc","version":1,"content":content})
}

pub fn plain_to_adf(text: &str) -> Value {
    let content = text
        .lines()
        .map(|line| {
            if line.is_empty() {
                json!({"type":"paragraph"})
            } else {
                json!({"type":"paragraph","content":[{"type":"text","text":line}]})
            }
        })
        .collect();
    document(content)
}

pub struct Markdown {
    doc: Value,
    images: Vec<String>,
}

impl Markdown {
    pub fn parse(text: &str) -> Result<Self> {
        let mut parser =
            Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES);
        let mut images = Vec::new();
        let doc = document(children(&mut parser, &[], 0, &mut images)?);
        Ok(Self { doc, images })
    }
    pub fn images(&self) -> &[String] {
        &self.images
    }
    pub fn adf(&self, links: &[String]) -> Result<Value> {
        if !links.is_empty() && links.len() != self.images.len() {
            return Err("Expected one URL per image");
        }
        let mut doc = self.doc.clone();
        let mut urls = links.iter();
        resolve_images(&mut doc, &mut urls);
        Ok(doc)
    }
    pub fn wiki(&self) -> Result<String> {
        wiki(&self.doc, "")
    }
}

fn resolve_images<'a>(node: &mut Value, urls: &mut impl Iterator<Item = &'a String>) {
    if node["type"] == "localImage" {
        let text = node["text"].as_str().unwrap_or_default();
        *node = if let Some(url) = urls.next() {
            text_node(text, &[json!({"type":"link","attrs":{"href":url}})])
        } else {
            text_node(text, &[])
        };
    } else if let Some(children) = node.get_mut("content").and_then(Value::as_array_mut) {
        for child in children {
            resolve_images(child, urls);
        }
    }
}

pub fn markdown_to_adf(text: &str) -> Result<Value> {
    let parsed = Markdown::parse(text)?;
    if !parsed.images.is_empty() {
        return Err("Markdown images require --upload-assets");
    }
    Ok(parsed.doc)
}

fn text_node(value: &str, marks: &[Value]) -> Value {
    let mut node = json!({"type":"text","text":value});
    if !marks.is_empty() {
        node["marks"] = json!(marks);
    }
    node
}

fn wrap_item(content: Vec<Value>) -> Vec<Value> {
    let mut result = vec![];
    let mut inline = Vec::new();
    for node in content {
        if matches!(
            node["type"].as_str(),
            Some("text" | "hardBreak" | "localImage")
        ) {
            inline.push(node);
        } else {
            if !inline.is_empty() {
                result.push(json!({"type":"paragraph","content":inline}));
                inline.clear();
            }
            result.push(node);
        }
    }
    if !inline.is_empty() || result.is_empty() {
        result.push(json!({"type":"paragraph","content":inline}));
    }
    result
}

fn children<'a>(
    events: &mut impl Iterator<Item = Event<'a>>,
    marks: &[Value],
    depth: usize,
    images: &mut Vec<String>,
) -> Result<Vec<Value>> {
    if depth > 48 {
        return Err("Markdown nesting exceeds 48 levels");
    }
    let mut nodes = Vec::new();
    while let Some(event) = events.next() {
        let node = match event {
            Event::End(_) => break,
            Event::Rule => json!({"type":"rule"}),
            Event::HardBreak => json!({"type":"hardBreak"}),
            Event::SoftBreak => text_node(" ", marks),
            Event::Text(value) => text_node(&value, marks),
            Event::Code(value) if marks.is_empty() => text_node(&value, &[json!({"type":"code"})]),
            Event::Start(Tag::CodeBlock(kind)) => {
                let mut code = String::new();
                for e in events.by_ref() {
                    match e {
                        Event::Text(t) => code.push_str(&t),
                        Event::End(_) => break,
                        _ => return Err("Unsupported event in code block"),
                    }
                }
                let mut block = json!({"type":"codeBlock"});
                if let CodeBlockKind::Fenced(info) = kind
                    && let Some(language) = info.split_whitespace().next()
                {
                    block["attrs"] = json!({"language":language});
                }
                if !code.is_empty() {
                    block["content"] = json!([text_node(&code, &[])]);
                }
                block
            }
            Event::Start(tag) => {
                let mut block = match tag {
                    Tag::Paragraph => json!({"type":"paragraph"}),
                    Tag::Heading { level, .. } => {
                        json!({"type":"heading","attrs":{"level":level as u8}})
                    }
                    Tag::BlockQuote(_) => json!({"type":"blockquote"}),
                    Tag::List(None) => json!({"type":"bulletList"}),
                    Tag::List(Some(n)) => json!({"type":"orderedList","attrs":{"order":n}}),
                    Tag::Item => json!({"type":"listItem"}),
                    Tag::Image { dest_url, .. } => {
                        if !marks.is_empty() {
                            return Err("Use an image outside formatted text and links");
                        }
                        let mut alt = String::new();
                        for event in events.by_ref() {
                            match event {
                                Event::Text(text) | Event::Code(text) => alt.push_str(&text),
                                Event::End(_) => break,
                                _ => return Err("Use plain text for the image label"),
                            }
                        }
                        let name = dest_url.rsplit('/').next().unwrap_or_default();
                        if name.is_empty()
                            || name.contains(['!', '|', '\\', ':'])
                            || name.chars().any(char::is_control)
                        {
                            return Err("Invalid image filename");
                        }
                        if alt.trim().is_empty() {
                            alt = name.to_string();
                        }
                        images.push(dest_url.to_string());
                        nodes.push(json!({"type":"localImage","text":alt,"filename":name}));
                        continue;
                    }
                    _ => {
                        let mark = match tag {
                            Tag::Emphasis => json!({"type":"em"}),
                            Tag::Strong => json!({"type":"strong"}),
                            Tag::Strikethrough => json!({"type":"strike"}),
                            Tag::Link {
                                dest_url, title, ..
                            } => {
                                let mut attrs = json!({"href":dest_url.as_ref()});
                                if !title.is_empty() {
                                    attrs["title"] = json!(title.as_ref());
                                }
                                json!({"type":"link","attrs":attrs})
                            }
                            _ => {
                                return Err(
                                    "Unsupported Markdown block. Use a native document or plain text.",
                                );
                            }
                        };
                        let mut nested = marks.to_vec();
                        if nested.iter().all(|other| other["type"] != mark["type"]) {
                            nested.push(mark);
                        }
                        nodes.extend(children(events, &nested, depth + 1, images)?);
                        continue;
                    }
                };
                let content = children(events, marks, depth + 1, images)?;
                let content = if block["type"] == "listItem" {
                    wrap_item(content)
                } else {
                    content
                };
                if matches!(block["type"].as_str(), Some("listItem" | "blockquote"))
                    && (content.is_empty()
                        || content.iter().any(|child| {
                            !matches!(
                                child["type"].as_str(),
                                Some("paragraph" | "orderedList" | "bulletList" | "codeBlock")
                            )
                        }))
                {
                    return Err(
                        "Unsupported nested content in list or quote. Use native formatting.",
                    );
                }
                block["content"] = Value::Array(content);
                block
            }
            _ => return Err("Unsupported Markdown content. Use a native document or plain text."),
        };
        nodes.push(node);
    }
    Ok(nodes)
}

pub fn markdown_to_wiki(text: &str) -> Result<String> {
    let doc = markdown_to_adf(text)?;
    wiki(&doc, "")
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '{' | '}' | '[' | ']' | '!' | '*' | '_' | '|' | '+' | '^' | '~' | '#' | '-'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn wiki(node: &Value, prefix: &str) -> Result<String> {
    let kind = node["type"].as_str().ok_or("Missing node type")?;
    let children = node["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let nested = |prefix: &str, sep: &str| -> Result<String> {
        Ok(children
            .iter()
            .map(|c| wiki(c, prefix))
            .collect::<Result<Vec<_>>>()?
            .join(sep))
    };
    match kind {
        "doc" => nested(prefix, "\n\n"),
        "paragraph" => nested(prefix, ""),
        "localImage" => Ok(format!(
            "!{}!",
            node["filename"].as_str().ok_or("Missing filename")?
        )),
        "heading" => Ok(format!(
            "h{}. {}",
            node["attrs"]["level"],
            nested(prefix, "")?
        )),
        "blockquote" => Ok(format!("{{quote}}\n{}\n{{quote}}", nested(prefix, "\n\n")?)),
        "rule" => Ok("----".into()),
        "hardBreak" => Ok("\\\\\n".into()),
        "bulletList" => nested(&format!("{prefix}*"), "\n"),
        "orderedList" if node["attrs"]["order"] == 1 => nested(&format!("{prefix}#"), "\n"),
        "listItem" => Ok(format!("{prefix} {}", nested(prefix, "\n")?)),
        "codeBlock" => {
            let lang = node["attrs"]["language"].as_str().unwrap_or("");
            let body = node["content"][0]["text"].as_str().unwrap_or("");
            if body.contains("{code") || lang.contains(['{', '}', '|']) {
                return Err("Cannot represent this code block in Jira wiki markup");
            }
            let start = if lang.is_empty() {
                "{code}".into()
            } else {
                format!("{{code:{lang}}}")
            };
            Ok(format!("{start}\n{body}{{code}}"))
        }
        "text" => {
            let raw = node["text"].as_str().ok_or("Missing text")?;
            let mut value = escape(raw);
            for mark in node["marks"].as_array().into_iter().flatten().rev() {
                value = match mark["type"].as_str() {
                    Some("strong") => format!("*{value}*"),
                    Some("em") => format!("_{value}_"),
                    Some("strike") => format!("-{value}-"),
                    Some("code") if !raw.contains(['{', '}']) => format!("{{{{{raw}}}}}"),
                    Some("link") => {
                        let href = mark["attrs"]["href"].as_str().ok_or("Missing link URL")?;
                        if href.contains(['|', ']', '[', '\n', '\r'])
                            || !mark["attrs"]["title"].is_null()
                        {
                            return Err("Cannot represent this link in Jira wiki markup");
                        }
                        format!("[{value}|{href}]")
                    }
                    _ => return Err("Unsupported wiki formatting"),
                }
            }
            Ok(value)
        }
        _ => Err("Unsupported wiki layout. Supply Jira wiki markup explicitly."),
    }
}

mod draft;
pub use draft::Draft;

mod wiki_draft;
pub use wiki_draft::WikiDraft;
