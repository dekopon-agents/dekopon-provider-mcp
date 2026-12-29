# dekopon-provider-mcp

A [Dekopon](https://github.com/dekopon-agents/dekopon) provider that turns any
[MCP](https://modelcontextprotocol.io) service into a command. Its tools, their help and the checks
on their arguments are read from the service in the same command, so a service that changes its
tools needs no release here.

```
mcp                                  the services, one line each
mcp tracker                          its tools, one line each: read, write or ?
mcp tracker --search create issue    the tools that match, best first
mcp tracker list_issues --help       one tool's arguments, choices and defaults
mcp tracker list_issues --state open --labels bug,docs | jq '.items[].title'
```

Wrong words are refused before the tool is called, with exit 2 and the nearest right name. A tool's
own failure is its own words on stderr, with exit 1. `--help` or `-h` alone is always a request for
help, never a value or a call: `--title=--help` says it as text, and `--help=true` sets a tool's own
`help` argument.

- Exit 75: busy or rate limited; stderr gives the wait when the service named one.
- Exit 5: it may have taken effect. Check before sending it again.
- Exit 124: time ran out and nothing was called.

## Setting it up

It does nothing until an operator lists a service and grants `mcp.call`. A service needs a name, an
address and one line about it:

```yaml
providerSettings:
  mcp:
    servers:
      tracker:
        url: https://mcp.example.com/mcp
        about: Issues and projects
        # protocolVersion: "2025-11-25"   # optional
        # secret: drn:secret:mcp/tracker  # optional: the login its commands should name
```

It speaks MCP 2026-07-28 and falls back to the 2025-11-25 handshake. `protocolVersion` skips finding
out: it saves an older service one request, and helps when a service breaks on the first try.

The grant names each service's host:

```yaml
capabilities:
  mcp:
    constraints:
      timeoutMs: 60000
      http:
        allowedHosts: [mcp.example.com]
        allowedMethods: [POST]
        maxRequests: 8
        maxRequestBytes: 262144
        maxResponseBytes: 4194304
    capabilities:
      mcp.call: {}
```

A call takes two requests, or five to an older service, and one more for each further page of
its tool list.

A command names a login before the service: `mcp --secret drn:secret:mcp/tracker tracker list_issues`.
That asks the broker to add it as a bearer token, and the broker decides; this provider never sees it.
With `secret` in the settings, `mcp` and the help pages show the command that way. Without `--secret`
no login is asked for.

## What Cedar can hold it to

There is one capability, `mcp.call`, marked as able to write, because the provider can't know what a
tool does before it has asked the service. The `read` and `write` marks in a list are the service's
own word. Only a rule is a control.

Open, for every tool of every service the grant names:

```cedar
@id("mcp-open")
permit(principal in Dekopon::Group::"engineering", action == Dekopon::Action::"mcp.call", resource)
when { context.agent == "helper" };
```

Named tools only, for one service. Add it beside the open rule:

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
