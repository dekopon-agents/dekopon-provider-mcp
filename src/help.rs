//! What an agent reads: the services, one service's tools, one tool's arguments.

use crate::mirror::HeaderFault;
use crate::schema::{Kind, Root, Schema, choices, extra, kind, props, required, text};
use crate::settings::Service;
use crate::wire::{Listing, Tool};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub fn services(services: &BTreeMap<String, Service>) -> String {
    let Some((first, service)) = services.first_key_value() else {
        return "No MCP services are set up. An operator lists them in this provider's settings.\n"
            .to_owned();
    };
    let command = service.command(first);
    let width = services.keys().map(String::len).max().unwrap_or_default();
    let mut out = format!(
        "{}. `{command}` lists its tools, `{command} --search WORDS` finds one, \
         `{command} TOOL --help` shows its arguments.\n\n",
        count(services.len(), "MCP service"),
    );
    for (name, service) in services {
        let about = one_line(&service.about);
        out += &format!("{name:width$}  {about}");
        if service.secret.is_some() {
            let end = if about.ends_with('.') { "" } else { "." };
            out += &format!("{end} It needs a login: `{} ...`", service.command(name));
        }
        out.push('\n');
    }
    out
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first sentences of a description, or as many words as fit.
fn opening(text: &str) -> String {
    let text = one_line(text);
    let start = &text[..text.floor_char_boundary(110)];
    if start.len() == text.len() {
        return text;
    }
    match start.rfind(". ").filter(|end| *end > 40) {
        Some(end) => start[..=end].to_owned(),
        None => format!(
            "{}...",
            start.rsplit_once(' ').map_or(start, |(cut, _)| cut)
        ),
    }
}

/// The service's own claim, or `?` when it makes none.
fn effect(tool: &Tool) -> &'static str {
    match tool.annotations.as_ref().and_then(|own| own.read_only_hint) {
        Some(true) => "read ",
        Some(false) => "write",
        None => "?    ",
    }
}

fn line(tool: &Tool) -> String {
    let about = tool.description.as_deref().or(tool.title.as_deref());
    let about = opening(about.unwrap_or_default());
    format!("{} {}  {about}", effect(tool), tool.name)
        .trim_end()
        .to_owned()
        + "\n"
}

/// One line a tool, so `grep` works on it.
pub fn tools(service: &str, command: &str, listing: &Listing) -> String {
    let mut out = format!(
        "{service} has {}. `{command} TOOL --help` shows one, `{command} --search WORDS` \
         finds one. `?` means the service doesn't say whether a tool writes.\n\n",
        count(listing.tools.len(), "tool"),
    );
    out.extend(listing.tools.iter().map(line));
    out.extend(listing.left_out.iter().map(left_out));
    out
}

fn left_out((tool, fault): &(Tool, HeaderFault)) -> String {
    let name = &tool.name;
    format!("left out: {name}, whose definition breaks MCP's rules: {fault}\n")
}

const BEST: usize = 15;

/// The tools that hold the words, the best match first. A word in the name counts most.
pub fn search(service: &str, command: &str, listing: &Listing, wanted: &str) -> String {
    let words: Vec<String> = wanted.split_whitespace().map(str::to_lowercase).collect();
    let mut hits: Vec<(usize, &Tool)> = listing
        .tools
        .iter()
        .map(|tool| (score(tool, &words), tool))
        .filter(|(score, _)| *score > 0)
        .collect();
    hits.sort_by_key(|(score, _)| Reverse(*score));
    if hits.is_empty() {
        let mut out = format!(
            "None of {service}'s {} matches {wanted:?}. `{command}` lists them.\n",
            count(listing.tools.len(), "tool"),
        );
        out.extend(
            listing
                .left_out
                .iter()
                .filter(|(tool, _)| score(tool, &words) > 0)
                .map(left_out),
        );
        return out;
    }
    let mut out = format!(
        "{} of {service}'s {} match, best first{}. `{command} TOOL --help` shows one.\n\n",
        hits.len(),
        count(listing.tools.len(), "tool"),
        if hits.len() > BEST {
            format!("; the first {BEST} are here, and more words narrow it")
        } else {
            String::new()
        },
    );
    out.extend(hits.iter().take(BEST).map(|(_, tool)| line(tool)));
    out
}

fn score(tool: &Tool, words: &[String]) -> usize {
    let name = tool.name.to_lowercase();
    let mut rest = [&tool.title, &tool.description]
        .into_iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>();
    for (key, schema) in props(&tool.input_schema) {
        rest.push(key.clone());
        rest.extend(about(schema));
    }
    let rest = rest.join(" ").to_lowercase();
    words
        .iter()
        .map(|word| {
            3 * usize::from(name.contains(word.as_str()))
                + usize::from(rest.contains(word.as_str()))
        })
        .sum()
}

fn about(schema: &Value) -> Option<String> {
    schema
        .get("description")
        .and_then(Value::as_str)
        .map(one_line)
}

pub fn tool(command: &str, tool: &Tool) -> String {
    let schema = Schema(&tool.input_schema);
    let forms = schema.forms();
    let forms: Vec<&Value> = forms.iter().collect();
    let root = Root::of(&forms);
    let name = &tool.name;
    let is_required = |key: &String| root.required.contains(key);
    let mut usage = format!("{command} {name}");
    let ways = ways(&schema, &root, &forms);
    let in_ways = |key: &String| ways.iter().any(|way| way.contains(&format!("--{key} ")));
    for key in root.required.iter().filter(|key| !in_ways(key)) {
        let wants = word(&schema, &root.properties[key]);
        usage += &match root.required.as_slice() {
            [_only] if !wants.contains(['=', ' ', '{']) => format!(" {}", key.to_uppercase()),
            _ => format!(" --{key} {wants}"),
        };
    }
    if root.properties.len() > root.required.len() {
        usage += " [flags]";
    }
    let about_tool = tool.description.as_deref().unwrap_or(name).trim();
    if !ways.is_empty() {
        usage += "\nand all of one of these lines:";
        usage.extend(ways.iter().map(|way| format!("\n  {way}")));
    }
    let mut out = format!("{about_tool}\n\n{usage}\n\n");
    let (must, may): (Vec<_>, Vec<_>) = root
        .properties
        .iter()
        .partition(|(key, _)| is_required(key));
    for (key, own) in must.into_iter().chain(may) {
        out += &argument(&schema, key, own, is_required(key));
    }
    let short_only = root.properties.contains_key("args");
    out += &format!(
        "  -a{} JSON|-\n      all arguments at once as a JSON object, sent unchecked; - reads stdin\n",
        if short_only { "" } else { ", --args" },
    );
    out
}

/// What each of the tool's forms wants beyond what they all want, or nothing when one wants no more.
fn ways(schema: &Schema, root: &Root, forms: &[&Value]) -> Vec<String> {
    let mut out = Vec::new();
    for form in forms {
        let need = required(form);
        let part = |(key, own): (&String, &Value)| {
            let alike = root.properties.get(key) == Some(own)
                && forms
                    .iter()
                    .all(|form| props(form).any(|(own, _)| own == key));
            let flag = format!("--{key} {}", word(schema, own));
            match (need.contains(&key.as_str()), alike) {
                (true, true) if root.required.contains(key) => None,
                (true, _) => Some((true, flag)),
                (false, false) => Some((false, format!("[{flag}]"))),
                (false, true) => None,
            }
        };
        let parts: Vec<(bool, String)> = props(form).filter_map(part).collect();
        if !parts.iter().any(|(needed, _)| *needed) {
            return Vec::new();
        }
        let way: Vec<String> = parts.into_iter().map(|(_, flag)| flag).collect();
        let way = way.join(" ");
        if !out.contains(&way) {
            out.push(way);
        }
    }
    if out.len() > 1 { out } else { Vec::new() }
}

fn argument(schema: &Schema, key: &str, own: &Value, required: bool) -> String {
    let shapes = schema.shapes(own);
    let lists = shapes.iter().any(|shape| kind(shape) == Kind::List);
    let default = [own]
        .into_iter()
        .chain(&shapes)
        .find_map(|shape| shape.get("default").filter(|value| !value.is_null()));
    // `--help` alone is always this page.
    let equals = if key == "help" { '=' } else { ' ' };
    let mut out = format!("  --{key}{equals}{}", word(schema, own));
    if required {
        out += " (required)";
    }
    if lists {
        out += " (repeat for more)";
    }
    if let Some(default) = default {
        out += &format!(" (default {})", text(default));
    }
    out.push('\n');
    if let Some(about) = about(own).or_else(|| shapes.iter().find_map(about)) {
        out += &format!("      {about}\n");
    }
    let items = shapes.iter().flat_map(|shape| match kind(shape) {
        Kind::List => shape
            .get("items")
            .map_or_else(Vec::new, |items| schema.shapes(items)),
        Kind::Object => vec![shape.clone()],
        _ => Vec::new(),
    });
    let mut said = Vec::new();
    for item in items {
        for (key, own) in props(&item) {
            let shapes = schema.shapes(own);
            let Some(about) = about(own).or_else(|| shapes.iter().find_map(about)) else {
                continue;
            };
            let line = format!("      {key}: {about}\n");
            if !said.contains(&line) {
                out += &line;
                said.push(line);
            }
        }
    }
    out
}

/// What goes after a flag, short enough to read: `TEXT`, `open|closed`, `column=TEXT,op=TEXT`.
pub fn word(schema: &Schema, wanted: &Value) -> String {
    let shapes = schema.shapes(wanted);
    let is_text = |shape: &Value| kind(shape) == Kind::Text;
    // Beside text, `a,b` is one text. A list of texts is then the flag again for each, and any other
    // list is JSON.
    let beside_text = shapes.iter().any(is_text);
    let repeats = |shape: &&Value| {
        let items = schema.shapes(shape.get("items").unwrap_or(&Value::Null));
        beside_text && kind(shape) == Kind::List && items.iter().all(is_text)
    };
    let shown = shapes.iter().filter(|shape| !repeats(shape));
    join(shown.map(|shape| match kind(shape) {
        Kind::List if beside_text => json(schema, shape, 0),
        Kind::List => {
            let items = shape.get("items").unwrap_or(&Value::Null);
            join(schema.shapes(items).iter().map(|item| match kind(item) {
                Kind::Object => pairs(schema, item),
                Kind::List => json(schema, item, 0),
                _ => format!("{},...", scalar(item)),
            }))
        }
        Kind::Object => pairs(schema, shape),
        _ => scalar(shape),
    }))
}

fn join(words: impl Iterator<Item = String>) -> String {
    let mut out: Vec<String> = Vec::new();
    for word in words {
        if !out.contains(&word) {
            out.push(word);
        }
    }
    if out.len() > 1 {
        out.retain(|word| word != "null");
    }
    out.join(" | ")
}

fn scalar(shape: &Value) -> String {
    match kind(shape) {
        Kind::Choice => choices(shape).map(text).collect::<Vec<_>>().join("|"),
        Kind::Boolean => "true|false".into(),
        Kind::Integer => "INT".into(),
        Kind::Number => "NUMBER".into(),
        Kind::Null => "null".into(),
        Kind::Text => match shape.get("format").and_then(Value::as_str) {
            Some("date") => "YYYY-MM-DD".into(),
            Some("date-time") => "DATE-TIME".into(),
            Some("uuid") => "UUID".into(),
            _ => "TEXT".into(),
        },
        Kind::List | Kind::Object | Kind::Any => "JSON".into(),
    }
}

fn pairs(schema: &Schema, object: &Value) -> String {
    let need = required(object);
    let part = |(key, own): (&String, &Value)| {
        let shapes = schema.shapes(own);
        let beside_text = shapes.iter().any(|shape| kind(shape) == Kind::Text);
        let value = join(shapes.iter().map(|shape| match kind(shape) {
            Kind::List => {
                let items = schema.shapes(shape.get("items").unwrap_or(&Value::Null));
                let nested = |item: &Value| matches!(kind(item), Kind::List | Kind::Object);
                // Beside text, only JSON says that a list is meant.
                if beside_text || items.iter().any(nested) {
                    json(schema, shape, 0)
                } else {
                    join(items.iter().map(|item| format!("{},...", scalar(item))))
                }
            }
            Kind::Object => json(schema, shape, 0),
            _ => scalar(shape),
        }));
        if need.is_empty() || need.contains(&key.as_str()) {
            format!("{key}={value}")
        } else {
            format!("[{key}={value}]")
        }
    };
    let parts: Vec<String> = props(object).map(part).collect();
    match (parts.is_empty(), extra(object)) {
        (false, _) => parts.join(","),
        (true, crate::schema::Extra::None) => "{}".into(),
        (true, _) => "KEY=VALUE,...".into(),
    }
}

/// What only JSON can say, as its outline: `{name: TEXT, tags?: [TEXT]}`.
fn json(schema: &Schema, shape: &Value, depth: usize) -> String {
    let inner = |own: &Value| {
        join(schema.shapes(own).iter().map(|shape| match kind(shape) {
            Kind::List | Kind::Object if depth < 3 => json(schema, shape, depth + 1),
            _ => scalar(shape),
        }))
    };
    match kind(shape) {
        Kind::List => format!("[{}]", inner(shape.get("items").unwrap_or(&Value::Null))),
        _ if props(shape).next().is_none() => "JSON".into(),
        _ => {
            let need = required(shape);
            let part = |(key, own): (&String, &Value)| {
                let mark = if need.contains(&key.as_str()) {
                    ""
                } else {
                    "?"
                };
                format!("{key}{mark}: {}", inner(own))
            };
            format!(
                "{{{}}}",
                props(shape).map(part).collect::<Vec<_>>().join(", ")
            )
        }
    }
}
