//! The README rules and optional tracker login, run by the policy engine the broker uses.

use crate::broker::{TRACKER, json as output_json, run, synthetic_value};
use crate::server::server;
use dekopon_broker_host::RequestAuthorizer;
use dekopon_core::SecretSinkKind;
use dekopon_mcp_provider::McpProvider;
use dekopon_policy::{
    HttpRequestFacts, PolicyContext, PolicyDecision, PolicyEngine, PolicyRequest, PolicyTarget,
    PolicyWorld, RequestBody, SecretSelection,
};

use serde_json::{Value, json};
use std::sync::Arc;

const HOST: &str = "mcp.example.com";

/// The README's Cedar, the open rule and then the one that names tools.
fn rules() -> [String; 2] {
    let blocks: Vec<String> = include_str!("../../README.md")
        .split("```cedar\n")
        .skip(1)
        .filter_map(|block| Some(block.split_once("```")?.0.to_owned()))
        .collect();
    blocks.try_into().expect("two rules in the README")
}

fn engine(rules: &str) -> PolicyEngine {
    let manifest = dekopon_provider_sdk::provider::manifest::<McpProvider>().expect("the manifest");
    let capabilities = manifest
        .capabilities
        .into_iter()
        .map(|own| (own.id, manifest.id.clone()));
    let world = PolicyWorld::new([], capabilities)
        .expect("the world")
        .with_secrets([TRACKER.parse().expect("tracker login")])
        .with_group_members([(
            "test-user".parse().expect("principal"),
            "engineering".parse().expect("group"),
        )]);
    PolicyEngine::new(rules, &world).expect("the README's rules are valid")
}

fn request() -> PolicyRequest {
    let manifest = dekopon_provider_sdk::provider::manifest::<McpProvider>().expect("the manifest");
    let own = &manifest.capabilities[0];
    PolicyRequest {
        principal: "test-user".parse().expect("principal"),
        target: PolicyTarget::Capability {
            capability: own.id.clone(),
            provider: manifest.id.clone(),
            effect: own.effect,
            risk: own.risk,
        },
        context: PolicyContext {
            via: Some("gateway".to_owned()),
            agent: Some("helper".to_owned()),
            ..PolicyContext::default()
        },
    }
}

fn decide(engine: &PolicyEngine, host: &str, body: impl Into<Vec<u8>>) -> PolicyDecision {
    engine.authorize_http(
        request(),
        HttpRequestFacts {
            method: "POST".to_owned(),
            host: host.to_owned(),
            path: "/mcp".to_owned(),
            query: String::new(),
            headers: Vec::new(),
            body: RequestBody::Buffered(body.into()),
            content_type: Some("application/json".to_owned()),
        },
    )
}

fn call(tool: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
}

const HANDSHAKE_AND_LIST: [&str; 3] = ["initialize", "notifications/initialized", "tools/list"];

/// Requests a rule that names tools must refuse, however they are dressed.
fn dressed_up_writes() -> Vec<(&'static str, String)> {
    let write = call("create_issue", json!({ "title": "x" }));
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    vec![
        ("a write", write.to_string()),
        ("a write in a batch", json!([write]).to_string()),
        ("a write behind a list in a batch", json!([list, write]).to_string()),
        (
            "a write over 16 KB",
            call("create_issue", json!({ "body": "x".repeat(17_000) })).to_string(),
        ),
        (
            "a write that says its method twice",
            r#"{"method":"tools/list","method":"tools/call","params":{"name":"create_issue"}}"#.to_owned(),
        ),
        ("a call without a name", json!({ "method": "tools/call", "params": {} }).to_string()),
        ("a call without params", json!({ "method": "tools/call" }).to_string()),
        (
            "a call with two names",
            json!({ "method": "tools/call", "params": { "name": ["list_issues", "create_issue"] } }).to_string(),
        ),
        ("another method", json!({ "method": "resources/read" }).to_string()),
        ("no method", "{}".to_owned()),
        ("not JSON", "tools/list".to_owned()),
        ("nothing", String::new()),
    ]
}

#[test]
fn the_open_rule_lets_every_request_through() {
    let [open, _] = rules();
    let engine = engine(&open);
    let decision = engine.authorize(request());
    assert!(decision.allowed, "{decision:?}");
    for method in HANDSHAKE_AND_LIST {
        assert!(decide(&engine, HOST, json!({ "method": method }).to_string()).allowed);
    }
    for (what, body) in dressed_up_writes() {
        let decision = decide(&engine, HOST, body);
        assert!(decision.allowed, "{what}: {decision:?}");
    }
    let mut stranger = request();
    stranger.context.agent = Some("another".to_owned());
    assert!(!engine.authorize(stranger).allowed);
}

#[test]
fn the_named_tools_rule_refuses_every_other_tool_however_it_is_sent() {
    let engine = engine(&rules().concat());
    let decision = engine.authorize(request());
    assert!(decision.allowed, "{decision:?}");
    for method in HANDSHAKE_AND_LIST {
        let decision = decide(&engine, HOST, json!({ "method": method }).to_string());
        assert!(decision.allowed, "{method}: {decision:?}");
    }
    for tool in ["list_issues", "get_issue"] {
        assert!(decide(&engine, HOST, call(tool, json!({ "limit": 5 })).to_string()).allowed);
    }
    for (what, body) in dressed_up_writes() {
        let decision = decide(&engine, HOST, body.clone());
        assert!(!decision.allowed, "{what}: {decision:?}");
        assert!(
            decide(&engine, "mcp.example.org", body).allowed,
            "{what}, to another service"
        );
    }
    // The README says so: what Cedar can't read is refused, a named tool's call as well.
    let long = call("list_issues", json!({ "query": "x".repeat(17_000) }));
    assert!(!decide(&engine, HOST, long.to_string()).allowed);
}

/// The same rules on the requests the component itself makes.
fn cedar(rules: &str) -> RequestAuthorizer {
    let engine = Arc::new(engine(&rules.replace(HOST, "127.0.0.1")));
    Arc::new(move |facts| {
        let facts = HttpRequestFacts {
            method: facts.method,
            host: facts.host,
            path: facts.path,
            query: facts.query,
            headers: facts.headers,
            body: facts
                .body
                .map_or(RequestBody::Streamed, RequestBody::Buffered),
            content_type: facts.content_type,
        };
        let engine = Arc::clone(&engine);
        // Off the component's own small stack, which Cedar's recursion guard refuses to run on.
        let decision = std::thread::spawn(move || engine.authorize_http(request(), facts))
            .join()
            .expect("a decision");
        assert!(decision.refusal.is_none(), "{decision:?}");
        Box::pin(async move { decision.allowed })
    })
}

#[test]
fn the_component_s_own_requests_pass_or_stop_as_the_rules_say() {
    let [open, named] = rules();
    let locked = [open.clone(), named].concat();
    let read = ["list_issues", "P1"];
    let write = ["create_issue", "--project", "P1", "--title", "A"];
    for service in ["guarded", "guarded-older"] {
        let calls = || {
            let methods = server().methods(service);
            methods.iter().filter(|own| *own == "tools/call").count()
        };
        let run = |words: &[&str], rules: &str| {
            run(&[&[service], words].concat(), None, Some(cedar(rules)))
        };
        assert_eq!(run(&read, &locked).status, 0);
        assert_eq!(calls(), 1);
        let refused = run(&write, &locked);
        assert_eq!(refused.status, 126, "{refused:?}");
        assert_eq!(calls(), 1, "the write never left");
        assert_eq!(run(&write, &open).status, 0);
        assert_eq!(calls(), 2);
    }
}

const TRACKER_POLICY: &str = include_str!("../../examples/tracker/login.cedar");

#[test]
fn only_the_helper_can_request_the_tracker_login() {
    let public = rules().concat();
    let mut login = request();
    login.target = PolicyTarget::SecretUse {
        secret: TRACKER.parse().expect("tracker login"),
        capability: "mcp.call".parse().expect("capability"),
        provider: "mcp".parse().expect("provider"),
        sink: SecretSinkKind::HttpBearer,
        selection: SecretSelection::Proposed,
    };
    assert!(!engine(&public).authorize(login.clone()).allowed);
    let policy = engine(TRACKER_POLICY);
    assert!(policy.authorize(login.clone()).allowed);
    login.context.agent = Some("another".to_owned());
    assert!(!policy.authorize(login).allowed);
}

#[test]
fn the_tracker_alone_gets_the_requested_bearer() {
    let public = rules().concat();
    let authenticated = format!("{public}{TRACKER_POLICY}");
    let read = ["tracker", "list_issues", "P1"];
    let call = |words: &[&str], rules: &str| run(words, None, Some(cedar(rules)));
    let anonymous = call(&read, &public);
    assert_eq!(
        output_json(&anonymous)["items"]
            .as_array()
            .expect("items")
            .len(),
        2
    );
    let with_login = |service| {
        server()
            .seen(service)
            .into_iter()
            .filter(|seen| seen.headers.contains_key("authorization"))
            .collect::<Vec<_>>()
    };
    assert!(with_login("tracker").is_empty());
    let named = |words: &[&str]| call(&[&["--secret", TRACKER], words].concat(), &authenticated);
    assert_eq!(output_json(&named(&read)), output_json(&anonymous));
    let sent = with_login("tracker");
    assert_eq!(
        sent.iter().map(|seen| seen.method()).collect::<Vec<_>>(),
        ["tools/list", "tools/call"]
    );
    assert!(
        sent.iter()
            .all(|seen| seen.headers["authorization"] == format!("Bearer {}", synthetic_value()))
    );

    let write = named(&["tracker", "create_issue", "--project", "P1", "--title", "A"]);
    assert_eq!(write.status, 126, "{write:?}");
    let sent = with_login("tracker");
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2].method(), "tools/list");

    // Both services are on the same permitted HTTP host. Only the path changes.
    let elsewhere = named(&["private", "list_issues", "P1"]);
    assert_eq!(elsewhere.status, 126, "{elsewhere:?}");
    assert!(with_login("private").is_empty());
}
