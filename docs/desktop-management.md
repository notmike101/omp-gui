# Desktop OMP management

Open **Settings → OMP configuration**. **Global** edits defaults in the Windows OMP profile. Without a checkout the desktop asks the installed OMP executable for its profile directory, shows the resolved YAML path, and reads and writes locally. This works without a host connection. The usual path is `%USERPROFILE%\.omp\agent\config.yml`. Choose a checkout in Projects and switch to **Project** to override a setting or model role for that checkout. Removing a project override leaves the global configuration intact. Project rows identify inherited values and offer removal for explicit overrides. Runtime flags and environment settings can also affect the result. [OMP settings and precedence](https://omp.sh/docs/settings)

**Back to workbench** returns to the conversation. Unfinished edits are kept for the same connected target. Changing the checkout or disconnecting clears them. A confirmed request already accepted by the host can still finish.

![Dedicated Settings area showing synthetic OMP options](images/desktop-settings.png)

Search **OMP configuration** by key or description, or browse by category. OMP 19.3.0 reports 659 keys in a fresh profile. Model roles have their own section. Boolean and enum controls appear on the row. Enter numbers or text directly and use JSON for lists and mappings. **Load value** brings a stored free-form value into its editor. Each save or reset identifies the key and scope before writing.

- **Providers** edits named provider definitions in the profile's models YAML. Use the endpoint, protocol, and credential fields, and JSON for model definitions or other OMP fields. Blank fields preserve existing values. The inventory lists provider IDs only. OMP validates the resulting catalog, and a failed validation restores the previous document. Credentials entered as literals are stored in the native models file. The connected environment also provides account and model catalog controls.
- **Skills** lists discovered skills and opens editable native skill files. **New skill** creates a skill with YAML frontmatter and a Markdown body. **Registry package** installs, updates, or removes a named package through OMP.
- **Plugins** lists installed npm and marketplace plugins, with enable and disable actions. The package action form also supports install, link, upgrade, uninstall, feature toggles, plugin option changes, and marketplace management. [OMP plugins and marketplaces](https://omp.sh/docs/plugins)
- **MCP** edits server definitions and user allow/deny lists. Omitted fields preserve existing values. **Resources** edits agents, commands, hooks, instructions, and the other native resource files. Opening a file records its revision so an external edit can be detected before saving. [Host management contract](management.md)

In a conversation, **Session → MCP connections** lists the configured servers, tests a temporary connection, or asks OMP to open the browser for OAuth reauthorization. Results appear in the conversation's command output. If a server stays disconnected after reauthorization, its saved credentials apply on the next connection.

### Live MCP controls on Windows

The packaged `omp-mcp.exe` is OMP 19.3.0 with a small RPC patch that calls OMP's own live MCP manager. To use it, launch the matching GUI and host, then open **Settings → Host & providers → Manage OMP**, enter the bundled engine's absolute path, and choose **Set path…**. The new engine is used the next time a session attaches. Once attached, **Session → MCP connections** offers **Reconnect server** and **Reload MCP configuration**. Both preserve the session and refresh its tools. Hosts only show these actions for sessions whose engine advertises the capability.

Rebuild with `pwsh -File packaging/build-omp-mcp.ps1`. The build script validates the pinned OMP source and native addon archives and applies the checked-in patch. The Windows fixture runs against both the official engine and the companion build. Run `py -3 tests/mcp_e2e.py <omp-host.exe> <omp-mcp.exe> --live-lifecycle` to verify the live controls with disposable data. [Engine patch](../packaging/omp-rpc-mcp-19.3.0.patch)

With the official OMP 19.3.0 build, live reconnect and reload are available through the OMP terminal. Detach the settled session, open its saved history in the terminal, and run `/mcp reconnect <name>` or `/mcp reload`. Close that terminal and remove it before reattaching the workbench.
