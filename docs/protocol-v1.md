# OMP GUI client protocol v1

Reference implementation is the Rust host. Desktop reads `%LOCALAPPDATA%\OMP GUI\host.json` for the current loopback URL and Bearer token. Browser access is configured separately and uses an authorized secure session cookie. Every call requires authorization. Never log the token, pairing link material, action body, or transcript.

## Requests

| Method and path | Request / result |
| --- | --- |
| GET `/v1/hello` | Protocol version, host epoch, engine information, capability names |
| GET / POST `/v1/workspaces` | List, or create using `project`, `name`, ordered absolute Windows `paths` |
| GET / POST `/v1/sessions` | List, or create using `workspace_id`, `root_id`, `name`, optional absolute OMP `resume` path and `context_root_ids` |
| GET `/v1/sessions/{id}/events?after=0` | Ordered envelopes `{seq,event}`, `cursor`, `epoch`, `gap`, `status`, current `pending` dialogs and `attached` |
| POST `/v1/sessions/{id}/actions` | `{id,action,data}`. Use a fresh UUID per logical action. `accepted` means the host queued the command |
| POST `/v1/sessions/{id}/detach` | Detach a settled engine so its canonical history can be opened in another process |
| GET `/v1/workspaces/{id}/roots/{id}/files?path=` | List entries or preview a bounded UTF-8 text file under the selected root |
| GET `/v1/workspaces/{id}/roots/{id}/review` | Selected checkout branch, porcelain status, unstaged and staged unified diffs |
| GET `/v1/engine` | Current native engine, pinned release metadata, rollback availability |
| POST `/v1/engine/install`, `/v1/engine/rollback` | Explicit `{confirmed:true}`, affects new processes |
| POST `/v1/engine/path` | Local-only trusted native executable selection with `path` and `confirmed` |
| POST `/v1/shutdown` | Local-only. Call with `{}` for current affected engines, then `{confirmed:true,sessions:[ids]}` |

HTTP errors from host handlers carry `{error}`. Client input rejection by the HTTP framework may return a text error. Polling `hello` is a heartbeat. Polling events never starts an engine. Send `get_state` to attach and use `get_messages` for the canonical history snapshot. Attaching can run OMP startup hooks selected by the user’s existing configuration.

## Sequencing and retries

Event ordering is per GUI session and host epoch. Send the last applied cursor and epoch on reconnect. On a gap, discard derived transcript state and request `get_messages`; use the authoritative pending-dialog list on each page. Unknown OMP event types can pass through. The bounded OMP v1 history response can fail for very large histories. History itself remains in OMP's session store.

Correlate ordinary OMP responses using the UUID on the wire. For extension dialogs the on-wire ID belongs to OMP, and the outer UUID still identifies the host request. The host journals mutation claims before enqueueing to OMP. A repeated claim in the same session is acknowledged without producing a second side effect. After a crash a claim can have uncertain delivery. Inspect the canonical history before issuing a new logical request. One desktop or browser request can claim a pending dialog. Further answers receive a conflict.

Use OMP's correlated `prompt_result` or a response with `data.agentInvoked:false` as the prompt outcome. `agent_end` tracks the run's yield, and `session_settled` tracks whether background work can still wake the session. Read raw OMP event fields against the pinned upstream contract. [OMP v19.3.0 JSON-RPC documentation](https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/rpc.md)
