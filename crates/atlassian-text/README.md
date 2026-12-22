# atlassian-text

This crate converts new text to Atlassian Document Format (ADF) or Jira wiki markup.
It runs locally and makes no network requests.

```rust
use atlassian_text::{markdown_to_adf, markdown_to_wiki, plain_to_adf};

let cloud = markdown_to_adf("**Ready**")?;
assert_eq!(cloud["content"][0]["content"][0]["marks"][0]["type"], "strong");

let dc = markdown_to_wiki("**Ready**")?;
assert_eq!(dc, "*Ready*");

let literal = plain_to_adf("**Ready**");
assert_eq!(literal["content"][0]["content"][0]["text"], "**Ready**");
Ok::<(), &'static str>(())
```

The Markdown parser accepts paragraphs, headings, lists, emphasis, links, block quotes, rules and code. Unsupported structures return an error. For example, an embedded image requires a separate upload. Retain the source text when conversion fails.

The crate does not import existing ADF documents. Pass native documents directly to Jira to retain their nodes and marks.
