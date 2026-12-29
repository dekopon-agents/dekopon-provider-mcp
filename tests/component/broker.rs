//! What a broker does with one command: the words become a proposal, the proposal is authorized
//! under a grant, and every request the component sends can be put to Cedar.

use crate::server::server;
use dekopon_broker_host::{
    BoundCredential, BrokerHostError, BrokerHostLimits, BrokerHostOptions, BrokerProviderRegistry,
    CommandRunOutcome, HttpInvocation, RequestAuthorizer, Streams, asset::AssetInputs,
};
use dekopon_capability::{
    ExecutionConstraints, HttpConstraints, ProposedInvocation, SecretUseGrant,
    broker::AuthorizationGate,
};
use dekopon_core::{Actor, SecretBytes, SecretUseProposal, TraceId};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::OnceLock;
use tokio::runtime::Runtime;

pub fn component() -> PathBuf {
    std::env::var_os("DEKOPON_PROVIDER_COMPONENT")
        .expect("DEKOPON_PROVIDER_COMPONENT must point at a freshly built component")
        .into()
}

#[derive(Debug)]
pub struct Output {
    pub status: u8,
    pub stdout: String,
    pub stderr: String,
}

/// What the broker says when a request falls outside the grant or the policy.
const REFUSED_BY_THE_BROKER: u8 = 126;

struct Broker {
    runtime: Runtime,
    registry: BrokerProviderRegistry,
}

/// One for the whole test run: loading compiles the component.
fn broker() -> &'static Broker {
    static BROKER: OnceLock<Broker> = OnceLock::new();
    BROKER.get_or_init(|| {
        let runtime = Runtime::new().expect("runtime");
        let mut servers = server().services();
        servers["deepwiki"] = json!({
            "url": "https://mcp.deepwiki.com/mcp",
            "about": "Questions about any public GitHub repository",
        });
        let settings = json!({ "servers": servers }).to_string();
        let options = BrokerHostOptions {
            provider_settings: std::sync::Arc::new(
                [("mcp".parse().expect("provider"), settings)].into(),
            ),
            ..BrokerHostOptions::default()
        };
        let registry = runtime
            .block_on(BrokerProviderRegistry::load_with_options(
                [component()],
                BrokerHostLimits::default(),
                None,
                &options,
            ))
            .expect("the component loads");
        Broker { runtime, registry }
    })
}

/// The login a command names, which the broker is asked for and this provider never sees.
pub fn named_login(line: &str) -> Option<SecretUseProposal> {
    let Broker { runtime, registry } = broker();
    let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    let outcome = runtime
        .block_on(registry.run_command("mcp", &words, false))
        .expect("the command runs");
    match outcome {
        CommandRunOutcome::Proposed { secret_use, .. } => secret_use,
        other => panic!("{other:?}"),
    }
}

/// Runs `mcp` with these words, split at spaces.
pub fn mcp(line: &str) -> Output {
    let words: Vec<&str> = line.split_whitespace().collect();
    run(&words, None, None)
}

pub fn run(words: &[&str], piped: Option<&str>, cedar: Option<RequestAuthorizer>) -> Output {
    let Broker { runtime, registry } = broker();
    let words: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
    let outcome = runtime
        .block_on(registry.run_command("mcp", &words, piped.is_some()))
        .expect("the command runs");
    let (capability, input, secret_use) = match outcome {
        CommandRunOutcome::Proposed {
            capability,
            input,
            secret_use,
            ..
        } => (capability, input, secret_use),
        CommandRunOutcome::Rendered {
            stdout,
            stderr,
            status,
        } => {
            return Output {
                status,
                stdout,
                stderr,
            };
        }
        CommandRunOutcome::Failed { error } => panic!("{}", error.message),
    };
    let mut constraints = grant();
    constraints.secret_use = secret_use.as_ref().map(|_| tracker_grant());
    let credential = constraints.secret_use.as_ref().map(|binding| {
        BoundCredential::secret_bearer(SecretBytes::new(synthetic_value().into_bytes()), binding)
            .expect("synthetic bearer")
    });
    let proposal = ProposedInvocation::new(
        "one-call".parse().expect("invocation"),
        capability,
        Actor::Agent {
            agent: "helper".parse().expect("agent"),
        },
        TraceId::new([1; 16]).expect("trace"),
        input,
    )
    .with_secret_use(secret_use);
    let authorized = AuthorizationGate::new()
        .authorize(
            proposal,
            "mcp".parse().expect("provider"),
            "decision".to_owned(),
            "broker".parse().expect("principal"),
            "a".repeat(64),
            constraints,
        )
        .expect("the grant is valid");

    let (stdout, mut reader) = UnixStream::pair().expect("stdout");
    let stdin = piped.map(|body| {
        let (stdin, mut writer) = UnixStream::pair().expect("stdin");
        writer.write_all(body.as_bytes()).expect("stdin takes it");
        stdin.into()
    });
    let printed = std::thread::spawn(move || {
        let mut printed = String::new();
        reader.read_to_string(&mut printed).map(|_| printed)
    });
    let result = runtime.block_on(registry.invoke_with_storage(
        authorized,
        credential,
        None,
        HttpInvocation {
            authorizer: cedar,
            ..HttpInvocation::default()
        },
        AssetInputs {
            streams: Some(Streams {
                stdin,
                stdout: stdout.into(),
            }),
            ..AssetInputs::default()
        },
    ));
    let stdout = printed.join().expect("reader").expect("UTF-8 output");
    let (status, stderr) = match result {
        Ok(output) => (0, output.stderr),
        Err(failure) => match *failure.error {
            BrokerHostError::ProviderFailure { status, stderr, .. } => (status, stderr),
            error @ BrokerHostError::HostCallRejected { .. } => {
                (REFUSED_BY_THE_BROKER, error.to_string())
            }
            error => panic!("{error}"),
        },
    };
    Output {
        status,
        stdout,
        stderr,
    }
}

pub const TRACKER: &str = "drn:secret:mcp/tracker";

pub fn synthetic_value() -> String {
    "x".repeat(24)
}

/// Use the published binding, moving only the tracker endpoint to the fixture.
fn tracker_grant() -> SecretUseGrant {
    let map: Value = serde_json::from_str(include_str!("../../examples/tracker/secret-map.json"))
        .expect("example map");
    let tracker = map["secrets"]
        .as_array()
        .expect("secrets")
        .iter()
        .find(|entry| entry["drn"] == TRACKER)
        .expect("tracker login");
    let mut binding = tracker["bindings"][0].clone();
    assert_eq!(binding["allowedHosts"], tracker["destinations"]);
    assert_eq!(binding["allowedHosts"], json!(["mcp.example.com"]));
    assert_eq!(
        binding["allowedPaths"],
        json!([{"match": "exact", "path": "/mcp"}])
    );
    assert_eq!(
        binding["maxInjections"],
        grant().http.expect("HTTP").max_requests
    );
    binding["allowedHosts"][0] = server().authority().into();
    binding["allowedPaths"][0]["path"] = "/tracker".into();
    binding["secret"] = tracker["drn"].clone();
    let fields = binding.as_object_mut().expect("binding");
    assert_eq!(fields.remove("capabilities"), Some(json!(["mcp.call"])));
    let id = fields.remove("id").expect("binding id");
    binding["bindingId"] = id;
    serde_json::from_value(binding).expect("tracker grant")
}

/// The grant the README shows, with this machine's server added.
fn grant() -> ExecutionConstraints {
    ExecutionConstraints {
        timeout_ms: 30_000,
        http: Some(HttpConstraints {
            allowed_hosts: vec![server().authority(), "mcp.deepwiki.com".to_owned()],
            allowed_methods: vec!["POST".to_owned()],
            max_requests: 8,
            max_request_bytes: 262_144,
            max_response_bytes: 4 * 1024 * 1024,
            allow_plaintext_loopback: true,
            propagate_trace: false,
            request_templates: Vec::new(),
            signed_download: None,
        }),
        storage: None,
        asset: None,
        secret_use: None,
    }
}

pub fn json(output: &Output) -> Value {
    assert_eq!(output.status, 0, "{output:?}");
    serde_json::from_str(&output.stdout).expect("JSON on stdout")
}
