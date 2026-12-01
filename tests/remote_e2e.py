"""Loopback API acceptance for remote access, using OMP 19.3.0 on Windows."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import http.client
import http.server
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import uuid
from urllib.parse import urlencode

from host_e2e import Host, SyntheticModel, wait_for


ORIGIN = "https://omp.example.test"
PAIR = "/v1/remote/pairing"
SCOPES = ["view", "create_sessions", "session_actions", "admin", "terminal"]
PROMPT = {"message": "Show the fixture form using the ask tool, then answer."}


def request(port, route, *, method="GET", headers=None, body=None):
    return exchange(http.client.HTTPConnection("127.0.0.1", port, timeout=10),
                    route, method=method, headers=headers, body=body)


def exchange(connection, route, *, method="GET", headers=None, body=None):
    with closing(connection):
        connection.request(method, route, body=json.dumps(body) if body is not None else None,
                           headers=headers or {})
        response = connection.getresponse()
        payload = response.read()
        if response.getheader("Content-Type", "").startswith("application/json"):
            payload = json.loads(payload)
        return response.status, response.headers, payload


def cookie(headers, name):
    value = next(value for value in headers.get_all("Set-Cookie") if value.startswith(name + "="))
    attributes = set(value.split("; ")[1:])
    assert {"Path=/", "Secure", "HttpOnly", "SameSite=Strict"} <= attributes
    assert not any(attribute.lower().startswith("domain=") for attribute in attributes)
    return value.split(";", 1)[0]


def action(kind, data):
    return {"id": str(uuid.uuid4()), "action": kind, "data": data}


def close_desktop(process, env, root):
    # Send the native window-close request and require the normal desktop exit.
    command = (
        f"$p = Get-Process -Id {process.pid}; "
        "if (!$p -or !$p.CloseMainWindow()) { exit 1 }"
    )
    powershell = str(Path(env["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe")
    wait_for(lambda: subprocess.run(
        [powershell, "-NoProfile", "-NonInteractive", "-Command", command],
        env=env, cwd=root, capture_output=True, timeout=5, creationflags=subprocess.CREATE_NO_WINDOW,
    ).returncode == 0, "desktop window close")
    assert process.wait(timeout=15) == 0


def provider_lifecycle(phone, env, workspace, model_port):
    scope = {"workspace_id": workspace["id"], "root_id": workspace["roots"][0]["id"]}
    catalog = "/v1/providers?" + urlencode(scope)
    route = "/v1/providers/custom"
    status, _, baseline = phone(catalog)
    assert status == 200
    selector = "omp-gui-custom/fixture-model"
    assert all(row["selector"] != selector for row in baseline["models"])
    spec = {**scope, "confirmed": True, "base_url": f"http://127.0.0.1:{model_port}/v1",
            "model_id": "fixture-model", "context_window": 32768, "max_tokens": 1024}
    keys = ["synthetic-lan-credential-initial", "synthetic-lan-credential-rotated"]
    config = Path(env["PI_CODING_AGENT_DIR"]) / "models.yml"
    for key in keys:
        status, _, result = phone(route, "POST", {**spec, "api_key": key})
        assert status == 200, status
        assert any(row["selector"] == selector for row in result["models"])
        assert all(secret not in json.dumps(result) for secret in keys)
        assert key in config.read_text(encoding="utf-8")
    assert keys[0] not in config.read_text(encoding="utf-8")
    status, _, check = phone("/v1/providers/check", "POST", {**scope, "confirmed": True, "model": selector})
    assert status == 200 and check == {"ok": True, "model": selector}, (status, check)
    assert phone(route, "DELETE", {**scope, "confirmed": False})[0] == 400
    status, _, removed = phone(route, "DELETE", {**scope, "confirmed": True})
    assert status == 200 and removed == baseline
    assert phone(catalog)[2] == baseline
    assert all(secret not in config.read_text(encoding="utf-8") for secret in keys)
    print("PASS: paired Admin created, rotated, checked and removed a real OMP provider without returning credentials", flush=True)


def exercise(host, desktop, env, root, port, model_port, *, origin=ORIGIN, tls_connection=None):
    local_port = int(host.endpoint["url"].rsplit(":", 1)[1])
    local_headers = {"Authorization": "Bearer " + host.endpoint["token"]}

    def local(route, method="GET", body=None):
        return request(local_port, route, method=method, body=body,
                       headers={**local_headers, "Content-Type": "application/json"})

    # Model the headers sent by Serve directly to its IPv4 loopback backend.
    # shortcut: no proxy or TLS here, run the Android checklist for browser coverage.
    forwarded = {
        "Origin": origin, "Content-Type": "application/json",
    }
    if tls_connection is None:
        forwarded.update({"Host": origin.removeprefix("https://"), "X-Forwarded-Proto": "https"})

    def remote_connection():
        if tls_connection is not None:
            return tls_connection()
        return http.client.HTTPConnection("127.0.0.1", port, timeout=10)

    def remote(route, method="GET", body=None, lease=""):
        return exchange(remote_connection(), route, method=method, body=body, headers={**forwarded, "Cookie": lease})

    if tls_connection is None:
        assert request(port, "/v1/hello")[0] == 403
        assert request(port, "/", headers={**forwarded, "Connection": "Upgrade", "Upgrade": "websocket"})[0] == 403
    assert remote("/v1/hello")[0] == 401
    status, headers, markdown = remote("/vendor/markdown-it.js")
    expected = Path(__file__).resolve().parents[1] / "mobile" / "vendor" / "markdown-it.js"
    assert status == 200 and headers.get("Cache-Control") == "no-store"
    assert markdown.endswith(expected.read_bytes()) and b"BSD-2-Clause" in markdown
    status, _, invite = local("/v1/remote/invites", "POST")
    assert status == 201 and invite["url"].startswith(origin + "/#pair=")
    payload = {"name": "Synthetic phone", "challenge": invite["url"].split("#pair=", 1)[1]}
    status, headers, pairing = remote(PAIR, "POST", payload)
    assert status == 201 and pairing["status"] == "pending"
    assert remote(PAIR, "POST", payload)[0] == 410
    pending = cookie(headers, "__Host-omp-pair")
    assert remote(PAIR + "/claim", "POST", lease=pending)[0] == 409
    approve = f'/v1/remote/pairings/{pairing["id"]}/approve'
    assert remote(approve, "POST", {"code": pairing["code"], "scopes": SCOPES}, pending)[0] == 404
    assert local(approve, "POST", {"code": pairing["code"], "scopes": SCOPES})[0] == 200
    status, headers, device = remote(PAIR + "/claim", "POST", lease=pending)
    assert status == 200 and device["scopes"] == SCOPES
    assert remote(PAIR + "/claim", "POST", lease=pending)[0] == 404
    lease = cookie(headers, "__Host-omp-remote")

    def phone(route, method="GET", body=None):
        return remote(route, method, body, lease)

    def read_phone(route):
        status, _, payload = phone(route)
        assert status == 200, (route, status)
        return payload

    hello = read_phone("/v1/hello")
    assert hello["engine"]["version"] == "19.3.0" and not hello["engine"]["error"]
    assert phone("/v1/workspaces", "POST", {})[0] == 403
    assert phone("/v1/shutdown", "POST", {})[2]["stopping"] is False
    assert phone("/v1/engine/path", "POST", {"path": hello["engine"]["path"], "confirmed": False})[0] == 400
    selection = {"path": hello["engine"]["path"], "confirmed": True, "request_id": str(uuid.uuid4())}
    assert phone("/v1/engine/path", "POST", selection)[0] == 200
    change = read_phone("/v1/engine/change")["change"]
    assert change["id"] == selection["request_id"] and change["state"] == "completed"
    workspace = host.request("/v1/workspaces", {
        "project": "Synthetic", "name": "Remote acceptance", "paths": [str(root)],
    })
    provider_lifecycle(phone, env, workspace, model_port)
    terminal_options = {"workspace_id": workspace["id"], "root_id": workspace["roots"][0]["id"],
                        "rows": 24, "cols": 100}

    def start_terminal(route="/v1/terminals", **fields):
        payload = {**terminal_options, "id": str(uuid.uuid4()), **fields}
        status, _, record = phone(route, "POST", payload)
        assert status == 200, status
        return "/v1/terminals/" + record["id"]

    stopped_terminal = start_terminal(shell="powershell")
    another_terminal = start_terminal(shell="powershell")
    login_terminal = start_terminal("/v1/terminals/provider-login")
    initial = wait_for(lambda: read_phone(stopped_terminal)["bytes"], "initial live PowerShell output")
    assert phone(stopped_terminal, "DELETE")[0] == 422
    assert phone(stopped_terminal + "/terminate", "POST", {})[0] == 400
    assert not read_phone(stopped_terminal)["closed"]
    for client in (phone, local):
        status, _, result = client(stopped_terminal + "/terminate", "POST", {"confirmed": True})
        assert status == 200 and result["accepted"], status
    terminal_exit = wait_for(lambda: (state := read_phone(stopped_terminal))["exit_code"] is not None
                             and state["closed"] and state, "terminated terminal exit and output drain")
    assert terminal_exit["exit_code"] != 0 and terminal_exit["bytes"][:len(initial)] == initial
    assert not read_phone(another_terminal)["closed"]
    assert phone(stopped_terminal, "DELETE")[0] == 200
    assert phone(stopped_terminal)[0] == 404
    print("PASS: confirmed terminal stop preserved drained output and left a second PowerShell running", flush=True)
    status, _, session = phone("/v1/sessions", "POST", {
        "workspace_id": workspace["id"], "root_id": workspace["roots"][0]["id"],
        "name": "Remote fixture session",
    })
    assert status == 200, status
    base = "/v1/sessions/" + session["id"]
    events, actions = base + "/events", base + "/actions"
    page = read_phone(events)
    first = action("prompt", PROMPT)

    # Confirm acceptance locally, then drop the client's connection without reading its reply.
    with closing(remote_connection()) as disconnected:
        disconnected.request("POST", actions, json.dumps(first), {**forwarded, "Cookie": lease})
        dialog = wait_for(lambda: next(iter(host.request(events)["pending"]), None), "real OMP form")
    assert dialog["method"] == "form"
    preview = phone("/v1/shutdown", "POST", {"confirmed": True, "sessions": [], "terminals": []})[2]
    assert not preview["stopping"] and session["id"] in {row["id"] for row in preview["affected"]}
    if desktop is not None:
        close_desktop(desktop, env, root)
    assert read_phone("/v1/hello")["epoch"] == hello["epoch"]
    resumed = read_phone(f'{events}?epoch={page["epoch"]}&after={page["cursor"]}')
    assert resumed["attached"] and not resumed["gap"]
    assert resumed["cursor"] > page["cursor"] and resumed["events"]
    assert [entry["id"] for entry in resumed["pending"]] == [dialog["id"]]
    status, _, duplicate = phone(actions, "POST", first)
    assert status == 200 and duplicate["duplicate"]

    def answer(value):
        return action("extension_ui_response", {"id": dialog["id"], "data": {"answer": value}})

    ready = threading.Barrier(2, timeout=10)

    def submit(client, value):
        body = answer(value)
        ready.wait()
        return client(actions, "POST", body)[0]

    with ThreadPoolExecutor(max_workers=2) as pool:
        desktop_answer = pool.submit(submit, local, "desktop")
        phone_answer = pool.submit(submit, phone, "phone")
        assert sorted([desktop_answer.result(), phone_answer.result()]) == [200, 409]

    def settled():
        return any(item["event"]["type"] == "session_settled"
                   for item in read_phone(events)["events"])

    wait_for(settled, "real OMP settlement over remote API")
    assert "Synthetic answer received." in json.dumps(read_phone(events))
    second = action("prompt", PROMPT)
    assert phone(actions, "POST", second)[2]["accepted"]
    dialog = wait_for(lambda: next(iter(read_phone(events)["pending"]), None), "second OMP form")
    device_path = "/v1/remote/devices/" + device["id"]
    for scope, route in [("admin", "/v1/engine"), ("terminal", "/v1/terminals")]:
        assert phone(route)[0] == 200
        status, _, permissions = local(f"{device_path}/scopes/{scope}", "DELETE")
        assert status == 200, (scope, status)
        assert scope not in permissions["scopes"], scope
        denied_checks = [
            ("GET", route, None),
            ("POST", "/v1/shutdown", {}),
            ("POST", "/v1/engine/path", {"path": hello["engine"]["path"], "confirmed": True}),
        ]
        for method, endpoint, body in denied_checks:
            status, _, _ = phone(endpoint, method, body)
            assert status == 403, (scope, method, endpoint, status)
        if scope == "admin":
            assert phone("/v1/engine/change")[0] == 403
            assert phone("/v1/providers/custom", "POST", {})[0] == 403
            assert login_terminal.rsplit("/", 1)[1] not in {row["id"] for row in read_phone("/v1/terminals")}
            for method, suffix, body in [("GET", "", None), ("DELETE", "", None),
                                          ("POST", "/input", {"text": "0\r"}),
                                          ("POST", "/resize", {"rows": 24, "cols": 100}),
                                          ("POST", "/terminate", {"confirmed": True})]:
                assert phone(login_terminal + suffix, method, body)[0] == 403, (method, suffix)
            assert not read_phone(another_terminal)["closed"]
            assert local(login_terminal)[0] == 200
        else:
            assert phone(another_terminal + "/terminate", "POST", {"confirmed": True})[0] == 403
        assert [pending["id"] for pending in read_phone(events)["pending"]] == [dialog["id"]]
    print("PASS: Admin revocation hid the live provider sign-in terminal and denied all operations; Terminal revocation denied stop", flush=True)
    assert local(device_path, "DELETE")[0] == 200
    assert phone("/v1/remote/me")[0] == 401
    assert phone(events)[0] == 401
    assert phone(actions, "POST", answer("revoked"))[0] == 401
    assert host.request(events)["pending"][0]["id"] == dialog["id"]
    assert local(actions, "POST", answer("local after revoke"))[0] == 200

    def completed_after_revoke():
        return any(event["type"] == "prompt_result" and event.get("id") == second["id"]
                   and event["status"] == "completed"
                   for event in (item["event"] for item in host.request(events)["events"]))

    wait_for(completed_after_revoke, "accepted OMP work completed after revocation")

    history_page = actions.removesuffix("/actions") + "/history-page"
    page_request = {"id": str(uuid.uuid4()), "limit": 1}
    assert remote(history_page, "POST", page_request)[0] == 401
    status, _, invite = local("/v1/remote/invites", "POST")
    assert status == 201
    status, headers, viewer = remote(PAIR, "POST", {"name": "Synthetic viewer",
        "challenge": invite["url"].split("#pair=", 1)[1]})
    assert status == 201
    pending = cookie(headers, "__Host-omp-pair")
    assert local(f'/v1/remote/pairings/{viewer["id"]}/approve', "POST",
                 {"code": viewer["code"], "scopes": ["view"]})[0] == 200
    status, headers, viewer = remote(PAIR + "/claim", "POST", lease=pending)
    assert status == 200 and viewer["scopes"] == ["view"]
    view_lease = cookie(headers, "__Host-omp-remote")
    assert remote(actions, "POST", first, view_lease)[0] == 403
    assert remote(history_page, "POST", {**page_request, "action": "prompt"}, view_lease)[0] == 422
    assert remote(history_page, "POST", {**page_request, "limit": 129}, view_lease)[0] == 400

    def read_history_page(body):
        assert remote(history_page, "POST", body, view_lease)[0] == 200

        def response():
            status, _, journal = remote(events, lease=view_lease)
            assert status == 200
            return next((item["event"] for item in journal["events"]
                         if item["event"].get("id") == "view-history:" + body["id"]), None)

        result = wait_for(response, "real OMP history page for a View device")
        assert result["command"] == "get_messages_page" and result["success"]
        return result["data"]

    page = read_history_page(page_request)
    assert len(page["messages"]) == 1 and page["nextCursor"]
    following = read_history_page({"id": str(uuid.uuid4()), "limit": 1, "cursor": page["nextCursor"]})
    assert len(following["messages"]) == 1 and following["messages"] != page["messages"]
    assert local(actions.removesuffix("/actions") + "/detach", "POST", {})[0] == 200
    assert remote(history_page, "POST", page_request, view_lease)[0] == 409
    saved_route = actions.removesuffix("/actions") + "/saved-history"
    assert remote(saved_route, "POST", {"limit": 50})[0] == 401
    status, _, saved = remote(saved_route, "POST", {"limit": 50}, view_lease)
    assert status == 200 and saved["source"] == "saved", (status, saved)
    assert len(saved["messages"]) >= 4 and "Synthetic answer received." in json.dumps(saved["messages"])
    status, _, archived = local(actions.removesuffix("/actions"), "PATCH", {"archived": True})
    assert status == 200 and archived["archived"] is True
    status, _, first_saved = remote(saved_route, "POST", {"limit": 1}, view_lease)
    assert status == 200 and first_saved["messages"] == saved["messages"][:1]
    status, _, next_saved = remote(saved_route, "POST", {"limit": 1, "cursor": first_saved["nextCursor"]}, view_lease)
    assert status == 200 and next_saved["messages"] == saved["messages"][1:2]
    assert host.request(events)["attached"] is False
    assert local('/v1/remote/devices/' + viewer["id"], "DELETE")[0] == 200
    assert remote(events, lease=view_lease)[0] == 401
    print("PASS: View device read live and saved OMP history and could not mutate or attach an engine", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bin_dir", type=Path, help="directory containing omp-host.exe and, for a desktop-close check, omp-gui.exe")
    parser.add_argument("omp", type=Path)
    parser.add_argument("--no-desktop", action="store_true", help="run API and OMP checks without starting the desktop window")
    args = parser.parse_args()
    omp = args.omp.resolve(strict=True)
    host_exe = (args.bin_dir / "omp-host.exe").resolve(strict=True)
    desktop_exe = None if args.no_desktop else (args.bin_dir / "omp-gui.exe").resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-remote-e2e-", ignore_cleanup_errors=True) as scratch, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel) as model:
        root = Path(scratch)
        home = root / "home"
        agent = home / "agent"
        agent.mkdir(parents=True)
        workspace = root / "Synthetic workspace"
        workspace.mkdir()
        (agent / "models.yml").write_text(f"""providers:
  fixture:
    baseUrl: http://127.0.0.1:{model.server_port}/v1
    api: openai-completions
    apiKey: fixture-only
    models:
      - id: fixture-model
        name: Fixture Model
        contextWindow: 32768
        maxTokens: 1024
""", encoding="utf-8")
        system_root = os.environ["SYSTEMROOT"]
        env = {name: str(home) for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP")}
        env.update(SYSTEMROOT=system_root, WINDIR=system_root,
                   COMSPEC=str(Path(system_root) / "System32/cmd.exe"),
                   PATH=str(Path(system_root) / "System32"),
                   OMP_GUI_OMP=str(omp), PI_CODING_AGENT_DIR=str(agent),
                   OMP_GUI_DATA_DIR=str(root / "gui"), OMP_REMOTE_ORIGIN=ORIGIN)
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        env["OMP_REMOTE_PORT"] = str(port)
        worker = threading.Thread(target=model.serve_forever, daemon=True)
        worker.start()
        host = desktop = None
        try:
            host = Host(host_exe, env, workspace)
            if desktop_exe:
                desktop = subprocess.Popen([desktop_exe], env=env, cwd=workspace)
            try:
                exercise(host, desktop, env, workspace, port, model.server_port)
            finally:
                if desktop is not None and desktop.poll() is None:
                    desktop.kill()
                    desktop.wait(timeout=15)
        finally:
            try:
                if host is not None:
                    try:
                        host.close()
                    finally:
                        host.kill()
            finally:
                model.shutdown()
                worker.join()
    mode = "background host" if args.no_desktop else "desktop close"
    print(f"PASS: loopback pairing, {mode}, real OMP disconnect/retry, race, and revocation")


if __name__ == "__main__":
    main()
