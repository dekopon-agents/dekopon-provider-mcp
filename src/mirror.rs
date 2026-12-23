//! `x-mcp-header`: arguments a service wants repeated as HTTP headers.
//! <https://modelcontextprotocol.io/specification/2026-07-28/server/tools#x-mcp-header>

use crate::schema::{Kind, Schema, choices, kind};
use serde_json::{Map, Value};
use std::fmt;

const KEYWORD: &str = "x-mcp-header";

#[derive(Debug)]
pub struct Mirror {
    path: Vec<String>,
    name: String,
}

/// What makes a definition one a client must leave out.
#[derive(Debug, Eq, PartialEq)]
pub enum HeaderFault {
    NotAName(String),
    Twice(String),
    NotPlain(String),
    OutOfReach(String),
}

impl fmt::Display for HeaderFault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAName(name) => write!(out, "{KEYWORD} {name} is no header name"),
            Self::Twice(name) => write!(out, "{KEYWORD} {name} is on two arguments"),
            Self::NotPlain(name) => {
                write!(
                    out,
                    "{KEYWORD} {name} is not on text, an integer or true/false"
                )
            }
            Self::OutOfReach(name) => {
                write!(
                    out,
                    "{KEYWORD} {name} is on something other than an argument"
                )
            }
        }
    }
}

impl Mirror {
    pub fn header(&self) -> String {
        format!("mcp-param-{}", self.name.to_lowercase())
    }

    pub fn value<'v>(&self, arguments: &'v Map<String, Value>) -> Option<&'v Value> {
        let (first, rest) = self.path.split_first()?;
        let start = arguments.get(first)?;
        let value = rest.iter().try_fold(start, |value, key| value.get(key))?;
        (!value.is_null()).then_some(value)
    }
}

/// Every argument to repeat, or the first thing wrong with how they are marked.
pub fn mirrors(input: &Value) -> Result<Vec<Mirror>, HeaderFault> {
    let mut found = Vec::new();
    walk(&Schema(input), input, Some(&[]), &mut found)?;
    Ok(found)
}

/// `path` is the chain of `properties` that leads here, and `None` once anything else is on the way.
fn walk(
    schema: &Schema,
    node: &Value,
    path: Option<&[String]>,
    found: &mut Vec<Mirror>,
) -> Result<(), HeaderFault> {
    if let Value::Array(nodes) = node {
        return nodes
            .iter()
            .try_for_each(|node| walk(schema, node, None, found));
    }
    let Value::Object(map) = node else {
        return Ok(());
    };
    if let Some(mark) = map.get(KEYWORD) {
        found.push(mirror(schema, node, path, mark, found)?);
    }
    for (keyword, inner) in map {
        match (keyword.as_str(), inner) {
            ("enum" | "const" | "default" | "examples" | KEYWORD, _) => {}
            (
                "properties" | "patternProperties" | "dependentSchemas" | "$defs" | "definitions",
                Value::Object(named),
            ) => {
                for (key, node) in named {
                    let path = path.filter(|_| keyword == "properties").map(|path| {
                        let mut path = path.to_vec();
                        path.push(key.clone());
                        path
                    });
                    walk(schema, node, path.as_deref(), found)?;
                }
            }
            _ => walk(schema, inner, None, found)?,
        }
    }
    Ok(())
}

fn mirror(
    schema: &Schema,
    node: &Value,
    path: Option<&[String]>,
    mark: &Value,
    found: &[Mirror],
) -> Result<Mirror, HeaderFault> {
    let is_token = |name: &&str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
    };
    let Some(name) = mark.as_str().filter(is_token) else {
        return Err(HeaderFault::NotAName(mark.to_string()));
    };
    let name = name.to_owned();
    if found.iter().any(|own| own.name.eq_ignore_ascii_case(&name)) {
        return Err(HeaderFault::Twice(name));
    }
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Err(HeaderFault::OutOfReach(name));
    };
    let is_plain = |shape: &Value| match kind(shape) {
        Kind::Text | Kind::Integer | Kind::Boolean | Kind::Null => true,
        Kind::Choice => {
            shape.get("type").is_none_or(|own| own != "number")
                && choices(shape).all(is_plain_value)
        }
        Kind::Number | Kind::List | Kind::Object | Kind::Any => false,
    };
    if !schema.shapes(node).iter().all(is_plain) {
        return Err(HeaderFault::NotPlain(name));
    }
    Ok(Mirror {
        path: path.to_vec(),
        name,
    })
}

/// Text, true/false, null, or a whole number that every reader of JSON holds exactly.
fn is_plain_value(value: &Value) -> bool {
    const SAFE: u64 = (1 << 53) - 1;
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => true,
        Value::Number(_) => {
            let size = value.as_i64().map(i64::unsigned_abs).or(value.as_u64());
            size.is_some_and(|size| size <= SAFE)
        }
        Value::Array(_) | Value::Object(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{HeaderFault, mirrors};
    use serde_json::{Value, json};

    fn headers(input: &Value, arguments: Value) -> Vec<(String, Value)> {
        let mirrors = mirrors(input).unwrap_or_default();
        let Value::Object(arguments) = arguments else {
            return Vec::new();
        };
        mirrors
            .iter()
            .filter_map(|own| Some((own.header(), own.value(&arguments)?.clone())))
            .collect()
    }

    #[test]
    fn marked_arguments_are_found_at_any_depth_of_properties() {
        let input = json!({ "properties": {
            "region": { "type": "string", "x-mcp-header": "Region" },
            "page": { "properties": { "size": { "type": ["integer", "null"], "x-mcp-header": "Size" } } },
            "x-mcp-header": { "type": "string", "default": { "x-mcp-header": 1 } },
        }});
        assert_eq!(
            headers(
                &input,
                json!({ "region": "eu", "page": { "size": 5 }, "x-mcp-header": "a" })
            ),
            [
                ("mcp-param-region".to_owned(), json!("eu")),
                ("mcp-param-size".to_owned(), json!(5)),
            ]
        );
        assert_eq!(headers(&input, json!({ "region": null, "page": {} })), []);
    }

    #[test]
    fn a_definition_that_breaks_the_marking_rules_is_a_fault() {
        let marked = |name: &str, kind: &str| json!({ "type": kind, "x-mcp-header": name });
        let name = || "A".to_owned();
        for (input, fault) in [
            (
                json!({ "properties": { "a": marked("", "string") } }),
                HeaderFault::NotAName("\"\"".into()),
            ),
            (
                json!({ "properties": { "a": marked("a b", "string") } }),
                HeaderFault::NotAName("\"a b\"".into()),
            ),
            (
                json!({ "properties": { "a": marked("a", "string"), "b": marked("A", "string") } }),
                HeaderFault::Twice(name()),
            ),
            (
                json!({ "properties": { "a": marked("A", "number") } }),
                HeaderFault::NotPlain(name()),
            ),
            (
                json!({ "properties": { "a": { "type": "number", "enum": [1], "x-mcp-header": "A" } } }),
                HeaderFault::NotPlain(name()),
            ),
            (
                json!({ "properties": { "a": { "enum": [["b"]], "x-mcp-header": "A" } } }),
                HeaderFault::NotPlain(name()),
            ),
            (
                json!({ "properties": { "a": { "enum": [9_007_199_254_740_992_u64], "x-mcp-header": "A" } } }),
                HeaderFault::NotPlain(name()),
            ),
            (
                json!({ "properties": { "a": { "type": "array", "items": marked("A", "string") } } }),
                HeaderFault::OutOfReach(name()),
            ),
            (
                json!({ "properties": { "a": { "anyOf": [marked("A", "string")] } } }),
                HeaderFault::OutOfReach(name()),
            ),
            (
                json!({ "$defs": { "a": marked("A", "string") } }),
                HeaderFault::OutOfReach(name()),
            ),
        ] {
            assert_eq!(mirrors(&input).err(), Some(fault), "{input}");
        }
    }
}
