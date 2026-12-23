//! The words after a tool's name, as the `arguments` of a `tools/call`.

use crate::help::word;
use crate::schema::{
    Extra, Kind, Misfit, Root, Schema, choices, did_you_mean, extra, find, keys, kind, nearest,
    no_key, props, required, text,
};
use serde_json::{Map, Number, Value};
use std::fmt;
use std::io;

#[derive(Debug, PartialEq)]
pub enum Parsed {
    Help,
    Call(Map<String, Value>),
}

/// One thing wrong with the words. A refusal lists them all, so one more try is enough.
#[derive(Debug)]
pub enum Mistake {
    NoFlag {
        flag: String,
        near: Option<String>,
        flags: Vec<String>,
    },
    NoValue {
        flag: String,
        wants: String,
    },
    Twice(String),
    Stray(String),
    Missing {
        key: String,
        wants: String,
    },
    Misfit {
        flag: String,
        why: Misfit,
    },
    NothingPiped,
    Stdin(io::Error),
}

impl fmt::Display for Mistake {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFlag { flag, near, flags } => {
                write!(out, "there is no {flag}{}", did_you_mean("--", near))?;
                match flags.as_slice() {
                    [] => write!(out, " It takes no arguments"),
                    flags => write!(out, " It takes --{}", flags.join(" --")),
                }
            }
            Self::NoValue { flag, wants } => write!(out, "{flag} wants {wants}"),
            Self::Twice(flag) => write!(out, "{flag} was given twice"),
            Self::Stray(word) => write!(
                out,
                "{word:?} belongs to no flag; put quotes around a value that has spaces"
            ),
            Self::Missing { key, wants } => write!(out, "it needs --{key} {wants}"),
            Self::Misfit { flag, why } => write!(out, "{flag} {why}"),
            Self::NothingPiped => {
                write!(
                    out,
                    "--args - reads a JSON object from stdin, and nothing is piped in"
                )
            }
            Self::Stdin(cause) => write!(out, "stdin can't be read: {cause}"),
        }
    }
}

const WHOLE: &str = "--args";

/// Reads the words against the tool's own schema. `stdin` is asked for only by `--args -`.
pub fn parse(
    input: &Value,
    words: &[String],
    stdin: impl FnOnce() -> Result<String, Mistake>,
) -> Result<Parsed, Vec<Mistake>> {
    let schema = Schema(input);
    let root = schema.root();
    let mut line = Line {
        schema: &schema,
        root: &root,
        names: root.properties.keys().map(String::as_str).collect(),
        words: words.iter(),
        arguments: Map::new(),
        whole: None,
        tried: Vec::new(),
        mistakes: Vec::new(),
    };
    while let Some(word) = line.words.next() {
        if line.word(word) == Next::Help {
            return Ok(Parsed::Help);
        }
    }
    let Line {
        arguments,
        whole,
        tried,
        mut mistakes,
        ..
    } = line;
    let arguments = match whole {
        // Sent as written, for a service whose schema is wrong about itself.
        Some(given) => match read_whole(given, stdin) {
            Ok(mut body) => {
                body.extend(arguments);
                body
            }
            Err(mistake) => {
                mistakes.push(mistake);
                Map::new()
            }
        },
        None => {
            let missing = root
                .required
                .iter()
                .filter(|key| !arguments.contains_key(*key) && !tried.contains(key));
            mistakes.extend(missing.map(|key| Mistake::Missing {
                key: key.clone(),
                wants: word(&schema, &root.properties[key]),
            }));
            arguments
        }
    };
    if mistakes.is_empty() {
        Ok(Parsed::Call(arguments))
    } else {
        Err(mistakes)
    }
}

fn read_whole(
    given: &str,
    stdin: impl FnOnce() -> Result<String, Mistake>,
) -> Result<Map<String, Value>, Mistake> {
    let body = if given == "-" {
        stdin()?
    } else {
        given.to_owned()
    };
    let misfit = |why| Mistake::Misfit {
        flag: WHOLE.to_owned(),
        why,
    };
    match serde_json::from_str(&body) {
        Ok(Value::Object(body)) => Ok(body),
        Ok(other) => Err(misfit(Misfit::Wants {
            wants: "a JSON object".to_owned(),
            got: other.to_string(),
            near: None,
        })),
        Err(cause) => Err(misfit(Misfit::NotJson(cause))),
    }
}

#[derive(PartialEq)]
enum Next {
    Word,
    Help,
}

struct Line<'a> {
    schema: &'a Schema<'a>,
    root: &'a Root,
    names: Vec<&'a str>,
    words: std::slice::Iter<'a, String>,
    arguments: Map<String, Value>,
    whole: Option<&'a str>,
    /// Arguments given with a value that doesn't fit: wrong, but not missing.
    tried: Vec<String>,
    mistakes: Vec<Mistake>,
}

impl<'a> Line<'a> {
    fn word(&mut self, given: &'a str) -> Next {
        let (flag, inline) = match given.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (given, None),
        };
        let own = flag
            .strip_prefix("--")
            .and_then(|name| find(name, &self.names));
        match (own, flag) {
            (Some(key), _) => self.own(key, inline),
            (None, "--help" | "-h") => return Next::Help,
            (None, WHOLE | "-a") => match inline.or_else(|| self.next_word()) {
                None => self.mistakes.push(Mistake::NoValue {
                    flag: WHOLE.to_owned(),
                    wants: "a JSON object, or - to read one from stdin".to_owned(),
                }),
                Some(_) if self.whole.is_some() => {
                    self.mistakes.push(Mistake::Twice(WHOLE.to_owned()));
                }
                Some(body) => self.whole = Some(body),
            },
            (None, _) if flag.len() > 1 && flag.starts_with('-') && !is_number(given) => {
                // Its value goes with it, or it would be reported as a second mistake.
                let value = self.words.as_slice().first();
                if inline.is_none() && value.is_some_and(|next| !next.starts_with('-')) {
                    self.words.next();
                }
                self.mistakes.push(Mistake::NoFlag {
                    flag: flag.to_owned(),
                    near: nearest(flag.trim_start_matches('-'), &self.names),
                    flags: self.names.iter().map(|&name| name.to_owned()).collect(),
                });
            }
            (None, _) => match self.root.required.as_slice() {
                [only] if !self.arguments.contains_key(only) && !self.tried.contains(only) => {
                    self.put(only, given);
                }
                _ => self.mistakes.push(Mistake::Stray(given.to_owned())),
            },
        }
        Next::Word
    }

    fn next_word(&mut self) -> Option<&'a str> {
        self.words.next().map(String::as_str)
    }

    fn own(&mut self, key: &str, inline: Option<&'a str>) {
        let schema = &self.root.properties[key];
        let shapes = self.schema.shapes(schema);
        let switch = shapes.iter().any(|shape| kind(shape) == Kind::Boolean)
            && shapes.iter().all(|shape| kind(shape) != Kind::Text);
        let given = match inline {
            Some(value) => Some(value),
            None if switch => {
                let said = self.words.as_slice().first().map(String::as_str);
                match said.filter(|next| matches!(*next, "true" | "false" | "null")) {
                    Some(_) => self.next_word(),
                    None => Some("true"),
                }
            }
            None => self.next_word(),
        };
        match given {
            Some(given) => self.put(key, given),
            None => {
                self.tried.push(key.to_owned());
                self.mistakes.push(Mistake::NoValue {
                    flag: format!("--{key}"),
                    wants: word(self.schema, schema),
                });
            }
        }
    }

    fn put(&mut self, key: &str, given: &str) {
        let schema = &self.root.properties[key];
        let read = read(self.schema, given, schema)
            .and_then(|value| self.schema.check(&value, schema).map(|()| value));
        let value = match read {
            Ok(value) => value,
            Err(why) => {
                self.tried.push(key.to_owned());
                return self.mistakes.push(Mistake::Misfit {
                    flag: format!("--{key}"),
                    why,
                });
            }
        };
        // A flag given again adds to a list, and is a mistake for anything else.
        match (self.arguments.get_mut(key), value) {
            (None, value) => {
                self.arguments.insert(key.to_owned(), value);
            }
            (Some(Value::Array(have)), Value::Array(more)) => have.extend(more),
            (Some(have), more) => {
                let mut list = match have {
                    Value::Array(have) => have.clone(),
                    ref one => vec![(*one).clone()],
                };
                list.push(more);
                let list = Value::Array(list);
                let takes_a_list = |shape: &Value| kind(shape) == Kind::List;
                if self.schema.shapes(schema).iter().any(takes_a_list)
                    && self.schema.check(&list, schema).is_ok()
                {
                    *have = list;
                } else {
                    self.mistakes.push(Mistake::Twice(format!("--{key}")));
                }
            }
        }
    }
}

/// A number as JSON writes it, or `None` when this type would change it.
fn number(given: &str) -> Option<Number> {
    let number: Number = serde_json::from_str(given).ok()?;
    if given.trim() != given {
        return None;
    }
    let whole = !given.contains(['.', 'e', 'E']);
    (!(whole && number.is_f64())).then_some(number)
}

fn is_number(given: &str) -> bool {
    number(given).is_some()
}

/// One value from its words. What a schema allows decides how they read: `12` is a number for a
/// number and text for text. Where both are allowed, only what JSON would call a number is one.
pub fn read(schema: &Schema, given: &str, wanted: &Value) -> Result<Value, Misfit> {
    let shapes = schema.shapes(wanted);
    let has = |wanted: Kind| shapes.iter().any(|shape| kind(shape) == wanted);
    let listed: Vec<&Value> = shapes.iter().flat_map(choices).collect();
    if let Some(&choice) = listed.iter().find(|choice| text(choice) == given) {
        return Ok(choice.clone());
    }
    let any = has(Kind::Any);
    if given == "null" && (any || has(Kind::Null)) {
        return Ok(Value::Null);
    }
    let mut why = None;
    if given.starts_with(['{', '[']) && (has(Kind::Object) || has(Kind::List) || any) {
        match serde_json::from_str(given) {
            Ok(value) => return Ok(value),
            Err(cause) if given.starts_with('{') => why = Some(Misfit::NotJson(cause)),
            Err(_bracketed_words) => {}
        }
    }
    if let Some(number) = number(given)
        && (any || has(Kind::Number) || (has(Kind::Integer) && !number.is_f64()))
    {
        return Ok(Value::Number(number));
    }
    if let Ok(said) = given.parse::<bool>()
        && (any || has(Kind::Boolean))
    {
        return Ok(Value::Bool(said));
    }
    for shape in shapes.iter().filter(|shape| kind(shape) == Kind::Object) {
        if !keyed(given, shape) {
            why = why.or_else(|| wrong_key(given, shape));
            continue;
        }
        let object = pairs(schema, given, shape);
        match object.and_then(|value| schema.check(&value, shape).map(|()| value)) {
            Ok(value) => return Ok(value),
            Err(reason) => why = why.or(Some(reason)),
        }
    }
    let string = has(Kind::Text);
    for list in shapes
        .iter()
        .filter(|shape| kind(shape) == Kind::List && !string)
    {
        let items = list.get("items").unwrap_or(&Value::Null);
        let inner = schema.shapes(items);
        let one = |shape: &Value| match kind(shape) {
            Kind::Object => keyed(given, shape),
            Kind::List => true,
            _ => false,
        };
        if inner.iter().any(one) {
            return read(schema, given, items).map(|one| Value::Array(vec![one]));
        }
        if inner.iter().any(|shape| kind(shape) != Kind::Object) {
            let words = split(given);
            return words.iter().map(|one| read(schema, one, items)).collect();
        }
        why = why.or_else(|| inner.iter().find_map(|shape| wrong_key(given, shape)));
    }
    if string || any {
        return Ok(Value::String(given.to_owned()));
    }
    let listed: Vec<String> = listed.into_iter().map(text).collect();
    let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
    Err(why.unwrap_or_else(|| Misfit::Wants {
        wants: word(schema, wanted),
        got: format!("{given:?}"),
        near: nearest(given, &listed),
    }))
}

/// Whether the words start as `key=` for one of the object's own keys, or any key if it's open.
fn keyed(given: &str, object: &Value) -> bool {
    let names = keys(object);
    match given.split_once('=') {
        Some((key, _)) if find(key.trim(), &names).is_some() => true,
        Some(_) => !matches!(extra(object), Extra::None) && named(given),
        None => false,
    }
}

fn wrong_key(given: &str, object: &Value) -> Option<Misfit> {
    let (key, _) = given.split_once('=').filter(|_| named(given))?;
    Some(no_key(key.trim(), &keys(object)))
}

/// `word=` at the start, which is what makes a comma end the value before it.
fn named(rest: &str) -> bool {
    let of_a_key = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    rest.split_once('=').is_some_and(|(key, _)| {
        let key = key.trim_start();
        !key.is_empty() && key.chars().all(of_a_key)
    })
}

/// `column=status,op=in,values=open,closed`: a comma ends a value only when `word=` follows it.
fn pairs(schema: &Schema, given: &str, object: &Value) -> Result<Value, Misfit> {
    let names = keys(object);
    let mut out = Map::new();
    let mut rest = given;
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else {
            return Err(Misfit::NotPair(rest.to_owned()));
        };
        let key = key.trim();
        let name = find(key, &names).unwrap_or(key);
        let own = object.get("properties").and_then(|named| named.get(name));
        let wanted = match (own, extra(object)) {
            (Some(own), _) => own,
            (None, Extra::Of(more)) => more,
            (None, Extra::Any) => &Value::Null,
            (None, Extra::None) => return Err(no_key(key, &names)),
        };
        if out.contains_key(name) {
            return Err(Misfit::KeyTwice(name.to_owned()));
        }
        let (taken, left) = take(after);
        let shapes = schema.shapes(wanted);
        let is_text = shapes.iter().any(|shape| kind(shape) == Kind::Text);
        let value = match taken {
            Taken::Quoted(value) if is_text => Value::String(value.to_owned()),
            Taken::Quoted(value) | Taken::Bare(value) => {
                read(schema, value, wanted).map_err(|why| Misfit::Inside {
                    key: name.to_owned(),
                    why: Box::new(why),
                })?
            }
        };
        out.insert(name.to_owned(), value);
        rest = left;
    }
    // A fixed value the service insists on is filled in.
    for (key, wanted) in props(object).filter(|(key, _)| required(object).contains(&key.as_str())) {
        if let (None, [only]) = (out.get(key), schema.shapes(wanted).as_slice())
            && let (Some(fixed), None) = (choices(only).next(), choices(only).nth(1))
        {
            out.insert(key.clone(), fixed.clone());
        }
    }
    Ok(Value::Object(out))
}

enum Taken<'a> {
    Quoted(&'a str),
    Bare(&'a str),
}

/// One value off the front of `value,key=...`, and what follows its comma.
fn take(after: &str) -> (Taken<'_>, &str) {
    if let Some(open) = after.strip_prefix('"') {
        if let Some((value, rest)) = open.split_once("\",") {
            return (Taken::Quoted(value), rest);
        }
        if let Some(value) = open.strip_suffix('"') {
            return (Taken::Quoted(value), "");
        }
    }
    let end = after
        .match_indices(',')
        .find(|(at, _)| named(&after[at + 1..]));
    match end {
        Some((at, _)) => (Taken::Bare(&after[..at]), &after[at + 1..]),
        None => (Taken::Bare(after), ""),
    }
}

/// `a,b,"c, d"`, as `gh --label` reads it.
fn split(given: &str) -> Vec<String> {
    let given = given
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(given);
    if given.is_empty() {
        return Vec::new();
    }
    let (mut out, mut one, mut quoted) = (Vec::new(), String::new(), false);
    for c in given.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut one)),
            c => one.push(c),
        }
    }
    out.push(one);
    out.iter().map(|one| one.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::{Mistake, Parsed, parse};
    use serde_json::{Value, json};

    fn tool() -> Value {
        json!({
            "type": "object",
            "properties": {
                "state": { "enum": ["open", "closed", "all"] },
                "limit": { "type": "integer" },
                "ratio": { "type": "number" },
                "draft": { "type": "boolean" },
                "query": { "type": "string" },
                "labels": { "type": "array", "items": { "type": "string" } },
                "ids": { "type": "array", "items": { "type": "integer" } },
                "repo": { "anyOf": [
                    { "type": "string" },
                    { "type": "array", "items": { "type": "string" } },
                ] },
                "id": { "type": ["string", "integer"] },
                "parent": { "type": ["string", "null"] },
                "value": {},
                "env": { "type": "object", "additionalProperties": { "type": "integer" } },
                "filters": { "type": "array", "items": { "$ref": "#/$defs/filter" } },
                "order_by": { "type": "string" },
            },
            "$defs": { "filter": {
                "type": "object",
                "properties": {
                    "kind": { "const": "column" },
                    "column": { "type": "string" },
                    "op": { "enum": ["eq", "in"] },
                    "value": { "type": "string" },
                    "values": { "type": "array", "items": { "type": "string" } },
                },
                "required": ["kind", "column", "op"],
                "additionalProperties": false,
            } },
        })
    }

    fn read(input: &Value, words: &[&str], stdin: Option<&str>) -> Result<Value, String> {
        let words: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
        let stdin = || stdin.map(str::to_owned).ok_or(Mistake::NothingPiped);
        match parse(input, &words, stdin) {
            Ok(Parsed::Call(arguments)) => Ok(Value::Object(arguments)),
            Ok(Parsed::Help) => Ok(json!("help")),
            Err(mistakes) => Err(mistakes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")),
        }
    }

    #[test]
    fn each_form_the_help_teaches_reads_as_the_arguments_it_means() {
        let cases: &[(&[&str], Value)] = &[
            (
                &["--state", "open", "--limit=5"],
                json!({ "state": "open", "limit": 5 }),
            ),
            (
                &["--ratio", "0.5", "--draft"],
                json!({ "ratio": 0.5, "draft": true }),
            ),
            (&["--draft", "false"], json!({ "draft": false })),
            (
                &["--labels", "bug,\"a, b\""],
                json!({ "labels": ["bug", "a, b"] }),
            ),
            (
                &["--labels", "bug", "--labels", "x"],
                json!({ "labels": ["bug", "x"] }),
            ),
            (&["--labels", ""], json!({ "labels": [] })),
            (&["--ids", "1,2"], json!({ "ids": [1, 2] })),
            (&["--repo", "a/b"], json!({ "repo": "a/b" })),
            (
                &["--repo", "a/b", "--repo", "c/d"],
                json!({ "repo": ["a/b", "c/d"] }),
            ),
            (
                &["--orderBy", "x", "--query=--x"],
                json!({ "order_by": "x", "query": "--x" }),
            ),
            (&["--env", "A=1,B=2"], json!({ "env": { "A": 1, "B": 2 } })),
            (
                &[
                    "--filters",
                    "column=status,op=in,values=open,closed",
                    "--filters",
                    "column=a,op=eq,value=\"x,y=z\"",
                ],
                json!({ "filters": [
                    { "column": "status", "op": "in", "values": ["open", "closed"], "kind": "column" },
                    { "column": "a", "op": "eq", "value": "x,y=z", "kind": "column" },
                ] }),
            ),
            (
                &["--filters", r#"[{"kind":"column","column":"a","op":"eq"}]"#],
                json!({ "filters": [{ "kind": "column", "column": "a", "op": "eq" }] }),
            ),
            (
                &["--args", r#"{"limit":1,"new":2}"#, "--limit", "3"],
                json!({ "limit": 3, "new": 2 }),
            ),
            (&["--limit", "x", "--help"], json!("help")),
        ];
        for (words, wanted) in cases {
            assert_eq!(read(&tool(), words, None).as_ref(), Ok(wanted), "{words:?}");
        }
    }

    #[test]
    fn text_that_looks_like_a_number_stays_text_unless_it_is_one() {
        for (words, wanted) in [
            (["--id", "02134"], json!({ "id": "02134" })),
            (["--id", "+15550100"], json!({ "id": "+15550100" })),
            (["--id", " 12"], json!({ "id": " 12" })),
            (["--id", "12"], json!({ "id": 12 })),
            (
                ["--id", "12345678901234567890123"],
                json!({ "id": "12345678901234567890123" }),
            ),
            (
                ["--value", "12345678901234567890123"],
                json!({ "value": "12345678901234567890123" }),
            ),
            (
                ["--limit", "18446744073709551615"],
                json!({ "limit": u64::MAX }),
            ),
            (["--query", "12"], json!({ "query": "12" })),
            (["--query", "null"], json!({ "query": "null" })),
            (["--parent", "null"], json!({ "parent": null })),
            (["--value", "null"], json!({ "value": null })),
        ] {
            assert_eq!(read(&tool(), &words, None), Ok(wanted), "{words:?}");
        }
        assert_eq!(
            read(&tool(), &["--limit", "12345678901234567890123"], None),
            Err("--limit wants INT, got \"12345678901234567890123\"".to_owned())
        );
        // A float would round it.
        assert_eq!(
            read(&tool(), &["--ratio", "12345678901234567890123"], None),
            Err("--ratio wants NUMBER, got \"12345678901234567890123\"".to_owned())
        );
    }

    #[test]
    fn the_only_required_argument_is_also_a_bare_word() {
        let input = json!({
            "properties": { "table": { "type": "string" }, "limit": { "type": "integer" } },
            "required": ["table"],
        });
        let ok = |words: &[&str]| read(&input, words, None);
        assert_eq!(
            ok(&["orders", "--limit", "1"]),
            Ok(json!({ "table": "orders", "limit": 1 }))
        );
        assert_eq!(ok(&["-5"]), Ok(json!({ "table": "-5" })));
        assert_eq!(
            ok(&["big", "orders"]),
            Err("\"orders\" belongs to no flag; put quotes around a value that has spaces".into())
        );
        assert_eq!(ok(&[]), Err("it needs --table TEXT".into()));
    }

    #[test]
    fn a_refusal_names_every_mistake_and_the_nearest_right_name() {
        let flags = "It takes --state --limit --ratio --draft --query --labels --ids --repo --id \
                     --parent --value --env --filters --order_by";
        for (words, said) in [
            (
                &["--lables", "bug", "--limit", "ten", "--state", "opne"][..],
                format!(
                    "there is no --lables; did you mean --labels? {flags}\n\
                     --limit wants INT, got \"ten\"\n\
                     --state wants open|closed|all, got \"opne\"; did you mean open?"
                ),
            ),
            (&["--limit", "1", "--limit", "2"], "--limit was given twice".into()),
            (&["--value", "1", "--value", "2"], "--value was given twice".into()),
            (&["--limit"], "--limit wants INT".into()),
            (
                &["--filters", "colum=a,op=eq"],
                "--filters has no colum; did you mean column? It takes kind, column, op, value, values".into(),
            ),
            (&["--filters", "column=a"], "--filters needs op".into()),
            (
                &["--filters", "column=a,op=eq,op=in"],
                "--filters has op twice; put quotes around a value that holds op=".into(),
            ),
            (
                &["--filters", "column=\"a\",junk"],
                "--filters wants key=value, got \"junk\"".into(),
            ),
            (&["--env", "A=x"], "--env A: wants INT, got \"x\"".into()),
            (
                &["--env", "{\"A\":"],
                "--env isn't valid JSON: EOF while parsing a value at line 1 column 5".into(),
            ),
            (&["--args", "[1]"], "--args wants a JSON object, got [1]".into()),
            (
                &["--args", "-"],
                "--args - reads a JSON object from stdin, and nothing is piped in".into(),
            ),
        ] {
            assert_eq!(read(&tool(), words, None), Err(said), "{words:?}");
        }
        assert_eq!(
            read(&tool(), &["--args", "-"], Some("{\"a\":1}")),
            Ok(json!({ "a": 1 }))
        );
    }
}
