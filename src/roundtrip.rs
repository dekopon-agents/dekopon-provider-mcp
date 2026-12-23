//! Random valid arguments for every tool of two public services, written as the words a person
//! would type, read back, and compared. Then words broken on purpose, which must all be refused.

use crate::args::{Mistake, Parsed, parse};
use crate::schema::{Kind, Root, Schema, choices, keys, kind, props, required, text};
use serde_json::{Map, Value, json};

const GITHUB: &str = include_str!("../tests/lists/github.json");
const DEEPWIKI: &str = include_str!("../tests/lists/deepwiki.json");
const CALLS_PER_TOOL: usize = 200;

/// Text chosen to look like something else: a flag, a pair, a list, a number, JSON.
const TEXTS: [&str; 28] = [
    "--help",
    "-h",
    "open",
    "Acme, Inc",
    "a=b",
    "x,y=z",
    "say \"hi\"",
    "--flag",
    "-1",
    "12",
    "007",
    "1.50",
    "+1",
    "true",
    "null",
    "",
    "  pad ",
    "née 東京",
    "[1]",
    "{",
    "a,b",
    "it's",
    "line\nbreak",
    "https://x.test/?a=1&b=2",
    "\"",
    "a\",b=c",
    "owner=x",
    "-",
];

/// Xorshift: the same calls on every run, so a failure can be run again.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(n).unwrap_or(1)).unwrap_or_default()
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }

    fn coin(&mut self) -> bool {
        self.below(2) == 0
    }
}

/// A value the schema allows.
fn value(schema: &Schema, wanted: &Value, depth: usize, dice: &mut Dice) -> Value {
    let shapes = schema.shapes(wanted);
    let shape = dice.pick(&shapes).clone();
    let bound = |key: &str| shape.get(key).and_then(Value::as_i64);
    let size = |key: &str| shape.get(key).and_then(Value::as_u64);
    match kind(&shape) {
        Kind::Choice => dice
            .pick(&choices(&shape).collect::<Vec<_>>())
            .to_owned()
            .clone(),
        Kind::Null => Value::Null,
        Kind::Boolean => json!(dice.coin()),
        Kind::Integer | Kind::Number => {
            let low = bound("minimum").unwrap_or(-50);
            let high = bound("maximum").unwrap_or(low + 100);
            let whole = low + i64::try_from(dice.below(100)).unwrap_or_default() % (high - low + 1);
            if kind(&shape) == Kind::Number && whole < high && dice.below(3) == 0 {
                json!(whole as f64 + 0.5)
            } else {
                json!(whole)
            }
        }
        Kind::Text => match shape.get("format").and_then(Value::as_str) {
            Some("date") => json!("2026-07-01"),
            Some("date-time") => json!("2026-07-01T00:00:00Z"),
            Some("uuid") => json!("11111111-2222-3333-4444-555555555555"),
            _ => {
                let text = *dice.pick(&TEXTS);
                let len = u64::try_from(text.chars().count()).unwrap_or_default();
                let fits = size("minLength").is_none_or(|least| len >= least)
                    && size("maxLength").is_none_or(|most| len <= most);
                json!(if fits { text } else { "ordinary" })
            }
        },
        Kind::List => {
            let least = usize::try_from(size("minItems").unwrap_or_default()).unwrap_or_default();
            let count = least + dice.below(4 - least.min(3));
            let items = shape.get("items").unwrap_or(&Value::Null);
            (0..count)
                .map(|_| value(schema, items, depth + 1, dice))
                .collect()
        }
        Kind::Object => {
            let need = required(&shape);
            let mut out = Map::new();
            for (key, own) in props(&shape) {
                if need.contains(&key.as_str()) || dice.below(2 * (depth + 1)) == 0 {
                    out.insert(key.clone(), value(schema, own, depth + 1, dice));
                }
            }
            if depth > 0
                && out.is_empty()
                && !matches!(crate::schema::extra(&shape), crate::schema::Extra::None)
            {
                out.insert("Due".to_owned(), json!("soon"));
            }
            Value::Object(out)
        }
        Kind::Any => dice
            .pick(&[
                json!("words"),
                json!(3),
                json!(false),
                Value::Null,
                json!({ "a": [1] }),
            ])
            .clone(),
    }
}

/// Whether text stays text where the schema takes other kinds as well.
fn stays_text(given: &str, shapes: &[Value]) -> bool {
    let has = |wanted: &[Kind]| shapes.iter().any(|shape| wanted.contains(&kind(shape)));
    let only_choices = shapes.iter().all(|shape| kind(shape) == Kind::Choice);
    let reads_as: Option<Value> = serde_json::from_str(given).ok();
    only_choices
        || !match reads_as {
            Some(Value::Null) => has(&[Kind::Null, Kind::Any]),
            Some(Value::Number(_)) => has(&[Kind::Integer, Kind::Number, Kind::Any]),
            Some(Value::Bool(_)) => has(&[Kind::Boolean, Kind::Any]),
            Some(Value::Array(_) | Value::Object(_)) => has(&[Kind::List, Kind::Object, Kind::Any]),
            Some(Value::String(_)) | None => given.contains('=') && has(&[Kind::Object]),
        }
}

/// One plain word for a value, or `None` when only JSON will do.
fn plain(schema: &Schema, value: &Value, wanted: &Value) -> Option<String> {
    match value {
        Value::Array(_) | Value::Object(_) => None,
        Value::String(given) => stays_text(given, &schema.shapes(wanted)).then(|| given.clone()),
        other => Some(other.to_string()),
    }
}

/// `key=value,key=value`, or `None` when a value in it needs JSON.
fn pairs(schema: &Schema, value: &Value, wanted: &Value) -> Option<String> {
    let object = value.as_object().filter(|object| !object.is_empty())?;
    let shapes = schema.shapes(wanted);
    let mut fitting = shapes
        .iter()
        .filter(|shape| kind(shape) == Kind::Object)
        .filter(|shape| object.keys().all(|key| keys(shape).contains(&key.as_str())));
    let (Some(shape), None) = (fitting.next(), fitting.next()) else {
        return None;
    };
    let mut parts = Vec::new();
    for (key, value) in object {
        let own = &shape["properties"][key.as_str()];
        let simple = |one: &Value| {
            one.as_str().is_some_and(|text| {
                !text.is_empty() && text != "null" && text.chars().all(char::is_alphanumeric)
            })
        };
        let only_a_list = schema
            .shapes(own)
            .iter()
            .all(|shape| matches!(kind(shape), Kind::List | Kind::Null));
        let mut word = match value.as_array().filter(|list| !list.is_empty()) {
            Some(list) if only_a_list && list.iter().all(simple) => {
                list.iter().map(text).collect::<Vec<_>>().join(",")
            }
            _ => plain(schema, value, own)?,
        };
        if word.starts_with('"') {
            return None;
        }
        // A comma ends a value only when `word=` follows, so only then does it need quotes.
        let ends_early = word.split(',').skip(1).any(|rest| rest.contains('='));
        if value.is_string() && ends_early {
            if word.contains('"') {
                return None;
            }
            word = format!("\"{word}\"");
        }
        parts.push(format!("{key}={word}"));
    }
    Some(parts.join(","))
}

/// A list as `a,b,"c, d"`, one word an entry, or `None` when an entry needs JSON.
fn entries(schema: &Schema, list: &[Value], items: &Value) -> Option<Vec<String>> {
    let shapes = schema.shapes(items);
    let simple = |shape: &Value| matches!(kind(shape), Kind::Text | Kind::Integer | Kind::Choice);
    if list.is_empty() || !shapes.iter().all(simple) {
        return None;
    }
    list.iter()
        .map(|one| {
            let word = text(one);
            let awkward = word.starts_with('"')
                || (word.contains('"') && word.contains(','))
                || word.trim() != word
                || word.starts_with('[')
                || word.is_empty();
            (!awkward).then(|| {
                if word.contains(',') {
                    format!("\"{word}\"")
                } else {
                    word
                }
            })
        })
        .collect()
}

/// The arguments as words, in one of the forms the help page teaches.
fn words(input: &Value, arguments: &Map<String, Value>, dice: &mut Dice) -> Vec<String> {
    let schema = Schema(input);
    let root = root(&schema);
    let mut out = Vec::new();
    let mut whole = Map::new();
    if let ([only], [(key, value)]) = (
        root.required.as_slice(),
        arguments.iter().collect::<Vec<_>>().as_slice(),
    ) && only == *key
        && let Some(word) = plain(&schema, value, &root.properties[only])
        && !word.starts_with('-')
        && dice.coin()
    {
        return vec![word];
    }
    for (key, value) in arguments {
        let own = &root.properties[key];
        let shapes = schema.shapes(own);
        let flag = if dice.coin() {
            format!("--{key}")
        } else {
            format!("--{}", key.replace('_', "-"))
        };
        let mut say = |word: String| {
            // Help asked for alone is help, so as a value it goes behind the `=`.
            if dice.coin() && !matches!(word.as_str(), "--help" | "-h") {
                out.extend([flag.clone(), word]);
            } else {
                out.push(format!("{flag}={word}"));
            }
        };
        if let Some(word) = plain(&schema, value, own) {
            let switch = shapes.iter().all(|shape| kind(shape) == Kind::Boolean);
            if switch && word == "true" {
                out.push(flag);
            } else {
                say(word);
            }
            continue;
        }
        if let Some(word) = pairs(&schema, value, own) {
            say(word);
            continue;
        }
        let items = shapes.iter().find_map(|shape| shape.get("items"));
        if let (Value::Array(list), Some(items), true) = (
            value,
            items,
            shapes.iter().all(|shape| kind(shape) != Kind::Text),
        ) {
            let each: Option<Vec<String>> =
                list.iter().map(|one| pairs(&schema, one, items)).collect();
            if let Some(each) = each.filter(|each| !each.is_empty()) {
                each.into_iter().for_each(say);
                continue;
            }
            if let Some(each) = entries(&schema, list, items) {
                if list.len() % 2 == 0 {
                    say(each.join(","));
                } else {
                    each.into_iter().for_each(say);
                }
                continue;
            }
        }
        if value.is_string() {
            whole.insert(key.clone(), value.clone());
        } else {
            say(value.to_string());
        }
    }
    if !whole.is_empty() {
        out.extend(["--args".to_owned(), Value::Object(whole).to_string()]);
    }
    out
}

fn root(schema: &Schema) -> Root {
    Root::of(&schema.forms().iter().collect::<Vec<_>>())
}

fn read(input: &Value, words: &[String]) -> Result<Parsed, String> {
    parse(input, words, || Err(Mistake::NothingPiped))
        .map_err(|mistakes| mistakes.iter().map(|one| format!("{one}\n")).collect())
}

fn tools(list: &str) -> Vec<Value> {
    let list: Value = serde_json::from_str(list).unwrap_or_default();
    list["tools"].as_array().cloned().unwrap_or_default()
}

fn round_trip(list: &str, how_many: usize) {
    let tools = tools(list);
    assert_eq!(tools.len(), how_many);
    std::thread::scope(|scope| {
        for (part, tools) in tools.chunks(how_many.div_ceil(8)).enumerate() {
            scope.spawn(move || {
                let mut dice = Dice(0x9e37_79b9 + u64::try_from(part).unwrap_or_default());
                for tool in tools {
                    every_call_comes_back(tool, &mut dice);
                    every_broken_call_is_refused(tool, &mut dice);
                }
            });
        }
    });
}

fn arguments(input: &Value, dice: &mut Dice) -> Map<String, Value> {
    match value(&Schema(input), input, 0, dice) {
        Value::Object(arguments) => arguments,
        other => Map::from_iter([("not an object".to_owned(), other)]),
    }
}

fn every_call_comes_back(tool: &Value, dice: &mut Dice) {
    let input = &tool["inputSchema"];
    for _ in 0..CALLS_PER_TOOL {
        let wanted = arguments(input, dice);
        let words = words(input, &wanted, dice);
        assert_eq!(
            read(input, &words),
            Ok(Parsed::Call(wanted)),
            "{} {words:?}",
            tool["name"]
        );
    }
}

fn every_broken_call_is_refused(tool: &Value, dice: &mut Dice) {
    let input = &tool["inputSchema"];
    let schema = Schema(input);
    let root = root(&schema);
    let refused = |words: &[String]| {
        let said = read(input, words);
        assert!(
            said.is_err(),
            "{} let {words:?} through: {said:?}",
            tool["name"]
        );
    };
    for _ in 0..CALLS_PER_TOOL / 4 {
        let whole = arguments(input, dice);
        let said = words(input, &whole, dice);
        // `--args` is sent as written, by design.
        if said.iter().any(|word| word == "--args") {
            continue;
        }
        for key in root.properties.keys() {
            refused(&[said.clone(), vec![format!("--{key}q=1")]].concat());
            let takes = |wanted: &[Kind]| {
                let shapes = schema.shapes(&root.properties[key]);
                shapes.iter().all(|shape| wanted.contains(&kind(shape)))
            };
            if takes(&[Kind::Integer, Kind::Number, Kind::Boolean, Kind::Null]) {
                refused(&[said.clone(), vec![format!("--{key}=ten")]].concat());
            }
        }
        for key in &root.required {
            let mut less = whole.clone();
            less.shift_remove(key);
            refused(&words(input, &less, dice));
        }
    }
}

#[test]
fn every_generated_call_to_github_comes_back_and_every_broken_one_is_refused() {
    round_trip(GITHUB, 158);
}

#[test]
fn every_generated_call_to_deepwiki_comes_back_and_every_broken_one_is_refused() {
    round_trip(DEEPWIKI, 3);
}

#[test]
fn no_github_tool_is_left_out_for_how_it_marks_its_headers() {
    let marked = tools(GITHUB)
        .iter()
        .map(|tool| crate::mirror::mirrors(&tool["inputSchema"]).map(|own| own.len()))
        .sum::<Result<usize, _>>();
    assert_eq!(marked, Ok(104));
}

#[test]
fn github_s_labels_and_assignees_refuse_an_object_with_a_mistake_in_it() {
    let tools = tools(GITHUB);
    for (name, flag, key) in [
        ("update_issue_labels", "--labels", "name"),
        ("update_issue_assignees", "--assignees", "login"),
    ] {
        let input = tools.iter().find(|tool| tool["name"] == name);
        let input = &input.unwrap_or(&Value::Null)["inputSchema"];
        let said = |value: String| {
            let rest = ["--owner=a", "--repo=b", "--issue_number=1", flag, &value];
            read(input, &rest.map(str::to_owned))
        };
        assert!(said(format!("{key}=bot,is_suggestion=true")).is_ok());
        assert_eq!(
            said(format!("{key}=bot,is_suggestion=treu")),
            Err(format!(
                "{flag} is_suggestion: wants true|false, got \"treu\"\n"
            ))
        );
    }
}
