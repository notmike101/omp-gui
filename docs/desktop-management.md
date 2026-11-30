# Desktop OMP management

Select the execution root, then open **Host → OMP environment management**. The window shows searchable settings, model roles, MCP declarations, resources, and packages. Project scope edits the selected root’s OMP configuration. User scope follows the selected environment’s OMP profile and can affect other workspaces. Changing roots closes the window and clears its drafts. A confirmed request already accepted by the host can still finish.

Each change shows its exact target and scope before confirmation. Settings, role and MCP replacement fields start blank. MCP inventory shows names, scopes, transport and enablement. Existing command, URL, argument, environment and header values stay in their config. Open ordinary resources explicitly to load their text. If a resource changes before save, reopen it to resolve the revision conflict.

Plugin and marketplace operations delegate to OMP. Inspect the package source before accepting a change that can load executable code. After a timeout, refresh inventory before retrying. [Host management contract](management.md)

For live MCP tools and status, detach the settled session and open the same saved history in the OMP terminal. Use `/mcp list`, `/mcp reconnect <name>`, and `/mcp reload` in that terminal. The Windows harness exercised all three against a disposable stdio server and checked the error for a missing server. Close the TUI and remove its terminal before reattaching the workbench.
