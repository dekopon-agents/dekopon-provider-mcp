# Changelog

## [0.4.0] - 2026-12-30

- Move the MCP tracker setup into runnable examples (#6)

## [0.3.0] - 2026-12-29

- Document and test an optional bearer for the MCP tracker (#5)

## [0.2.0] - 2026-12-29

- Release from main, without a pull request (#3)
- Keep HTTP status and retry guidance beside MCP errors (#4)

## [0.1.0] - 2026-12-23

- `mcp` lists the MCP services an operator set up, `mcp SERVER` lists and searches a service's tools, and `mcp SERVER TOOL --help` shows a tool's arguments. All of it is read from the service in the same command.
- `mcp SERVER TOOL [flags]` checks the arguments, calls the tool once and prints its JSON or text. Wrong words are refused before the call.
- Speaks MCP 2026-07-28 and falls back to the 2025-11-25 handshake.
- `mcp --secret DRN SERVER` asks the broker to add a login; the provider never sees it.
- One capability, `mcp.call`, marked as an external write. It does nothing until an operator lists a service and grants it.
