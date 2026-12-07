# OMP 19.3.0 stdio adapter

The host selects the pinned OMP executable. The adapter starts it directly with the workspace root as the working directory, passes `--mode rpc-ui`, and adds one `--add-dir=<path>` per extra root. An explicit resume reference becomes `--session=<ref>`. A fresh launch uses a temporary `autoResume: false` overlay so the GUI starts a new session even when the OMP profile enables automatic resume.

OMP needs to select a model before startup completes. With an empty profile it exits with code 1 and writes the missing model error to stderr before emitting a ready frame. The version check only confirms the binary is installed. A static synthetic model in the isolated profile's `models.yml` is sufficient for `ready` and `get_state` even with no listening endpoint. The native prompt probe supplies a loopback model that returns synthetic responses.

## Framing and process lifetime

OMP starts at RPC protocol version 1. Each stdin command and stdout frame is one UTF-8 JSON object terminated by LF. The adapter accepts CRLF and bounds each line to 1 MiB including LF. After a compatible `ready` advertisement the host asks for protocol 2. The adapter recognizes chunked outbound frames only after OMP acknowledges version 2 and reassembles up to the negotiated limit capped at 8 MiB. It checks chunk ordering, decoded size and UTF-8 and reports malformed or truncated frames separately from OMP command errors. A separate reader drains OMP stderr. The host logs one generic notice when there is output, keeping potentially sensitive process text out of diagnostics and client events.

`Engine::send` serializes one frame and uses `try_send` on an eight-frame FIFO. One additional frame can be in flight on stdin. A full queue returns `WouldBlock`. Success acknowledges enqueueing. A dedicated writer handles pipe backpressure. A write failure requests process termination and surfaces through `ProtocolError` before `Exited`.

Callbacks run on the stdout reader thread and receive complete frames in order. `Exited` follows stdout draining and confirmed child termination. `Drop` signals shutdown and returns without joining. Windows uses a kill-on-close Job Object to terminate descendants. The adapter assigns the child immediately after spawn, leaving a short interval before job membership. Job assignment failure fails the launch.

## Command correlation

Commands use a top-level `type` with command arguments as sibling fields. The host can correlate `response` and `prompt_result` frames by the supplied `id`. `prompt` can emit streaming and tool events after its acknowledgement. The terminal `prompt_result` carries the outcome.

Map the HTTP `get_commands` action to wire `get_available_commands`. OMP includes the wire name in the response `command` field. For `extension_ui_response`, send the OMP extension UI request ID as the wire `id`. A form answer goes in the wire `data` object. OMP sends no command response for an extension UI answer.

The host forwards `clear_context` only to a settled attached engine. The live transcript resets after a successful response. When reconstructing the saved active branch, the host stops at OMP's `reset_boundary` entry. Older entries remain in the session file.

## Session identity and ownership

In 19.3.0, `--session=<ref>` and `--resume=<ref>` call the same parser. The explicit value can be a native transcript path or a session ID or prefix. ID lookup searches the current project's sessions first and can fall back to global sessions. OMP can follow a continuation to another transcript and can adopt the resumed session's recorded working directory. Use `get_state.data.sessionId` and `sessionFile` to confirm the attachment.

The OMP lease is keyed by the transcript header's session ID. On Windows it uses a named mutex. OMP can open an owned transcript and fork to a new ID and file on a persistence write. A successful `ready` or `get_state` only confirms that OMP opened the session. For GUI-side exclusivity, key live attachments by the header session ID so different filesystem references to the same transcript contend for the same slot. A canonical path also identifies filesystem aliases for a single transcript.

`omp session lease --json -- <session-id>` lists `held` and `unknown` IDs, with free IDs absent from both. RPC `get_session_lease` takes a top-level `sessionIds` array and returns the same data. Both observe the lease without acquiring it. The pinned native probe verified held and free states before and after terminating the adapter's child.

## Verification

- Run `cargo test --test engine_rpc` for framing, separate stderr, queue backpressure, writer failure, exit ordering and Windows descendant termination.
- Run `cargo test --test engine_rpc --no-run`, then pass the resulting test executable and the pinned native OMP executable to `py -3 tests/fixtures/omp/probe.py <omp.exe> <engine_rpc.exe>`. The harness uses a temporary profile and a synthetic loopback model. The native test covers streaming, form response, repeat-turn form delivery, lease ownership, resume aliases and fresh startup with automatic resume enabled.
- [rpc-ui-19.3.0.jsonl](../tests/fixtures/omp/rpc-ui-19.3.0.jsonl) contains selected fields from a successful probe. It replaces session and UI identifiers with synthetic values and omits model prompts, absolute paths and credentials.

[Upstream 19.3.0 RPC reference](https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/rpc.md)
