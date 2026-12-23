//! The words after a tool's name, as the `arguments` of a `tools/call`.

use crate::help::word;
use crate::schema::{
    Extra, Kind, Misfit, Root, Schema, choices, did_you_mean, extra, find, is_closed, is_whole,
    keys, kind, nearest, no_key, props, required, text,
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
        /// The flag that stood where the value belongs.
        next: Option<String>,
    },
    Twice(String),
    Stray(String),
    Missing(Need),
    /// Each entry is all that one of the tool's forms still needs.
    MissingOneOf(Vec<Vec<Need>>),
    /// An argument that only another of the tool's forms takes.
    OtherForm(String),
    Misfit {
        flag: String,
        why: Misfit,
    },
    NothingPiped,
    Stdin(io::Error),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    key: String,
    wants: String,
}

impl fmt::Display for Need {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "--{} {}", self.key, self.wants)
    }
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
            Self::NoValue { flag, wants, next } => {
                write!(out, "{flag} wants {wants}")?;
                match next {
                    Some(next) => write!(
                        out,
                        ", and {next} is a flag; for that very text, write {flag}={next}"
                    ),
                    None => Ok(()),
                }
            }
            Self::Twice(flag) => write!(out, "{flag} was given twice"),
            Self::Stray(word) => write!(
                out,
                "{word:?} belongs to no flag; put quotes around a value that has spaces"
            ),
            Self::Missing(need) => write!(out, "it needs {need}"),
            Self::MissingOneOf(ways) => {
                for (at, needs) in ways.iter().enumerate() {
                    out.write_str(if at == 0 { "it needs" } else { ", or" })?;
                    needs.iter().try_for_each(|need| write!(out, " {need}"))?;
                }
                Ok(())
            }
            Self::OtherForm(flag) => {
                write!(out, "{flag} doesn't go with the other arguments given")
            }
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
    // Before anything else: a request for help must never become a call.
    if words.iter().any(|word| is_help(word)) {
        return Ok(Parsed::Help);
    }
    let schema = Schema(input);
    let forms = schema.forms();
    let forms: Vec<&Value> = forms.iter().collect();
    let every = Root::of(&forms);
    let line = Line::read(&schema, &every, words);
    if let Some(given) = line.whole {
        // Sent unchecked, for a service whose schema is wrong about itself.
        let mut mistakes = line.mistakes;
        return match read_whole(given, stdin) {
            Ok(mut body) if mistakes.is_empty() => {
                body.extend(line.arguments);
                Ok(Parsed::Call(body))
            }
            Ok(_) => Err(mistakes),
            Err(mistake) => {
                mistakes.push(mistake);
                Err(mistakes)
            }
        };
    }
    let form_of = |forms: &[&Value]| {
        let mut own = every.clone();
        let Root {
            properties,
            required,
        } = Root::of(forms);
        own.properties.extend(properties);
        own.required = required;
        own
    };
    let mut meant = forms.clone();
    meant.retain(|form| !ruled_out(&schema, form, &line.arguments));
    if meant.is_empty() {
        meant.clone_from(&forms);
    }
    let line = if meant.len() == forms.len() {
        line
    } else {
        Line::read(&schema, &form_of(&meant), words)
    };
    let deep: Vec<String> = line
        .arguments
        .iter()
        .filter(|(_, value)| value.is_object() || value.is_array())
        .map(|(key, _)| key.clone())
        .collect();
    let read_well = line.mistakes.is_empty();
    let refused = match line.fit(&schema, &every, &meant) {
        Ok(arguments) => return Ok(Parsed::Call(arguments)),
        Err(mistakes) => mistakes,
    };
    if read_well && meant.len() > 1 {
        // `12` can be text to one form and a number to another, so each form reads for itself.
        // Words that read as an object or a list are never taken back as plain text.
        for form in meant {
            let own = Line::read(&schema, &form_of(&[form]), words);
            let flattened = deep
                .iter()
                .any(|key| own.arguments.get(key).is_some_and(Value::is_string));
            if let (false, Ok(arguments)) = (flattened, own.fit(&schema, &every, &[form])) {
                return Ok(Parsed::Call(arguments));
            }
        }
    }
    Err(refused)
}

/// A word by itself. `--title=--help` is how to say it as a value, and `--help=true` how to give a
/// tool its own `help` argument.
fn is_help(word: &str) -> bool {
    matches!(word, "--help" | "-h")
}

/// Whether an argument with listed choices, such as `--kind user`, says another form is meant.
fn ruled_out(schema: &Schema, form: &Value, arguments: &Map<String, Value>) -> bool {
    props(form)
        .filter_map(|(key, own)| Some((own, arguments.get(key)?)))
        .any(|(own, value)| {
            let shapes = schema.shapes(own);
            shapes.iter().all(|shape| kind(shape) == Kind::Choice)
                && schema.check(value, own).is_err()
        })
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

struct Line<'a, 'w> {
    schema: &'a Schema<'a>,
    root: &'a Root,
    names: Vec<&'a str>,
    words: std::slice::Iter<'w, String>,
    arguments: Map<String, Value>,
    whole: Option<&'w str>,
    /// Arguments given with a value that doesn't fit: wrong, but not missing.
    tried: Vec<String>,
    mistakes: Vec<Mistake>,
}

/// What a flag got.
enum Given<'w> {
    Value(&'w str),
    /// Nothing, or another flag in its place.
    Nothing(Option<&'w str>),
}

impl<'a, 'w> Line<'a, 'w> {
    fn read(schema: &'a Schema<'a>, root: &'a Root, words: &'w [String]) -> Read<'w> {
        let mut line = Line {
            schema,
            root,
            names: root.properties.keys().map(String::as_str).collect(),
            words: words.iter(),
            arguments: Map::new(),
            whole: None,
            tried: Vec::new(),
            mistakes: Vec::new(),
        };
        while let Some(word) = line.words.next() {
            line.word(word);
        }
        Read {
            arguments: line.arguments,
            whole: line.whole,
            tried: line.tried,
            mistakes: line.mistakes,
        }
    }

    fn named(&self, flag: &str) -> Option<&'a str> {
        find(flag.strip_prefix("--")?, &self.names)
    }

    fn word(&mut self, given: &'w str) {
        let (flag, inline) = match given.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (given, None),
        };
        match (self.named(flag), flag) {
            (Some(key), _) => self.own(key, inline),
            (None, WHOLE | "-a") => match self.value(inline) {
                Given::Nothing(next) => self.mistakes.push(Mistake::NoValue {
                    flag: WHOLE.to_owned(),
                    wants: "a JSON object, or - to read one from stdin".to_owned(),
                    next: next.map(str::to_owned),
                }),
                Given::Value(_) if self.whole.is_some() => {
                    self.mistakes.push(Mistake::Twice(WHOLE.to_owned()));
                }
                Given::Value(body) => self.whole = Some(body),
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
    }

    /// A flag's value. The tool's own flags are never one: `--title --draft` forgot the title.
    fn value(&mut self, inline: Option<&'w str>) -> Given<'w> {
        if let Some(value) = inline {
            return Given::Value(value);
        }
        let Some(next) = self.words.as_slice().first() else {
            return Given::Nothing(None);
        };
        let flag = next.split_once('=').map_or(next.as_str(), |(flag, _)| flag);
        if self.named(flag).is_some() || matches!(flag, WHOLE | "-a") {
            return Given::Nothing(Some(next));
        }
        self.words.next();
        Given::Value(next)
    }

    fn own(&mut self, key: &str, inline: Option<&'w str>) {
        let schema = &self.root.properties[key];
        let shapes = self.schema.shapes(schema);
        let switch = shapes.iter().any(|shape| kind(shape) == Kind::Boolean)
            && shapes.iter().all(|shape| kind(shape) != Kind::Text);
        let said = self.words.as_slice().first().map(String::as_str);
        let given = if inline.is_none()
            && switch
            && !said.is_some_and(|next| matches!(next, "true" | "false" | "null"))
        {
            Given::Value("true")
        } else {
            self.value(inline)
        };
        match given {
            Given::Value(given) => self.put(key, given),
            Given::Nothing(next) => {
                self.tried.push(key.to_owned());
                self.mistakes.push(Mistake::NoValue {
                    flag: format!("--{key}"),
                    wants: word(self.schema, schema),
                    next: next.map(str::to_owned),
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

/// The words, read.
struct Read<'w> {
    arguments: Map<String, Value>,
    whole: Option<&'w str>,
    tried: Vec<String>,
    mistakes: Vec<Mistake>,
}

impl Read<'_> {
    /// The arguments, when the words were right and all of one form is there. Otherwise every
    /// mistake, in the words and in what they add up to.
    fn fit(
        self,
        schema: &Schema,
        every: &Root,
        forms: &[&Value],
    ) -> Result<Map<String, Value>, Vec<Mistake>> {
        let unfit = self.unfit(schema, every, forms);
        let mistakes: Vec<Mistake> = self.mistakes.into_iter().chain(unfit).collect();
        if mistakes.is_empty() {
            Ok(self.arguments)
        } else {
            Err(mistakes)
        }
    }

    fn unfit(&self, schema: &Schema, every: &Root, forms: &[&Value]) -> Vec<Mistake> {
        let mut ways = Vec::new();
        let mut closest: Option<(Vec<Mistake>, Vec<Need>)> = None;
        for form in forms {
            let (wrong, needs) = self.against(schema, every, form);
            if wrong.is_empty() {
                if !ways.contains(&needs) {
                    ways.push(needs);
                }
            } else if closest
                .as_ref()
                .is_none_or(|(least, less)| wrong.len() + needs.len() < least.len() + less.len())
            {
                closest = Some((wrong, needs));
            }
        }
        if ways.is_empty() {
            let (mut wrong, needs) = closest.unwrap_or_default();
            wrong.extend(needs.into_iter().map(Mistake::Missing));
            return wrong;
        }
        let by_all: Vec<Need> = ways[0]
            .iter()
            .filter(|need| ways.iter().all(|needs| needs.contains(need)))
            .cloned()
            .collect();
        for needs in &mut ways {
            needs.retain(|need| !by_all.contains(need));
        }
        let mut missing: Vec<Mistake> = by_all.into_iter().map(Mistake::Missing).collect();
        if ways.iter().all(|needs| !needs.is_empty()) {
            missing.push(Mistake::MissingOneOf(ways));
        }
        missing
    }

    fn against(&self, schema: &Schema, every: &Root, form: &Value) -> (Vec<Mistake>, Vec<Need>) {
        let own = |key: &str| form.get("properties").and_then(|named| named.get(key));
        let mut wrong = Vec::new();
        for (key, value) in &self.arguments {
            let flag = format!("--{key}");
            match (own(key), extra(form)) {
                (Some(own), _) | (None, Extra::Of(own)) => {
                    if let Err(why) = schema.check(value, own) {
                        wrong.push(Mistake::Misfit { flag, why });
                    }
                }
                (None, _) if is_closed(form) => wrong.push(Mistake::OtherForm(flag)),
                (None, _) => {}
            }
        }
        let mut needs: Vec<Need> = Vec::new();
        for key in required(form) {
            let given = self.arguments.contains_key(key)
                || self.tried.iter().any(|tried| tried == key)
                || needs.iter().any(|need| need.key == key);
            if let (false, Some(known)) = (given, every.properties.get(key)) {
                needs.push(Need {
                    key: key.to_owned(),
                    wants: word(schema, own(key).unwrap_or(known)),
                });
            }
        }
        (wrong, needs)
    }
}

/// A number as JSON writes it. It keeps its digits, however many.
fn number(given: &str) -> Option<Number> {
    let number = serde_json::from_str(given).ok()?;
    (given.trim() == given).then_some(number)
}

fn is_number(given: &str) -> bool {
    number(given).is_some()
}

/// Past what 64 bits hold, where many a reader of JSON would round it.
fn is_huge(number: &Number) -> bool {
    is_whole(number) && !number.is_i64() && !number.is_u64()
}

/// Whether broken JSON was still meant as JSON. `[a,b]` and a lone `{` may be plain words, and so
/// may `["a, b",c]` where only a list is wanted.
fn begins_as_json(given: &str, may_be_text: bool) -> bool {
    let start: String = given
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(3)
        .collect();
    start.starts_with("{\"")
        || start.starts_with("[{\"")
        || (may_be_text && start.starts_with("[\""))
}

/// How many lists deep one plain word is wrapped. A list whose items are that list again never ends.
const DEEPEST_WORD: usize = 8;

/// One value from its words. What a schema allows decides how they read: `12` is a number for a
/// number and text for text. Where both are allowed, only what JSON would call a number is one.
pub fn read(schema: &Schema, given: &str, wanted: &Value) -> Result<Value, Misfit> {
    read_within(schema, given, wanted, 0)
}

fn read_within(
    schema: &Schema,
    given: &str,
    wanted: &Value,
    depth: usize,
) -> Result<Value, Misfit> {
    let shapes = schema.shapes(wanted);
    let has = |wanted: Kind| shapes.iter().any(|shape| kind(shape) == wanted);
    let listed: Vec<&Value> = shapes.iter().flat_map(choices).collect();
    if let Some(&choice) = listed.iter().find(|choice| text(choice) == given) {
        return Ok(choice.clone());
    }
    let any = has(Kind::Any);
    let string = has(Kind::Text);
    if given == "null" && (any || has(Kind::Null)) {
        return Ok(Value::Null);
    }
    let mut why = None;
    if given.starts_with(['{', '[']) && (has(Kind::Object) || has(Kind::List) || any) {
        match serde_json::from_str(given) {
            Ok(value) => return Ok(value),
            Err(cause) if begins_as_json(given, string || any) => {
                return Err(Misfit::NotJson(cause));
            }
            Err(cause) if given.starts_with('{') => why = Some(Misfit::NotJson(cause)),
            Err(_bracketed_words) => {}
        }
    }
    if let Some(number) = number(given)
        && (any || has(Kind::Number) || (has(Kind::Integer) && is_whole(&number)))
        && !(is_huge(&number) && (string || any))
    {
        return Ok(Value::Number(number));
    }
    if let Ok(said) = given.parse::<bool>()
        && (any || has(Kind::Boolean))
    {
        return Ok(Value::Bool(said));
    }
    // One of an object's own keys at the start means that object, so what is wrong with it is said
    // and the words are never passed on as text.
    let mut is_object = false;
    for shape in shapes.iter().filter(|shape| kind(shape) == Kind::Object) {
        if !keyed(given, shape) {
            why = why.or_else(|| wrong_key(given, shape));
            continue;
        }
        let object = pairs(schema, given, shape);
        match object.and_then(|value| schema.check(&value, shape).map(|()| value)) {
            Ok(value) => return Ok(value),
            Err(reason) => {
                is_object |= starts_with_own_key(given, shape);
                why = Some(Misfit::nearer(why, reason));
            }
        }
    }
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
        if inner.iter().any(one) && depth < DEEPEST_WORD {
            return read_within(schema, given, items, depth + 1).map(|one| Value::Array(vec![one]));
        }
        if inner.iter().any(one) || is_object {
            continue;
        }
        if inner.iter().any(|shape| kind(shape) != Kind::Object) {
            let words = split(given);
            return words.iter().map(|one| read(schema, one, items)).collect();
        }
        why = why.or_else(|| inner.iter().find_map(|shape| wrong_key(given, shape)));
    }
    if (string || any) && !is_object {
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
    starts_with_own_key(given, object) || (!matches!(extra(object), Extra::None) && named(given))
}

fn starts_with_own_key(given: &str, object: &Value) -> bool {
    given
        .split_once('=')
        .is_some_and(|(key, _)| find(key.trim(), &keys(object)).is_some())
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
    let mut found = Vec::new();
    let mut tried = Vec::new();
    let mut rest = given;
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else {
            found.push(Misfit::NotPair(rest.to_owned()));
            break;
        };
        let (taken, left) = take(after);
        rest = left;
        let key = key.trim();
        let name = find(key, &names).unwrap_or(key);
        if out.contains_key(name) || tried.contains(&name) {
            found.push(Misfit::KeyTwice(name.to_owned()));
            continue;
        }
        let own = object.get("properties").and_then(|named| named.get(name));
        let wanted = match (own, extra(object)) {
            (Some(own), _) => own,
            (None, Extra::Of(more)) => more,
            (None, Extra::Any) => &Value::Null,
            (None, Extra::None) => {
                let wrong = no_key(key, &names);
                // The name it is most like is meant, so that one isn't missing as well.
                if let Misfit::NoKey { near, .. } = &wrong {
                    tried.extend(names.iter().find(|name| Some(**name) == near.as_deref()));
                }
                found.push(wrong);
                continue;
            }
        };
        let shapes = schema.shapes(wanted);
        let is_text = shapes.iter().any(|shape| kind(shape) == Kind::Text);
        let value = match taken {
            Taken::Quoted(value) if is_text => Ok(Value::String(value.to_owned())),
            Taken::Quoted(value) | Taken::Bare(value) => read(schema, value, wanted),
        };
        match value {
            Ok(value) => {
                out.insert(name.to_owned(), value);
            }
            Err(why) => {
                tried.push(name);
                found.push(Misfit::Inside {
                    key: name.to_owned(),
                    why: Box::new(why),
                });
            }
        }
    }
    // A fixed value the service insists on is filled in.
    for (key, wanted) in props(object).filter(|(key, _)| required(object).contains(&key.as_str())) {
        if let (None, [only]) = (out.get(key), schema.shapes(wanted).as_slice())
            && let (Some(fixed), None) = (choices(only).next(), choices(only).nth(1))
        {
            out.insert(key.clone(), fixed.clone());
        }
    }
    if !found.is_empty() {
        let missing = |key: &&str| !out.contains_key(*key) && !tried.contains(key);
        let missing = required(object).into_iter().filter(missing);
        found.extend(missing.map(|key| Misfit::Needs(key.to_owned())));
    }
    Misfit::all(found).map(|()| Value::Object(out))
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
    let mut out = Vec::new();
    let mut rest = Some(given);
    while let Some(entries) = rest {
        let (one, left) = match quoted_entry(entries.trim_start()) {
            Some(entry) => entry,
            None => match entries.split_once(',') {
                Some((one, left)) => (one.trim(), Some(left)),
                None => (entries.trim(), None),
            },
        };
        out.push(one.to_owned());
        rest = left;
    }
    out
}

/// `"c, d"` off the front, and what follows its comma. Quotes around less than a whole entry are
/// part of its text: `"exact phrase" word`.
fn quoted_entry(entries: &str) -> Option<(&str, Option<&str>)> {
    let open = entries.strip_prefix('"')?;
    open.match_indices('"').find_map(|(at, _)| {
        let after = open[at + 1..].trim_start();
        match after.strip_prefix(',') {
            Some(left) => Some((&open[..at], Some(left))),
            None => after.is_empty().then_some((&open[..at], None)),
        }
    })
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
                "tags": { "type": "array", "items": { "anyOf": [
                    { "type": "string" },
                    {
                        "type": "object",
                        "properties": { "name": { "type": "string" }, "sure": { "type": "boolean" } },
                        "required": ["name"],
                    },
                ] } },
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
            (
                &["--labels", "say \"hi\",\"exact phrase\" word"],
                json!({ "labels": ["say \"hi\"", "\"exact phrase\" word"] }),
            ),
            (
                &["--tags", "a=b,c", "--tags", "name=bug,sure=true"],
                json!({ "tags": ["a=b", "c", { "name": "bug", "sure": true }] }),
            ),
            (
                &["--query=--help", "--order_by=--draft"],
                json!({ "query": "--help", "order_by": "--draft" }),
            ),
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
    }

    #[test]
    fn a_number_keeps_every_digit_however_it_is_given() {
        const WHOLE: &str = "12345678901234567890123";
        const PART: &str = "0.12345678901234567890123";
        let nested = format!(r#"{{"A":{WHOLE}}}"#);
        let list = format!("[{WHOLE}]");
        let whole = format!(r#"{{"limit":{WHOLE},"deep":[{PART}]}}"#);
        for (words, sent) in [
            (["--limit", WHOLE], format!(r#"{{"limit":{WHOLE}}}"#)),
            (["--ratio", PART], format!(r#"{{"ratio":{PART}}}"#)),
            (["--env", &nested], format!(r#"{{"env":{nested}}}"#)),
            (["--ids", &list], format!(r#"{{"ids":{list}}}"#)),
            (["--value", &nested], format!(r#"{{"value":{nested}}}"#)),
            (["--args", &whole], whole.clone()),
        ] {
            let read = read(&tool(), &words, None).map(|value| value.to_string());
            assert_eq!(read, Ok(sent), "{words:?}");
        }
        let piped = read(&tool(), &["--args", "-"], Some(&whole)).map(|value| value.to_string());
        assert_eq!(piped, Ok(whole));
        assert_eq!(
            read(&tool(), &["--limit", "1.5"], None),
            Err("--limit wants INT, got \"1.5\"".to_owned())
        );
    }

    #[test]
    fn help_by_itself_is_help_wherever_it_stands() {
        let own = json!({ "properties": {
            "help": { "type": "boolean" }, "title": { "type": "string" },
        } });
        for words in [
            &["--help"][..],
            &["-h"],
            &["--title", "--help"],
            &["--title", "a", "--help", "true"],
            &["--limit", "x", "--help"],
            &["--args", "{}", "-h"],
        ] {
            assert_eq!(read(&own, words, None), Ok(json!("help")), "{words:?}");
        }
        assert_eq!(
            read(&own, &["--help=true", "--title=--help"], None),
            Ok(json!({ "help": true, "title": "--help" }))
        );
    }

    #[test]
    fn a_flag_is_not_the_value_of_the_flag_before_it() {
        assert_eq!(
            read(&tool(), &["--query", "--draft"], None),
            Err("--query wants TEXT, and --draft is a flag; for that very text, write --query=--draft".into())
        );
        assert_eq!(
            read(&tool(), &["--args", "--limit=3"], None),
            Err("--args wants a JSON object, or - to read one from stdin, and --limit=3 is a flag; for that very text, write --args=--limit=3".into())
        );
        assert_eq!(
            read(&tool(), &["--query", "--else"], None),
            Ok(json!({ "query": "--else" }))
        );
    }

    #[test]
    fn a_broken_object_is_never_sent_as_text_where_text_is_also_allowed() {
        let either = json!({ "properties": { "who": { "anyOf": [
            { "type": "string" },
            { "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] },
        ] } } });
        for (input, words, said) in [
            (
                tool(),
                ["--tags", "name=bug,sure=treu"],
                "--tags sure: wants true|false, got \"treu\"",
            ),
            (tool(), ["--tags", "sure=true"], "--tags needs name"),
            (
                either.clone(),
                ["--who", "id=x"],
                "--who id: wants INT, got \"x\"",
            ),
            (
                either.clone(),
                ["--who", r#"{"id":treu}"#],
                "--who isn't valid JSON: expected ident at line 1 column 9",
            ),
            (
                tool(),
                ["--tags", r#"{"name":"bug","sure":treu}"#],
                "--tags isn't valid JSON: expected ident at line 1 column 24",
            ),
            (
                tool(),
                ["--tags", r#"[{"name":"bug","sure":treu}]"#],
                "--tags isn't valid JSON: expected ident at line 1 column 25",
            ),
            (
                tool(),
                ["--repo", r#"["a/b","c/d""#],
                "--repo isn't valid JSON: EOF while parsing a list at line 1 column 12",
            ),
        ] {
            assert_eq!(
                read(&input, &words, None),
                Err(said.to_owned()),
                "{words:?}"
            );
        }
        for text in ["a=b", "{", "id", "{draft} a"] {
            assert_eq!(
                read(&either, &["--who", text], None),
                Ok(json!({ "who": text }))
            );
        }
    }

    #[test]
    fn a_call_must_be_the_whole_of_one_form() {
        let lookup = json!({
            "properties": {
                "org": { "type": "string" },
                "id": { "type": "integer" },
                "name": { "type": "string" },
            },
            "required": ["org"],
            "oneOf": [{ "required": ["id"] }, { "required": ["name"] }],
        });
        assert_eq!(
            read(&lookup, &[], None),
            Err("it needs --org TEXT\nit needs --id INT, or --name TEXT".into())
        );
        assert_eq!(
            read(&lookup, &["--id", "x", "--org", "a"], None),
            Err("--id wants INT, got \"x\"".into())
        );
        for words in [["--org", "a", "--id=1"], ["--org", "a", "--name=1"]] {
            assert!(read(&lookup, &words, None).is_ok(), "{words:?}");
        }
        assert_eq!(read(&lookup, &["--args", "{}"], None), Ok(json!({})));

        let kinds = json!({ "oneOf": [
            {
                "properties": {
                    "kind": { "const": "user" }, "id": { "type": "string" },
                },
                "required": ["kind", "id"],
                "additionalProperties": false,
            },
            {
                "properties": {
                    "kind": { "enum": ["team", "group"] }, "id": { "type": "integer" },
                    "deep": { "type": "boolean" },
                },
                "required": ["kind"],
                "additionalProperties": false,
            },
        ] });
        for (words, wanted) in [
            (
                &["--kind", "user", "--id", "12"][..],
                json!({ "kind": "user", "id": "12" }),
            ),
            (
                &["--kind", "group", "--id", "12"],
                json!({ "kind": "group", "id": 12 }),
            ),
            (
                &["--kind", "team", "--deep"],
                json!({ "kind": "team", "deep": true }),
            ),
        ] {
            assert_eq!(read(&kinds, words, None), Ok(wanted), "{words:?}");
        }
        for (words, said) in [
            (&["--kind", "user"][..], "it needs --id TEXT"),
            (
                &["--kind", "team", "--id", "x"],
                "--id wants INT, got \"x\"",
            ),
            (
                &["--kind", "user", "--id", "a", "--deep"],
                "--deep doesn't go with the other arguments given",
            ),
            (
                &["--kind", "usr"],
                "--kind wants user | team|group, got \"usr\"; did you mean user?",
            ),
        ] {
            assert_eq!(read(&kinds, words, None), Err(said.to_owned()), "{words:?}");
        }
    }

    #[test]
    fn each_form_reads_a_value_its_own_way_but_never_flattens_an_object() {
        let forms = json!({ "anyOf": [
            {
                "properties": { "v": { "type": "string" }, "a": { "type": "string" } },
                "required": ["v", "a"],
            },
            {
                "properties": {
                    "v": { "anyOf": [
                        { "type": "integer" },
                        { "type": "object", "properties": { "k": { "type": "boolean" } } },
                    ] },
                    "b": { "type": "string" },
                },
                "required": ["v", "b"],
            },
        ] });
        assert_eq!(
            read(&forms, &["--v", "12", "--a", "x"], None),
            Ok(json!({ "v": "12", "a": "x" }))
        );
        assert_eq!(
            read(&forms, &["--v", "k=true", "--a", "x"], None),
            Err("it needs --b TEXT".into())
        );
    }

    #[test]
    fn a_list_of_itself_ends_in_a_refusal() {
        let nested = json!({
            "properties": { "tree": { "$ref": "#/$defs/tree" } },
            "$defs": { "tree": { "type": "array", "items": {
                "anyOf": [{ "type": "integer" }, { "$ref": "#/$defs/tree" }],
            } } },
        });
        assert_eq!(
            read(&nested, &["--tree", "5"], None),
            Ok(json!({ "tree": [5] }))
        );
        assert_eq!(
            read(&nested, &["--tree", "[1,[2]]"], None),
            Ok(json!({ "tree": [1, [2]] }))
        );
        let refused = read(&nested, &["--tree", "ten"], None);
        assert!(refused.is_err_and(|said| said.starts_with("--tree wants INT")));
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
                     --parent --value --env --filters --order_by --tags";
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
                &["--filters", "value=a"],
                "--filters needs column; needs op".into(),
            ),
            (
                &["--filters", "op=ex,vale=a"],
                "--filters op: wants eq|in, got \"ex\"; has no vale; did you mean value? It takes \
                 kind, column, op, value, values; needs column".into(),
            ),
            (
                &["--filters", "column=a,op=eq,op=in"],
                "--filters has op twice; put quotes around a value that holds op=".into(),
            ),
            (
                &["--filters", "column=\"a\",junk"],
                "--filters wants key=value, got \"junk\"; needs op".into(),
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
