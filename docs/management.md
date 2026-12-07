# OMP environment management

All four routes use this prefix and require host authorization.

    /v1/workspaces/{workspace_id}/roots/{root_id}/management

Use desktop Bearer authentication or the integrating client's explicit Admin scope. A management mutation can grant execution under the host account through plugins, extensions, hooks, settings, or MCP. Show the action, exact target, and scope before asking for confirmation. Keep request bodies out of logs.

## GET

    {
      "agent_dir": "C:\\Users\\example\\.omp\\agent",
      "project_dir": "D:\\example\\.omp",
      "settings": {
        "effective": {"autoResume":{"value":false,"type":"boolean","description":"…"}},
        "user": {},
        "project": {}
      },
      "skills": {"skills":[],"warnings":[]},
      "plugins": {"npm":[],"marketplace":[]},
      "resources": [
        {"scope":"project","kind":"template","name":"review.md","path":"D:\\example\\.omp\\prompts\\review.md","editable":true}
      ],
      "mcp": [
        {"scope":"project","path":"D:\\example\\.omp\\mcp.json","editable":true,
         "servers":[{"name":"example","transport":"stdio","enabled":true}],
         "disabled_servers":[],"enabled_servers":[]}
      ],
      "warnings": []
    }

Settings use OMP's dotted keys and JSON schema. OMP marks configured credential settings with `redacted: true` and omits `value`. Each skill has `name`, `description`, `filePath`, `baseDir`, `source`, and `hide`. Each npm plugin has `name`, `version`, and `enabled`. Each marketplace plugin has `id`, `scope`, `entries`, and optional `shadowedBy`. Top-level warnings identify independent inspection failures.

In the mobile **OMP management** view, choose an inventory category and search by name, scope, or the displayed metadata. **Open** reads an editable resource. **Manage** opens the scoped configuration or plugin form with the target selected. Discovered read-only resources have no edit action. Inventory search uses metadata and excludes setting values.

Use `GET ?scope=project&kind=template&name=review.md` for editable resource text. URL-encode each parameter. The response is `{"content":"…","revision":"<sha256>"}`. MCP inventory shows server names, configured transports, and enablement flags. Server connection details stay on disk.

The inventory retains the provider ID list in `providers`. The optional `provider_details` map includes endpoint origins, protocol and authentication options, key presence, discovery type, and model IDs. Endpoint userinfo, paths, queries, and fragments, key values, headers, and nested model configuration stay on disk.

Use `GET ?plugin=package&option=key` to read a declared option through OMP at the selected checkout. With the companion engine, the plugin can be a qualified marketplace ID and `scope=user` or `scope=project` selects the installation. The response reports `source` as `configured`, `default`, or `unset`, plus a `secret` flag. A secret option always returns a null `value`. The plugin inventory also omits secret defaults. For marketplace option writes, the same scope selects the installed manifest, and writes go to the global settings of the resolved runtime package.

For each management write, the bundled clients show the workspace, execution environment, and root path in the confirmation, then send the reviewed path and environment as the `root_path` and `root_environment` query parameters. If the registered root changed, the host returns HTTP 409 before selecting an engine or invoking the management operation. Protocol v1 clients can omit both parameters for compatibility.

For runtime MCP details, select the same environment and workspace root, then open **Terminal → OMP CLI**. This starts a separate OMP session. Use `/mcp list` for source and runtime state, `/mcp test NAME` for connection diagnostics, `/mcp reconnect NAME`, `/mcp reload` or `/mcp reauth NAME` for the native workflows. Detach and reopen a settled workbench engine to apply external MCP configuration edits to that engine. [OMP 19.3.0 MCP management commands](https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/mcp-config.md)

When **Test MCP connection** reports HTTP 401, both clients can copy the reauthorization command. If the server uses OAuth, paste it into the OMP terminal for that workspace root and follow OMP’s sign-in flow. For other credential types, review the server’s authentication settings.

## POST /config

    {"scope":"project","kind":"setting","key":"autoResume","value":false,"confirmed":true}
    {"scope":"user","kind":"role","key":"review","value":"provider/model","confirmed":true}
    {"scope":"project","kind":"mcp","key":"example","value":{"type":"stdio","command":"mcp-example","args":[]},"confirmed":true}
    {"scope":"user","kind":"mcp_disabled","key":"example","value":true,"confirmed":true}

- `setting` edits a registered dotted setting. Send a JSON value of its OMP type. OMP validates the value in an isolated config directory. Null or omitted `value` removes the native YAML override.
- `role` edits one `modelRoles` entry. Send a model selector string or null to remove the entry.
- `mcp` patches one server in the primary `mcp.json`. Omitted server fields are preserved. Explicit null fields are removed. A null or omitted `value` removes the server entry.
- `mcp_disabled` and `mcp_enabled` edit the user profile's denylist and allowlist. Use true to add the server name and false or null to remove it. OMP gives the denylist precedence.

User scope follows `omp config path`, including named profiles. User settings use an existing `config.yaml` when `config.yml` is absent. Project settings use `.omp/config.yml` under the registered root. YAML edits preserve unrelated structured values and can change formatting and comments. Resetting an override can reveal other settings sources. JSON patches preserve unrelated entries. The management writer rejects malformed documents and linked target files.

## POST /resource

    {"scope":"project","kind":"template","name":"review.md","content":"Review $ARGUMENTS","confirmed":true}
    {"scope":"project","kind":"template","name":"review.md","content":"Updated template","revision":"<sha256>","confirmed":true}
    {"scope":"project","kind":"template","name":"review.md","content":null,"revision":"<sha256>","confirmed":true}

Omit `revision` for creation. Supply the revision returned by the read for replacement or deletion. Null or omitted `content` requests deletion. Use the exact filename as `name` except for skills, which use the directory name.

| Kind | Path in the scoped directory |
| --- | --- |
| `skill` | `skills/<name>/SKILL.md` |
| `extension` | `extensions/<name>.ts` or `.js` |
| `agent` | `agents/<name>.md` |
| `rule` | `rules/<name>.md` or `.mdc` |
| `hook_pre`, `hook_post` | `hooks/pre/<name>.ts` and `hooks/post/<name>.ts`, or `.js` |
| `template`, `command`, `instructions` | `prompts/<name>.md`, `commands/<name>.md`, `instructions/<name>.md` |
| `context`, `sticky_rules` | `AGENTS.md`, `RULES.md` |
| `system_prompt`, `system_template` | `SYSTEM.md`, `SYSTEM_TEMPLATE.md` |

The scope values are `user` and `project`. Agent and skill documents require YAML frontmatter with a name and description, followed by a body. OMP loads extension and hook code when a session starts or reloads.

## POST /plugin

    {"scope":"user","action":"install","target":"@example/extension","confirmed":true}
    {"scope":"project","action":"disable","target":"plugin@marketplace","confirmed":true}
    {"scope":"user","action":"marketplace_add","target":"./local-marketplace","confirmed":true}

Actions are `install`, `uninstall`, `upgrade`, `enable`, `disable`, `link`, `marketplace_add`, `marketplace_remove`, and `marketplace_update`. Each call delegates a single target to OMP. Project scope requires a qualified `name@marketplace`. Remaining package sources, local links, and marketplace registry operations use user scope.

Skill actions are `skill_install`, `skill_update`, `skill_uninstall`, and `skill_forget`. For install and update, send `approval: null` on the initial request. The companion may reply with `script_review` containing `id`, `version`, `files`, and `approval` before downloading the package. After showing the package and files and getting confirmation, resend the same request with the returned `approval`. A changed script-bearing selection returns a new review. The approval is bound to the operation, scope, destination manifest, registry, and package content.

Successful mutations return `{"ok":true}`. Invalid input returns 400, a stale resource revision or missing project-scope installation returns 409, and a timed-out OMP command returns 504. Refresh after a lifecycle operation or a timeout because OMP owns its registry and may make partial progress.

## Discovery coverage

The pinned CLI supplies effective skills, scoped and effective settings, and installed packages. The file inventory covers native resources in the active agent directory and the selected project's `.omp` directory, plus root MCP fallback files. Other providers, inherited rules and agents, installed plugins, and configured paths also affect what OMP loads. The existing session `get_commands` action exposes effective slash commands. Inspection starts no engine session or MCP server. Interactive MCP OAuth and live third-party discovery require other entry points.

## WSL roots

For a registered WSL root, the CLI probes and plugin actions run the distro's pinned `omp` as its default user, the same identity used for sessions. The inspection response uses Linux paths. The project directory is the physical Linux workspace's `.omp` directory. The agent directory comes from that OMP profile. The GUI verifies scoped directories inside Linux before mapping them to the selected distro's UNC share. Edits use a staged Linux file with mode `0600` and compare expected contents before replacement. A linked or unrepresentable path, a config file owned by another user, or a mount without the required Linux permissions can prevent an edit.

Use a disposable distro with OMP 19.3.0 installed on its default user's PATH for acceptance testing. Register a guest workspace in the host and run the inspection, config, resource, and plugin lifecycle on synthetic data. Verify that Windows and Linux profile paths each resolve to their own files.

The live [WSL session fixture](wsl.md) covers project template revisions, a guest stdio MCP connection, disablement across host restart, and removal through the management API. The WSL plugin lifecycle and direct desktop and mobile management dialogs need separate live checks.

## Verification

On Windows, point the real-engine test at the installed OMP executable and a synthetic fixture directory outside the user profile. The test creates temporary project and home directories and clears inherited credential variables from OMP child processes.

    $env:OMP_GUI_MANAGEMENT_ENGINE = (Get-Command omp).Source
    $env:OMP_GUI_MANAGEMENT_FIXTURES = 'D:/your-existing-fixture-directory'
    cargo test --lib management:: -- --include-ignored

The fixture uses OMP's default config root under its synthetic home. The pinned Windows executable rejected a drive-letter PI_CONFIG_DIR override in the marketplace command during a separate probe. Configuration-path discovery and ordinary settings validation use OMP's own resolver.
