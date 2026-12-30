# MCP for Dekopon

Gives a [Dekopon](https://github.com/dekopon-agents/dekopon) agent the command `mcp`, which uses the tools
of any [MCP](https://modelcontextprotocol.io) service you allow. It reads the tools and their help from the
service each time, so nothing here changes when the service does.

```sh
mcp                                                  # the services
mcp tracker --search create issue                    # the tools that match
mcp tracker list_issues --help
mcp tracker list_issues P1 | jq '.items | length'
```

## Try the config

The files in [`examples/tracker`](examples/tracker) let one group's agent use a made-up issue tracker. With
`dekopon-brokerd` and OpenSSL on your path, this checks them, without a login and then with one. It calls no
service.

```sh
git clone --depth 1 https://github.com/dekopon-agents/dekopon-provider-mcp
cd dekopon-provider-mcp
curl -fsSLO https://github.com/dekopon-agents/dekopon-provider-mcp/releases/latest/download/mcp-provider.wasm
sh examples/tracker/check.sh
```

It prints `ok` twice, and warns that the example maps no people.

## Use your own

1. **Copy the grant** from [`broker.yaml`](examples/tracker/broker.yaml) into your broker's configuration.
   Put your service under `servers`, with an `about` that tells the agent what it is for, and its host in
   `allowedHosts`.
2. **Permit it.** [`open.cedar`](examples/tracker/open.cedar) lets a group's agent call every tool of every
   service you list. [`named-tools.cedar`](examples/tracker/named-tools.cedar) then holds one host to the
   tools you name. Change its host too, or it holds nothing.
3. **If the service needs a login,** save the token without the `Bearer` prefix in a file in a private
   directory outside the checkout. The broker's user must own that file and `secret-map.json` (mode 0600
   for both). Name the token file and your service in
   [`secret-map.json`](examples/tracker/secret-map.json), and add
   [`login.yaml`](examples/tracker/login.yaml) and [`login.cedar`](examples/tracker/login.cedar). The agent
   then asks for it by name: `mcp --secret drn:secret:mcp/tracker tracker list_issues P1`. Keep the
   `sink: none` entry as the default, or a call that names no login goes out with this one.
4. **[Install](https://dekopon-agents.github.io/providers/ship/#install)
   `ghcr.io/dekopon-agents/provider-mcp` by its digest,** with
   `providerSet: {lockPath: providers.lock.yaml, storePath: store}` in place of `providers:`.

Calling a tool takes two to five requests, and one more for each further page of tools. `maxRequests` and
`maxInjections` are 8 to leave room for that. Left out, `maxInjections` is 1, and the login runs out before
the tool is called.

## What it leaves open

- **One permit, `mcp.call`, covers every tool, those that write too.** The words `read` and `write` in a
  list are the service's own claim and hold nothing back. Only a rule like `named-tools.cedar` does.
- **The service writes its tools' descriptions and answers,** and they can steer the agent.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you choose.

Report a security hole
[privately, in the main repository](https://github.com/dekopon-agents/dekopon/security/advisories/new),
not in a public issue.
