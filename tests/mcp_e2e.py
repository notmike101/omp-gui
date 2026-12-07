"""Exercise the Windows release host's project MCP lifecycle with disposable local fixtures."""
import argparse
import base64
from contextlib import ExitStack
import hashlib
import http.server
import io
import json
import os
import re
import socket
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import uuid
from urllib.parse import parse_qs, urlsplit
from urllib.request import ProxyHandler, build_opener

from host_e2e import Host, rejects, wait_for
from fixtures.mcp_oauth import CALLBACK, CLIENT, SCOPE, Handler as OAuthHandler


SERVER = "disposable:echo-fixture"
TOOL_PREFIX = SERVER.replace(":", "_").replace("-", "_")
MARKER = "fixture echo payload"
PROMPT = "Ask the disposable echo tool to echo the fixture payload."
GOAL_OBJECTIVE = "Exercise OMP continuation using only the synthetic model"
GUIDED_IDEA = "Guided fixture: verify a build without editing files"
GUIDED_CONFIRM = "Guided fixture: yes, run fixture-check once and make no edits"
GUIDED_QUESTION = "Which command should verify the build?"
GUIDED_DRAFT = "I propose fixture-check, one attempt, and no file edits. Confirm?"
RESOURCE_RELOAD_PROMPT = "Hold this synthetic turn while a skill is added."
LOOP_COUNTED = "OMP repeat fixture: count"
LOOP_GATED = "OMP repeat fixture: gate"
LOOP_REARMED = "OMP repeat fixture: rearm"
LOOP_DURATION = "OMP repeat fixture: duration"
LOOP_SKILL = "OMP repeat fixture: expanded skill"
LOOP_BUILTIN = "OMP repeat fixture: builtin command"
LOOP_CONTEXT = "OMP loop context fixture: repeat this"
LOOP_CONTEXT_SEED = "OMP loop context fixture: preserve this archived history"
LOOP_CONTEXT_SUMMARY = "Synthetic loop context compaction summary."
VIBE_FIXTURE = "Synthetic vibe mode request"
GUIDED_OBJECTIVE = (
    "## Objective\nVerify the synthetic build.\n## Success criteria\nfixture-check exits 0.\n"
    "## Verification\nRun fixture-check.\n## Boundaries\nNo file edits.\n"
    "## Stop conditions\nStop after one attempt or on ambiguity."
)


def terminal_lifecycle(host, session, trace, config_path, management_route):
    terminal = host.request("/v1/terminals/resume", {
        "id": str(uuid.uuid4()), "session_id": session["id"], "cols": 112, "rows": 40,
    })
    route = "/v1/terminals/" + terminal["id"]
    cursor, screen, answered = 0, bytearray(), False

    def read():
        nonlocal cursor, answered
        page = host.request(f"{route}?after={cursor}")
        cursor = page["cursor"]
        screen.extend(page["bytes"])
        if not answered and b"\x1b[6n" in screen:
            host.request(route + "/input", {"text": "\x1b[1;1R"})
            answered = True
        return page

    def command(text, expected):
        offset = len(screen)
        host.request(route + "/input", {"text": text + "\r"})
        try:
            wait_for(lambda: read() and expected in screen[offset:], text, timeout=20)
        except AssertionError as error:
            raise AssertionError((text, bytes(screen[offset:][-1000:]))) from error
        return offset

    try:
        history = b"Fixture echo verified."
        wait_for(lambda: read() and history in screen, "MCP saved history in OMP TUI")
        connected = f"Connected to MCP server: {SERVER}".encode()
        wait_for(lambda: read() and connected in screen, "TUI connects to the configured server")
        starts = methods(trace).count("started")
        command(f"/mcp reconnect {SERVER}", b"Reconnected to")
        assert methods(trace).count("started") > starts
        command("/mcp reconnect fixture-missing", b"Failed to reconnect")
        command("/mcp reload", b"MCP reload complete")
        original = config_path.read_bytes()
        try:
            config_path.write_bytes(b"{ malformed fixture")
            before = methods(trace).count("started")
            assert "Could not read Project mcp.json" in host.request(management_route)["warnings"]
            offset = command("/mcp reload", b"MCP reload complete")
            wait_for(lambda: read() and b"Connected servers: 0" in screen[offset:],
                     "OMP reload reported no connected servers")
            assert methods(trace).count("started") == before
            command(f"/mcp reconnect {SERVER}", b"Failed to reconnect")
        finally:
            config_path.write_bytes(original)
        offset = command("/mcp reload", b"MCP reload complete")
        wait_for(lambda: read() and b"Connected servers: 1" in screen[offset:],
                 "OMP reconnected the restored server")
        command("/mcp list", SERVER.encode())
        host.request(route + "/input", {"text": "\x1b"})
        host.request(route + "/input", {"text": "/quit\r"})
        wait_for(lambda: (page := read())["closed"] and page["exit_code"] == 0, "MCP TUI exits")
    except Exception:
        host.close()
        raise
    assert host.request(route, method="DELETE")["closed"]
    print("Saved OMP terminal listed servers, reconnected the fixture, reported a missing server, and reloaded", flush=True)
    print("Malformed MCP configuration yielded zero live servers. Restoring the file and reloading recovered the MCP connection.", flush=True)


class EchoModel(http.server.BaseHTTPRequestHandler):
    """Ask OMP to call the advertised echo tool, then require its result."""
    def log_message(self, *_args):
        pass

    def do_GET(self):
        request = urlsplit(self.path)
        if request.path == "/api/v1/search":
            assert parse_qs(request.query)["q"] == ["fixture synthetic"]
            result = {"total": 1, "page": 1, "perPage": 20, "hits": [{
                "scope": "fixture", "name": "synthetic", "version": "1.2.3",
                "description": "Skill registry fixture", "keywords": [],
                "publisher": {"username": "fixture"}, "updatedAt": 0, "weeklyDownloads": 0,
            }]}
        elif request.path in self.server.skill_payloads:
            result = self.server.skill_payloads[request.path]
        else:
            self.send_error(404)
            return
        if isinstance(result, bytes):
            body, kind = result, "application/gzip"
            self.server.skill_downloads.append(request.path)
        else:
            body, kind = json.dumps(result).encode(), "application/json"
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.path == "/v1/chat/completions" and body["model"] in ("fixture-model", "fixture-secondary")
        last_user = next((message["content"] for message in reversed(body["messages"])
                          if message["role"] == "user"), None)
        last_user_text = json.dumps(last_user)
        session_turn = PROMPT in last_user_text
        looping = next((marker for marker in (LOOP_COUNTED, LOOP_GATED, LOOP_REARMED, LOOP_DURATION,
                                              LOOP_SKILL, LOOP_BUILTIN)
                        if marker in last_user_text), None)
        if getattr(self.server, "plan_fixture", False) and "Plan approved." in last_user_text and "<plan path=" in last_user_text:
            self.server.plan_execution_inputs.append(json.dumps(body["messages"]))
            delta, reason = {"role": "assistant", "content": "Synthetic approved plan executed."}, "stop"
        elif getattr(self.server, "plan_fixture", False) and "<conversation>" in last_user_text:
            if (gate := getattr(self.server, "plan_compaction_gate", None)) is not None:
                arrived, release = gate
                arrived.set()
                assert release.wait(20), "Synthetic plan compaction fixture did not release the model"
                return
            delta, reason = {"role": "assistant", "content": "Synthetic plan context summary."}, "stop"
        elif getattr(self.server, "plan_fixture", False):
            names = {tool["function"]["name"] for tool in body.get("tools", [])}
            messages = body["messages"]
            prompt = self.server.plan_fixture
            start = max((i for i, message in enumerate(messages) if message["role"] == "user"
                         and prompt in json.dumps(message["content"])), default=None)
            prefix = "fixture_plan_" + prompt.split()[-1] + "_"
            turn = messages[start:] if start is not None else []
            results = {message.get("tool_call_id") for message in turn if message["role"] == "tool"}
            if any(message["role"] == "user" and "Add a rollback step" in json.dumps(message["content"])
                   for message in turn):
                self.server.plan_refined = True
            if start is None or "write" not in names or prefix + "propose" in results:
                delta, reason = {"role": "assistant", "content": "Synthetic plan review finished."}, "stop"
            else:
                if prefix + "guard" not in results:
                    call, name, arguments = "guard", "write", {"path": "fixture-plan-guard.txt", "content": "Blocked"}
                elif prefix + "write" not in results:
                    call, name, arguments = "write", "write", {
                        "path": "local://fixture-plan.md", "content": "# Synthetic plan\n\n1. Inspect the fixture.\n",
                    }
                else:
                    assert "propose" in names or "bash" in names, names
                    call, name, arguments = ("propose", "propose", {"title": "fixture"}) if "propose" in names else (
                        "propose", "bash", {"command": "propose fixture", "timeout": 30},
                    )
                delta = {"role": "assistant", "tool_calls": [{
                    "index": 0, "id": prefix + call, "type": "function",
                    "function": {"name": name, "arguments": json.dumps(arguments)},
                }]}
                reason = "tool_calls"
        elif VIBE_FIXTURE in last_user_text:
            names = {tool["function"]["name"] for tool in body.get("tools", [])}
            assert {"vibe_spawn", "vibe_send", "vibe_wait", "vibe_kill", "vibe_list"} <= names, names
            assert "write" not in names, names
            delta, reason = {"role": "assistant", "content": "Synthetic vibe turn finished."}, "stop"
        elif hasattr(self.server, "loop_context_inputs") and "<conversation>" in last_user_text:
            delta, reason = {"role": "assistant", "content": LOOP_CONTEXT_SUMMARY}, "stop"
        elif LOOP_CONTEXT in last_user_text and hasattr(self.server, "loop_context_inputs"):
            self.server.loop_context_inputs.append(json.dumps(body["messages"]))
            delta, reason = {"role": "assistant", "content": "Synthetic loop context response."}, "stop"
        elif LOOP_CONTEXT_SEED in last_user_text:
            delta, reason = {"role": "assistant", "content": "Synthetic seed response."}, "stop"
        elif looping and (turns := getattr(self.server, "loop_turns", None)) is not None:
            if looping == LOOP_BUILTIN:
                assert "/force" not in json.dumps(last_user), last_user
            if looping == LOOP_SKILL:
                self.server.loop_skill_inputs.append(json.dumps(last_user))
            turns[looping] = turns.get(looping, 0) + 1
            if looping == LOOP_DURATION:
                time.sleep(1.1)
            delta, reason = {"role": "assistant", "content": "Synthetic repeat iteration finished."}, "stop"
        elif (gate := getattr(self.server, "resource_gate", None)) and RESOURCE_RELOAD_PROMPT in last_user_text:
            arrived, release = gate
            arrived.set()
            assert release.wait(20), "Synthetic skill refresh fixture did not release the model"
            delta, reason = {"role": "assistant", "content": "Synthetic held turn finished."}, "stop"
        elif (gate := getattr(self.server, "goal_gate", None)) and GOAL_OBJECTIVE in json.dumps(body["messages"]):
            arrived, release = gate
            arrived.set()
            assert release.wait(20), "Synthetic goal fixture did not release the model"
            delta, reason = {"role": "assistant", "content": "Synthetic goal turn finished."}, "stop"
        elif getattr(self.server, "guided_goal", False) and any(
            GUIDED_IDEA in json.dumps(message["content"]) for message in body["messages"]
        ):
            messages = body["messages"]
            names = {tool["function"]["name"] for tool in body.get("tools", [])}
            assert "goal" in names
            assert any("Exactly one concise question" in json.dumps(message["content"]) for message in messages)
            if any(message.get("tool_call_id") == "fixture_goal_create" for message in messages):
                delta, reason = {"role": "assistant", "content": "Confirmed goal created."}, "stop"
            elif any(message["role"] == "user" and GUIDED_CONFIRM in json.dumps(message["content"])
                     for message in messages):
                delta = {"role": "assistant", "tool_calls": [{
                    "index": 0, "id": "fixture_goal_create", "type": "function",
                    "function": {"name": "goal", "arguments": json.dumps({
                        "op": "create", "objective": GUIDED_OBJECTIVE, "token_budget": 100_000,
                    })},
                }]}
                reason = "tool_calls"
            elif any(message["role"] == "user" and '"fixture-check"' in json.dumps(message["content"])
                     for message in messages):
                delta, reason = {"role": "assistant", "content": GUIDED_DRAFT}, "stop"
            else:
                delta, reason = {"role": "assistant", "content": GUIDED_QUESTION}, "stop"
        elif not session_turn:
            # OMP can ask its model for auxiliary text outside the fixture turn.
            delta, reason = {"role": "assistant", "content": "Synthetic auxiliary response."}, "stop"
        elif any(message["role"] == "tool" for message in body["messages"]):
            assert MARKER in json.dumps(body["messages"][-1])
            delta, reason = {"role": "assistant", "content": "Fixture echo verified."}, "stop"
        else:
            name, = [tool["function"]["name"] for tool in body.get("tools", [])
                     if TOOL_PREFIX in tool["function"]["name"]]
            delta = {"role": "assistant", "tool_calls": [{
                "index": 0, "id": "fixture_echo_call", "type": "function",
                "function": {"name": name, "arguments": json.dumps({"message": MARKER})},
            }]}
            reason = "tool_calls"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for choice in ({"index": 0, "delta": delta, "finish_reason": None},
                       {"index": 0, "delta": {}, "finish_reason": reason}):
            event = {"id": "fixture-model-reply", "object": "chat.completion.chunk",
                     "created": 1, "model": "fixture-model", "choices": [choice]}
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        if session_turn:
            usage = {**event, "choices": [], "usage": {"prompt_tokens": 300, "completion_tokens": 42,
                                                       "total_tokens": 342}}
            self.wfile.write(f"data: {json.dumps(usage)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def methods(trace):
    if not trace.exists():
        return []
    return [json.loads(line)["method"] for line in trace.read_text(encoding="utf-8").splitlines()
            if line.endswith("}")]


def windows_oauth(host, base, management, action, engine_reply, find_event, state):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), OAuthHandler) as issuer:
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            issuer.callback_port = port.getsockname()[1]
        issuer.codes, issuer.access, issuer.grants, issuer.lists = {}, None, 0, 0
        worker = threading.Thread(target=issuer.serve_forever, daemon=True)
        worker.start()
        try:
            origin = f"http://127.0.0.1:{issuer.server_port}"
            callback = f"http://127.0.0.1:{issuer.callback_port}{CALLBACK}"
            server = "windows-oauth-fixture"
            assert host.request(management + "/config", {
                "scope": "project", "kind": "mcp", "key": server, "confirmed": True,
                "value": {"type": "http", "url": origin + "/mcp",
                          "oauth": {"clientId": CLIENT, "scope": SCOPE, "redirectUri": callback}},
            }) == {"ok": True}
            engine_reply("mcp_reload", {})
            assert issuer.grants == 0
            before = state()
            assert host.request(base + "/events")["mcp_oauth"]
            for stage in ("cancel", "authorize", "rotate"):
                request_id = action("mcp_reauth", {"server": server})
                def authorization_prompt():
                    page = host.request(base + "/events")
                    if early := next((row["event"] for row in page["events"]
                                      if row["event"].get("id") == request_id), None):
                        raise AssertionError(f'Authorization ended before prompting: {early.get("error")}')
                    return page if page["mcp_auth_url"] else None

                event_page = wait_for(authorization_prompt, f"MCP authorization URL for {stage}", timeout=20)
                url = event_page["mcp_auth_url"]
                if urlsplit(url)._replace(query="", fragment="").geturl() != origin + "/authorize":
                    raise AssertionError("OMP returned an unexpected authorization endpoint")
                assert not any(entry["event"].get("type") == "mcp_auth_url"
                               for entry in event_page["events"])
                assert "code_challenge=" not in json.dumps(event_page["events"])
                if stage == "cancel":
                    engine_reply("abort", {})
                else:
                    with build_opener(ProxyHandler({})).open(url, timeout=10) as result:
                        assert result.status == 200 and urlsplit(result.url).path == CALLBACK
                reply = wait_for(lambda: find_event(lambda event: event.get("id") == request_id),
                                 f"completed MCP OAuth {stage}", timeout=20)
                if stage == "cancel":
                    assert reply["success"] is False and issuer.grants == 0
                else:
                    assert reply["success"] and reply["data"]["connected"], reply
                    assert issuer.grants == (1 if stage == "authorize" else 2)
                    assert issuer.lists >= issuer.grants
                assert host.request(base + "/events")["mcp_auth_url"] is None
            after = state()
            assert after["sessionId"] == before["sessionId"] and after["sessionFile"] == before["sessionFile"]
            assert any("protected_echo" in tool["name"] for tool in after["dumpTools"])
            assert "fixture-access-" not in json.dumps(host.request(base + "/events"))
            assert host.request(base + "/events")["mcp_unauth"]
            observations = (issuer.grants, issuer.lists)
            assert engine_reply("mcp_unauth", {"server": server}) == {"server": server, "removed": True}
            cleared = state()
            assert cleared["sessionId"] == before["sessionId"] and cleared["sessionFile"] == before["sessionFile"]
            assert not any("protected_echo" in tool["name"] for tool in cleared["dumpTools"])
            assert any(TOOL_PREFIX in tool["name"] for tool in cleared["dumpTools"])
            request_id = action("mcp_check", {"server": server})
            anonymous = wait_for(lambda: find_event(lambda event: event.get("id") == request_id),
                                 "credential is absent on the next probe")
            assert anonymous["data"]["status"] == "authentication_failed", anonymous
            assert (issuer.grants, issuer.lists) == observations
            assert engine_reply("mcp_unauth", {"server": server}) == {"server": server, "removed": False}
            print("Native OAuth removal cleared the credential, retained unrelated tools, and was idempotent", flush=True)
            assert host.request(management + "/config", {
                "scope": "project", "kind": "mcp", "key": server, "confirmed": True, "value": None,
            }) == {"ok": True}
            engine_reply("mcp_reload", {})
            print("Windows MCP OAuth cancelled safely, exchanged and rotated loopback credentials, and rebound the protected tool", flush=True)
        finally:
            issuer.shutdown()
            worker.join()


def goal_lifecycle(host, base, model, engine_reply, state):
    rejects(400, lambda: host.request(base + "/actions", {
        "id": str(uuid.uuid4()), "action": "goal",
        "data": {"op": "create", "objective": "invalid budget", "token_budget": 0},
    }))
    before = state()
    arrived, release = threading.Event(), threading.Event()
    assert engine_reply("goal", {"op": "get"})["goal"] is None
    model.goal_gate = arrived, release
    try:
        created = engine_reply("goal", {"op": "create", "objective": GOAL_OBJECTIVE, "token_budget": 100_000})["goal"]
        assert created["status"] == "active" and created["tokenBudget"] == 100_000
        assert arrived.wait(20), "Goal did not schedule its first RPC continuation"
        if host.request(base + "/events")["goal_editing"]:
            updated = engine_reply("goal", {"op": "budget", "token_budget": 200_000})["goal"]
            assert updated["id"] == created["id"] and updated["tokenBudget"] == 200_000
            unlimited = engine_reply("goal", {"op": "budget"})["goal"]
            assert unlimited.get("tokenBudget") is None and unlimited["id"] == created["id"]
            replacement = GOAL_OBJECTIVE + " (replacement)"
            replaced = engine_reply("goal", {"op": "replace", "objective": replacement,
                                             "token_budget": 300_000})["goal"]
            assert replaced["id"] != created["id"] and replaced["objective"] == replacement
            assert replaced["tokenBudget"] == 300_000
            created = replaced
            print("Companion changed and cleared an active goal's budget and replaced the objective in place", flush=True)
        else:
            rejects(409, lambda: host.request(base + "/actions", {
                "id": str(uuid.uuid4()), "action": "goal", "data": {"op": "budget"},
            }))
        paused = engine_reply("goal", {"op": "pause"})["goal"]
        assert paused["id"] == created["id"] and paused["status"] == "paused"
    finally:
        release.set()
    wait_for(lambda: host.request(base + "/events")["status"] == "idle", "paused goal settles")
    assert host.request(base + "/detach", {})["detached"]
    assert state()["goal"]["goal"]["status"] == "paused"
    arrived, release = threading.Event(), threading.Event()
    model.goal_gate = arrived, release
    try:
        resumed = engine_reply("goal", {"op": "resume"})["goal"]
        assert resumed["id"] == created["id"] and resumed["status"] == "active"
        assert arrived.wait(20), "Resumed goal did not schedule another continuation"
        dropped = engine_reply("goal", {"op": "drop"})
        assert dropped["goal"] is None or dropped["goal"]["status"] == "dropped"
    finally:
        model.goal_gate = None
        release.set()
    wait_for(lambda: host.request(base + "/events")["status"] == "idle", "dropped goal settles")
    after = state()
    assert after["sessionId"] == before["sessionId"] and after["sessionFile"] == before["sessionFile"]
    print("Native goal started a continuation, paused and persisted across detach, resumed, and dropped in place", flush=True)


def foreign_history(host, route, root, home, project):
    original = root / "Original checkout"
    original.mkdir()
    stamp = "2025-01-01T00:00:00.000Z"
    for source in ("claude", "codex"):
        source_id = str(uuid.uuid4())
        marker = f"Synthetic {source} history"
        if source == "claude":
            file = home / ".claude" / "projects" / "fixture" / f"{source_id}.jsonl"
            records = [{"type": "user", "sessionId": source_id, "uuid": str(uuid.uuid4()),
                        "parentUuid": None, "cwd": str(original), "timestamp": stamp,
                        "message": {"role": "user", "content": marker}}]
        else:
            file = home / ".codex" / "sessions" / f"rollout-2025-01-01T00-00-00-{source_id}.jsonl"
            records = [{"type": "session_meta", "payload": {"id": source_id, "cwd": str(original),
                                                            "timestamp": stamp}},
                       {"type": "response_item", "payload": {"type": "message", "role": "user",
                           "content": [{"type": "input_text", "text": marker}]}}]
        file.parent.mkdir(parents=True)
        content = "".join(json.dumps(record) + "\n" for record in records).encode()
        file.write_bytes(content)
        endpoint = route + "/foreign-sessions/" + source
        listed, = host.request(endpoint)["sessions"]
        assert listed["id"] == source_id and Path(listed["cwd"]) == original, listed
        assert host.request(endpoint + "?q=does-not-exist")["sessions"] == []
        assert host.request(endpoint + "?q=" + source_id)["sessions"] == [listed]
        rejects(422, lambda: host.request(endpoint, {"id": source_id, "path": str(original / "fake.jsonl")}))
        imported = host.request(endpoint, {"id": listed["id"], "path": listed["path"]})
        records = [json.loads(line) for line in Path(imported["omp_file"]).read_text(encoding="utf-8").splitlines()]
        header = next(record for record in records[:2] if record["type"] == "session")
        assert header["id"] != source_id and Path(header["cwd"]) == project, header
        saved = host.request(f"/v1/sessions/{imported['id']}/saved-history", {"limit": 32})
        assert marker in json.dumps(saved["messages"]), saved
        assert file.read_bytes() == content
    print("Claude Code and Codex copies retained their transcripts and opened in the selected checkout", flush=True)


def registry_skill(model, name, version, script=False):
    skill_markdown = f"---\nname: {name}\ndescription: Registry fixture skill\n---\nFixture content\n".encode()
    paths = [("SKILL.md", skill_markdown, False)]
    if script:
        paths.append((f"scripts/check-{version}.sh", b"#!/bin/sh\n# Fixture only\n", True))
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w:gz") as bundle:
        for path, body, executable in paths:
            entry = tarfile.TarInfo(path)
            entry.size = len(body)
            entry.mode = 0o755 if executable else 0o644
            bundle.addfile(entry, io.BytesIO(body))
    data = archive.getvalue()
    integrity = "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode()
    summary = {"version": version, "integrity": integrity, "hasScripts": script, "yanked": False}
    package = f"/api/v1/skills/@fixture/{name}"
    entry = model.skill_payloads.setdefault(package, {"scope": "fixture", "name": name, "distTags": {}, "versions": {}})
    entry["distTags"]["latest"] = version
    entry["versions"][version] = summary
    manifest = f"{package}/versions/{version}"
    model.skill_payloads[manifest] = {**summary, "files": [
        {"path": path, "executable": executable, "size": len(body), "sha256": hashlib.sha256(body).hexdigest()}
        for path, body, executable in paths
    ]}
    model.skill_payloads[manifest + "/tarball"] = data


def skill_script_approval(host, route, model, project, companion):
    registry_skill(model, "scripted", "1.0.0", script=True)
    install = {"scope": "project", "action": "skill_install", "target": "@fixture/scripted", "confirmed": True}
    before = len(model.skill_downloads)
    if not companion:
        rejects(400, lambda: host.request(route + "/plugin", install))
        assert len(model.skill_downloads) == before
        return

    def review(body, version):
        result = host.request(route + "/plugin", body)["script_review"]
        assert result["id"] == "@fixture/scripted" and result["version"] == version
        assert result["files"] == [{"path": f"scripts/check-{version}.sh", "executable": True}]
        return result["approval"]

    lock_file = project / ".omp/skills.lock.json"
    initial = lock_file.read_bytes()
    first = review(install, "1.0.0")
    registry_skill(model, "scripted", "1.1.0", script=True)
    second = review(install | {"approval": first}, "1.1.0")
    assert first != second and lock_file.read_bytes() == initial
    assert len(model.skill_downloads) == before
    assert host.request(route + "/plugin", install | {"approval": second}) == {"ok": True}
    assert json.loads(lock_file.read_bytes())["skills"]["@fixture/scripted"]["version"] == "1.1.0"
    registry_skill(model, "scripted", "1.2.0", script=True)
    update = install | {"action": "skill_update"}
    approved = review(update, "1.2.0")
    assert len(model.skill_downloads) == before + 1
    assert host.request(route + "/plugin", update | {"approval": approved}) == {"ok": True}
    assert json.loads(lock_file.read_bytes())["skills"]["@fixture/scripted"]["version"] == "1.2.0"

    registry_skill(model, "scripted", "1.3.0", script=True)
    manifest = model.skill_payloads["/api/v1/skills/@fixture/scripted/versions/1.3.0"]
    manifest["files"][1]["path"] = "scripts/incorrect.sh"
    pending = host.request(route + "/plugin", update)["script_review"]
    old_lock = lock_file.read_bytes()
    rejects(400, lambda: host.request(route + "/plugin", update | {"approval": pending["approval"]}))
    assert lock_file.read_bytes() == old_lock
    print("Skill installs and updates waited for exact script approval and rejected a mismatched archive", flush=True)


def global_skill_script_approval(omp, env, model, root, agent):
    registry_skill(model, "global-scripted", "1.0.0", script=True)

    def invoke(directory, *args):
        cwd = root / directory
        cwd.mkdir()
        command = [omp, "skill", "install", "--json", "--global", *args, "--", "@fixture/global-scripted"]
        return json.loads(subprocess.check_output(command, cwd=cwd, env=env, timeout=15))

    review = invoke("profile-review")["script_review"]
    assert not (agent / "skills.lock.json").exists()
    assert invoke("profile-apply", "--script-approval", review["approval"]) == {"ok": True}
    assert json.loads((agent / "skills.lock.json").read_bytes())["skills"]["@fixture/global-scripted"]["version"] == "1.0.0"


def run(host_exe, omp, root, model, live_lifecycle, oauth, goals, plans, vibes):
    home = root / "home"
    agent = home / "agent"
    agent.mkdir(parents=True)
    extensions = agent / "extensions"
    extensions.mkdir()
    skill = agent / "skills" / "fixture-repeat"
    skill.mkdir(parents=True)
    (skill / "SKILL.md").write_text(
        f"---\nname: fixture-repeat\ndescription: Synthetic skill for native repeat mode.\n---\n{LOOP_SKILL}\n",
        encoding="utf-8",
    )
    fixture_ui = Path(__file__).resolve().parent / "fixtures/omp/fixture-tui.ts"
    (extensions / fixture_ui.name).write_bytes(fixture_ui.read_bytes())
    project = root / "workspace with spaces"
    project.mkdir()
    model.skill_payloads, model.skill_downloads = {}, []
    registry_skill(model, "synthetic", "1.2.3")
    trace = root / "mcp-events.jsonl"
    (agent / "config.yml").write_text(
        "autoResume: false\nsession:\n  autoTitle: false\n"
        "tools:\n  commands: false\nmcp:\n  startupTimeoutMs: 0\n"
        "retry:\n  enabled: false\n  modelFallback: false\n"
        "modelRoles:\n  slow: fixture/fixture-secondary\n"
        f"skills:\n  registryUrl: http://127.0.0.1:{model.server_port}\n"
        + ("goal:\n  continuationModes: [rpc]\n" if goals else ""), encoding="utf-8"
    )
    # JSON is valid YAML and avoids quoting path and URL values by hand.
    (agent / "models.yml").write_text(json.dumps({"providers": {"fixture": {
        "baseUrl": f"http://127.0.0.1:{model.server_port}/v1",
        "api": "openai-completions", "apiKey": "synthetic-only",
        "models": [{"id": "fixture-model", "name": "Fixture Model",
                    "contextWindow": 32768, "maxTokens": 128},
                   {"id": "fixture-secondary", "name": "Secondary Fixture",
                    "contextWindow": 32768, "maxTokens": 128}],
    }}}), encoding="utf-8")
    baseline = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
    env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
    env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
    env.update(TEMP=str(root), TMP=str(root), OMP_GUI_OMP=str(omp),
               PI_CODING_AGENT_DIR=str(agent), OMP_GUI_DATA_DIR=str(root / "gui"),
               OMP_MCP_TIMEOUT_MS="8000", PI_NO_TITLE="1", OMP_BUILD_LABEL="Synthetic desktop build")
    editor = Path(__file__).resolve().parent / "fixtures/omp/fixture-editor.ps1"
    env["EDITOR"] = f'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "{editor}"'
    version = subprocess.check_output([omp, "--version"], cwd=project, env=env,
                                      text=True, timeout=10).strip()
    assert version == "omp/19.3.0", version
    print(f"Engine version {version}", flush=True)
    with ExitStack() as hosts:
        host = Host(host_exe, env, root)
        hosts.callback(host.kill)
        settings = host.request("/v1/management/global")["settings"]
        assert len(settings["effective"]) >= 650 and settings["user"]["autoResume"]["value"] is False
        if live_lifecycle:
            loop_mode = settings["effective"]["loop.mode"]
            assert loop_mode["label"] == "Loop Mode" and loop_mode["choices"] == ["prompt", "compact", "reset"]
        ws = host.request("/v1/workspaces", {
            "project": "Synthetic", "name": "MCP acceptance", "paths": [str(project)],
        })
        ids = {"workspace_id": ws["id"], "root_id": ws["roots"][0]["id"]}
        route = f"/v1/workspaces/{ids['workspace_id']}/roots/{ids['root_id']}/management"
        hit, = host.request(route + "/skills?q=fixture%20synthetic")["hits"]
        assert (hit["scope"], hit["name"], hit["version"]) == ("fixture", "synthetic", "1.2.3")
        assert host.request(route + "/plugin", {"scope": "project", "action": "skill_install",
                                                 "target": "@fixture/synthetic@1.2.3", "confirmed": True}) == {"ok": True}
        lock = json.loads((project / ".omp/skills.lock.json").read_text(encoding="utf-8"))
        assert lock["skills"]["@fixture/synthetic"]["version"] == "1.2.3"
        assert not (agent / "skills.lock.json").exists()
        skill_script_approval(host, route, model, project, live_lifecycle)
        if live_lifecycle:
            global_skill_script_approval(omp, env, model, root, agent)
            foreign_history(host, route.removesuffix("/management"), root, home, project)
            learned = agent / "managed-skills" / "fixture-repeat" / "SKILL.md"
            learned.parent.mkdir(parents=True)
            learned.write_text("---\nname: fixture-repeat\ndescription: Learned fixture\n"
                               "x-omp-provenance:\n  generator: learn\n  updated: '2025-01-01'\n"
                               "  sessions: [fixture-session]\n  projects: [fixture-project]\n---\nSynthetic body\n",
                               encoding="utf-8")
            entry, = host.request(route + "/skills")["skills"]
            assert entry["name"] == "fixture-repeat" and entry["provenance"]["sessions"] == ["fixture-session"]
            forget = {"scope": "user", "action": "skill_forget", "target": "fixture-repeat"}
            for invalid in ({"confirmed": False}, {"confirmed": True, "scope": "project"},
                            {"confirmed": True, "target": "../skills/fixture-repeat"}):
                rejects(400, lambda: host.request(route + "/plugin", forget | invalid))
            assert learned.is_file()
            assert host.request(route + "/plugin", forget | {"confirmed": True}) == {"ok": True}
            assert host.request(route + "/skills")["skills"] == []
            assert not learned.exists() and (skill / "SKILL.md").is_file()
        print("Skill registry search and versioned project install passed using the loopback fixture", flush=True)

        def config(value):
            assert host.request(route + "/config", {
                "scope": "project", "kind": "mcp", "key": SERVER,
                "value": value, "confirmed": True,
            }) == {"ok": True}

        def matching_sources():
            return [(source, server) for source in host.request(route)["mcp"]
                    for server in source["servers"] if server["name"] == SERVER]

        definition = {"type": "stdio", "command": sys.executable,
                      "args": [str(Path(__file__).parent.resolve() / "fixtures" / "mcp_echo.py"),
                               str(trace)]}
        config(definition)
        config(definition)
        (source, server), = matching_sources()
        assert source["scope"] == "project" and source["editable"] and server["enabled"]
        assert Path(source["path"]) == project / ".omp" / "mcp.json"
        assert not (agent / "mcp.json").exists() and not trace.exists()
        print("Project config persisted idempotently through /management/config; inspection did not start MCP", flush=True)

        session = host.request("/v1/sessions", {**ids, "name": "MCP fixture", "model": "fixture/fixture-model"})
        base = f"/v1/sessions/{session['id']}"
        event_source = (host, base)
        event_cursor = 0
        events = []

        def find_event(predicate):
            nonlocal event_source, event_cursor
            if event_source != (host, base):
                event_source, event_cursor = (host, base), 0
                events.clear()
            while True:
                page = host.request(f"{base}/events?after={event_cursor}")
                events.extend(item["event"] for item in page["events"])
                event_cursor = page["cursor"]
                match = next((event for event in events if predicate(event)), None)
                if match is not None or not page["events"]:
                    return match

        def action(kind, data=None):
            command_id = str(uuid.uuid4())
            assert host.request(base + "/actions", {
                "id": command_id, "action": kind, "data": data or {},
            })["accepted"]
            return command_id

        def state():
            command_id = action("get_state")
            response = wait_for(lambda: find_event(lambda event: event.get("id") == command_id),
                                "correlated get_state", timeout=20)
            assert response["success"]
            return response["data"]

        def echo_tools(state_data):
            return [tool["name"] for tool in state_data["dumpTools"]
                    if TOOL_PREFIX in tool["name"]]

        state()
        def engine_reply(command, data):
            request_id = action(command, data)
            reply = wait_for(lambda: find_event(lambda event: event.get("id") == request_id), command)
            assert reply["success"], reply
            return reply.get("data")

        models = engine_reply("get_model_picker", {"query": "fixture/", "limit": 8})
        assert {row["id"] for row in models["rows"]} == {"fixture-model", "fixture-secondary"}
        roles = engine_reply("get_model_picker", {"query": "@slow", "limit": 8})
        slow, = [row for row in roles["rows"] if row.get("role") == "slow"]
        assert slow["id"] == "fixture-secondary"
        engine_reply("set_model", {"provider": slow["provider"], "modelId": slow["id"], "role": "slow", "thinkingLevel": "off"})
        picked = state()
        assert picked["model"]["id"] == "fixture-secondary" and picked["thinkingLevel"] == "off", picked
        engine_reply("set_model", {"provider": "fixture", "modelId": "fixture-model"})
        print("Pinned model picker ranked both fixture models and applied the quick role with its effort", flush=True)
        wait_for(lambda: "tools/list" in methods(trace), "MCP tools/list", timeout=15)
        tool, = wait_for(lambda: echo_tools(state()), "MCP tool mounted in get_state", timeout=15)
        assert all(method in methods(trace) for method in
                   ("initialize", "notifications/initialized", "tools/list"))
        print(f"OMP initialized and listed MCP tools; get_state exposed {tool}", flush=True)

        action("prompt", {"message": "/fixture-presentation"})
        def get_presentation():
            return host.request(base + "/events?after=999999")["extension_presentation"]

        presentation = wait_for(lambda: (p := get_presentation())["widgets"].get("fixture-below") and p,
                                "extension presentation snapshot without journal events")
        assert presentation["statuses"] == {"fixture-status": "Fixture status"}
        assert presentation["widgets"] == {
            "fixture-above": {"lines": ["Fixture above"], "below_editor": False},
            "fixture-below": {"lines": ["Fixture below"], "below_editor": True},
        }
        action("prompt", {"message": "/fixture-presentation clear"})
        wait_for(lambda: get_presentation() == {"statuses": {}, "widgets": {}},
                 "extension clears its presentation by key")
        wait_for(lambda: host.request(base + "/events")["status"] == "idle", "fixture extension settles")
        print("OMP keyed extension widgets and status appeared in the host snapshot and then cleared", flush=True)

        if live_lifecycle:
            def active_control():
                return next((dialog for dialog in host.request(base + "/events")["pending"]
                             if dialog["method"] == "custom"), None)

            invocation = action("prompt", {"message": "/fixture-tui"})
            initial = wait_for(active_control, "native interactive extension view")
            assert initial["overlay"] is True, initial
            assert "Fixture terminal control. Press q." in initial["lines"]
            action("extension_ui_response", {"id": initial["id"], "data": {"columns": 67, "rows": 19}})
            wait_for(lambda: "Fixture width: 67" in (active_control() or {}).get("lines", []),
                     "extension layout follows the desktop size")
            action("extension_ui_response", {"id": initial["id"], "data": {"input": "\x1b[A"}})
            wait_for(lambda: "Fixture received arrow up" in (active_control() or {}).get("lines", []),
                     "extension redraws after keyboard input")
            action("extension_ui_response", {"id": initial["id"], "data": {"input": "q"}})
            wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                       and event.get("id") == invocation), "custom completion")
            assert not active_control()
            wait_for(lambda: find_event(lambda event: event.get("message") == "Fixture terminal control handled q"),
                     "extension resumed after custom UI returned")
            action("prompt", {"message": "/fixture-tui"})
            cancellation = wait_for(active_control, "second interactive extension view")
            action("extension_ui_response", {"id": cancellation["id"], "cancelled": True})
            wait_for(lambda: not active_control() and host.request(base + "/events")["status"] in ("idle", "error"),
                     "cancel releases the interactive extension")
            action("prompt", {"message": "/fixture-tui close"})
            closing = wait_for(active_control, "overlay whose extension closes it")
            action("extension_ui_response", {"id": closing["id"], "data": {"input": "q"}})
            wait_for(lambda: find_event(lambda event: event.get("message") ==
                                       "Fixture closed the overlay and then completed"), "extension finishes after hiding the overlay")
            wait_for(lambda: not active_control() and host.request(base + "/events")["status"] == "idle",
                     "programmatically closed extension settles")
            action("prompt", {"message": "/fixture-node"})
            node = wait_for(active_control, "declarative extension view")
            assert node["overlay"] is False and node["fullscreen"] is False, node
            assert "Fixture node count: 0" in [line.rstrip() for line in node["lines"]]
            action("extension_ui_response", {"id": node["id"], "data": {"input": "\x1b[A"}})
            wait_for(lambda: any("Fixture node count: 1" in line
                                 for line in (active_control() or {}).get("lines", [])),
                     "declarative extension node redraws on key")
            action("extension_ui_response", {"id": node["id"], "data": {"input": "\r"}})
            wait_for(lambda: find_event(lambda event: event.get("message") == "Fixture declarative node finished"),
                     "declarative extension node returns control")
            wait_for(lambda: host.request(base + "/events")["status"] == "idle", "custom node settles")
            action("prompt", {"message": "/fixture-pointer fullscreen"})
            pointer = wait_for(active_control, "mouse-enabled extension view")
            assert pointer["mouse"] == "any" and pointer["fullscreen"] is True
            action("extension_ui_response", {"id": pointer["id"], "data": {"columns": 48, "rows": 16}})
            narrow = wait_for(lambda: (view := active_control()) and view["columns"] == 48 and view,
                              "pointer layout repaints at the narrow width")
            action("extension_ui_response", {"id": pointer["id"], "data": {"columns": 70, "rows": 16}})
            wide = wait_for(lambda: (view := active_control()) and view["columns"] == 70 and view,
                            "pointer layout repaints at the wide width")
            def target_row(view):
                return next(index for index, line in enumerate(view["lines"], start=1) if "Second target" in line)
            assert target_row(wide) == target_row(narrow) + 1
            rejects(400, lambda: host.request(base + "/actions", {
                "id": str(uuid.uuid4()), "action": "extension_ui_response",
                "data": {"id": pointer["id"], "data": {"input": "\x1b[<0;3;1M", "paint": wide["paint"] + 100}},
            }))
            action("extension_ui_response", {"id": pointer["id"], "data": {
                "input": f"\x1b[<0;3;{target_row(wide)}M", "paint": wide["paint"],
            }})
            wait_for(lambda: find_event(lambda event: event.get("message") == "Fixture pointer selected second"),
                     "a click reaches the second button in the resized view")
            wait_for(lambda: not active_control() and host.request(base + "/events")["status"] == "idle",
                     "pointer-selected extension settles")
            if "extension-terminal" in host.request("/v1/hello")["capabilities"]:
                original = state()["sessionId"]
                def open_editor():
                    action("prompt", {"message": "/fixture-external-editor"})
                    editor = wait_for(active_control, "extension asks to run the external editor")
                    action("extension_ui_response", {"id": editor["id"], "data": {
                        "columns": 80, "rows": 20, "terminalSupported": True,
                    }})
                    action("extension_ui_response", {"id": editor["id"], "data": {"input": "e"}})
                    def editor_pty():
                        terminal = (active_control() or {}).get("terminal") or {}
                        output = base64.b64decode(terminal.get("data", ""))
                        pid = re.search(rb"Fixture external terminal PID=(\d+)\r", output)
                        if pid:
                            return terminal, int(pid[1])
                    terminal, pid = wait_for(editor_pty, "editor opens a real disposable PTY")
                    return editor, terminal, pid

                editor, terminal, _ = open_editor()
                assert not find_event(lambda event: "terminal" in event and event.get("id") == editor["id"])
                action("extension_ui_response", {"id": editor["id"], "data": {
                    "input": "synthetic editor input\r", "terminalId": terminal["id"],
                }})
                wait_for(lambda: find_event(lambda event: event.get("message") ==
                                           "Fixture external editor returned synthetic editor input"),
                         "editor writes the buffer and returns to the extension")
                wait_for(lambda: not active_control() and host.request(base + "/events")["status"] == "idle",
                         "extension editor settles")
                editor, _, pid = open_editor()
                action("extension_ui_response", {"id": editor["id"], "cancelled": True})
                wait_for(lambda: not active_control() and host.request(base + "/events")["status"] == "idle",
                         "cancelled editor returns to the session")
                def editor_exited():
                    tasks = subprocess.check_output(["tasklist.exe", "/FI", f"PID eq {pid}", "/FO", "CSV", "/NH"],
                                                    env=env, encoding="utf-8", timeout=5)
                    return f'"{pid}"' not in tasks
                wait_for(editor_exited, "cancellation closes the spawned editor", timeout=15)
                assert state()["sessionId"] == original
                print("External editor used a disposable terminal and returned its edited draft to the same session", flush=True)
            print("Native custom extension rendered, resized, received keys, and settled after completion and cancellation", flush=True)

        starts = methods(trace).count("started")
        check_id = action("mcp_check", {"server": SERVER})
        response = wait_for(lambda: find_event(lambda event: event.get("id") == check_id),
                            "correlated MCP test response")
        assert response["success"] and response["command"] == "mcp_check"
        assert response["data"]["status"] == "connected" and response["data"]["tools"] == ["echo"]
        assert methods(trace).count("started") == starts + 1
        assert find_event(lambda event: event.get("type") == "command_output") is None
        wait_for(lambda: host.request(base + "/events")["status"] == "idle", "MCP check settles")
        retry = {"id": check_id, "action": "mcp_check", "data": {"server": SERVER}}
        assert host.request(base + "/actions", retry)["duplicate"]
        missing_id = action("mcp_check", {"server": "fixture-missing"})
        missing = wait_for(lambda: find_event(lambda event: event.get("id") == missing_id),
                           "missing MCP fixture result")
        assert missing["data"]["status"] == "not_found" and methods(trace).count("started") == starts + 1
        print("OMP /mcp test opened a temporary connection and returned its tool list", flush=True)

        help_id = action("prompt", {"message": "/mcp help"})
        help_reply = wait_for(lambda: find_event(lambda event: event.get("id") == help_id), "MCP help response")
        assert help_reply["success"] and help_reply["data"]["agentInvoked"] is False
        help_output = find_event(lambda event: event.get("type") == "command_output")
        assert "/mcp test <name>" in help_output["text"] and "id" not in help_output
        assert methods(trace).count("started") == starts + 1
        print("OMP /mcp help returned command output without invoking the model", flush=True)

        for message, expected in (
            ("/mcp list", SERVER),
            ("/mcp reauth fixture-missing", 'Server "fixture-missing" not found'),
        ):
            request_id = action("prompt", {"message": message})
            result = wait_for(lambda: find_event(lambda event: event.get("id") == request_id), message)
            assert result["success"] and result["data"]["agentInvoked"] is False
            wait_for(lambda: find_event(lambda event: event["type"] == "command_output"
                                       and expected in event.get("text", "")), f"output for {message}")
        print("RPC listed the MCP server and rejected reauthorization of an unknown server", flush=True)

        prompt_id = action("prompt", {"message": PROMPT})
        wait_for(lambda: find_event(lambda event: event.get("type") == "agent_end"
                                   and "Fixture echo verified." in json.dumps(event)),
                 "synthetic model verifies echo result", timeout=25)
        assert methods(trace).count("tools/call") == 1
        result = wait_for(lambda: find_event(lambda event: event["type"] == "prompt_result"
                                             and event.get("id") == prompt_id), "MCP prompt completes")
        assert result["status"] == "completed"
        wait_for(lambda: host.request(base + "/events")["status"] == "idle", "session settles")
        reply = find_event(lambda event: event.get("type") == "message_end"
                           and event.get("message", {}).get("role") == "toolResult")["message"]
        request = find_event(lambda event: event.get("type") == "message_end"
                             and any(block.get("id") == reply["toolCallId"]
                                     for block in event.get("message", {}).get("content", [])
                                     if isinstance(block, dict)))["message"]
        call, = [block for block in request["content"] if block.get("id") == reply["toolCallId"]]
        assert call["type"] == "toolCall" and isinstance(call["arguments"], dict)
        assert call["name"] == reply["toolName"] and reply["isError"] is False
        for kind in ("tool_execution_start", "tool_execution_end"):
            execution = find_event(lambda event: event.get("type") == kind
                                   and event.get("toolCallId") == call["id"])
            assert execution["toolName"] == call["name"]
        print("One real tools/call completed and the synthetic model verified the echo", flush=True)
        stats = engine_reply("get_session_stats", {})
        assert stats["sessionId"] == state()["sessionId"]
        assert stats["userMessages"] >= 1 and stats["toolCalls"] >= 1 and stats["toolResults"] >= 1
        assert stats["tokens"]["input"] >= 300 and stats["tokens"]["output"] >= 42, stats["tokens"]
        print("Session usage reads saved counts and model-reported token totals from OMP", flush=True)
        if host.request(base + "/events").get("session_diagnostics"):
            groups = {section["title"]: {row["label"]: row["value"] for row in section["rows"]}
                      for section in stats["diagnostics"]}
            assert project.name in groups["Checkout"]["Local root"]
            assert any("Synthetic desktop build" in value for value in groups["OMP runtime"].values())
            assert "Fast tier" in groups["Modes"]
            assert groups["Provider"]["Name"] == "fixture" and groups["Provider"]["Model"] == "fixture-model"
            assert "Append-only context" in groups["Prompt cache"]
            assert groups["MCP servers"][SERVER] == "Connected · 1 tools"
            assert "synthetic-only" not in json.dumps(stats["diagnostics"])
            print("Native session diagnostics report the checkout, build, provider, cache settings and live MCP tools", flush=True)
        else:
            assert "diagnostics" not in stats
        assert host.request(base + "/events")["mcp_lifecycle"] is live_lifecycle
        if live_lifecycle:
            before = state()
            count = methods(trace).count("started")
            reconnected = engine_reply("mcp_reconnect", {"server": SERVER})
            assert reconnected["server"] == SERVER and len(reconnected["tools"]) == 1, reconnected
            assert methods(trace).count("started") == count + 1
            missing = action("mcp_reconnect", {"server": "fixture-missing"})
            failed = wait_for(lambda: find_event(lambda event: event.get("id") == missing), "missing live MCP server")
            assert not failed["success"] and failed["error"] == "Unknown MCP server", failed
            assert methods(trace).count("started") == count + 1
            config({"enabled": False})
            removed = engine_reply("mcp_reload", {})
            assert SERVER not in removed["connected"] and not echo_tools(state()), removed
            config({"enabled": True})
            loaded = engine_reply("mcp_reload", {})
            assert SERVER in loaded["connected"] and echo_tools(state()), loaded
            after = state()
            assert after["sessionId"] == before["sessionId"] and after["sessionFile"] == before["sessionFile"]
            assert host.request(base + "/events")["attached"]
            print("Native MCP reconnect and reload changed the live tools without replacing the session", flush=True)
        else:
            rejects(409, lambda: host.request(base + "/actions", {
                "id": str(uuid.uuid4()), "action": "mcp_reload", "data": {},
            }))
        if oauth:
            windows_oauth(host, base, route, action, engine_reply, find_event, state)
        if plans:
            assert host.request(base + "/events")["plan_supported"]
            identity = state()["sessionId"]
            assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
            assert state()["planMode"] is True
            def pending_plan():
                return next((item for item in host.request(base + "/events")["pending"]
                             if item["method"] == "confirm" and item.get("planReview") is True), None)
            for decision in ("decline", "refine", "approve"):
                model.plan_fixture = f"Synthetic plan mode request {decision}"
                request = action("prompt", {"message": model.plan_fixture})
                review = wait_for(pending_plan, f"native plan review for {decision}")
                assert "Inspect the fixture." in review["message"], review
                tiers = review["planOptions"].get("tiers")
                assert [tier["role"] for tier in tiers or []] == ["default", "slow"], review["planOptions"]
                assert review["planOptions"]["tierIndex"] == 0, review["planOptions"]
                assert review["planOptions"]["restoredTierIndex"] == 0, review["planOptions"]
                assert review["planOptions"]["contextUsage"]["contextWindow"] == 32768, review["planOptions"]
                page = host.request(base + "/events")
                assert not any(item["event"].get("planReview") for item in page["events"])
                assert not (project / "fixture-plan-guard.txt").exists()
                assert state()["planMode"] is True
                if decision == "refine":
                    save_path = "Synthetic Review Plan.md"
                    data = {"action": "save", "path": save_path, "feedback": "Add a rollback step"}
                    for notice in ("Saved plan", "Could not save plan"):
                        previous_id = review["id"]
                        action("extension_ui_response", {"id": previous_id, "data": data})
                        review = wait_for(lambda: (current := pending_plan()) and current["id"] != previous_id and current,
                                          "plan review to reopen after saving")
                        assert review["planOptions"]["notice"].startswith(notice), review
                        assert review["planOptions"]["feedback"] == data["feedback"]
                        assert (project / save_path).read_text(encoding="utf-8") == review["message"]
                    action("extension_ui_response", {"id": review["id"], "data": {
                        "action": "refine", "feedback": data["feedback"],
                    }})
                else:
                    action("extension_ui_response", {"id": review["id"], "confirmed": decision == "approve"})
                wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                            and event.get("id") == request), "reviewed plan to finish")
                after = state()
                assert after["planMode"] == (decision != "approve") and after["sessionId"] == identity, after
                if decision == "refine":
                    wait_for(lambda: getattr(model, "plan_refined", False), "refinement feedback to reach the model")
                if decision == "decline":
                    wait_for(lambda: host.request(base + "/events")["status"] == "idle",
                             "declined plan session to settle")
                    assert host.request(base + "/detach", {})["detached"]
                    restored = state()
                    assert restored["planMode"] is True and restored["sessionId"] == identity, restored
                assert not (project / "fixture-plan-guard.txt").exists()
            model.plan_fixture = False
            print("Native plan review blocked agent checkout writes, restored after detach, saved without overwriting, delivered refinement, and resumed the same session on approval", flush=True)
            main_base = base
            assert host.request(route + "/config", {
                "scope": "project", "kind": "setting", "key": "compaction.keepRecentTokens", "value": 1, "confirmed": True,
            }) == {"ok": True}
            for mode in ("execute", "compact", "compact-cancel"):
                context_session = host.request("/v1/sessions", {
                    **ids, "name": f"Plan {mode} fixture", "model": "fixture/fixture-model",
                })
                base = f"/v1/sessions/{context_session['id']}"
                seed_id = action("prompt", {"message": LOOP_CONTEXT_SEED})
                wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                            and event.get("id") == seed_id and event.get("status") == "completed"),
                         "context seed to settle")
                before = state()
                assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
                model.plan_execution_inputs = []
                model.plan_fixture = f"Synthetic plan mode request {mode}"
                action("prompt", {"message": model.plan_fixture})
                review = wait_for(pending_plan, f"plan review for {mode}")
                assert review["planOptions"]["contextChoices"]
                assert not model.plan_execution_inputs
                if mode == "compact-cancel":
                    arrived, release = threading.Event(), threading.Event()
                    model.plan_compaction_gate = arrived, release
                    try:
                        action("extension_ui_response", {"id": review["id"], "data": {"action": "compact"}})
                        assert arrived.wait(15), "Approved plan did not start compaction"
                        engine_reply("abort", {})
                    finally:
                        release.set()
                        model.plan_compaction_gate = None
                    after = wait_for(lambda: (current := state())["isSettled"] and current, "cancelled plan execution to settle")
                    assert not model.plan_execution_inputs
                    assert after["planMode"] is True and after["sessionId"] == before["sessionId"], after
                    assert host.request(base + "/detach", {})["detached"]
                    model.plan_fixture = False
                    print("Stopping plan compaction preserved the planning session and skipped execution", flush=True)
                    continue
                action("extension_ui_response", {"id": review["id"], "data": {"action": mode}})
                execution = wait_for(lambda: find_event(lambda event: (
                    event.get("type") == "message_end" and "Synthetic approved plan executed." in json.dumps(event)
                ) or (
                    event.get("type") == "notice" and event.get("source") == "plan-mode"
                )), f"approved plan execution ({mode})")
                assert execution["type"] == "message_end", execution
                wait_for(lambda: host.request(base + "/events")["status"] == "idle", "the execution to settle")
                after = state()
                [executed] = model.plan_execution_inputs
                assert "Inspect the fixture." in executed and LOOP_CONTEXT_SEED not in executed
                assert after["planMode"] is False
                assert (after["sessionId"] != before["sessionId"]) == (mode == "execute"), after
                if mode == "execute":
                    assert find_event(lambda event: event.get("command") == "new_session" and event.get("success"))
                    assert LOOP_CONTEXT_SEED in Path(before["sessionFile"]).read_text(encoding="utf-8")
                    assert any(path.read_text(encoding="utf-8") == review["message"]
                               for path in root.rglob("fixture-plan.md") if after["sessionId"] in str(path))
                else:
                    assert "Synthetic plan context summary." in executed
                    assert find_event(lambda event: event.get("type") == "manual_compaction_end" and event.get("result"))
                assert host.request(base + "/detach", {})["detached"]
                model.plan_fixture = False
                print(f"Approved plan executed with {mode} context and a verified provider payload", flush=True)
            # Role-tier selection, inline edits, and pause/resume parity.
            tier_session = host.request("/v1/sessions", {
                **ids, "name": "Plan tiers fixture", "model": "fixture/fixture-model",
            })
            base = f"/v1/sessions/{tier_session['id']}"
            seed_id = action("prompt", {"message": LOOP_CONTEXT_SEED})
            wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                        and event.get("id") == seed_id and event.get("status") == "completed"),
                     "tier context seed to settle")
            assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
            model.plan_execution_inputs = []
            model.plan_fixture = "Synthetic plan mode request tiers"
            action("prompt", {"message": model.plan_fixture})
            review = wait_for(pending_plan, "plan review with role tiers")
            tier = next(item for item in review["planOptions"]["tiers"] if item["role"] == "slow")
            assert tier["model"] == "fixture-secondary" and tier["contextWindow"] == 32768, tier
            action("extension_ui_response", {"id": review["id"], "data": {"action": "execute", "role": "slow"}})
            wait_for(lambda: find_event(lambda event: (
                event.get("type") == "message_end" and "Synthetic approved plan executed." in json.dumps(event)
            )), "tier-selected plan execution")
            wait_for(lambda: host.request(base + "/events")["status"] == "idle", "tier execution to settle")
            after = state()
            assert "fixture-secondary" in json.dumps(after["model"]), after["model"]
            assert after["planMode"] is False
            assert host.request(base + "/detach", {})["detached"]
            print("Plan execution switched to the selected role tier after execution", flush=True)
            edit_session = host.request("/v1/sessions", {
                **ids, "name": "Plan edit fixture", "model": "fixture/fixture-model",
            })
            base = f"/v1/sessions/{edit_session['id']}"
            seed_id = action("prompt", {"message": LOOP_CONTEXT_SEED})
            wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                        and event.get("id") == seed_id and event.get("status") == "completed"),
                     "edit context seed to settle")
            assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
            model.plan_refined = False
            model.plan_fixture = "Synthetic plan mode request edit"
            action("prompt", {"message": model.plan_fixture})
            review = wait_for(pending_plan, "plan review for inline edit")
            edited = "# Edited synthetic plan\n\n- marker-inline-edit\n"
            action("extension_ui_response", {"id": review["id"], "data": {
                "action": "refine", "feedback": "Add a rollback step", "content": edited,
            }})
            wait_for(lambda: getattr(model, "plan_refined", False), "inline-edited refinement to reach the model")
            assert any("marker-inline-edit" in path.read_text(encoding="utf-8")
                       for path in root.rglob("fixture-plan.md")), "inline edit did not reach the plan file"
            wait_for(lambda: host.request(base + "/events")["status"] == "idle",
                     "edited plan session to settle")
            assert engine_reply("set_plan_mode", {"enabled": False}) == {"enabled": False}
            paused = state()
            assert paused["planMode"] is False and paused["planPaused"] is True, paused
            assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
            resumed = state()
            assert resumed["planMode"] is True and resumed["planPaused"] is False, resumed
            assert engine_reply("set_plan_mode", {"enabled": False}) == {"enabled": False}
            assert state()["planPaused"] is True
            assert engine_reply("set_plan_mode", {"enabled": False}) == {"enabled": False}
            final = state()
            assert final["planMode"] is False and final["planPaused"] is False, final
            assert host.request(base + "/detach", {})["detached"]
            model.plan_fixture = False
            print("Inline plan edits reached the plan file, and plan toggles paused, resumed, and discarded", flush=True)
            base = main_base
            assert host.request(route + "/config", {
                "scope": "project", "kind": "setting", "key": "compaction.keepRecentTokens", "value": None, "confirmed": True,
            }) == {"ok": True}
        if vibes:
            assert host.request(base + "/events")["vibe_supported"]
            vibe_prev_base = base
            vibe_session = host.request("/v1/sessions", {
                **ids, "name": "Vibe fixture", "model": "fixture/fixture-model",
            })
            base = f"/v1/sessions/{vibe_session['id']}"
            seed_id = action("prompt", {"message": LOOP_CONTEXT_SEED})
            wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                        and event.get("id") == seed_id and event.get("status") == "completed"),
                     "vibe context seed to settle")
            # The plan gate blocks vibe entry; clearing the plan fully restores it.
            assert engine_reply("set_plan_mode", {"enabled": True}) == {"enabled": True}
            gate_id = action("set_vibe_mode", {"enabled": True})
            gate_reply = wait_for(lambda: find_event(lambda event: event.get("id") == gate_id),
                                  "vibe plan gate reply")
            assert gate_reply["success"] is False and gate_reply["error"] == "Exit plan mode first.", gate_reply
            assert engine_reply("set_plan_mode", {"enabled": False}) == {"enabled": False}
            assert engine_reply("set_plan_mode", {"enabled": False}) == {"enabled": False}
            assert engine_reply("set_vibe_mode", {"enabled": True}) == {"enabled": True}
            vibe_state = state()
            assert vibe_state["vibeMode"] is True
            vibe_tools = {tool["name"] for tool in vibe_state["dumpTools"]}
            assert {"vibe_spawn", "vibe_send", "vibe_wait", "vibe_kill", "vibe_list"} <= vibe_tools, vibe_tools
            assert "write" not in vibe_tools, vibe_tools
            prompt_id = action("prompt", {"message": VIBE_FIXTURE})
            wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                        and event.get("id") == prompt_id and event.get("status") == "completed"),
                     "vibe turn to complete")
            assert engine_reply("set_vibe_mode", {"enabled": False}) == {"enabled": False}
            restored = state()
            assert restored["vibeMode"] is False
            restored_tools = {tool["name"] for tool in restored["dumpTools"]}
            assert "write" in restored_tools, restored_tools
            assert not any(name.startswith("vibe_") for name in restored_tools), restored_tools
            assert host.request(base + "/detach", {})["detached"]
            base = vibe_prev_base
            print("Vibe mode swapped in the worker-director toolset, gated on plan mode, and restored it", flush=True)
        if goals:
            goal_lifecycle(host, base, model, engine_reply, state)
            if host.request(base + "/events")["goal_editing"]:
                assert host.request(base + "/events").get("guided_goal"), "Companion must advertise guided goals"
                model.guided_goal = True
                try:
                    engine_reply("goal", {"op": "guide", "objective": GUIDED_IDEA})
                    for expected, answer in [(GUIDED_QUESTION, "fixture-check"), (GUIDED_DRAFT, GUIDED_CONFIRM)]:
                        wait_for(lambda: find_event(lambda event: event.get("type") == "message_end"
                                                    and expected in json.dumps(event)), expected)
                        goal = engine_reply("goal", {"op": "get"})["goal"]
                        assert goal is None or goal["status"] == "dropped"
                        action("prompt", {"message": answer})
                    created = wait_for(lambda: find_event(lambda event: event.get("type") == "goal_updated"
                                                          and (event.get("goal") or {}).get("objective")
                                                          == GUIDED_OBJECTIVE), "confirmed guided objective")
                    assert created["goal"]["tokenBudget"] == 100_000
                    engine_reply("goal", {"op": "drop"})
                    print("Guided goal interviewed in the same session and created a goal after confirmation", flush=True)
                finally:
                    model.guided_goal = False
            else:
                rejects(409, lambda: host.request(base + "/actions", {
                    "id": str(uuid.uuid4()), "action": "goal", "data": {"op": "guide"},
                }))
        if host.request(base + "/events").get("loop_supported"):
            model.loop_turns = {}
            model.loop_skill_inputs = []
            assert engine_reply("loop", {"op": "toggle", "args": f"2 {LOOP_COUNTED}"})["status"] == "running"
            wait_for(lambda: model.loop_turns.get(LOOP_COUNTED) == 3, "initial turn and two repeat turns")
            wait_for(lambda: state()["loop"]["status"] == "disabled", "repeat count exhausted")
            assert model.loop_turns[LOOP_COUNTED] == 3
            assert engine_reply("loop", {"op": "toggle", "args": "1 /skill:fixture-repeat"})["status"] == "running"
            wait_for(lambda: model.loop_turns.get(LOOP_SKILL) == 2, "inline skill and its expanded repeat")
            wait_for(lambda: state()["loop"]["status"] == "disabled", "skill repeat count exhausted")
            assert engine_reply("loop", {"op": "toggle", "args": "1"})["status"] == "waiting"
            action("prompt", {"message": "synthetic repeat skill alias"})
            wait_for(lambda: model.loop_turns.get(LOOP_SKILL) == 4, "manual skill captured by armed loop")
            wait_for(lambda: state()["loop"]["status"] == "disabled", "manual skill repeat count exhausted")
            assert "hook invocation 1" in model.loop_skill_inputs[2]
            assert "hook invocation 2" in model.loop_skill_inputs[3]
            assert engine_reply("loop", {"op": "toggle", "args": f"1 /force:read {LOOP_BUILTIN}"})["status"] == "running"
            wait_for(lambda: model.loop_turns.get(LOOP_BUILTIN) == 2, "builtin command forwards both prompt turns")
            wait_for(lambda: state()["loop"]["status"] == "disabled", "builtin repeat count exhausted")
            assert engine_reply("loop", {"op": "toggle", "args": "1 /session info"})["status"] == "paused"
            engine_reply("loop", {"op": "disable"})
            assert engine_reply("loop", {"op": "toggle", "args": "1 /fixture-presentation"})["status"] == "paused"
            engine_reply("loop", {"op": "disable"})
            action("prompt", {"message": "/fixture-presentation clear"})
            engine_reply("loop", {"op": "toggle", "args": f"--until 'exit 0' {LOOP_GATED}"})
            wait_for(lambda: state()["loop"]["status"] == "disabled", "successful condition ends the loop")
            assert model.loop_turns[LOOP_GATED] == 1
            assert find_event(lambda event: event.get("type") == "loop_update"
                              and "is now satisfied" in event.get("message", ""))
            engine_reply("loop", {"op": "toggle", "args": f"--while 'exit 1' {LOOP_GATED}"})
            wait_for(lambda: state()["loop"]["status"] == "disabled", "false while condition ends the loop")
            assert model.loop_turns[LOOP_GATED] == 2
            assert find_event(lambda event: event.get("type") == "loop_update"
                              and "no longer holds" in event.get("message", ""))
            engine_reply("loop", {"op": "toggle", "args": f"1s {LOOP_DURATION}"})
            wait_for(lambda: state()["loop"]["status"] == "disabled", "duration ends the loop")
            assert model.loop_turns[LOOP_DURATION] == 1
            args = f"--while 'touch loop-check-started; sleep 2; touch loop-check-finished' {LOOP_GATED}"
            engine_reply("loop", {"op": "toggle", "args": args})
            wait_for(lambda: (project / "loop-check-started").exists(), "loop condition started")
            assert engine_reply("loop", {"op": "pause"})["status"] == "paused"
            time.sleep(2.2)
            assert not (project / "loop-check-finished").exists()
            assert model.loop_turns[LOOP_GATED] == 3
            engine_reply("loop", {"op": "disable"})
            assert engine_reply("loop", {"op": "toggle"})["status"] == "waiting"
            assert engine_reply("loop", {"op": "pause"})["status"] == "paused"
            action("prompt", {"message": LOOP_REARMED})
            wait_for(lambda: model.loop_turns.get(LOOP_REARMED, 0) >= 2, "normal prompt resumes a paused loop")
            assert engine_reply("loop", {"op": "disable"})["status"] == "disabled"
            wait_for(lambda: host.request(base + "/events")["status"] == "idle", "disabled loop settles")
            assert not find_event(lambda event: event.get("type") == "prompt_result" and not event.get("id"))
            print("Native repeat loop dispatched skills, input hooks and slash commands, and applied count, duration, shell gates, pause and rearm", flush=True)
        else:
            rejects(409, lambda: host.request(base + "/actions", {
                "id": str(uuid.uuid4()), "action": "loop", "data": {"op": "toggle"},
            }))
        assert host.request(base + "/detach", {})["detached"]
        rejects(409, lambda: host.request(base + "/actions", {
            "id": str(uuid.uuid4()), "action": "get_session_stats", "data": {},
        }))
        assert not host.request(base + "/events")["attached"]
        terminal_lifecycle(host, session, trace, Path(source["path"]), route)

        # Reopen through the ordinary host action, then clear this saved conversation.
        state_before_clear = state()
        refreshed = engine_reply("prompt", {"message": "/fresh"})
        if live_lifecycle:
            assert refreshed == {"agentInvoked": False}, refreshed
        assert find_event(lambda event: event.get("type") == "command_output"
                          and "Fresh provider session started" in event.get("text", ""))
        assert state()["sessionId"] == state_before_clear["sessionId"]
        clear = action("clear_context")
        cleared = wait_for(lambda: find_event(lambda event: event.get("id") == clear),
                           "clear active context in the saved session")
        assert cleared["success"] and cleared["command"] == "clear_context", cleared
        state_after_clear = state()
        assert state_after_clear["sessionId"] == state_before_clear["sessionId"]
        assert state_after_clear["sessionFile"] == state_before_clear["sessionFile"]
        assert state_after_clear["model"] == state_before_clear["model"]
        messages = action("get_messages")
        empty = wait_for(lambda: find_event(lambda event: event.get("id") == messages),
                         "cleared session messages")
        assert empty["success"] and empty["data"]["messages"] == [], empty
        assert "Fixture echo verified." in Path(state_after_clear["sessionFile"]).read_text(encoding="utf-8")
        assert host.request(base + "/detach", {})["detached"]
        assert host.request(base + "/saved-history", {"limit": 32})["messages"] == []
        print("Native Clear preserves the OMP identity and earlier history while resetting active context", flush=True)
        state()
        rejects(400, lambda: host.request(base + "/actions", {
            "id": str(uuid.uuid4()), "action": "new_session", "data": {"drop": True},
        }))
        assert engine_reply("new_session", {}) == {"cancelled": False}
        fresh = state()
        assert fresh["sessionId"] != state_after_clear["sessionId"]
        assert fresh["sessionFile"] != state_after_clear["sessionFile"]
        assert "Fixture echo verified." in Path(state_after_clear["sessionFile"]).read_text(encoding="utf-8")
        wait_for(lambda: any(row["id"] == session["id"] and Path(row["omp_file"]) == Path(fresh["sessionFile"])
                             for row in host.request("/v1/sessions") if row.get("omp_file")),
                 "registered session follows the new OMP history")
        history_route = route.removesuffix("/management") + "/sessions"
        previous = host.request(f"{history_route}?q={state_after_clear['sessionId']}")["sessions"]
        assert any(candidate["id"] == state_after_clear["sessionId"]
                   and Path(candidate["path"]) == Path(state_after_clear["sessionFile"])
                   for candidate in previous)
        rejects(400, lambda: host.request(base + "/actions", {
            "id": str(uuid.uuid4()), "action": "prompt", "data": {"message": "/session:DeLeTe"},
        }))
        if live_lifecycle:
            wait_for(lambda: host.request(base + "/events").get("deletable_session_id") == fresh["sessionId"],
                     "known saved OMP deletion target")
            assert engine_reply("loop", {"op": "toggle", "args": "1 /session delete"})["status"] == "paused"
            engine_reply("loop", {"op": "disable"})
            assert Path(fresh["sessionFile"]).exists(), fresh["sessionFile"]
            for status, target, confirmed in [(400, fresh["sessionId"], False),
                                               (409, state_after_clear["sessionId"], True)]:
                rejects(status, lambda: host.request(base + "/actions", {
                    "id": str(uuid.uuid4()), "action": "delete_session",
                    "data": {"sessionId": target, "confirmed": confirmed},
                }))
            deleted = engine_reply("delete_session", {"sessionId": fresh["sessionId"], "confirmed": True})
            assert deleted == {"cancelled": False, "deleted": True}, deleted
            successor = state()
            assert successor["sessionId"] != fresh["sessionId"] and successor["sessionFile"] != fresh["sessionFile"]
            assert not Path(fresh["sessionFile"]).exists()
            assert "Fixture echo verified." in Path(state_after_clear["sessionFile"]).read_text(encoding="utf-8")
            print("Native Delete removed only the confirmed OMP history and bound the desktop chat to its successor", flush=True)
        else:
            rejects(409, lambda: host.request(base + "/actions", {
                "id": str(uuid.uuid4()), "action": "delete_session",
                "data": {"sessionId": fresh["sessionId"], "confirmed": True},
            }))
        assert host.request(base + "/detach", {})["detached"]
        assert host.request(base + "/saved-history", {"limit": 32})["messages"] == []
        print("Native New starts an empty OMP conversation while preserving the previous saved history", flush=True)

        if live_lifecycle:
            def set_project_setting(key, value):
                assert host.request(route + "/config", {
                    "scope": "project", "kind": "setting", "key": key, "value": value, "confirmed": True,
                }) == {"ok": True}

            main_base = base
            for mode, keep_tokens in (("reset", 1), ("compact", 1), ("compact", 20000)):
                set_project_setting("loop.mode", mode)
                set_project_setting("compaction.keepRecentTokens", keep_tokens)
                context_session = host.request("/v1/sessions", {
                    **ids, "name": f"Loop {mode} context fixture", "model": "fixture/fixture-model",
                })
                base = f"/v1/sessions/{context_session['id']}"
                model.loop_context_inputs = []
                seed_id = action("prompt", {"message": LOOP_CONTEXT_SEED})
                wait_for(lambda: find_event(lambda event: event.get("type") == "prompt_result"
                                            and event.get("id") == seed_id and event.get("status") == "completed"),
                         f"seed prompt finished before {mode} loop")
                before = state()
                assert engine_reply("loop", {"op": "toggle", "args": "1 " + LOOP_CONTEXT})["status"] == "running"
                wait_for(lambda: len(model.loop_context_inputs) == 2, f"model received both {mode} loop turns")
                wait_for(lambda: state()["loop"]["status"] == "disabled", f"{mode} loop count exhausted")
                after = state()
                assert LOOP_CONTEXT_SEED in model.loop_context_inputs[0]
                assert LOOP_CONTEXT_SEED in Path(before["sessionFile"]).read_text(encoding="utf-8")
                if mode == "reset":
                    assert LOOP_CONTEXT_SEED not in model.loop_context_inputs[1]
                    assert before["sessionId"] != after["sessionId"]
                    assert before["sessionFile"] != after["sessionFile"]
                    assert LOOP_CONTEXT_SEED not in Path(after["sessionFile"]).read_text(encoding="utf-8")
                    assert find_event(lambda event: event.get("command") == "new_session" and event.get("success"))
                    wait_for(lambda: any(
                        row["id"] == context_session["id"] and Path(row["omp_file"]) == Path(after["sessionFile"])
                        for row in host.request("/v1/sessions") if row.get("omp_file")
                    ), "host follows the new OMP history")
                else:
                    assert before["sessionId"] == after["sessionId"] and before["sessionFile"] == after["sessionFile"]
                    if keep_tokens == 1:
                        assert LOOP_CONTEXT_SEED not in model.loop_context_inputs[1]
                        assert LOOP_CONTEXT_SUMMARY in model.loop_context_inputs[1]
                        assert find_event(lambda event: event.get("type") == "manual_compaction_end"
                                          and event.get("result"))
                    else:
                        assert LOOP_CONTEXT_SEED in model.loop_context_inputs[1]
                        assert find_event(lambda event: event.get("type") == "manual_compaction_end"
                                          and event.get("skipped"))
                assert host.request(base + "/detach", {})["detached"]
                label = f"{mode} with nothing to compact" if keep_tokens == 20000 else mode
                print(f"Native loop {label} passed provider-context and saved-history checks", flush=True)
            base = main_base
            set_project_setting("loop.mode", None)
            set_project_setting("compaction.keepRecentTokens", None)

        config({"enabled": False})
        (_, disabled), = matching_sources()
        assert not disabled["enabled"]
        before = methods(trace)
        old_epoch = host.request("/v1/hello")["epoch"]
        host.close()
        host = Host(host_exe, env, root)
        hosts.callback(host.kill)
        assert host.request("/v1/hello")["epoch"] != old_epoch
        assert not echo_tools(state())
        assert methods(trace) == before
        print("After disabling and restarting host and OMP, tool absent and MCP process did not start", flush=True)

        assert host.request(base + "/detach", {})["detached"]
        assert methods(trace) == before
        config(None)
        config(None)
        assert not matching_sources()
        host.close()
        host = Host(host_exe, env, root)
        hosts.callback(host.kill)
        assert not matching_sources() and not echo_tools(state())
        assert methods(trace) == before
        assert before.count("started") >= 1
        if live_lifecycle:
            other = root / "Unrelated checkout"
            other.mkdir()
            other_workspace = host.request("/v1/workspaces", {
                "project": "Synthetic", "name": "Unrelated resource scope", "paths": [str(other)],
            })
            other_session = host.request("/v1/sessions", {
                "workspace_id": other_workspace["id"], "root_id": other_workspace["roots"][0]["id"],
                "name": "Unrelated resource scope", "model": "fixture/fixture-model",
            })
            other_base = f"/v1/sessions/{other_session['id']}"
            other_request = str(uuid.uuid4())
            host.request(other_base + "/actions", {"id": other_request, "action": "get_state", "data": {}})
            wait_for(lambda: any(row["event"].get("id") == other_request for row in
                                 host.request(other_base + "/events")["events"]), "unrelated session attached")

            def commands():
                return {row["name"] for row in engine_reply("get_commands", {})["commands"]}

            name = "fixture-live-reload"
            command = "skill:" + name
            assert command not in commands()
            identity = state()["sessionId"]
            arrived, release = threading.Event(), threading.Event()
            model.resource_gate = (arrived, release)
            try:
                action("prompt", {"message": RESOURCE_RELOAD_PROMPT})
                assert arrived.wait(15), "The isolated model did not start the held turn"
                assert host.request(route + "/resource", {
                    "scope": "project", "kind": "skill", "name": name,
                    "content": f"---\nname: {name}\ndescription: Live refresh fixture\n---\nSynthetic skill body",
                    "confirmed": True,
                }) == {"ok": True}
                assert command not in commands(), "Skill changed while the turn was running"
                assert not find_event(lambda event: event.get("command") == "reload_resources"), "Refreshed during a running turn"
            finally:
                release.set()
                model.resource_gate = None

            def has_skill(expected):
                return lambda event: event.get("type") == "available_commands_update" and (
                    command in {row["name"] for row in event["commands"]}) == expected

            wait_for(lambda: find_event(has_skill(True)), "added skill published after the held turn")
            assert command in commands() and state()["sessionId"] == identity
            assert not any(row["event"].get("command") == "reload_resources" for row in
                           host.request(other_base + "/events")["events"]), "Project skill edit refreshed an unrelated checkout"
            page = host.request(base + "/events")
            resource = host.request(route + f"?scope=project&kind=skill&name={name}")
            assert host.request(route + "/resource", {
                "scope": "project", "kind": "skill", "name": name, "content": None,
                "revision": resource["revision"], "confirmed": True,
            }) == {"ok": True}
            wait_for(lambda: any(has_skill(False)(row["event"]) for row in host.request(
                f"{base}/events?after={page['cursor']}")["events"]), "removed skill published on the settled session")
            assert command not in commands() and state()["sessionId"] == identity
            print("Skill edits refreshed the same attached conversation after settlement and when idle", flush=True)
        host.close()
        assert methods(trace) == before
        print(f"Repeated removal persisted across a second restart; tool stayed absent. MCP process starts: {before.count('started')} while enabled, 0 after disable or removal.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("omp", type=Path)
    parser.add_argument("--live-lifecycle", action="store_true")
    parser.add_argument("--oauth", action="store_true", help="complete a disposable browser callback on Windows")
    parser.add_argument("--goals", action="store_true", help="exercise real RPC goal continuation")
    parser.add_argument("--plans", action="store_true", help="exercise companion Plan Mode through a synthetic model")
    parser.add_argument("--vibes", action="store_true", help="exercise companion Vibe Mode through a synthetic model")
    parser.add_argument("--fixture-parent", type=Path, default=Path("C:/Users/Public"))
    args = parser.parse_args()
    if args.oauth and not args.live_lifecycle:
        parser.error('--oauth requires --live-lifecycle')
    with tempfile.TemporaryDirectory(prefix="omp-mcp-e2e-", dir=args.fixture_parent, ignore_cleanup_errors=True) as scratch, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), EchoModel) as model:
        worker = threading.Thread(target=model.serve_forever, daemon=True)
        worker.start()
        try:
            run(args.host.resolve(strict=True), args.omp.resolve(strict=True), Path(scratch), model, args.live_lifecycle, args.oauth, args.goals, args.plans, args.vibes)
        finally:
            model.shutdown()
            worker.join()


if __name__ == "__main__":
    main()
