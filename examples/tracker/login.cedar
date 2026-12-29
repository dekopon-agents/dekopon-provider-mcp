@id("tracker-login")
permit(principal in Dekopon::Group::"engineering",
       action == Dekopon::Action::"secret.use",
       resource == Dekopon::Secret::"drn:secret:mcp/tracker")
when { context.agent == "helper" && context.capability == "mcp.call"
       && context.sink == "httpBearer" && context.selection == "proposed" };
