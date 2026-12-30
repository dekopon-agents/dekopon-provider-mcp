// A tool the service adds later is refused until this rule names it. So is what Cedar can't read, such as a batch
// or a body over 16 KiB, and that includes a long call to a tool the rule does name.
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
