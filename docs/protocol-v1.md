# OMP GUI client protocol v1

Reference implementation is the Rust host. Desktop reads `%LOCALAPPDATA%\OMP GUI\host.json` for the current loopback URL and Bearer token. Browser access is configured separately and uses an authorized secure session cookie. Every call requires authorization. Never log the token, pairing link material, action body, or transcript.

## Requests

Sessions retain the directory and environment they were created in. Changing a root registration preserves its ID for the workspace and keeps existing session targets unchanged. `execution_block` is `root_removed`, `root_relocated`, or `context_changed` while execution is unavailable. Detached saved history remains readable from its original environment. Engine attachment and same-history terminal handoff return HTTP 409 until the original registrations are restored. Create a new session to work in the newly registered checkout.

| Method and path | Request / result |
| --- | --- |
| GET `/v1/hello` | Protocol version, host epoch, engine information, capability names |
| GET `/v1/environments` | Windows availability and discovered WSL distributions with running state |
| GET / POST `/v1/workspaces` | List, or create using `project`, `name` and ordered absolute Windows `paths` or `roots:[{path,environment}]`. Environment is `windows` or `wsl:<distribution>` |
| PATCH `/v1/workspaces/{id}` | Edit with optional `expected` revision, `name`, `project` and a full ordered `roots` replacement. Keep a root's `id` for reorder or relocation. Omitting an ID in the replacement removes its collection reference and preserves files |
| GET / POST `/v1/sessions` | List, or create using `workspace_id`, `root_id`, `name`, optional absolute OMP `resume` path, `model` selector and `context_root_ids`. Returned sessions include `root_registered` and `execution_block` |
| GET `/v1/workspaces/{id}/roots/{id}/sessions?q=` | Discover matching CLI histories under the active profile's standard sessions directory. Returns `sessions:[{id,path,name,updated,imported_id}]` and `truncated`. Import using `resume:path` on session creation |
| PATCH `/v1/sessions/{id}` | Optional GUI-owned `name`, `pinned` and `archived`. Detach the engine before archiving |
| GET `/v1/sessions/{id}/events?after=0` | Ordered envelopes `{seq,event}`, `cursor`, `epoch`, `gap`, `status`, `interruption_reason`, current `pending` dialogs, `attached`, `root_registered`, `execution_block`, and `has_saved_history` for a canonical history in the original environment |
| POST `/v1/sessions/{id}/history-page` | With the `view-history` capability, send `{id,limit,cursor?}` with a UUID, limit 1–128, and optional OMP cursor. Requires View. Accepts a read from an attached engine and publishes an OMP `get_messages_page` response to the event feed under `view-history:<uuid>`. The request never attaches an engine. |
| POST `/v1/sessions/{id}/saved-history` | With the `saved-history` capability, send `{limit,cursor?}` with limit 1–128 and an optional cursor from this endpoint. Requires View. Returns `{source:"saved",messages,totalMessages,nextCursor}` from the detached or archived session’s saved OMP v3 branch. Saved `fileMention` messages expose the `files` array with `path` and nullable `skippedReason`. The host reads up to 16 MiB of JSONL and returns up to 512 KiB of display messages per page. A file revision change invalidates the cursor. The request leaves the engine stopped. |
| POST `/v1/sessions/{id}/actions` | `{id,action,data}`. Use a fresh UUID per logical action. `accepted` means the host queued the command |
| POST `/v1/sessions/{id}/detach` | Detach a settled engine so its canonical history can be opened in another process |
| POST `/v1/sessions/{id}/export` | Export a saved, settled session through OMP. Returns `{filename,html}` as download data |
| GET / PATCH `/v1/sessions/{id}/draft` | Read `{text,revision}` or save `{text,expected}`. Conflicting edits return 409. Saving a draft never sends it to OMP |
| GET `/v1/workspaces/{id}/roots/{id}/files?path=` | List entries or preview a bounded UTF-8 text file under the selected root. A text preview may include `omp_mention`, an absolute quoted OMP prompt reference for that root's execution environment. |
| GET `/v1/workspaces/{id}/roots/{id}/search?q=&path=` | Search rooted paths and UTF-8 text with bounded result and path traversal limits |
| GET `/v1/workspaces/{id}/roots/{id}/review` | Selected checkout branch, porcelain status, unstaged and staged unified diffs |
| GET `/v1/workspaces/{id}/roots/{id}/review/file?path=` | Read one file’s indexed and worktree differences, patch token, and supported hunk IDs |
| POST `/v1/workspaces/{id}/roots/{id}/review` | Stage, unstage, or discard a literal file with `{kind,path,token,hunk?,confirmed?}`. Discard requires confirmation. [Review contract](review.md) |
| POST `/v1/workspaces/{id}/roots/{id}/editor` | Launch a configured editor on the workstation with a rooted file `path` and 1-based `line`. Requires Admin for a paired device |
| GET `/v1/worktrees` | List registered app-owned checkouts |
| POST `/v1/workspaces/{id}/roots/{id}/worktrees` | Create a Windows Git worktree with a client-selected UUID `id` |
| POST `/v1/worktrees/{id}/cleanup` | Use `{}` for preview, then `{confirmation}` for revalidated cleanup |
| GET / POST `/v1/terminals` | List, or start with `{id,workspace_id,root_id,shell,cols,rows}`. Use `powershell` on Windows, `wsl` in the selected distro, or `omp` for a separate CLI session. Terminal records include the launch `environment` (`windows` or `wsl:<distro>`) and `cwd`. The older `powershell` request on a WSL root remains a shell alias. |
| POST `/v1/terminals/resume` | Open detached OMP history in an interactive PTY with `{id,session_id,cols,rows}`. A paired device needs Terminal and Session Actions. Exit OMP and remove the terminal to reattach in the workbench. |
| POST `/v1/terminals/provider-login` | Run interactive `omp login` with `{id,workspace_id,root_id,cols,rows}`. A paired device needs Admin and Terminal. The terminal has `shell:"omp-login"`. |
| GET / DELETE `/v1/terminals/{id}` | Poll raw `bytes` with `?after=<byte cursor>`, or remove a terminal after exit |
| POST `/v1/terminals/{id}/input`, `/resize` | Write `{text}` or `{bytes}`, or resize using `{cols,rows}` |
| POST `/v1/terminals/{id}/terminate` | With `terminal-terminate` advertised, send `{confirmed:true}` to stop the selected process. Poll for its exit code and drained output, then use DELETE to remove the record. A repeated stop has no additional effect. |
| GET `/v1/providers?workspace_id=&root_id=` | Read the selected environment’s OMP agent scope and available model selectors. Existing keys are excluded |
| POST / DELETE `/v1/providers/custom` | Save or remove the GUI-owned provider with `workspace_id`, `root_id`, and explicit `confirmed:true`. Saving adds `base_url,model_id,context_window,max_tokens,api_key` |
| POST `/v1/providers/check` | Try a small request through the selected OMP provider. Takes `workspace_id`, `root_id`, catalog `model`, and `confirmed:true`. [Provider setup](providers.md) |
| GET `/v1/workspaces/{id}/roots/{id}/management` | Inspect OMP configuration and discovery. Optional `scope`, `kind`, and `name` identify a resource. [Management contract](management.md) |
| POST `/v1/workspaces/{id}/roots/{id}/management/config`, `/resource`, `/plugin` | Confirmed scoped mutations using the management contract |
| GET `/v1/engine` | Current engine, pinned release metadata and rollback availability. Optional `workspace_id` and `root_id` select a WSL distro. |
| GET `/v1/engine/change` | With `engine-change-status` capability and Admin scope, returns `{change:null}` or the latest host-owned engine change with an `id`, `environment`, `operation`, `state` and optional `error`. States are `running`, `completed` and `failed`. This read does not probe OMP or start work. |
| GET `/v1/engine/releases` | Report the selected path, observed installed version, exact compatibility pin and latest stable upstream release. `engine` carries the observed health for the client summary, and `external_installation` carries optional resolved path and ownership evidence, plus remediation. Optional `workspace_id` and `root_id` target a named distro. |
| POST `/v1/engine/bun-update` | Use `{confirmed:true,confirmation}` from the preceding response's optional `bun_update` preview. Admin scope. The host revalidates the selected Windows x64 Bun launcher and upgrades its packages to the pin. Previews expire after three minutes and can be consumed once. |
| POST `/v1/engine/install`, `/v1/engine/rollback` | Explicit `{confirmed:true}` with optional `workspace_id` and `root_id`. Affects new processes. |
| POST `/v1/engine/path` | Trusted executable selection with `path`, `confirmed`, and optional root IDs. Paired devices need Admin and Terminal. |
| POST `/v1/shutdown` | Call with `{}` for affected sessions and terminals, then `{confirmed:true,sessions:[ids],terminals:[ids]}`. If an engine change is running, either request returns `stopping:false` and the active `engine_change`. Refresh the preview after the change finishes. Paired devices need Admin and Terminal. |

See [the remote setup and local pairing endpoints](remote.md) for cookie handling, invitations and device scopes. Browser access covers the method/path pairs allowed by that device's scopes.

HTTP errors from host handlers carry `{error}`. Client input rejection by the HTTP framework may return a text error. Polling `hello` is a heartbeat. Polling events never starts an engine. Send `get_state` to attach and use `get_messages_page` for canonical history. For an attached saved session, `host:history` delivers the first page. When the first page holds the entire snapshot, it uses the legacy `get_messages` response shape. Attaching can run OMP startup hooks selected by the user’s existing configuration.

Confirmed engine changes continue in the current host after the HTTP caller detaches. Supply an optional UUID `request_id` on each engine mutation. The host serializes these changes and retains the last 64 request IDs and outcomes. While a request ID is running, a retry gets HTTP 409 with the original change still in progress. After completion, the same ID, operation and root IDs replay the original response. When a response is lost, read `/v1/engine/change` and the selected environment's `/v1/engine`. A host restart clears the report and request IDs. The saved engine selection and any Bun repair record remain authoritative after restart.

## Sequencing and retries

Event ordering is per GUI session and host epoch. Send the last applied cursor and epoch on reconnect. On a gap, rebuild the derived transcript from a paged history snapshot and use the authoritative pending-dialog list on each event page. Unknown OMP event types can pass through. History remains in OMP's session store.

Session records and event pages include nullable `interruption_reason`. A known reason is `host_shutdown`, `host_exit`, `os_restart`, `engine_exit`, or `host_restart_unknown`. Older hosts can omit the field. Windows reboot classification compares the operating system's reported boot time across host starts. If either boot time is unavailable, the host reports `host_restart_unknown`. A recovery reason never schedules or retries a turn.

Correlate ordinary OMP responses using the UUID on the wire. For extension dialogs the on-wire ID belongs to OMP, and the outer UUID still identifies the host request. The host journals mutation claims before enqueueing to OMP. A repeated claim in the same session is acknowledged without producing a second side effect. After a crash a claim can have uncertain delivery. Inspect the canonical history before issuing a new logical request. One desktop or browser request can claim a pending dialog. Further answers receive a conflict.

Use `get_messages_page` with optional `limit` and `cursor` to page chronological history. Both `get_messages_page` and `get_messages` return HTTP 409 if the engine has detached. Use `/saved-history` for the detached transcript and start with a fresh cursor after an attachment change. Discard partial snapshots on an OMP `stale_cursor` or `session_busy` response. `get_entries` and `get_tree` return OMP's canonical entry IDs. The `fork` action accepts optional `entryId` on a saved, settled engine; success publishes `host_session_forked` with the new GUI session object. The original remains available as a detached session. `navigate_tree` applies to the current history file. On a successful, non-cancelled navigation response, attached clients invalidate history for the old branch and request a fresh paged transcript. Only the client that requested the navigation should apply the response's `editorText` to its composer.

Queue actions use OMP wire fields unchanged. `remove_queued_message` takes `message` and `queue` (`steering` or `followUp`). `promote_queued_message` takes `message`. `abort_and_deliver_queue` interrupts streaming only when upstream has queued input to deliver. `resume` is an explicit continuation request and can rerun an unanswered prompt. Host recovery never sends it automatically.

The `mcp-check` capability adds the host action `mcp_check` with `{server}` to attached, settled sessions. It requires `session_actions` and runs OMP 19.3.0’s `/mcp test <name>` as a temporary connection. The action supports namespaced server names. OMP parses the name as one whitespace-delimited word, so the action rejects names containing spaces. Until the correlated OMP response arrives, the host excludes other session actions apart from reads and consumes the uncorrelated command output. The replayable `response` with `command: "mcp_check"` contains `data.server`, `data.status` and a displayable `data.message`. On `connected`, it also includes `tool_count` and up to 50 tool names. Other statuses are `not_found`, `connection_failed` or `unconfirmed`. Upstream error text can contain credentials or endpoint details and is excluded from this result. Use the OMP terminal for live reconnect and detailed diagnostics.

Use OMP's correlated `prompt_result` or a response with `data.agentInvoked:false` as the prompt outcome. `agent_end` tracks the run's yield, and `session_settled` tracks whether background work can still wake the session. Read raw OMP event fields against the pinned upstream contract. [OMP v19.3.0 JSON-RPC documentation](https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/rpc.md)

An explicit `resume` sends OMP's continuation command. The acknowledgement describes admission. The host prevents detach, fork, and export during admission and checks OMP's session state after the reply. Continuation progress and settlement use the usual session events. As with Prompt, a retry with the same request ID does not send the action again.
