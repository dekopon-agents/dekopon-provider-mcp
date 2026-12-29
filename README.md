# dekopon-provider-mcp

A [Dekopon](https://github.com/dekopon-agents/dekopon) provider that turns any
[MCP](https://modelcontextprotocol.io) service into a command. Its tools, their help and the checks
on their arguments are read from the service in the same command, so a service that changes its
tools needs no release here.

Start with `mcp` in a Dekopon shell. Look for `tracker  Issues and projects`. On a fresh checkout,
[try the synthetic tracker offline](#try-the-tracker-offline) without a running broker or an account.

```
mcp                                  the services, one line each
mcp tracker                          its tools, one line each: read, write or ?
mcp tracker --search create issue    the tools that match, best first
mcp tracker list_issues --help       one tool's arguments, choices and defaults
mcp tracker list_issues P1 | jq '.items | length'    # 2 on the synthetic tracker
```

Wrong words are refused before the tool is called, with exit 2 and the nearest right name. A tool's
own failure is its own words on stderr, with exit 1. `--help` or `-h` alone is always a request for
help, never a value or a call: `--title=--help` says it as text, and `--help=true` sets a tool's own
`help` argument.

- Exit 75: busy or rate limited; stderr gives the wait when the service named one.
- Exit 5: it may have taken effect. Check before sending it again.
- Exit 124: time ran out and nothing was called.

## Try the tracker offline

Run these commands from the repository root with the pinned Rust toolchain and `wasm-tools` on PATH.

```sh
cargo build --locked --release --target wasm32-unknown-unknown
export DEKOPON_PROVIDER_COMPONENT="$PWD/target/mcp-provider.wasm"
wasm-tools component new target/wasm32-unknown-unknown/release/dekopon_mcp_provider.wasm \
  -o "$DEKOPON_PROVIDER_COMPONENT"
cargo test --locked --test component
```

The [component tests](tests/component/cedar.rs) run the commands for you against loopback services.
Expect two issues with or without the login. Only the authenticated list and call carry a bearer.
`create_issue` exits 126 before the call leaves. Asking for the tracker login on another path
also exits 126. The public Internet test stays ignored.

To check the configuration too, run `sh examples/tracker/check.sh` in the same shell with
`dekopon-brokerd` and OpenSSL on PATH. The [script](examples/tracker/check.sh) copies the YAML
and both Cedar rules below into a private temporary directory. It checks the public setup before
creating a disposable value for the authenticated variant. Both checks print `ok` and warn about
missing identities because these examples map no users to a broker socket.

Verified with component 0.1.0 (SDK and test host 0.126.0), wasm-tools 1.264.0 and
`dekopon-brokerd check "$work/tracker.yaml" --materialized` on brokerd 0.183.0.

## Setting it up

### Public tracker

This example assumes an engineering group member already using agent `helper`. The operator lists
the service and grants `mcp.call` with HTTP access. It needs no secret map or login.

```yaml
apiVersion: dekopon.dev/brokerd/v1alpha1
socketPath: broker.sock
providers: [mcp-provider.wasm]
policiesPath: policies.cedar
principals:
  test-user:
    groups: [engineering]
providerSettings:
  mcp:
    servers:
      tracker:
        url: https://mcp.example.com/mcp
        about: Issues and projects
        # protocolVersion: "2025-11-25"   # optional
        # secret: drn:secret:mcp/tracker  # show the login in help
capabilities:
  mcp:
    constraints:
      timeoutMs: 30000
      http:
        allowedHosts: [mcp.example.com]
        allowedMethods: [POST]
        maxRequests: 8
        maxRequestBytes: 262144
        maxResponseBytes: 4194304
    capabilities:
      mcp.call: {}
```

### What Cedar can hold it to

Put both rules in `policies.cedar`. The first permits `mcp.call`, a write-capable operation,
for every tool on every granted service. The service supplies the `read` and `write` labels.
Neither label grants access.

```cedar
@id("mcp-open")
permit(principal in Dekopon::Group::"engineering", action == Dekopon::Action::"mcp.call", resource)
when { context.agent == "helper" };
```

The second restricts the tracker host to named tools while allowing initialization and every
page of `tools/list`. Even a named read needs the list to check its arguments.

```cedar
@id("tracker-named-tools-only")
forbid(principal, action == Dekopon::Action::"mcp.call", resource)
when { context has request }
when { context.request.url.host == "mcp.example.com" }
unless {
  context.request has body
  && (["initialize", "notifications/initialized", "tools/list"].contains(context.request.body.method)
      || (context.request.body.method == "tools/call"
          && ["list_issues", "get_issue"].contains(context.request.body.params.name)))
};
```

A tool the service adds later is refused until the rule names it. So is everything Cedar can't read,
such as a batch or a body over 16 KB, and that includes a long call to a tool the rule does name.

### Tracker with an optional bearer

Keep the public grant and both rules. To let `helper` request one service-issued bearer, the
operator makes three additions.

1. Put the raw value, without the `Bearer` prefix, in a broker-owned file (mode 0600 in a private
   directory) outside the checkout. Set the absolute `secureFile` path in
   [secret-map.json](examples/tracker/secret-map.json). Its `httpBearer` binding only sends
   the bearer for `mcp.call` POSTs to `https://mcp.example.com/mcp` with an exact path and no query.
2. Append [login.yaml](examples/tracker/login.yaml) to the broker YAML. It points to the map
   beside it and puts the tracker under `agents.helper.credentials.mcp.pick`. Keep the
   `sink: none` entry as the default. It has no credential and keeps unflagged requests anonymous.
   With only a single permitted pick, the broker can select it automatically.
3. Append [login.cedar](examples/tracker/login.cedar) to `policies.cedar`. It grants `secret.use`
   for that exact login to engineering through `helper` for `mcp.call`. Uncommenting `secret`
   in the tracker settings just shows the command in help.

Name the login before the service. The broker adds the header. Neither agent nor provider
receives the value. When replacing the example URL, update the HTTP grant, map and Cedar host
together so the tool restriction follows the tracker.

```sh
mcp --secret drn:secret:mcp/tracker tracker list_issues P1 | jq '.items | length'
```

Budget one injection per authenticated POST. MCP 2026-07-28 takes two for a list and a call.
Pinning `protocolVersion: "2025-11-25"` takes four including `initialize` and
`notifications/initialized`. Automatic fallback takes five including the first list attempt.
Add one per extra tool-list page. The default single injection runs out before the call, so the
map sets `maxInjections: 8` to match `maxRequests: 8`.

## What it doesn't do

It keeps no tool list between commands, answers no question a service asks back, and leaves out
resources and prompts. A tool whose definition breaks MCP's rules for `x-mcp-header` is left out of
the list and named below it.

## Building and testing

With [provider-workflows](https://github.com/dekopon-agents/provider-workflows) cloned next to this repository:

```sh
../provider-workflows/build.sh                     # writes mcp-provider.wasm
export DEKOPON_PROVIDER_COMPONENT=$PWD/mcp-provider.wasm
cargo test --locked
cargo test --locked --test component -- --ignored  # one call to a public service
```

[`tests/lists`](tests/lists/README.md) holds the tool lists of two public services.

Licensed under either of Apache-2.0 or MIT, at your option.
