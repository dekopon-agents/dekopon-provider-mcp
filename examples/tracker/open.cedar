@id("mcp-open")
permit(principal in Dekopon::Group::"engineering", action == Dekopon::Action::"mcp.call", resource)
when { context.agent == "helper" };
