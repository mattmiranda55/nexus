//! A value as the window shows it: a tree, a table when it's a list of records, and the SQL that
//! produced it.
//!
//! PHP projects send it ready made, from `resources/tinker/serializer.php`. A Rust or Go value
//! arrives as JSON and is shaped here, with the same limits.

use serde::Deserialize;
use serde_json::Value;

const MAX_DEPTH: usize = 6;
const MAX_CHILDREN: usize = 200;
const MAX_ROWS: usize = 500;
const MAX_STRING: usize = 20_000;

#[derive(Clone, Debug, Deserialize)]
pub struct Envelope {
    pub meta: Meta,
    pub root: Node,
    pub table: Option<Table>,
    #[serde(default)]
    pub queries: Vec<Query>,
    pub timing: Timing,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Meta {
    #[serde(rename = "phpType")]
    pub type_name: String,
    pub preview: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Timing {
    /// The user's code alone, without the project's boot.
    pub ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Null,
    Bool,
    Number,
    String,
    List,
    Assoc,
    Collection,
    Model,
    Object,
    Opaque,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Node {
    pub kind: Kind,
    pub value: Value,
    pub class: Option<String>,
    pub count: usize,
    /// A string's full length, when `value` holds only its start.
    pub length: usize,
    pub entries: Vec<Entry>,
    /// There was more than is shown.
    pub truncated: bool,
    /// Too deep to go into.
    pub collapsed: bool,
    pub preview: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Entry {
    pub key: String,
    pub node: Node,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// How many there were, of which `rows` may be the first few.
    pub count: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Query {
    pub sql: String,
    #[serde(default)]
    pub bindings: Vec<Value>,
    /// Milliseconds.
    pub time: Option<f64>,
}

impl Envelope {
    pub fn from_json(
        type_name: &str,
        json: Option<Value>,
        debug: &str,
        queries: Vec<Query>,
        ms: f64,
    ) -> Self {
        let type_name = short_type(type_name);
        let (preview, mut root) = match &json {
            Some(value) => (preview(value), node(value, 0)),
            None => {
                let text = if debug.is_empty() {
                    type_name.clone()
                } else {
                    shortened(debug.lines().next().unwrap_or(""), 120)
                };
                (
                    text.clone(),
                    Node {
                        kind: Kind::Opaque,
                        preview: Some(text),
                        ..Node::default()
                    },
                )
            }
        };
        if matches!(root.kind, Kind::Assoc | Kind::List) {
            root.class = Some(type_name.clone());
        }

        Self {
            table: json.as_ref().and_then(table),
            meta: Meta { type_name, preview },
            root,
            queries,
            timing: Timing { ms: Some(ms) },
        }
    }
}

/// `alloc::vec::Vec<app::models::user::User>` as `Vec<User>`.
fn short_type(name: &str) -> String {
    let mut short = String::with_capacity(name.len());
    for part in name.split_inclusive(|c: char| !(c.is_alphanumeric() || "_:{}".contains(c))) {
        short.push_str(part.rsplit_once("::").map_or(part, |(_, last)| last));
    }

    short
}

fn shortened(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn preview(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{}\"", shortened(text, 120)),
        Value::Array(items) => format!("list[{}]", items.len()),
        Value::Object(fields) => format!("object{{{}}}", fields.len()),
        value => value.to_string(),
    }
}

fn node(value: &Value, depth: usize) -> Node {
    let container = |kind, count: usize, entries: &mut dyn Iterator<Item = (String, &Value)>| {
        let mut container = Node {
            kind,
            count,
            ..Node::default()
        };
        if depth >= MAX_DEPTH {
            container.collapsed = true;
            container.preview = Some(preview(value));
        } else {
            container.entries = entries
                .take(MAX_CHILDREN)
                .map(|(key, value)| Entry {
                    key,
                    node: node(value, depth + 1),
                })
                .collect();
            container.truncated = count > MAX_CHILDREN;
        }
        container
    };

    match value {
        Value::Null => Node::default(),
        Value::Bool(_) => Node {
            kind: Kind::Bool,
            value: value.clone(),
            ..Node::default()
        },
        Value::Number(_) => Node {
            kind: Kind::Number,
            value: value.clone(),
            ..Node::default()
        },
        Value::String(text) => {
            let length = text.chars().count();
            Node {
                kind: Kind::String,
                value: Value::String(text.chars().take(MAX_STRING).collect()),
                length,
                truncated: length > MAX_STRING,
                ..Node::default()
            }
        }
        Value::Array(items) => container(
            Kind::List,
            items.len(),
            &mut items
                .iter()
                .enumerate()
                .map(|(index, item)| (index.to_string(), item)),
        ),
        Value::Object(fields) => container(
            Kind::Assoc,
            fields.len(),
            &mut fields.iter().map(|(key, item)| (key.clone(), item)),
        ),
    }
}

/// The rows of a list of records, or `None` for anything else.
fn table(value: &Value) -> Option<Table> {
    let items = value.as_array().filter(|items| !items.is_empty())?;
    let records = items
        .iter()
        .map(Value::as_object)
        .collect::<Option<Vec<_>>>()?;
    let shown = &records[..records.len().min(MAX_ROWS)];

    let mut columns: Vec<String> = Vec::new();
    for key in shown.iter().flat_map(|record| record.keys()) {
        if !columns.contains(key) {
            columns.push(key.clone());
        }
    }
    let rows = shown
        .iter()
        .map(|record| {
            columns
                .iter()
                .map(|column| match record.get(column) {
                    None => Value::Null,
                    Some(nested @ (Value::Array(_) | Value::Object(_))) => {
                        Value::String(preview(nested))
                    }
                    Some(value) => value.clone(),
                })
                .collect()
        })
        .collect();

    Some(Table {
        columns,
        rows,
        count: records.len(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn of(type_name: &str, value: Value) -> Envelope {
        Envelope::from_json(type_name, Some(value), "", Vec::new(), 1.0)
    }

    #[test]
    fn a_list_of_records_is_also_a_table() {
        let envelope = of(
            "alloc::vec::Vec<app::models::user::User>",
            json!([{"id": 1, "tags": ["a"]}, {"id": 2, "name": "Bo"}]),
        );

        assert_eq!(envelope.meta.type_name, "Vec<User>");
        assert_eq!(envelope.root.class.as_deref(), Some("Vec<User>"));
        let table = envelope.table.unwrap();
        assert_eq!(table.columns, ["id", "tags", "name"]);
        assert_eq!(
            table.rows,
            [
                [json!(1), json!("list[1]"), json!(null)],
                [json!(2), json!(null), json!("Bo")]
            ]
        );
    }

    #[test]
    fn scalars_lists_of_scalars_and_nothing_are_not() {
        for value in [
            json!(3),
            json!([1, 2]),
            json!([]),
            json!(null),
            json!({"a": 1}),
        ] {
            assert!(of("x", value).table.is_none());
        }
    }

    #[test]
    fn big_values_are_cut_and_say_so() {
        let many = of("x", Value::Array(vec![json!({"a": 1}); 600]));
        assert_eq!((many.root.entries.len(), many.root.truncated), (200, true));
        assert_eq!(
            many.table.map(|table| (table.rows.len(), table.count)),
            Some((500, 600))
        );

        let long = of("x", json!("é".repeat(20_001))).root;
        assert_eq!((long.length, long.truncated), (20_001, true));

        let deep = (0..10).fold(json!(1), |inner, _| json!([inner]));
        let mut node = of("x", deep).root;
        while let Some(entry) = node.entries.pop() {
            node = entry.node;
        }
        assert!(node.collapsed);
    }

    #[test]
    fn a_value_without_json_shows_its_debug_text() {
        let envelope =
            Envelope::from_json("app::Secret", None, "Secret { .. }\nmore", Vec::new(), 1.0);

        assert_eq!(
            (envelope.meta.preview.as_str(), envelope.root.kind),
            ("Secret { .. }", Kind::Opaque)
        );
    }

    #[test]
    fn type_names_lose_their_paths_everywhere() {
        assert_eq!(
            short_type("core::option::Option<(i64, a::b::C)>"),
            "Option<(i64, C)>"
        );
        assert_eq!(short_type("[]models.User"), "[]models.User");
        assert_eq!(short_type("app::run::{{closure}}::Shown"), "Shown");
    }
}
