//! A small MCP server for each way a service can behave. It checks what the specification tells a
//! server to check, and keeps every request it got.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Mutex, OnceLock};

pub struct Server {
    address: SocketAddr,
    seen: Mutex<BTreeMap<String, Vec<Seen>>>,
}

/// One request as it arrived.
#[derive(Clone, Debug)]
pub struct Seen {
    pub headers: BTreeMap<String, String>,
    pub body: Value,
    /// The body before anything read its numbers.
    pub raw: String,
}

impl Seen {
    pub fn method(&self) -> &str {
        self.body["method"].as_str().unwrap_or("none")
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// A number no 64-bit type holds, which must reach the reader digit for digit.
pub const BIG: &str = "12345678901234567890123";

/// The name of a login no broker here holds.
pub const LOGIN: &str = "drn:secret:mcp/private";

const SERVICES: [(&str, &str); 25] = [
    ("tracker", "Issues, on MCP 2026-07-28"),
    ("counted", "The same, for one test alone"),
    ("older", "The same, on the 2025-11-25 handshake"),
    ("pinned", "The same, with the version in the settings"),
    ("strict", "The same, answering as an event stream"),
    ("paged", "Three pages of tools"),
    ("github", "GitHub's saved tool list"),
    ("changing", "Renames a tool after the first list"),
    ("busy", "Answers every call with 429"),
    ("denied", "Refuses a call in MCP's own words"),
    ("limited", "Gives a wait with a refusal"),
    ("failures", "Fails after receiving a call"),
    ("listdown", "Cannot list its tools"),
    ("longpage", "Refuses with a long page"),
    ("broken", "Hangs up on every call"),
    ("locked", "Wants a login"),
    ("endless", "A list that never ends"),
    ("neither", "Speaks no version of MCP"),
    ("forms", "Tools whose arguments come in more than one form"),
    ("helped", "The same, for one test alone"),
    ("refused", "The same, for one test alone"),
    ("asking", "Asks in the middle of a reply, on the handshake"),
    ("private", "Issues, behind a login"),
    ("guarded", "Issues, behind Cedar"),
    ("guarded-older", "Issues on the handshake, behind Cedar"),
];

enum Reply {
    Json(u16, String),
    Stream(String),
    Opened(String),
    Empty(u16),
    Page(u16, &'static str),
    RetryAfter(&'static str, Box<Reply>),
    HangUp,
}

pub fn server() -> &'static Server {
    static SERVER: OnceLock<Server> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let mut listener = None;
    let server = SERVER.get_or_init(|| {
        let own = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = own.local_addr().expect("its address");
        listener = Some(own);
        Server {
            address,
            seen: Mutex::default(),
        }
    });
    if let Some(listener) = listener {
        STARTED.get_or_init(|| {
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || server.serve(stream));
                }
            });
        });
    }
    server
}

impl Server {
    pub fn authority(&self) -> String {
        self.address.to_string()
    }

    pub fn services(&self) -> Value {
        SERVICES
            .iter()
            .map(|(name, about)| {
                let mut service =
                    json!({ "url": format!("http://{}/{name}", self.address), "about": about });
                if *name == "pinned" {
                    service["protocolVersion"] = "2025-11-25".into();
                }
                if *name == "private" {
                    service["secret"] = LOGIN.into();
                }
                ((*name).to_owned(), service)
            })
            .collect()
    }

    /// Every request a service got so far.
    pub fn seen(&self, service: &str) -> Vec<Seen> {
        let seen = self.seen.lock().expect("log");
        seen.get(service).cloned().unwrap_or_default()
    }

    pub fn methods(&self, service: &str) -> Vec<String> {
        self.seen(service)
            .iter()
            .map(|seen| seen.method().to_owned())
            .collect()
    }

    fn serve(&self, stream: TcpStream) {
        let Some((service, seen)) = read(&stream) else {
            return;
        };
        let before = {
            let mut log = self.seen.lock().expect("log");
            let log = log.entry(service.clone()).or_default();
            log.push(seen.clone());
            log.len() - 1
        };
        reply(&service, &seen, before).send(stream, "");
    }
}

impl Reply {
    fn send(self, mut stream: TcpStream, extra: &str) {
        let (status, headers, body) = match self {
            Reply::RetryAfter(wait, inner) => {
                return inner.send(stream, &format!("Retry-After: {wait}\r\n"));
            }
            Reply::Json(status, body) => (status, "content-type: application/json", body),
            Reply::Stream(body) => (200, "content-type: text/event-stream", body),
            Reply::Opened(body) => (
                200,
                "content-type: application/json\r\nMcp-Session-Id: session-1",
                body,
            ),
            Reply::Empty(status) => (status, "x-empty: yes", String::new()),
            Reply::Page(status, body) => (status, "content-type: text/html", body.to_owned()),
            Reply::HangUp => return,
        };
        // A client that has gone away is its own test's business.
        write!(
            stream,
            "HTTP/1.1 {status} -\r\n{headers}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .ok();
    }
}

fn read(stream: &TcpStream) -> Option<(String, Seen)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let service = line.split(' ').nth(1)?.trim_start_matches('/').to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.insert(name.to_lowercase(), value.to_owned());
    }
    let length = headers.get("content-length")?.parse().ok()?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let raw = String::from_utf8(body).ok()?;
    let body = serde_json::from_str(&raw).ok()?;
    Some((service, Seen { headers, body, raw }))
}

fn error(status: u16, seen: &Seen, code: i64, message: &str) -> Reply {
    let id = &seen.body["id"];
    let error = json!({ "code": code, "message": message });
    let body = json!({ "jsonrpc": "2.0", "id": id, "error": error });
    Reply::Json(status, body.to_string())
}

fn reply(service: &str, seen: &Seen, before: usize) -> Reply {
    let result = match service {
        "listdown" => return Reply::Page(500, "List failed"),
        "longpage" => return Reply::Json(500, format!("{}é", "x".repeat(299))),
        "limited" if seen.method() == "initialize" => {
            return Reply::RetryAfter(
                "Wed,\t21 Oct 2015 07:28:00 GMT",
                Box::new(error(429, seen, -32000, "Slow down")),
            );
        }
        "limited" => return Reply::Page(400, "Initialize first"),
        "locked" => return Reply::Json(401, r#"{"error":"invalid_token"}"#.to_owned()),
        "neither" => return Reply::Page(404, "<h1>Not   here</h1>"),
        "older" | "pinned" | "asking" | "guarded-older" => match on_the_handshake(service, seen) {
            Ok(result) => result,
            Err(reply) => return reply,
        },
        _ => match on_its_own(seen) {
            Ok(()) => answer(service, seen, before),
            Err(why) => return error(400, seen, -32020, &why),
        },
    };
    let body = json!({ "jsonrpc": "2.0", "id": seen.body["id"], "result": result });
    let body = body.to_string().replace(&format!("\"{BIG}\""), BIG);
    match (service, seen.method()) {
        ("busy", "tools/call") => {
            let reply = match seen.body["params"]["name"].as_str() {
                Some("read_page") => Reply::Page(429, "Slow down"),
                Some("guess_issue") => error(429, seen, -32000, "Slow down"),
                Some("close_issue") => error(429, seen, -32603, "Internal error"),
                _ => return Reply::Page(429, "Slow down"),
            };
            Reply::RetryAfter("30", Box::new(reply))
        }
        ("denied", "tools/call") => {
            if seen.body["params"]["name"] == "list_issues" {
                return Reply::Json(422, json!({
                    "jsonrpc": "2.0", "id": seen.body["id"],
                    "error": { "code": -32602, "message": "Bad project", "data": {"project": "P1"} }
                }).to_string());
            }
            let status = match seen.body["params"]["name"].as_str() {
                Some("read_page") => 401,
                Some("guess_issue") => 403,
                _ => 200,
            };
            error(status, seen, -32000, "Unauthorized")
        }
        ("failures", "tools/call") => match seen.body["params"]["name"].as_str() {
            Some("read_page") => Reply::Page(500, "Server failed"),
            Some("guess_issue") => error(200, seen, -32603, "Internal error"),
            _ => Reply::Json(
                200,
                json!({"jsonrpc":"2.0", "id":seen.body["id"], "result":{"resultType":"unknown"}})
                    .to_string(),
            ),
        },
        ("broken", "tools/call") => Reply::HangUp,
        ("forms", "tools/call") if seen.body["params"]["name"] == "crash" => {
            error(500, seen, -32603, "Internal error")
        }
        ("asking", "tools/call") if seen.body["params"]["name"] == "ask" => Reply::Stream(format!(
            "data: {}\n\ndata: {body}\n\n",
            json!({ "jsonrpc": "2.0", "id": 9, "method": "elicitation/create", "params": { "message": "Which?" } }),
        )),
        ("strict", _) => Reply::Stream(format!(
            ": hello\r\n\r\nevent: message\r\ndata: {}\r\n\r\nevent: message\r\ndata: {body}\r\n\r\n",
            json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progress": 1 } }),
        )),
        (_, "initialize") => Reply::Opened(body),
        _ => Reply::Json(200, body),
    }
}

/// What 2026-07-28 tells a server to check on every request.
fn on_its_own(seen: &Seen) -> Result<(), String> {
    let params = &seen.body["params"];
    let meta = &params["_meta"];
    let version = meta["io.modelcontextprotocol/protocolVersion"].as_str();
    let mut wanted = vec![
        ("mcp-protocol-version".to_owned(), version),
        ("mcp-method".to_owned(), seen.body["method"].as_str()),
        ("mcp-name".to_owned(), params["name"].as_str()),
    ];
    let tenant = params["arguments"]["tenant"].as_str();
    wanted.push(("mcp-param-tenant".to_owned(), tenant));
    for (name, value) in wanted {
        let header = seen.header(&name);
        // This server's test values that need MCP's Base64 wrapping, unwrapped.
        let header = header.map(|own| {
            if own == "=?base64?bsOpZQ==?=" {
                "née"
            } else {
                own
            }
        });
        if header != value {
            return Err(format!(
                "header {name} is {header:?}, the body says {value:?}"
            ));
        }
    }
    if version != Some("2026-07-28")
        || !meta["io.modelcontextprotocol/clientCapabilities"].is_object()
    {
        return Err("the request says too little about itself".to_owned());
    }
    Ok(())
}

/// A service from before 2026-07-28: nothing without its handshake, which it answers with an even
/// older version than the one it was offered.
fn on_the_handshake(service: &str, seen: &Seen) -> Result<Value, Reply> {
    if seen.method() == "initialize" {
        return if seen.body["params"]["protocolVersion"] == "2025-11-25" {
            Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "older", "version": "1" },
            }))
        } else {
            Err(error(400, seen, -32602, "Unsupported protocol version"))
        };
    }
    if seen.header("mcp-session-id") != Some("session-1") {
        return Err(error(400, seen, -32600, "Bad Request: Missing session ID"));
    }
    if seen.header("mcp-protocol-version") != Some("2025-06-18") {
        return Err(error(
            400,
            seen,
            -32600,
            "Bad Request: Wrong protocol version",
        ));
    }
    if seen.method() == "notifications/initialized" {
        return Err(if seen.body.get("id").is_none() {
            Reply::Empty(202)
        } else {
            error(400, seen, -32600, "A notice has no id")
        });
    }
    Ok(answer(service, seen, 0))
}

fn answer(service: &str, seen: &Seen, before: usize) -> Value {
    let params = &seen.body["params"];
    if seen.method() == "tools/call" {
        return called(
            params["name"].as_str().unwrap_or_default(),
            &params["arguments"],
        );
    }
    let cursor = params["cursor"].as_str();
    match service {
        "github" => serde_json::from_str(include_str!("../lists/github.json")).expect("the list"),
        "endless" => json!({ "tools": [named("again")], "nextCursor": "more" }),
        // An empty cursor is a cursor.
        "paged" => match cursor {
            None => json!({ "tools": [named("first")], "nextCursor": "" }),
            Some("") => json!({ "tools": [named("second")], "nextCursor": "last" }),
            Some(_) => json!({ "tools": [named("third")] }),
        },
        "forms" | "helped" | "refused" | "asking" => json!({ "tools": forms() }),
        "changing" if before == 0 => json!({ "tools": [named("list_projects")] }),
        "changing" => json!({ "tools": [named("list_projects_v2")] }),
        _ => json!({ "resultType": "complete", "tools": tools() }),
    }
}

fn named(name: &str) -> Value {
    json!({ "name": name, "description": format!("The {name} tool."), "inputSchema": { "type": "object" } })
}

fn tools() -> Value {
    let tenant =
        json!({ "type": "string", "description": "Whose tracker", "x-mcp-header": "Tenant" });
    json!([
        {
            "name": "list_issues",
            "description": "List issues. The newest come first.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {
                "limit": { "type": "integer", "description": "How many", "default": 30 },
                "state": { "enum": ["open", "closed", "all"], "description": "Which issues", "default": "open" },
                "labels": { "type": "array", "items": { "type": "string" } },
                "tenant": tenant,
                "filters": { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "column": { "type": "string", "description": "The field to compare" },
                        "op": { "enum": ["eq", "gt"] },
                        "value": {},
                    },
                    "required": ["column", "op"],
                } },
                "project": { "type": "string", "description": "The project's key" },
            }, "required": ["project"] },
        },
        {
            "name": "create_issue",
            "description": "Create an issue.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": { "type": "object", "properties": {
                "project": { "type": "string" }, "title": { "type": "string" }, "body": { "type": "string" },
            }, "required": ["project", "title"] },
        },
        { "name": "close_issue", "inputSchema": { "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] } },
        { "name": "read_page", "description": "A page as text, with its picture.", "inputSchema": { "type": "object" } },
        { "name": "guess_issue", "description": "Asks before it answers.", "inputSchema": { "type": "object" } },
        {
            "name": "mismarked",
            "description": "Marks a number as a header.",
            "inputSchema": { "type": "object", "properties": { "n": { "type": "number", "x-mcp-header": "N" } } },
        },
    ])
}

fn forms() -> Value {
    json!([
        { "name": "refresh", "inputSchema": { "type": "object", "properties": {
            "help": { "type": "boolean", "description": "Send help" },
        } } },
        { "name": "post", "inputSchema": { "type": "object", "properties": {
            "title": { "type": "string" }, "draft": { "type": "boolean" },
        }, "required": ["title"] } },
        { "name": "find_person", "inputSchema": {
            "type": "object",
            "properties": {
                "org": { "type": "string" }, "id": { "type": "integer" }, "name": { "type": "string" },
            },
            "required": ["org"],
            "oneOf": [{ "required": ["id"] }, { "required": ["name"] }],
        } },
        { "name": "share", "inputSchema": { "type": "object", "oneOf": [
            {
                "properties": { "with": { "const": "person" }, "email": { "type": "string" } },
                "required": ["with", "email"],
            },
            {
                "properties": {
                    "with": { "const": "team" }, "team": { "type": "integer" }, "quietly": { "type": "boolean" },
                },
                "required": ["with", "team"],
            },
        ] } },
        { "name": "label", "inputSchema": { "type": "object", "properties": {
            "repo": { "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
            "labels": { "type": "array", "items": { "oneOf": [
                { "type": "string" },
                {
                    "type": "object",
                    "properties": { "name": { "type": "string" }, "is_suggestion": { "type": "boolean" } },
                    "required": ["name"],
                },
            ] } },
        } } },
        { "name": "look_up", "inputSchema": { "type": "object" } },
        { "name": "crash", "inputSchema": { "type": "object" } },
        { "name": "ask", "inputSchema": { "type": "object" } },
    ])
}

fn called(tool: &str, arguments: &Value) -> Value {
    let text = |text: &str| json!([{ "type": "text", "text": text }]);
    match tool {
        "list_issues" => json!({
            "content": text("shown to people"),
            "structuredContent": { "items": [{ "id": BIG }, { "id": 2 }], "sent": arguments },
        }),
        "close_issue" => json!({
            "isError": true,
            "content": text("{\"error\": \"no issue 7\",\n \"hint\": \"list_issues shows them\"}"),
        }),
        "read_page" => json!({ "content": [
            { "type": "text", "text": "# A page\n" },
            { "type": "image", "data": "aGk=", "mimeType": "image/png" },
            { "type": "resource", "resource": { "uri": "file:///a.md", "text": "attached" } },
            { "type": "resource_link", "name": "b.md", "uri": "file:///b.md" },
        ] }),
        "look_up" => json!({ "content": text("No match"), "structuredContent": null }),
        "ask" => json!({ "content": text("Nobody answered"), "isError": true }),
        "guess_issue" => json!({ "resultType": "input_required", "inputRequests": {
            "which": { "method": "elicitation/create", "params": { "message": "Which project?" } },
        } }),
        _ => json!({ "content": text(&format!("{tool} got {arguments}")) }),
    }
}
