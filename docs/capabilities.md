# OMP 19.3.0 compatibility and capabilities

OMP GUI targets [Oh My Pi v19.3.0][release], commit `828ffec8b1250c7da95df78d6ce27857ae9a8df7`. The workbench starts OMP in `rpc-ui` mode. Both clients use [host protocol v1](protocol-v1.md). The OMP pipe starts at upstream v1, negotiates v2 when advertised, and applies the [adapter limits](omp.md). Reference checked November 30, 2026.

| Upstream facility | Desktop | Android browser | Method and observed acceptance |
| --- | --- | --- | --- |
| Working directory and context · [CLI flags][cli] | Projects, workspace editor, session form | Workspace editor and session form | Select one execution root and pass compatible additional roots with `--add-dir`. Real Windows host and checkout harnesses verified independent execution, ordered roots, relocation, stale edits, and roots with the same basename. |
| Prompt, steer, follow-up, resume, queue · [RPC prompting][rpc] | Composer and session controls | Composer and queue cards | Host transmits OMP actions and tracks correlated `prompt_result` plus `session_settled`. Real Windows OMP ran concurrent tools and removed a queued follow-up without sending it. Chrome verified an attached image reached the synthetic provider through real OMP. Explicit resume still needs a recorded live turn. |
| Models, effort, commands and compaction · [RPC schema][rpc] | Composer menus and command palette | Session controls and commands | Uses OMP catalog, thinking levels, available commands, and compaction. Command pickers populate composer text. Individual command acceptance varies. |
| Canonical session history · [OMP sessions][session] and [RPC][rpc] | Session navigator, OMP history discovery, history actions | Session and history views | Scoped discovery, import, snapshots, OMP entry IDs, tree navigation, fork, and upstream HTML export. Real Windows OMP exercised paging, fork without rewriting source, export, and CLI read. Host restart retained history and draft, marked interrupted, and sent no duplicate mutation. |
| Interactive and extension UI · [RPC dialogs][rpc] and [TUI][tui] | Native dialog cards and independent OMP terminal | Native HTML controls and independent OMP terminal | Verify pending request and race one response. Native form unit tests and real loopback remote harness covered an OMP form, desktop window close, a competing answer, and revocation. Rich custom widgets still require their OMP terminal context. |
| Providers, secrets, model catalog · [OMP model config][models] and [CLI][cli] | Host Providers and OMP terminal sign-in | Providers and OMP terminal sign-in | Uses OMP configuration and model discovery. Only GUI-owned custom provider credentials are edited in the dedicated form. Existing or OAuth sign-in uses upstream OMP. Real synthetic provider verified the request boundary. A production OAuth sign-in and full provider account lifecycle remain open. |
| Roles, skills, agents, rules, templates, extensions and hooks · [CLI][cli], [extensions][extensions] and [skills][skills] | Host OMP environment management and command palette | Management and Session | Read scoped/effective settings and discover upstream resources. Edit supported native definitions with a revision and confirmation. Native Windows OMP fixture verified roles, scoped resource/skill edits, unknown config preservation, and discovery. Reload behavior depends on OMP; new sessions resolve the latest configuration. |
| Plugin packages · [OMP CLI][cli] and [extensions][extensions] | OMP environment management | Management | Confirmed actions delegate to `omp plugin`. Real Windows OMP verified install, disable, enable and uninstall with a local benign marketplace fixture. Live third-party update sources and arbitrary plugin dependency graphs remain open. |
| MCP · [OMP MCP configuration][mcp] | OMP environment management | Management | Scoped declarations and sanitized metadata with confirmed edits. Native test preserved unrelated servers. Live connectivity status, exposed tool inspection, reconnect and auth are not verified by the management surfaces. Use OMP directly for MCP authentication. |
| Subagents · [RPC][rpc] | Tools/transcript and OMP TUI | Tools/transcript and OMP TUI | The host allowlists list, subscriptions, message retrieval, steer and cancel. Dedicated native and browser subagent parity remains open. |
| Files and Git review · [Git diff][diff] | Files, search, native review and split diff | Files, search, review and scoped mutations | Rooted file previews, workstation editor at a line, per-file patch, file and hunk staging, confirmed discard, revision guard. Windows harness verified literal paths, binary/rename/truncation, same-basename isolation, no unintended index mutation, and reparse-point containment. |
| Isolated worktree · [Git worktree][git-worktree] | Host Worktrees | Worktrees | Deterministic host-owned worktree registration, cleanup preview and revalidation against dirty or active work. Windows checkout harness verified dirty protection and clean removal. App-owned worktree mutations currently target Windows Git. |
| Shell and full OMP TUI · [Microsoft ConPTY][conpty] and [OMP TUI][tui] | Terminal | Terminal with a separate permission | Host owns ConPTY and output cursor. Verified Windows input, resize, exit, and independent OMP first-run picker. Mobile native Chrome exercised the remote client. A custom extension TUI needs its own acceptance case. |
| Named distro execution · [Microsoft WSL][wsl] | Root environment selector | Root environment selector | Same named distro and user for OMP, Git and terminals. Earlier Alpine acceptance verified OMP ready/state, Git, UNC and terminal. Current machine WSL list stalled. A new deadline returns an actionable error. WSL inference, resume and newer management changes still need live verification. |
| Engine install and updates · [OMP release][release] | Host Manage OMP | Engine with Admin permission | Verified native x64 digest, size, version probe, rollback and exact version compatibility. Check latest stable per selected environment independently. App-managed install is native Windows. Existing external installations retain original manager ownership. |
| LAN / private VPN · [Caddy][caddy] and [Tailscale][serve] | Host Pair a device | Android Chrome pairing | Host is loopback-only by default. HTTPS proxy, one-time invitation, code verification, same-origin cookie, permissions and independent terminal or admin revocation. Real loopback remote harness verified races and detachment. See [remote acceptance](remote-acceptance.md) for the network and device actually tested. |

See [verification](verification.md) for commands, fixtures, artifact evidence, and open scenarios. TUI actions use a separate terminal session unless the user explicitly opens a detached OMP history there.

[release]: https://github.com/can1357/oh-my-pi/releases/tag/v19.3.0
[rpc]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/rpc.md
[cli]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/cli-reference.md
[session]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/session.md
[models]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/models.md
[tui]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/tui.md
[extensions]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/extensions.md
[mcp]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/mcp-config.md
[skills]: https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/skills.md
[diff]: https://git-scm.com/docs/git-diff
[git-worktree]: https://git-scm.com/docs/git-worktree
[conpty]: https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session
[wsl]: https://learn.microsoft.com/en-us/windows/wsl/basic-commands
[caddy]: https://caddyserver.com/docs/caddyfile/directives/tls
[serve]: https://tailscale.com/docs/reference/tailscale-cli/serve
