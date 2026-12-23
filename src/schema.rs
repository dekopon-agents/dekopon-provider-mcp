//! A tool's input schema, read the way a command line needs it. JSON Schema is open-ended, so what
//! this doesn't know it lets through: the service has the last word.

use serde_json::{Map, Value, json};
use std::fmt;

/// Kept whole because `$ref` points back into it.
pub struct Schema<'a>(pub &'a Value);

/// The top level of an input schema: every argument a call may carry, and those it must.
pub struct Root {
    pub properties: Map<String, Value>,
    pub required: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Choice,
    Null,
    Boolean,
    Integer,
    Number,
    Text,
    List,
    Object,
    Any,
}

/// What an object takes beyond the names it lists.
pub enum Extra<'a> {
    None,
    Any,
    Of(&'a Value),
}

/// Why a value doesn't fit its schema.
#[derive(Debug)]
pub enum Misfit {
    Wants {
        wants: String,
        got: String,
        near: Option<String>,
    },
    Needs(String),
    NoKey {
        key: String,
        near: Option<String>,
        keys: Vec<String>,
    },
    KeyTwice(String),
    NotPair(String),
    NotJson(serde_json::Error),
    Inside {
        key: String,
        why: Box<Misfit>,
    },
}

impl fmt::Display for Misfit {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wants { wants, got, near } => {
                write!(out, "wants {wants}, got {got}")?;
                match near {
                    Some(_) => out.write_str(&did_you_mean("", near)),
                    None => Ok(()),
                }
            }
            Self::Needs(key) => write!(out, "needs {key}"),
            Self::NoKey { key, near, keys } => write!(
                out,
                "has no {key}{} It takes {}",
                did_you_mean("", near),
                keys.join(", ")
            ),
            Self::KeyTwice(key) => write!(
                out,
                "has {key} twice; put quotes around a value that holds {key}="
            ),
            Self::NotPair(got) => write!(out, "wants key=value, got {got:?}"),
            Self::NotJson(cause) => write!(out, "isn't valid JSON: {cause}"),
            Self::Inside { key, why } => write!(out, "{key}: {why}"),
        }
    }
}

/// Ends a sentence: with the nearest right name when there is one, or with a full stop.
pub fn did_you_mean(prefix: &str, near: &Option<String>) -> String {
    match near {
        Some(near) => format!("; did you mean {prefix}{near}?"),
        None => ".".to_owned(),
    }
}

pub fn kind(schema: &Value) -> Kind {
    if schema.get("enum").is_some() {
        return Kind::Choice;
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("null") => Kind::Null,
        Some("boolean") => Kind::Boolean,
        Some("integer") => Kind::Integer,
        Some("number") => Kind::Number,
        Some("string") => Kind::Text,
        Some("array") => Kind::List,
        Some("object") => Kind::Object,
        Some(_) => Kind::Any,
        None if schema.get("properties").is_some() => Kind::Object,
        None if schema.get("items").is_some() => Kind::List,
        None => Kind::Any,
    }
}

pub fn props(schema: &Value) -> impl Iterator<Item = (&String, &Value)> {
    let named = schema.get("properties").and_then(Value::as_object);
    named.into_iter().flatten()
}

pub fn keys(schema: &Value) -> Vec<&str> {
    props(schema).map(|(key, _)| key.as_str()).collect()
}

pub fn required(schema: &Value) -> Vec<&str> {
    let names = schema.get("required").and_then(Value::as_array);
    names
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

pub fn choices(schema: &Value) -> impl Iterator<Item = &Value> {
    let listed = schema.get("enum").and_then(Value::as_array);
    listed.into_iter().flatten()
}

pub fn extra(schema: &Value) -> Extra<'_> {
    match schema.get("additionalProperties") {
        Some(more @ Value::Object(_)) => Extra::Of(more),
        Some(Value::Bool(true)) => Extra::Any,
        _ if schema.get("patternProperties").is_some() => Extra::Any,
        None if props(schema).next().is_none() => Extra::Any,
        _ => Extra::None,
    }
}

/// A value as a person types it: a string without its quotes.
pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The service's own spelling first; `order-by` and `orderBy` also find `order_by` when only one
/// name fits.
pub fn find<'n>(want: &str, names: &[&'n str]) -> Option<&'n str> {
    if let Some(exact) = names.iter().find(|name| **name == want) {
        return Some(exact);
    }
    let mut near = names.iter().filter(|name| plain(name) == plain(want));
    match (near.next(), near.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

pub fn nearest(want: &str, names: &[&str]) -> Option<String> {
    names
        .iter()
        .map(|name| (strsim::jaro_winkler(&plain(want), &plain(name)), name))
        .filter(|(score, _)| *score > 0.8)
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, name)| (*name).to_owned())
}

/// `branch` laid over `base`, as when both sides of an `allOf` hold.
fn overlay(base: &Value, branch: &Value) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    for (key, value) in branch.as_object().into_iter().flatten() {
        match (key.as_str(), out.get_mut(key), value) {
            ("properties", Some(Value::Object(have)), Value::Object(more)) => {
                have.extend(more.clone());
            }
            ("required", Some(Value::Array(have)), Value::Array(more)) => {
                have.extend(more.iter().cloned());
            }
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(out)
}

/// How far references and unions are followed: past any published schema, short of a loop.
const DEEPEST: usize = 16;

impl Schema<'_> {
    /// Every single-typed shape a value may take, with references, unions and type lists opened
    /// up. Never empty.
    pub fn shapes(&self, schema: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        self.open(schema, 0, &mut out);
        if out.is_empty() {
            out.push(json!({}));
        }
        out
    }

    fn open(&self, schema: &Value, depth: usize, out: &mut Vec<Value>) {
        let Some(map) = schema.as_object().filter(|_| depth < DEEPEST) else {
            return out.push(json!({}));
        };
        let without = |key: &str| {
            let mut rest = map.clone();
            rest.shift_remove(key);
            Value::Object(rest)
        };
        if let Some(target) = map.get("$ref").and_then(Value::as_str) {
            let rest = without("$ref");
            let found = target
                .strip_prefix('#')
                .and_then(|path| self.0.pointer(path));
            let whole = found.map_or_else(|| rest.clone(), |target| overlay(target, &rest));
            return self.open(&whole, depth + 1, out);
        }
        if let Some(parts) = map.get("allOf").and_then(Value::as_array) {
            let mut wholes = vec![without("allOf")];
            for part in parts {
                let mut opened = Vec::new();
                self.open(part, depth + 1, &mut opened);
                wholes = wholes
                    .iter()
                    .flat_map(|whole| opened.iter().map(|part| overlay(whole, part)))
                    .collect();
            }
            for whole in &wholes {
                self.open(whole, depth + 1, out);
            }
            return;
        }
        for key in ["anyOf", "oneOf"] {
            if let Some(branches) = map.get(key).and_then(Value::as_array) {
                let rest = without(key);
                for branch in branches {
                    self.open(&overlay(&rest, branch), depth + 1, out);
                }
                return;
            }
        }
        if let Some(only) = map.get("const") {
            return out.push(overlay(&without("const"), &json!({ "enum": [only] })));
        }
        let types = map.get("type").and_then(Value::as_array);
        if let Some(types) = types.filter(|_| kind(schema) != Kind::Choice) {
            out.extend(
                types
                    .iter()
                    .map(|one| overlay(schema, &json!({ "type": one }))),
            );
            return;
        }
        out.push(schema.clone());
    }

    /// A union at the top level takes any branch's arguments and needs only those every branch
    /// needs, so a call the service would accept is never refused here.
    pub fn root(&self) -> Root {
        let mut root: Option<Root> = None;
        for shape in self.shapes(self.0) {
            let needs: Vec<String> = required(&shape).into_iter().map(str::to_owned).collect();
            let named = props(&shape).map(|(key, value)| (key.clone(), value.clone()));
            match &mut root {
                None => {
                    root = Some(Root {
                        properties: named.collect(),
                        required: needs,
                    });
                }
                Some(root) => {
                    for (key, value) in named {
                        root.properties.entry(key).or_insert(value);
                    }
                    root.required.retain(|key| needs.contains(key));
                }
            }
        }
        let mut root = root.unwrap_or(Root {
            properties: Map::new(),
            required: Vec::new(),
        });
        let mut seen = Vec::new();
        root.required.retain(|key| {
            let new = root.properties.contains_key(key) && !seen.contains(key);
            seen.push(key.clone());
            new
        });
        root
    }

    /// Whether a value fits, down to names inside nested objects.
    pub fn check(&self, value: &Value, schema: &Value) -> Result<(), Misfit> {
        let mut inner = None;
        for shape in self.shapes(schema) {
            match self.check_one(value, &shape) {
                Fit::Yes => return Ok(()),
                // The value has the right type, so this reason is the useful one.
                Fit::Inside(why) => inner = inner.or(Some(why)),
                Fit::No => {}
            }
        }
        Err(inner.unwrap_or_else(|| Misfit::Wants {
            wants: crate::help::word(self, schema),
            got: value.to_string(),
            near: None,
        }))
    }

    fn check_one(&self, value: &Value, shape: &Value) -> Fit {
        let fits = match kind(shape) {
            Kind::Choice => choices(shape).any(|choice| choice == value),
            Kind::Null => value.is_null(),
            Kind::Boolean => value.is_boolean(),
            Kind::Integer => value.is_i64() || value.is_u64(),
            Kind::Number => value.is_number(),
            Kind::Text => value.is_string(),
            Kind::List => value.is_array(),
            Kind::Object => value.is_object(),
            Kind::Any => return Fit::Yes,
        };
        if !fits {
            return Fit::No;
        }
        let inside = match (value, shape.get("items")) {
            (Value::Array(list), Some(items)) => {
                list.iter().try_for_each(|one| self.check(one, items))
            }
            (Value::Object(map), _) => self.check_object(map, shape),
            _ => Ok(()),
        };
        inside.map_or_else(Fit::Inside, |()| Fit::Yes)
    }

    fn check_object(&self, map: &Map<String, Value>, shape: &Value) -> Result<(), Misfit> {
        if let Some(missing) = required(shape)
            .into_iter()
            .find(|key| !map.contains_key(*key))
        {
            return Err(Misfit::Needs(missing.to_owned()));
        }
        for (key, value) in map {
            let schema = match (
                shape.get("properties").and_then(|named| named.get(key)),
                extra(shape),
            ) {
                (Some(own), _) => own,
                (None, Extra::Of(more)) => more,
                (None, Extra::Any) => continue,
                (None, Extra::None) => return Err(no_key(key, &keys(shape))),
            };
            self.check(value, schema).map_err(|why| Misfit::Inside {
                key: key.clone(),
                why: Box::new(why),
            })?;
        }
        Ok(())
    }
}

enum Fit {
    Yes,
    No,
    Inside(Misfit),
}

pub fn no_key(key: &str, keys: &[&str]) -> Misfit {
    Misfit::NoKey {
        key: key.to_owned(),
        near: nearest(key, keys),
        keys: keys.iter().map(|&key| key.to_owned()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, Schema, kind, nearest};
    use serde_json::{Value, json};

    fn fits(schema: &Value, value: &Value) -> Result<(), String> {
        Schema(schema)
            .check(value, schema)
            .map_err(|why| why.to_string())
    }

    #[test]
    fn a_top_level_union_needs_only_what_every_branch_needs() {
        let either = json!({
            "type": "object",
            "properties": { "id": { "type": "integer" }, "name": { "type": "string" } },
            "oneOf": [{ "required": ["org", "id"] }, { "required": ["org", "name"] }],
        });
        let root = Schema(&either).root();
        assert_eq!(root.properties.keys().collect::<Vec<_>>(), ["id", "name"]);
        assert!(root.required.is_empty(), "org names no argument");

        let shared = json!({ "anyOf": [
            { "properties": { "a": {}, "b": {} }, "required": ["a", "b"] },
            { "properties": { "a": {}, "c": {} }, "required": ["a", "c"] },
        ]});
        let root = Schema(&shared).root();
        assert_eq!(root.properties.keys().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(root.required, ["a"]);
    }

    #[test]
    fn schemas_that_loop_or_hold_no_branch_still_open() {
        for schema in [
            json!({ "$ref": "#" }),
            json!({ "allOf": [{ "$ref": "#" }] }),
            json!({ "anyOf": [] }),
            json!({ "type": [] }),
            json!(true),
            Value::Null,
        ] {
            assert_eq!(kind(&Schema(&schema).shapes(&schema)[0]), Kind::Any);
            assert!(Schema(&schema).root().properties.is_empty());
        }
    }

    #[test]
    fn both_sides_of_an_all_of_hold_with_every_alternative_kept() {
        let schema = json!({ "allOf": [
            { "anyOf": [{ "type": "string" }, { "type": "integer" }] },
            { "description": "an id" },
        ]});
        assert_eq!(fits(&schema, &json!("a")), Ok(()));
        assert_eq!(fits(&schema, &json!(1)), Ok(()));
        assert!(fits(&schema, &json!(true)).is_err());
    }

    #[test]
    fn an_object_open_by_pattern_takes_any_name() {
        let schema = json!({
            "type": "object",
            "patternProperties": { "^x": { "type": "string" } },
            "additionalProperties": false,
        });
        assert_eq!(fits(&schema, &json!({ "xa": "1" })), Ok(()));
        let closed = json!({ "type": "object", "additionalProperties": false });
        assert!(fits(&closed, &json!({ "xa": "1" })).is_err());
    }

    #[test]
    fn a_far_name_is_not_suggested() {
        assert_eq!(
            nearest("colums", &["columns", "limit"]),
            Some("columns".into())
        );
        assert_eq!(nearest("zebra", &["columns", "limit"]), None);
    }
}
