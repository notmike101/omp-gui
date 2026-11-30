"""Verify automatic paging of an oversized saved OMP session in the native app."""

import argparse
from datetime import datetime, timezone
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import uuid

from host_e2e import Host, SyntheticModel, wait_for


TURNS = 4096


def write_history(path):
    date = datetime.now(timezone.utc)
    timestamp = date.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    milliseconds = int(date.timestamp() * 1000)
    usage = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
             "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}}
    with path.open("w", encoding="utf-8", newline="\n") as output:
        def write(record):
            output.write(json.dumps(record, separators=(",", ":")) + "\n")

        write({"type": "session", "version": 3, "id": str(uuid.uuid4()),
               "timestamp": timestamp, "cwd": str(path.parent)})
        write({"type": "model_change", "id": "00000000", "parentId": None, "timestamp": timestamp,
               "runtime": {"version": "19.3.0"}, "model": "fixture/fixture-model"})
        parent = "00000000"
        for turn in range(TURNS):
            for index, role in enumerate(("user", "assistant"), start=1):
                ordinal = turn * 2 + index
                identifier = f"{ordinal:08x}"
                text = f"Synthetic row {ordinal:04d}"
                message = {"role": role, "content": [{"type": "text", "text": text}],
                           "timestamp": milliseconds + ordinal}
                if role == "assistant":
                    paragraphs = "\n\n".join(f"Synthetic paragraph {i + 1} with wrapping text. " * 3
                                              for i in range(1 + turn % 9))
                    message["content"][0]["text"] += f"\n\n{paragraphs}\n\n```text\nfixture output\n```"
                    message.update(api="openai-completions", provider="fixture", model="fixture-model",
                                   usage=usage, stopReason="stop")
                write({"type": "message", "id": identifier, "parentId": parent, "timestamp": timestamp,
                       "runtime": {"version": "19.3.0"}, "message": message})
                parent = identifier


def observe(launcher, host, url):
    started = time.monotonic()
    cursor = received = pages = restarts = 0
    attach_page = False
    while launcher.poll() is None and time.monotonic() - started < 45:
        reply = host.request(f"{url}?after={cursor}")
        assert not reply["gap"], "Fixture observer fell behind host retention"
        cursor = reply["cursor"]
        for row in reply["events"]:
            event = row["event"]
            assert event["type"] != "host_protocol_error", event
            assert event.get("command") != "get_messages", "Large history requested an unbounded frame"
            if event.get("command") != "get_messages_page":
                continue
            if not event["success"]:
                assert event.get("code") == "stale_cursor" and restarts == 0, event
                restarts += 1
                received = pages = 0
                continue
            data = event["data"]
            assert data["totalMessages"] == TURNS * 2 and len(data["messages"]) <= 128
            if event.get("id") == "host:history":
                attach_page = bool(data.get("nextCursor"))
                continue
            received += len(data["messages"])
            pages += 1
            if not data.get("nextCursor"):
                assert attach_page and received == TURNS * 2
                print(f"PASS automatic attach loaded {received} messages in {pages} pages, "
                      f"{restarts} stale cursors, observed in {time.monotonic() - started:.2f} s", flush=True)
                return cursor
        time.sleep(0.075)
    raise AssertionError("The native app did not load the complete paged transcript automatically")


def observe_branch_change(host, route, cursor):
    request_id = str(uuid.uuid4())
    assert host.request(route + "/actions", {
        "id": request_id, "action": "navigate_tree", "data": {"entryId": "00000002"},
    })["accepted"]
    moved = False

    def snapshot():
        nonlocal cursor, moved
        page = host.request(f"{route}/events?after={cursor}")
        assert not page["gap"], "Branch observer fell behind host retention"
        cursor = page["cursor"]
        for row in page["events"]:
            frame = row["event"]
            if frame.get("id") == request_id and frame["type"] == "response":
                assert frame["success"] and frame["data"]["cancelled"] is False, frame
                moved = True
            if moved and frame.get("command") == "get_messages_page" and frame["success"]:
                return frame["data"]

    result = wait_for(snapshot, "native app's automatic snapshot after another client moved the branch")
    assert result["totalMessages"] == 2 and len(result["messages"]) == 2
    print("PASS native desktop requested the canonical two-message branch after a peer moved it", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bin_dir", type=Path, help="Directory containing omp-gui.exe and omp-host.exe")
    parser.add_argument("omp", type=Path, help="The pinned OMP executable")
    args = parser.parse_args()
    desktop = (args.bin_dir / "omp-gui.exe").resolve(strict=True)
    host_exe = (args.bin_dir / "omp-host.exe").resolve(strict=True)
    omp = args.omp.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-gui-long-history-", ignore_cleanup_errors=True) as scratch, \
         http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel) as model:
        threading.Thread(target=model.serve_forever, daemon=True).start()
        base = Path(scratch)
        project = base / "Synthetic Transcript"
        project.mkdir()
        home = base / "home"
        agent = home / "agent"
        agent.mkdir(parents=True)
        (agent / "models.yml").write_text(json.dumps({"providers": {"fixture": {
            "baseUrl": f"http://127.0.0.1:{model.server_port}/v1", "api": "openai-completions",
            "apiKey": "synthetic-only", "models": [{"id": "fixture-model", "name": "Fixture Model",
                                                   "contextWindow": 32768, "maxTokens": 128}],
        }}}), encoding="utf-8")
        baseline = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
        env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
        env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        env.update(TEMP=str(base), TMP=str(base), OMP_GUI_OMP=str(omp), PI_CODING_AGENT_DIR=str(agent),
                   OMP_GUI_DATA_DIR=str(base / "data"), PI_NO_TITLE="1")
        version = subprocess.check_output([omp, "--version"], cwd=project, env=env, text=True, timeout=15).strip()
        assert version == "omp/19.3.0", version
        history = project / "perf-fixture.jsonl"
        write_history(history)
        print(f"{version}, {history.stat().st_size} bytes of synthetic history", flush=True)
        host = Host(host_exe, env, base)
        try:
            workspace = host.request("/v1/workspaces", {"project": "Synthetic", "name": "Transcript benchmark",
                                                       "paths": [str(project)]})
            session = host.request("/v1/sessions", {"workspace_id": workspace["id"],
                "root_id": workspace["roots"][0]["id"], "name": "Oversized history", "resume": str(history),
                "model": "fixture/fixture-model"})
            route = f"/v1/sessions/{session['id']}"
            assert host.request(route + "/actions", {
                "id": str(uuid.uuid4()), "action": "get_state", "data": {},
            })["accepted"]
            process = subprocess.Popen([desktop], env=env, cwd=base)
            try:
                cursor = observe(process, host, route + "/events")
                observe_branch_change(host, route, cursor)
            finally:
                if process.poll() is None:
                    process.terminate()
                process.wait(timeout=10)
        finally:
            try:
                host.close()
            finally:
                host.kill()
                model.shutdown()


if __name__ == "__main__":
    main()
