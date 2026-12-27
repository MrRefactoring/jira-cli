use jira_rs_cli_core::fields::Field;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum FieldKind {
    Date,
    DateTime,
    Number,
    User,
    Options,
    Version,
    Component,
    Sprint,
    Project,
    #[default]
    Manual,
}

impl FieldKind {
    pub fn schema(schema: &Value) -> Self {
        if schema["custom"] == "com.pyxis.greenhopper.jira:gh-sprint" {
            return Self::Sprint;
        }
        let kind = schema["type"].as_str().unwrap_or_default();
        let item = if kind == "array" {
            schema["items"].as_str().unwrap_or_default()
        } else {
            kind
        };
        match item {
            "date" => Self::Date,
            "datetime" => Self::DateTime,
            "number" | "integer" if kind != "array" => Self::Number,
            "user" => Self::User,
            "option" | "option-with-child" => Self::Options,
            "version" => Self::Version,
            "component" => Self::Component,
            "project" => Self::Project,
            "sprint" => Self::Sprint,
            _ => Self::Manual,
        }
    }

    pub fn choices(self) -> Option<&'static str> {
        match self {
            Self::User => Some("Users"),
            Self::Options => Some("Options"),
            Self::Version => Some("Versions"),
            Self::Component => Some("Components"),
            Self::Sprint => Some("Sprints"),
            Self::Project => Some("Projects"),
            _ => None,
        }
    }
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::Date | Self::DateTime => Some("F4 Calendar"),
            Self::Number => Some("PgUp/PgDn ±1"),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Fields {
    ids: HashMap<String, FieldInfo>,
    names: HashMap<String, Vec<String>>,
}

struct FieldInfo {
    kind: FieldKind,
    ty: String,
    name: String,
}

impl Fields {
    pub fn new(fields: Vec<Field>) -> Self {
        let mut catalog = Self::default();
        for field in fields {
            let id = field.id.to_ascii_lowercase();
            let schema = &field.schema;
            let kind = FieldKind::schema(schema);
            let ty = if kind == FieldKind::Sprint {
                "sprint".into()
            } else if schema["type"] == "array" {
                format!("{}[]", schema["items"].as_str().unwrap_or("unknown"))
            } else {
                schema["type"].as_str().unwrap_or("unknown").to_owned()
            };
            catalog.ids.insert(
                id.clone(),
                FieldInfo {
                    kind,
                    ty,
                    name: super::clean(&field.name),
                },
            );
            catalog
                .names
                .entry(field.name.to_lowercase())
                .or_default()
                .push(id);
        }
        catalog
    }

    pub fn id(&self, name: &str) -> Option<&str> {
        let custom = name
            .strip_prefix("cf[")
            .and_then(|v| v.strip_suffix(']'))
            .map(|v| format!("customfield_{v}"));
        let key = custom.as_deref().unwrap_or(name);
        self.ids
            .get_key_value(key)
            .map(|(id, _)| id.as_str())
            .or_else(|| match self.names.get(name)?.as_slice() {
                [id] => Some(id.as_str()),
                _ => None,
            })
    }

    pub fn display_name(&self, key: &str) -> Option<&str> {
        let id = self.id(key)?;
        let name = self.ids.get(id)?.name.trim();
        (id.starts_with("customfield_")
            && (key == id || key.starts_with("cf["))
            && !name.is_empty())
        .then_some(name)
    }

    pub fn duplicates(&self, name: &str) -> Vec<(String, String)> {
        let Some(ids) = self.names.get(name) else {
            return vec![];
        };
        if ids.len() < 2 || self.id(name).is_some() {
            return vec![];
        }
        let mut choices = ids
            .iter()
            .filter_map(|id| {
                let n = id.strip_prefix("customfield_")?;
                if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                Some((id.clone(), self.ids[id].ty.clone()))
            })
            .collect::<Vec<_>>();
        choices.sort_unstable();
        choices.dedup();
        choices
    }

    pub fn resolve(&self, name: &str) -> FieldKind {
        if name == "sprint" {
            return FieldKind::Sprint;
        }
        if let Some(id) = self.id(name) {
            return self.ids[id].kind;
        }
        match name {
            "created" | "createddate" | "updated" | "updateddate" | "due" | "duedate"
            | "resolved" | "resolutiondate" | "lastviewed" | "worklogdate" | "created date"
            | "updated date" | "due date" | "resolution date" => FieldKind::Date,
            _ => FieldKind::Manual,
        }
    }
}

pub(super) fn step(input: &str, up: bool) -> Option<String> {
    let raw = input.trim();
    let raw = if raw.is_empty() { "0" } else { raw };
    let (whole, decimal) = raw.split_once('.').unwrap_or((raw, ""));
    if !decimal.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = 10i128.checked_pow(decimal.len().try_into().ok()?)?;
    let value = format!("{whole}{decimal}")
        .parse::<i128>()
        .ok()?
        .checked_add(if up { scale } else { -scale })?;
    if decimal.is_empty() {
        return Some(value.to_string());
    }
    let sign = if value < 0 { "-" } else { "" };
    let value = value.checked_abs()?;
    Some(format!(
        "{sign}{}.{:0width$}",
        value / scale,
        value % scale,
        width = decimal.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_unique_names_and_explicit_ids() {
        let fields=Fields::new(serde_json::from_value(json!([
            {"id":"customfield_10","name":"Points","schema":{"type":"number"}},
            {"id":"customfield_11","name":"Start","schema":{"type":"date"}},
            {"id":"customfield_12","name":"Start","schema":{"type":"datetime"}},
            {"id":"customfield_13","name":"Owners","schema":{"type":"array","items":"user"}},
            {"id":"customfield_14","name":"Iteration","schema":{"type":"array","custom":"com.pyxis.greenhopper.jira:gh-sprint"}},
            {"id":"customfield_15","name":"Extra","schema":{"type":"app-value"}}
        ])).unwrap());
        assert_eq!(fields.resolve("points"), FieldKind::Number);
        assert_eq!(fields.resolve("start"), FieldKind::Manual);
        assert_eq!(fields.resolve("cf[11]"), FieldKind::Date);
        assert_eq!(fields.resolve("customfield_12"), FieldKind::DateTime);
        assert_eq!(fields.resolve("owners"), FieldKind::User);
        assert_eq!(fields.resolve("iteration"), FieldKind::Sprint);
        assert_eq!(fields.resolve("extra"), FieldKind::Manual);
        assert_eq!(fields.resolve("missing"), FieldKind::Manual);
        for (item, kind) in [
            ("option", FieldKind::Options),
            ("component", FieldKind::Component),
            ("project", FieldKind::Project),
            ("version", FieldKind::Version),
        ] {
            assert_eq!(
                FieldKind::schema(&json!({"type":"array","items":item})),
                kind
            );
        }
    }

    #[test]
    fn steps_decimals_without_rounding() {
        assert_eq!(step("-0.125", true).as_deref(), Some("0.875"));
        assert_eq!(step("0.01", false).as_deref(), Some("-0.99"));
        assert_eq!(step("2.50", true).as_deref(), Some("3.50"));
        assert_eq!(step("now()", true), None);
    }
}
