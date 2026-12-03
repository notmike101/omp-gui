# Desktop OMP management

Open **Settings → OMP configuration**. **Global** edits defaults in the Windows OMP profile. Without a checkout the desktop asks the installed OMP executable for its profile directory, shows the resolved YAML path, and reads and writes locally. This works without a host connection. The usual path is `%USERPROFILE%\.omp\agent\config.yml`. Choose a checkout in Projects and switch to **Project** to override a setting or model role for that checkout. Removing a project override leaves the global configuration intact. The inventory shows which scopes define a key. For boolean and numeric values it shows the stored values and the value OMP reports in effect. Runtime flags and environment settings can also affect the result. [OMP settings and precedence](https://omp.sh/docs/settings)

**Back to workbench** returns to the conversation. Unfinished edits are kept for the same connected target. Changing the checkout or disconnecting clears them. A confirmed request already accepted by the host can still finish.

![Dedicated Settings area showing synthetic OMP options](images/desktop-settings.png)

Each change shows its exact target and scope before confirmation. Boolean settings offer **On** and **Off**. Other setting values, role assignments, and MCP replacement fields start blank. MCP inventory shows names, scopes, transport and enablement. Existing command, URL, argument, environment and header values stay in their config. Open ordinary resources explicitly to load their text. If a resource changes before save, reopen it to resolve the revision conflict.

Plugin and marketplace operations delegate to OMP. Inspect the package source before accepting a change that can load executable code. After a timeout, refresh inventory before retrying. [Host management contract](management.md)

For live MCP tools and status, detach the settled session and open the same saved history in the OMP terminal. Use `/mcp list`, `/mcp reconnect <name>`, and `/mcp reload` in that terminal. The Windows harness exercised all three against a disposable stdio server and checked the error for a missing server. Close the TUI and remove its terminal before reattaching the workbench.

Check the connected server count after `/mcp reload`. With a malformed project `mcp.json`, OMP 19.3.0 reported reload completion with zero connected servers in the disposable fixture. **OMP management** reported the unreadable configuration. After the fixture restored the file and repeated the reload in the same terminal, OMP reported one connected server and listed it by name. The same terminal commands are available from a paired device with Terminal access.
