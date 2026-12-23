# dekopon-provider-mcp

A Dekopon provider. `dekopon-provider-mcp` turns any MCP service into a command, with its tools, help and checked arguments read from the service itself.

It does nothing yet: the `mcp` command word has a help page and no features.

## Building and testing

With [provider-workflows](https://github.com/dekopon-agents/provider-workflows) cloned next to this repository:

```sh
../provider-workflows/build.sh                     # writes mcp-provider.wasm
DEKOPON_PROVIDER_COMPONENT=$PWD/mcp-provider.wasm cargo test --locked
```

Licensed under either of Apache-2.0 or MIT, at your option.
