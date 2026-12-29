//! MCP over HTTP: 2026-07-28, where every request stands alone, and the 2025-11-25 handshake.

use crate::mirror::{HeaderFault, mirrors};
use crate::settings::{Protocol, Service};
use dekopon_provider_sdk::provider::{
    Header, Http, HttpBuildError, HttpError, HttpErrorCode, Request, Response, method,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::fmt;
use std::str::Utf8Error;

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const SESSION: &str = "mcp-session-id";
const INTERNAL_ERROR: i64 = -32603;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    pub annotations: Option<Annotations>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    pub read_only_hint: Option<bool>,
}

/// A service's tools, and the ones whose definitions MCP says a client must leave out.
pub struct Listing {
    pub tools: Vec<Tool>,
    pub left_out: Vec<(Tool, HeaderFault)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    tools: Vec<Tool>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hello {
    protocol_version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallResult {
    pub result_type: Option<String>,
    pub input_requests: Option<Box<RawValue>>,
    pub content: Option<Vec<Block>>,
    /// `null` is a result too, so it isn't the same as nothing.
    #[serde(default, deserialize_with = "present")]
    pub structured_content: Option<Box<RawValue>>,
    pub is_error: Option<bool>,
}

fn present<'de, D: Deserializer<'de>>(given: D) -> Result<Option<Box<RawValue>>, D::Error> {
    Deserialize::deserialize(given).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    #[serde(rename = "type")]
    pub kind: String,
    pub text: Option<String>,
    pub name: Option<String>,
    pub uri: Option<String>,
    pub mime_type: Option<String>,
    pub resource: Option<Resource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub uri: Option<String>,
    pub text: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl fmt::Display for RpcError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)?;
        match &self.data {
            None | Some(Value::Null) => Ok(()),
            Some(data) => write!(out, "\n{}", crate::schema::text(data)),
        }
    }
}

/// Any JSON-RPC message a service may put in a reply.
#[derive(Deserialize)]
struct Incoming {
    id: Option<Value>,
    method: Option<String>,
    params: Option<Box<RawValue>>,
    result: Option<Box<RawValue>>,
    error: Option<RpcError>,
}

/// Why a request got no usable answer.
#[derive(Debug)]
pub enum Fault {
    Http(HttpError),
    Request(HttpBuildError),
    /// The service said no in MCP's own words.
    Rpc {
        status: u16,
        error: Box<RpcError>,
        wait: Option<String>,
    },
    /// An HTTP failure with no MCP message in it.
    Status {
        status: u16,
        said: String,
        wait: Option<String>,
    },
    NotText(Utf8Error),
    Unreadable(serde_json::Error),
    NoReply {
        status: u16,
    },
    /// An older service can ask in the middle of its reply.
    Asked {
        method: String,
        params: String,
    },
    /// Neither protocol version got a tool list.
    Neither {
        modern: Box<Fault>,
        legacy: Box<Fault>,
    },
}

fn answered(
    out: &mut fmt::Formatter<'_>,
    service: &str,
    status: u16,
    wait: Option<&str>,
) -> fmt::Result {
    write!(out, "{service} answered {status}")?;
    match status {
        401 | 403 => write!(
            out,
            ", which refuses this login or the lack of one. `mcp` shows the login a \
             service needs; without one there, ask the operator"
        ),
        429 => write!(
            out,
            ", which means too many requests; wait{} before the next",
            wait.unwrap_or("")
        ),
        _ => Ok(()),
    }
}

impl Fault {
    pub fn describe(&self, out: &mut fmt::Formatter<'_>, service: &str) -> fmt::Result {
        match self {
            Self::Http(cause) if self.may_have_run() => {
                write!(out, "{service} gave no answer: {cause}")
            }
            Self::Http(cause) => write!(out, "{service} can't be reached: {cause}"),
            Self::Request(cause) => write!(out, "{service} can't be sent this request: {cause}"),
            Self::Rpc {
                status: 200..=299,
                error,
                ..
            } => write!(out, "{service} refused: {error}"),
            Self::Rpc {
                status,
                error,
                wait,
            } => {
                writeln!(out, "{error}")?;
                answered(out, service, *status, wait.as_deref())
            }
            Self::Status { status, said, wait } => {
                answered(out, service, *status, wait.as_deref())?;
                if !said.is_empty() {
                    write!(out, ": {said}")?;
                }
                Ok(())
            }
            Self::NotText(cause) => write!(out, "{service} sent a reply that isn't text: {cause}"),
            Self::Unreadable(cause) => {
                write!(out, "{service} sent a reply MCP doesn't allow: {cause}")
            }
            Self::NoReply { status } => {
                write!(
                    out,
                    "{service} answered {status} without a reply to this request"
                )
            }
            Self::Asked { method, params } => write!(
                out,
                "{service} asked a question back, which this command can't answer: {method} {params}"
            ),
            Self::Neither { modern, legacy } => {
                write!(out, "{service} speaks neither MCP {MODERN} (")?;
                modern.describe(out, "it")?;
                write!(out, ") nor {LEGACY} (")?;
                legacy.describe(out, "it")?;
                write!(out, ")")
            }
        }
    }

    /// Whether this is how a service from before 2026-07-28 meets a request without a handshake.
    fn is_from_an_older_service(&self) -> bool {
        const HEADER_MISMATCH: i64 = -32020;
        const MISSING_CAPABILITY: i64 = -32021;
        const UNSUPPORTED_VERSION: i64 = -32022;
        const NO_SUCH_METHOD: i64 = -32601;
        match self {
            Self::Rpc { status, error, .. } => match error.code {
                HEADER_MISMATCH | MISSING_CAPABILITY => false,
                UNSUPPORTED_VERSION => {
                    let supported = error.data.as_ref().and_then(|data| data.get("supported"));
                    let versions = supported.and_then(Value::as_array).into_iter().flatten();
                    versions.filter_map(Value::as_str).any(|own| own < MODERN)
                }
                NO_SUCH_METHOD if *status == 404 => false,
                _ => !says_nothing_of_versions(*status),
            },
            Self::Status { status, .. } => {
                (400..500).contains(status) && !says_nothing_of_versions(*status)
            }
            _ => false,
        }
    }

    /// Whether a tool may have run although its answer never came.
    pub fn may_have_run(&self) -> bool {
        match self {
            Self::Http(cause) => matches!(
                cause.code,
                HttpErrorCode::Timeout
                    | HttpErrorCode::Protocol
                    | HttpErrorCode::ResponseTooLarge
                    | HttpErrorCode::Internal
            ),
            Self::Status { status, .. } => *status >= 500,
            Self::Rpc { status, error, .. } => *status >= 500 || error.code == INTERNAL_ERROR,
            Self::NotText(_) | Self::Unreadable(_) | Self::NoReply { .. } | Self::Asked { .. } => {
                true
            }
            Self::Request(_) | Self::Neither { .. } => false,
        }
    }
}

fn says_nothing_of_versions(status: u16) -> bool {
    matches!(status, 401 | 403 | 407 | 408 | 429 | 500..)
}

enum Era {
    Modern,
    /// `initialize` is on its way, and no version is agreed yet.
    Opening,
    Legacy {
        version: String,
        session: Option<Vec<u8>>,
    },
}

/// One service for the length of one command.
pub struct Connection<'a> {
    http: &'a Http,
    url: &'a str,
    era: Era,
    sent: u32,
}

impl<'a> Connection<'a> {
    /// Settles the protocol version on `tools/list`, which changes nothing and so can be asked
    /// twice. By the time a tool is called, there is nothing left to find out.
    pub fn open(http: &'a Http, service: &'a Service) -> Result<(Self, Listing), Fault> {
        let mut connection = Self {
            http,
            url: &service.url,
            era: Era::Modern,
            sent: 0,
        };
        let first = match service.protocol_version {
            Some(Protocol::Modern) => connection.page(None)?,
            Some(Protocol::Legacy) => connection.shake_hands_and_list()?,
            None => match connection.page(None) {
                Ok(page) => page,
                Err(modern) if modern.is_from_an_older_service() => connection
                    .shake_hands_and_list()
                    .map_err(|legacy| Fault::Neither {
                        modern: Box::new(modern),
                        legacy: Box::new(legacy),
                    })?,
                Err(fault) => return Err(fault),
            },
        };
        let mut tools = first.tools;
        let mut cursor = first.next_cursor;
        // The grant's own request limit ends a list that never does.
        while let Some(next) = cursor {
            let page = connection.page(Some(&next))?;
            tools.extend(page.tools);
            cursor = page.next_cursor;
        }
        let listing = connection.keep_valid(tools);
        Ok((connection, listing))
    }

    fn keep_valid(&self, tools: Vec<Tool>) -> Listing {
        let mut listing = Listing {
            tools: Vec::new(),
            left_out: Vec::new(),
        };
        for tool in tools {
            match (&self.era, mirrors(&tool.input_schema)) {
                (Era::Modern, Err(fault)) => listing.left_out.push((tool, fault)),
                _ => listing.tools.push(tool),
            }
        }
        listing
    }

    /// Takes the connection with it, so a call that failed can't be sent again.
    pub fn call(mut self, tool: &Tool, arguments: Map<String, Value>) -> Result<CallResult, Fault> {
        let mut headers = Vec::new();
        if let (Era::Modern, Ok(mirrors)) = (&self.era, mirrors(&tool.input_schema)) {
            headers.push(("mcp-name".to_owned(), header_text(&tool.name)));
            let sent = mirrors.iter().filter_map(|mirror| {
                let value = mirror.value(&arguments)?;
                Some((mirror.header(), header_text(&crate::schema::text(value))))
            });
            headers.extend(sent);
        }
        let params = Map::from_iter([
            ("name".to_owned(), Value::String(tool.name.clone())),
            ("arguments".to_owned(), Value::Object(arguments)),
        ]);
        let is_older = !matches!(self.era, Era::Modern);
        let id = self.next_id();
        let response = self.post("tools/call", Some(id), params, headers)?;
        let (mut result, asked): (CallResult, _) = answer(&response, id)?;
        match asked {
            // The service gave up waiting for an answer, so its question is what went wrong.
            Some(asked) if result.is_error == Some(true) => return Err(asked),
            _ => {}
        }
        // Before 2026-07-28 the structured result was always an object, and null meant none.
        let structured = result.structured_content.as_deref();
        if is_older && structured.is_some_and(|data| data.get() == "null") {
            result.structured_content = None;
        }
        Ok(result)
    }

    fn page(&mut self, cursor: Option<&str>) -> Result<Page, Fault> {
        let cursor = cursor.map(|cursor| ("cursor".to_owned(), Value::String(cursor.to_owned())));
        let id = self.next_id();
        let response = self.post("tools/list", Some(id), Map::from_iter(cursor), Vec::new())?;
        answer(&response, id).map(|(page, _)| page)
    }

    fn shake_hands_and_list(&mut self) -> Result<Page, Fault> {
        self.era = Era::Opening;
        let params = Map::from_iter([
            ("protocolVersion".to_owned(), json!(LEGACY)),
            ("capabilities".to_owned(), json!({})),
            ("clientInfo".to_owned(), me()),
        ]);
        let id = self.next_id();
        let response = self.post("initialize", Some(id), params, Vec::new())?;
        let (hello, _): (Hello, _) = answer(&response, id)?;
        let session = response
            .headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case(SESSION));
        self.era = Era::Legacy {
            version: hello.protocol_version,
            session: session.map(|header| header.value.clone()),
        };
        let done = self.post("notifications/initialized", None, Map::new(), Vec::new())?;
        if !(200..300).contains(&done.status) {
            return Err(refusal(&done));
        }
        self.page(None)
    }

    fn next_id(&mut self) -> u32 {
        self.sent += 1;
        self.sent
    }

    fn post(
        &self,
        rpc: &str,
        id: Option<u32>,
        mut params: Map<String, Value>,
        headers: Vec<(String, String)>,
    ) -> Result<Response, Fault> {
        let mut request = Request::new(method::POST, self.url).map_err(Fault::Request)?;
        let mut header = |name: &str, value: &[u8]| {
            let header = Header::new(name, value).map_err(Fault::Request)?;
            request.headers.push(header);
            Ok(())
        };
        header("content-type", b"application/json")?;
        header("accept", b"application/json, text/event-stream")?;
        match &self.era {
            Era::Modern => {
                header("mcp-protocol-version", MODERN.as_bytes())?;
                header("mcp-method", rpc.as_bytes())?;
                params.insert(
                    "_meta".to_owned(),
                    json!({
                        "io.modelcontextprotocol/protocolVersion": MODERN,
                        "io.modelcontextprotocol/clientInfo": me(),
                        "io.modelcontextprotocol/clientCapabilities": {},
                    }),
                );
            }
            Era::Opening => {}
            Era::Legacy { version, session } => {
                header("mcp-protocol-version", version.as_bytes())?;
                if let Some(session) = session {
                    header(SESSION, session)?;
                }
            }
        }
        for (name, value) in headers {
            header(&name, value.as_bytes())?;
        }
        let mut body = json!({ "jsonrpc": "2.0", "method": rpc });
        if let Some(id) = id {
            body["id"] = id.into();
        }
        if !params.is_empty() {
            body["params"] = params.into();
        }
        let request = request.with_body(body.to_string());
        self.http.send(request).map_err(Fault::Http)
    }
}

fn me() -> Value {
    json!({ "name": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION") })
}

/// The result for this request, from a JSON body or an event stream that has ended, and the question
/// an older service asked on the way.
fn answer<T: DeserializeOwned>(response: &Response, id: u32) -> Result<(T, Option<Fault>), Fault> {
    let status = response.status;
    let failed = !(200..300).contains(&status);
    let text = match std::str::from_utf8(&response.body) {
        Ok(text) => text,
        Err(_unreadable_page) if failed => return Err(refusal(response)),
        Err(cause) => return Err(Fault::NotText(cause)),
    };
    let messages = if text.trim_start().starts_with('{') {
        vec![text.to_owned()]
    } else {
        events(text)
    };
    let mut other = None;
    let mut asked = None;
    for message in messages {
        let message: Incoming = match serde_json::from_str(&message) {
            Ok(message) => message,
            Err(cause) => {
                other = other.or(Some(Fault::Unreadable(cause)));
                continue;
            }
        };
        let is_mine = message.id.as_ref().is_some_and(|own| *own == id);
        let has_no_id = message.id.as_ref().is_none_or(Value::is_null);
        match message {
            Incoming {
                error: Some(error), ..
            } if is_mine || has_no_id => {
                return Err(asked.unwrap_or_else(|| Fault::Rpc {
                    status,
                    error: Box::new(error),
                    wait: retry_after(response),
                }));
            }
            Incoming {
                result: Some(result),
                ..
            } if is_mine => {
                let result = serde_json::from_str(result.get()).map_err(Fault::Unreadable)?;
                return Ok((result, asked));
            }
            Incoming {
                method: Some(method),
                params,
                ..
            } if !has_no_id => {
                asked = Some(Fault::Asked {
                    method,
                    params: params.map_or_else(String::new, |params| params.get().to_owned()),
                });
            }
            _ => {}
        }
    }
    Err(match asked.or(other) {
        _ if failed => refusal(response),
        Some(fault) => fault,
        None => Fault::NoReply { status },
    })
}

fn retry_after(response: &Response) -> Option<String> {
    let header = response
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("retry-after"))?;
    let value = String::from_utf8_lossy(&header.value);
    let value = value.replace(
        |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
        " ",
    );
    let value = value.trim();
    match value {
        "" => None,
        seconds if seconds.bytes().all(|b| b.is_ascii_digit()) => {
            Some(format!(" {seconds} seconds"))
        }
        date => Some(format!(" until {date}")),
    }
}

/// A failure that isn't an answer, with the start of what came with it.
fn refusal(response: &Response) -> Fault {
    let said = String::from_utf8_lossy(&response.body);
    let mut said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    if said.len() > 300 {
        said.truncate(said.floor_char_boundary(300));
        said.push('…');
    }
    Fault::Status {
        status: response.status,
        said,
        wait: retry_after(response),
    }
}

/// The data of each server-sent event.
fn events(stream: &str) -> Vec<String> {
    let mut events = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    let stream = stream.replace("\r\n", "\n").replace('\r', "\n");
    // The added blank line ends a last event the service left open.
    for line in stream.split('\n').chain([""]) {
        if let Some(more) = line.strip_prefix("data:") {
            data.push(more.strip_prefix(' ').unwrap_or(more));
        } else if line.is_empty() && !data.is_empty() {
            events.push(data.join("\n"));
            data.clear();
        }
    }
    events
}

/// A value as a header carries it: as it is when that's safe, else in MCP's Base64 wrapping.
fn header_text(value: &str) -> String {
    let plain = value.trim() == value
        && value.bytes().all(|byte| (0x20..0x7f).contains(&byte))
        && !value.starts_with("=?base64?");
    if plain {
        value.to_owned()
    } else {
        format!("=?base64?{}?=", base64(value.as_bytes()))
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let group = |group: &[u8]| {
        let bits = (0..3).fold(0_usize, |bits, at| {
            bits << 8 | usize::from(group.get(at).copied().unwrap_or_default())
        });
        let len = group.len();
        (0..4).map(move |at| {
            if at > len {
                '='
            } else {
                char::from(ALPHABET[bits >> (18 - 6 * at) & 63])
            }
        })
    };
    bytes.chunks(3).flat_map(group).collect()
}

#[cfg(test)]
mod tests {
    use super::{events, header_text};

    #[test]
    fn header_values_match_the_specification_s_examples() {
        for (value, header) in [
            ("us-west1", "us-west1"),
            ("Hello, 世界", "=?base64?SGVsbG8sIOS4lueVjA==?="),
            (" padded ", "=?base64?IHBhZGRlZCA=?="),
            ("line1\nline2", "=?base64?bGluZTEKbGluZTI=?="),
            ("=?base64?literal?=", "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?="),
        ] {
            assert_eq!(header_text(value), header, "{value:?}");
        }
    }

    #[test]
    fn a_stream_is_read_whatever_its_line_ends_comments_and_split_data() {
        for end in ["\n", "\r\n", "\r"] {
            let stream = [
                ": ping",
                "",
                "event: message",
                "data: {\"a\":",
                "data:1}",
                "",
                "data: 2",
            ];
            assert_eq!(events(&stream.join(end)), ["{\"a\":\n1}", "2"]);
        }
    }
}
