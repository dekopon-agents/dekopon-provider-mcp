---
name: mcp
description: Use any MCP service an operator set up as a shell command. Find a tool, read its arguments, call it, filter the result with jq, and join two calls in one step.
---

# `mcp`

`mcp` reaches services that have no command of their own. If a service has one, such as `gh`, use that.

## Find, read, call

```sh
mcp                                   # the services
mcp tracker --search create issue     # the tools that match; `mcp tracker` lists them all
mcp tracker list_issues --help        # arguments, choices, defaults
mcp tracker list_issues --state open --labels bug,docs
```

`tracker` and its tools stand in for what `mcp` shows you. Read a tool's help before its first call:
the flags are the service's own names. `read` and `write` in a list are what the service says; `?`
means it doesn't say, so treat that tool as one that writes. If `mcp` shows a service as
`mcp --secret DRN SERVER`, start every command for it that way.

- A list: `--labels bug,docs`, or the flag again for each.
- An object: `--filters column=status,op=eq`, and the flag again for the next one.
- Text that looks like a flag: `--title=--draft`.
- Awkward text or deep JSON: `--args '{"title":"a, b=c"}'`, or pipe it to `--args -`.

## Keep the result small

Most tools print JSON. Cut it in the same step:

```sh
mcp tracker list_issues --state open | jq -r '.items[] | "\(.id) \(.title)"' | head -20
```

Join two calls without reading either in full:

```sh
{ mcp tracker list_issues --state open; mcp tracker list_people; } |
  jq -s '(.[1].people | map({(.id): .name}) | add) as $who | .[0].items[] | {title, owner: $who[.owner]}'
```

## When it fails

- Exit 2: the words were wrong and nothing was called. The message has the right name; fix and rerun.
- Exit 1: the service's own words.
- Exit 75: busy or rate limited; stderr gives the wait when the service named one.
- Exit 5: it may have taken effect. Check before sending it again.
- Exit 124: time ran out and nothing was called.
- Exit 126: the operator hasn't allowed that service or tool. Say so; another spelling won't help.

A failed call is never sent again by itself.
