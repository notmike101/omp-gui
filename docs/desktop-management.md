# Desktop OMP management

Select the execution root, then click **Settings** at the bottom of Projects. With Projects hidden, **Settings** is in the header. **OMP configuration** opens in a dedicated settings area and shows searchable settings, model roles, MCP declarations, resources, and packages. Project scope edits the selected root’s OMP configuration. User scope follows the selected environment’s OMP profile and can affect other workspaces. Choose **Back to workbench** to return to the conversation. Returning to Settings keeps unfinished configuration edits for the same connected checkout. Changing the checkout or disconnecting clears them. A confirmed request already accepted by the host can still finish.

![Dedicated Settings area showing synthetic OMP options](images/desktop-settings.png)

Each change shows its exact target and scope before confirmation. Boolean settings offer **On** and **Off**. Other setting values, role assignments, and MCP replacement fields start blank. MCP inventory shows names, scopes, transport and enablement. Existing command, URL, argument, environment and header values stay in their config. Open ordinary resources explicitly to load their text. If a resource changes before save, reopen it to resolve the revision conflict.

Plugin and marketplace operations delegate to OMP. Inspect the package source before accepting a change that can load executable code. After a timeout, refresh inventory before retrying. [Host management contract](management.md)

For live MCP tools and status, detach the settled session and open the same saved history in the OMP terminal. Use `/mcp list`, `/mcp reconnect <name>`, and `/mcp reload` in that terminal. The Windows harness exercised all three against a disposable stdio server and checked the error for a missing server. Close the TUI and remove its terminal before reattaching the workbench.

Check the connected server count after `/mcp reload`. With a malformed project `mcp.json`, OMP 19.3.0 reported reload completion with zero connected servers in the disposable fixture. **OMP management** reported the unreadable configuration. After the fixture restored the file and repeated the reload in the same terminal, OMP reported one connected server and listed it by name. The same terminal commands are available from a paired device with Terminal access.
