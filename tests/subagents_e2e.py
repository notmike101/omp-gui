"""Observe a real OMP subagent spawned by Task through the Windows host."""
import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import uuid

from host_e2e import Host, wait_for

PARENT = "Spawn the disposable WorkerOne now."
ASSIGNMENT = "Synthetic child assignment. Reply with the fixed fixture result."
CHILD = "Disposable child completed."


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.path == "/v1/chat/completions"
        messages = body["messages"]
        user = json.dumps([m["content"] for m in messages if m["role"] == "user"])
        finish = "stop"
        if body["model"] == "fixture-child" and ASSIGNMENT in user:
            self.server.started.set()
            assert self.server.release.wait(15), "Fixture child release timed out"
            if self.server.cancelled.is_set():
                return
            delta = {"role": "assistant", "content": CHILD}
        elif body["model"] == "fixture-parent" and PARENT in user and not any(
            m["role"] == "tool" for m in messages
        ):
            names = [tool["function"]["name"] for tool in body.get("tools", [])]
            name = next((name for name in names if name.lower() == "task"), None)
            if name is None:
                self.send_error(422, "Task missing from the model tool list")
                return
            delta = {"role": "assistant", "tool_calls": [{
                "index": 0, "id": "fixture_task_call", "type": "function",
                "function": {"name": name, "arguments": json.dumps({
                    "context": "Disposable loopback evidence run.",
                    "tasks": [{"name": "WorkerOne", "agent": "fixture-worker",
                               "task": ASSIGNMENT, "solutionSpace": "exact reply"}],
                })},
            }]}
            finish = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "Fixture parent acknowledgement."}
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for choice in ({"index": 0, "delta": delta, "finish_reason": None},
                       {"index": 0, "delta": {}, "finish_reason": finish}):
            event = {"id": "fixture", "object": "chat.completion.chunk", "created": 1,
                     "model": body["model"], "choices": [choice]}
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def run(host_exe, omp, root, model):
    home = root / "home"
    agent = home / "agent"
    agents = agent / "agents"
    agents.mkdir(parents=True)
    project = root / "workspace"
    project.mkdir()
    (agents / "fixture-worker.md").write_text(
        "---\nname: fixture-worker\ndescription: Disposable worker\n"
        "model: fixture/fixture-child\ntools: []\nblocking: true\n"
        "---\nReply to the synthetic task without tools.\n", encoding="utf-8")
    (agent / "config.yml").write_text(
        "autoResume: false\ntools:\n  commands: false\ntask:\n  batch: true\n"
        "retry:\n  enabled: false\n  modelFallback: false\n", encoding="utf-8")
    (agent / "models.yml").write_text(json.dumps({"providers": {"fixture": {
        "baseUrl": f"http://127.0.0.1:{model.server_port}/v1",
        "api": "openai-completions", "apiKey": "synthetic-only",
        "models": [{"id": name, "name": name, "contextWindow": 32768, "maxTokens": 512}
                   for name in ("fixture-parent", "fixture-child")],
    }}}), encoding="utf-8")
    baseline = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
    env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
    env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
    env.update(TEMP=str(root), TMP=str(root), OMP_GUI_OMP=str(omp),
               PI_CODING_AGENT_DIR=str(agent), OMP_GUI_DATA_DIR=str(root / "gui"),
               PI_NO_TITLE="1", PI_NO_SPOTLIGHT="1")
    version = subprocess.check_output([omp, "--version"], cwd=project, env=env,
                                      text=True, timeout=10).strip()
    assert version == "omp/19.3.0", version
    host = Host(host_exe, env, root)
    try:
        ws = host.request("/v1/workspaces", {
            "project": "Synthetic", "name": "Task acceptance", "paths": [str(project)],
        })
        session = host.request("/v1/sessions", {
            "workspace_id": ws["id"], "root_id": ws["roots"][0]["id"],
            "name": "Task evidence", "model": "fixture/fixture-parent",
        })
        base = f"/v1/sessions/{session['id']}"

        def events():
            return [item["event"] for item in host.request(base + "/events")["events"]]

        def action(kind, data=None):
            command_id = str(uuid.uuid4())
            assert host.request(base + "/actions", {
                "id": command_id, "action": kind, "data": data or {},
            })["accepted"]
            result = wait_for(lambda: next((event for event in events()
                                            if event.get("id") == command_id), None),
                              kind, timeout=8)
            assert result["success"], f"{kind} failed: {result.get('error')}"
            return result.get("data", {})

        state = action("get_state")
        task, = [tool for tool in state["dumpTools"] if tool["name"].lower() == "task"]
        print(f"{version}: available task tool name={task['name']}", flush=True)
        action("set_subagent_subscription", {"level": "events"})
        assert action("get_subagents")["subagents"] == []
        assert host.request(base + "/actions", {
            "id": str(uuid.uuid4()), "action": "prompt", "data": {"message": PARENT},
        })["accepted"]
        if not model.started.wait(12):
            tool_ends = [event for event in events() if event["type"] == "tool_execution_end"]
            raise AssertionError(f"Loopback child model did not receive its assignment; task results: {tool_ends}")
        running, = action("get_subagents")["subagents"]
        assert running["id"] == "WorkerOne" and running["status"] == "running", running
        print("get_subagents reported WorkerOne running while the loopback child reply was held", flush=True)
        model.release.set()
        lifecycle = wait_for(lambda: next((event for event in events()
            if event["type"] == "subagent_lifecycle"
            and event["payload"]["status"] in {"completed", "failed", "aborted"}), None),
            "terminal child lifecycle", timeout=12)
        assert lifecycle["payload"]["status"] == "completed", lifecycle["payload"]
        starts = [event for event in events()
                  if event["type"] == "subagent_lifecycle" and event["payload"]["status"] == "started"]
        assert starts and any(event["type"] == "subagent_event" for event in events())
        settled = action("get_subagents")["subagents"]
        assert all(item["id"] != running["id"] or item["status"] == "completed" for item in settled)
        messages = action("get_subagent_messages", {"subagentId": running["id"], "fromByte": 0})
        assert any(message["role"] == "assistant" and CHILD in json.dumps(message["content"])
                   for message in messages["messages"])
        offset = messages["nextByte"]
        assert offset > 0
        tail = action("get_subagent_messages", {"subagentId": running["id"], "fromByte": offset})
        assert tail["nextByte"] == offset and not tail["messages"]
        print(f"WorkerOne started then completed; registry settled entries={len(settled)}; forwarded child events and {len(messages['messages'])}"
              " transcript messages observed; incremental read at EOF was empty", flush=True)
        model.started.clear()
        model.release.clear()
        second = host.request("/v1/sessions", {
            "workspace_id": ws["id"], "root_id": ws["roots"][0]["id"],
            "name": "Task cancellation", "model": "fixture/fixture-parent",
        })
        base = f"/v1/sessions/{second['id']}"
        action("set_subagent_subscription", {"level": "events"})
        assert host.request(base + "/actions", {
            "id": str(uuid.uuid4()), "action": "prompt", "data": {"message": PARENT},
        })["accepted"]
        assert model.started.wait(10), "Cancellation fixture child did not start"
        running, = action("get_subagents")["subagents"]
        assert running["status"] == "running"
        identifier = {"subagentId": running["id"]}
        assert action("cancel_subagent", identifier)["cancelled"]
        wait_for(lambda: next((event for event in events()
                 if event["type"] == "subagent_lifecycle"
                 and event["payload"]["status"] == "aborted"), None),
                 "cancelled child lifecycle", timeout=8)
        assert not action("cancel_subagent", identifier)["cancelled"]
        model.cancelled.set()
        model.release.set()
        print("A second real worker cancelled successfully, emitted aborted, and rejected repeated cancellation", flush=True)
        host.close()
    finally:
        model.release.set()
        host.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("omp", type=Path)
    parser.add_argument("--fixture-parent", type=Path, default=Path("C:/Users/Public"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=args.fixture_parent, prefix="omp-task-e2e-") as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as model:
        model.started, model.release, model.cancelled = (threading.Event() for _ in range(3))
        thread = threading.Thread(target=model.serve_forever, daemon=True)
        thread.start()
        try:
            run(args.host.resolve(strict=True), args.omp.resolve(strict=True), Path(tmp), model)
        finally:
            model.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
