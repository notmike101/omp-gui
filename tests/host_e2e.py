"""Windows host acceptance with real OMP and a deterministic loopback model."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import http.server
import json
import os
import socket
import sqlite3
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from urllib.parse import urlencode, urlsplit
import uuid

sys.path.insert(0, str(Path(__file__).parent / "fixtures" / "omp"))
from probe import SyntheticModel
from fixtures.mcp_oauth import CALLBACK, Handler as OAuthHandler


class ProfileModel(SyntheticModel):
    def do_POST(self):
        if (self.headers.get("Authorization") or "").startswith("Bearer fixture-access-"):
            self.server.profile_authenticated = True
        super().do_POST()


def wait_for(predicate, label, timeout=35):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.12)
    raise AssertionError(f"Timed out waiting for {label}")


def rejects(status, request):
    try:
        request()
    except urllib.error.HTTPError as error:
        assert error.code == status, (error.code, error.read())
        return
    raise AssertionError(f"Expected HTTP {status}")


class Host:
    def __init__(self, exe, env, root):
        self.process = subprocess.Popen([exe], cwd=root, env=env)
        self.location = Path(env["OMP_GUI_DATA_DIR"]) / "host.json"
        self.endpoint = wait_for(self.connect, "host endpoint")

    def connect(self):
        if self.process.poll() is not None:
            raise AssertionError(f"Host exited before startup ({self.process.returncode})")
        try:
            config = json.loads(self.location.read_text(encoding="utf-8"))
            response = self.request("/v1/hello", endpoint=config)
        except (FileNotFoundError, OSError):
            return None
        return config if response["version"] == 1 else None

    def request(self, route, body=None, endpoint=None, method=None):
        config = endpoint or self.endpoint
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(config["url"] + route, data, method=method, headers={
            "Authorization": "Bearer " + config["token"],
            "Content-Type": "application/json",
        })
        with urllib.request.urlopen(req, timeout=15) as response:
            return json.load(response)

    def close(self):
        if self.process.poll() is None:
            preview = self.request("/v1/shutdown", {})
            ids = [session["id"] for session in preview["affected"]]
            terminals = [terminal["id"] for terminal in preview["terminals"]]
            assert self.request("/v1/shutdown", {"confirmed": True, "sessions": ids, "terminals": terminals})["stopping"]
            assert self.process.wait(timeout=15) == 0

    def kill(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=15)


def round_trip_cli(host, omp, env, directory, workspace, root):
    cli_marker = "Synthetic CLI-created exchange"
    gui_marker = "Synthetic GUI continuation using the ask tool"
    last_marker = "Synthetic CLI continuation after GUI detach"

    def print_turn(message, *args):
        result = subprocess.run([omp, "--print", "--model=fixture/fixture-model", *args, message],
                                cwd=directory, env=env, capture_output=True, encoding="utf-8", timeout=35)
        assert result.returncode == 0 and "Synthetic answer received." in result.stdout, result.returncode

    print_turn(cli_marker)
    listing = f"/v1/workspaces/{workspace['id']}/roots/{root['id']}/sessions"
    existing, = host.request(listing)["sessions"]
    assert existing["imported_id"] is None
    path = Path(existing["path"])
    imported = host.request("/v1/sessions", {
        "workspace_id": workspace["id"], "root_id": root["id"], "name": "CLI continuation",
        "resume": str(path),
    })
    route = f"/v1/sessions/{imported['id']}"

    def action(kind, data):
        identifier = str(uuid.uuid4())
        assert host.request(route + "/actions", {"id": identifier, "action": kind, "data": data})["accepted"]
        return identifier

    identifier = action("prompt", {"message": gui_marker})
    dialog = wait_for(lambda: next(iter(host.request(route + "/events")["pending"]), None),
                      "imported session's real OMP dialog")
    action("extension_ui_response", {"id": dialog["id"], "data": {"answer": "CLI round trip"}})

    def completed():
        page = host.request(route + "/events")
        return page["status"] == "idle" and any(
            event.get("type") == "prompt_result" and event.get("id") == identifier
            and event.get("status") == "completed" for event in (item["event"] for item in page["events"])
        )

    wait_for(completed, "imported OMP session settles")
    assert host.request(route + "/detach", {})["detached"]
    print_turn(last_marker, f"--session={path}")
    contents = path.read_text(encoding="utf-8")
    for marker in (cli_marker, gui_marker, last_marker):
        assert marker in contents, marker
    saved, = host.request(listing)["sessions"]
    assert Path(saved["path"]).samefile(path) and saved["imported_id"] == imported["id"]
    print("PASS: existing CLI history discovered, continued through the GUI host, and written again by the CLI", flush=True)


def verify_profile_providers(host, omp, env, root, model, terminal):
    profile = {"scope": "profile"}
    assert host.request("/v1/workspaces") == []
    assert "provider-profile" in host.request("/v1/hello")["capabilities"]
    rejects(400, lambda: host.request("/v1/providers?scope=profile&workspace_id=wrong"))
    catalog = host.request("/v1/providers?scope=profile")
    assert "fixture/fixture-model" in {item["selector"] for item in catalog["models"]}
    assert host.request("/v1/providers/check", {**profile, "model": "fixture/fixture-model", "confirmed": True})["ok"]
    route = "/v1/providers/custom"
    saved = host.request(route, {**profile, "confirmed": True, "no_auth": True,
                                 "base_url": f"http://127.0.0.1:{model.server_port}/fixture-catalog",
                                 "model_id": "fixture-model", "context_window": 8192, "max_tokens": 1024})
    assert "omp-gui-custom/fixture-model" in {item["selector"] for item in saved["models"]}
    assert host.request(route, {**profile, "confirmed": True}, method="DELETE")["custom"] is None

    fixture = root / "profile credentials.json"
    fixture.write_text(json.dumps({"version": 1, "credentials": [
        {"provider": "fixture-profile", "credential": {"type": "api_key", "key": "synthetic-profile-secret"}},
    ]}), encoding="utf-8")
    subprocess.run([omp, "auth", "import", fixture], cwd=root, env=env,
                   check=True, capture_output=True, timeout=15)
    accounts = "/v1/providers/accounts"
    assert host.request(accounts, {**profile, "action": "providers"})["providers"]
    query = {**profile, "action": "list", "provider": "fixture-profile"}
    account, = host.request(accounts, query)["accounts"]
    assert account["type"] == "api_key" and "synthetic-profile-secret" not in json.dumps(account)
    remove = {**query, "action": "remove", "credential_id": account["credentialId"],
              "revision": account["revision"], "confirmed": True}
    rejects(409, lambda: host.request(accounts, remove | {"revision": "0" * 64}))
    rejects(409, lambda: host.request(accounts, remove | {"expected_path": str(root)}))
    assert host.request(accounts, remove)["removed"]
    assert host.request(accounts, query)["accounts"] == []

    if terminal:
        login = {**profile, "id": str(uuid.uuid4()), "rows": 26, "cols": 100}
        entry = host.request("/v1/terminals/provider-login", login)
        assert host.request("/v1/terminals/provider-login", login) == entry
        assert entry["shell"] == "omp-login" and entry["environment"] == "windows"
        assert entry["session_id"] is None and entry["workspace_id"] == entry["root_id"] == ""
        base = "/v1/terminals/" + entry["id"]
        cursor, transcript, answered = 0, bytearray(), False

        def read():
            nonlocal cursor, answered
            page = host.request(f"{base}?after={cursor}")
            cursor = page["cursor"]
            transcript.extend(page["bytes"])
            if not answered and b"\x1b[6n" in transcript:
                host.request(base + "/input", {"text": "\x1b[1;1R"})
                answered = True
            return page

        wait_for(lambda: read() and b"Select a provider:" in transcript and b"Enter number" in transcript,
                 "Windows profile sign-in chooser")
        host.request(base + "/input", {"text": "0\r"})
        wait_for(lambda: read()["exit_code"] == 1, "profile sign-in exits after invalid selection")
        assert b"Invalid selection" in transcript
        assert host.request(base, method="DELETE")["closed"]
        verify_profile_oauth(host, omp, env, root, model)
    assert host.request("/v1/workspaces") == [] and host.request("/v1/sessions") == []
    print("PASS: verified provider catalog, model test, account removal, and requested sign-in controls without creating a workspace", flush=True)


def verify_profile_oauth(host, omp, env, root, model):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), OAuthHandler) as issuer:
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            issuer.callback_port = port.getsockname()[1]
        issuer.codes, issuer.access, issuer.grants, issuer.lists = {}, None, 0, 0
        authorization_url = root / "fixture-authorize.txt"
        source = Path(__file__).parent / "fixtures/omp/provider-oauth.ts"
        extension = source.read_text(encoding="utf-8").replace(
            "__ISSUER_ORIGIN__", f"http://127.0.0.1:{issuer.server_port}"
        ).replace("__MODEL_ORIGIN__", f"http://127.0.0.1:{model.server_port}").replace(
            "__CALLBACK_PORT__", str(issuer.callback_port)
        )
        browser = "onAuth({ url: `${issuer}/authorize?${authorization}` });"
        assert browser in extension
        extension = extension.replace(browser, f'await Bun.write({json.dumps(str(authorization_url))}, `${{issuer}}/authorize?${{authorization}}`);')
        extension_file = Path(env["PI_CODING_AGENT_DIR"]) / "extensions/profile-oauth.ts"
        extension_file.write_text(extension, encoding="utf-8")
        worker = threading.Thread(target=issuer.serve_forever, daemon=True)
        worker.start()
        try:
            spec = {"scope": "profile", "id": str(uuid.uuid4()), "rows": 26, "cols": 100, "provider": "fixture-oauth"}
            login = host.request("/v1/terminals/provider-login", spec)
            assert login["provider"] == "fixture-oauth" and login["root_id"] == ""
            route = f"/v1/terminals/{login['id']}"
            answered = False

            def read_authorization():
                nonlocal answered
                page = host.request(route)
                screen = bytes(page["bytes"])
                if not answered and not page["closed"] and b"\x1b[6n" in screen:
                    host.request(route + "/input", {"text": "\x1b[1;1R"})
                    answered = True
                assert not page["closed"], screen
                return authorization_url.read_text(encoding="utf-8") if authorization_url.is_file() else None

            url = wait_for(read_authorization, "synthetic OAuth authorization URL", timeout=15)
            parts = urlsplit(url)
            assert (parts.scheme, parts.netloc, parts.path) == ("http", f"127.0.0.1:{issuer.server_port}", "/authorize")
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            with opener.open(url, timeout=8) as response:
                assert urlsplit(response.url).path == CALLBACK and response.status == 200
            result = wait_for(lambda: (page := host.request(route))["closed"] and page, "profile OAuth terminal exits")
            screen = bytes(result["bytes"])
            assert result["exit_code"] == 0 and b"Credentials saved to" in screen, screen
            assert b"Select a provider:" not in screen and b"fixture-access-" not in screen
            assert host.request(route, method="DELETE")["closed"]
            assert issuer.grants == 1
            result = subprocess.run([omp, "--print", "--no-session", "--tools", "read", "--model=fixture-oauth/fixture-model",
                                     "Synthetic check after targeted sign-in"], cwd=login["cwd"], env=env,
                                    capture_output=True, encoding="utf-8", timeout=20)
            assert result.returncode == 0 and "Synthetic answer received." in result.stdout, result.stderr
            assert model.profile_authenticated
            accounts = "/v1/providers/accounts"
            query = {"scope": "profile", "action": "list", "provider": "fixture-oauth"}
            account, = host.request(accounts, query)["accounts"]
            assert account["type"] == "oauth" and "fixture-access-" not in json.dumps(account)
            assert host.request(accounts, query | {"action": "remove", "credential_id": account["credentialId"],
                                                    "revision": account["revision"], "confirmed": True})["removed"]
            assert host.request(accounts, query)["accounts"] == []
            print("PASS: targeted Windows profile login exchanged a loopback OAuth code, tested the credential, and removed it", flush=True)
        finally:
            extension_file.unlink()
            issuer.shutdown()
            worker.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("omp", type=Path)
    parser.add_argument("--terminal", action="store_true", help="also exercise the real interactive OMP terminal")
    args = parser.parse_args()
    executable = args.host.resolve(strict=True)
    omp = args.omp.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-gui-host-e2e-", ignore_cleanup_errors=True) as scratch, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), ProfileModel) as model:
        root = Path(scratch)
        home = root / "home"
        agent = home / "agent"
        agent.mkdir(parents=True)
        if args.terminal:
            extensions = agent / "extensions"
            extensions.mkdir()
            fixture = Path(__file__).resolve().parent / "fixtures/omp/fixture-tui.ts"
            (extensions / fixture.name).write_bytes(fixture.read_bytes())
        primary, extra = root / "workspace Ω" / "repo", root / "extra" / "repo"
        loose = root / "plain folder"
        for folder in [primary, extra, loose]:
            folder.mkdir(parents=True)
        (extra / "marker.txt").write_text("Synthetic context root", encoding="utf-8")
        mention_name = "File reference Ω.txt"
        (primary / mention_name).write_text("Wrong root reference marker", encoding="utf-8")
        (extra / mention_name).write_text("Selected context root reference marker", encoding="utf-8")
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
        baseline = {"SYSTEMROOT", "WINDIR", "PATH", "TEMP", "TMP", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
        env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
        env.update({key: str(home) for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"]})
        env.update(OMP_GUI_OMP=str(omp), PI_CODING_AGENT_DIR=str(agent), OMP_GUI_DATA_DIR=str(root / "gui"))
        for repository in (primary, extra):
            subprocess.run(["git", "init", "-q", "--template="], cwd=repository, env=env,
                           check=True, capture_output=True, timeout=15)
        worker = threading.Thread(target=model.serve_forever, daemon=True)
        worker.start()
        host = None
        try:
            host = Host(executable, env, root)
            verify_profile_providers(host, omp, env, root, model, args.terminal)
            workspace = host.request("/v1/workspaces", {
                "project": "Synthetic", "name": "Unicode", "paths": [str(primary), str(extra), str(loose)],
            })
            left, right, folder = workspace["roots"]
            second_workspace = host.request("/v1/workspaces", {
                "project": "Synthetic", "name": "Independent", "paths": [str(extra)],
            })
            assert host.request("/v1/environments") == {"windows": True, "wsl": [], "wsl_error": None}
            guest_root = {"path": "/home/fixture/project", "environment": "wsl:Fixture"}
            rejects(400, lambda: host.request("/v1/workspaces", {
                "project": "Synthetic", "name": "Unavailable", "roots": [guest_root],
            }))
            with sqlite3.connect(Path(env["OMP_GUI_DATA_DIR"]) / "workbench.db") as db:
                db.execute("INSERT INTO root (id,workspace_id,path,position,environment) VALUES (?,?,?,?,?)",
                           ("guest-root", workspace["id"], guest_root["path"], 3, guest_root["environment"]))
            legacy = next(row for row in host.request("/v1/workspaces") if row["id"] == workspace["id"])
            assert legacy["roots"][-1] == {"id": "guest-root", **guest_root}
            rejects(409, lambda: host.request("/v1/sessions", {
                "workspace_id": workspace["id"], "root_id": "guest-root", "name": "Unavailable",
            }))
            rejects(409, lambda: host.request(f"/v1/workspaces/{workspace['id']}/roots/guest-root/files"))
            kept = host.request("/v1/workspaces/" + workspace["id"], {
                "expected": legacy["revision"], "roots": legacy["roots"],
            }, method="PATCH")
            assert kept["roots"][-1] == {"id": "guest-root", **guest_root}
            host.request("/v1/workspaces/" + workspace["id"], {
                "expected": kept["revision"], "roots": kept["roots"][:-1],
            }, method="PATCH")
            print("PASS: legacy WSL registration remains visible and editable as a reference, with guest operations disabled")
            independent_root, = second_workspace["roots"]
            assert second_workspace["id"] != workspace["id"]
            assert second_workspace["project_id"] == workspace["project_id"]
            assert independent_root["id"] != right["id"]
            assert os.path.samefile(independent_root["path"], right["path"])
            assert os.path.samefile(folder["path"], loose) and not (loose / ".git").exists()
            account_data = root / "synthetic credentials.json"
            account_data.write_text(json.dumps({"version": 1, "credentials": [
                {"provider": provider, "credential": {"type": "api_key", "key": "disposable-" + provider}}
                for provider in ("fixture-stored", "fixture-unrelated")
            ]}), encoding="utf-8")
            subprocess.run([omp, "auth", "import", account_data], cwd=primary, env=env,
                           check=True, capture_output=True, timeout=15)
            route = "/v1/providers/accounts"
            scope = {"workspace_id": workspace["id"], "root_id": left["id"]}
            query = {**scope, "action": "list", "provider": "fixture-stored"}
            account, = host.request(route, query)["accounts"]
            assert account["type"] == "api_key" and "disposable-fixture-stored" not in json.dumps(account)
            removal = {**query, "action": "remove", "credential_id": account["credentialId"], "confirmed": True,
                       "expected_path": left["path"], "expected_environment": left["environment"],
                       "revision": account["revision"]}
            rejects(409, lambda: host.request(route, {**removal, "revision": "0" * 64}))

            def remove_account():
                try:
                    assert host.request(route, removal)["removed"]
                    return 200
                except urllib.error.HTTPError as error:
                    return error.code

            with ThreadPoolExecutor(2) as pool:
                left_request, right_request = pool.submit(remove_account), pool.submit(remove_account)
                assert sorted([left_request.result(), right_request.result()]) == [200, 409]
            assert host.request(route, query) == {"accounts": []}
            rejects(409, lambda: host.request(route, removal))
            assert len(host.request(route, {**query, "provider": "fixture-unrelated"})["accounts"]) == 1
            print("PASS Windows OMP removed a stored API key once after competing requests and kept the unrelated credential", flush=True)
            provider_route = "/v1/providers/custom"
            model_config = agent / "models.yml"
            original_models = model_config.read_bytes()
            rejects(422, lambda: host.request(provider_route, {
                **scope, "confirmed": True, "base_url": f"http://127.0.0.1:{model.server_port}/missing-catalog",
                "no_auth": True, "discover_models": True,
            }))
            assert model_config.read_bytes() == original_models
            saved = host.request(provider_route, {
                **scope, "confirmed": True, "base_url": f"http://127.0.0.1:{model.server_port}/fixture-catalog",
                "no_auth": True, "discover_models": True,
            })
            assert saved["custom"]["model_id"] == "" and saved["custom"]["context_window"] is None, saved
            assert saved["custom"]["no_auth"] and saved["custom"]["discover_models"], saved
            assert "api_key" not in saved["custom"] and "base_url" not in saved["custom"]
            catalog = host.request("/v1/providers?" + urlencode(scope))
            assert catalog["custom"] == saved["custom"]
            discovered = "omp-gui-custom/fixture-model"
            assert discovered in {row["selector"] for row in saved["models"]}, saved
            assert host.request("/v1/providers/check", {**scope, "confirmed": True, "model": discovered})["ok"]
            host.request(provider_route, {**scope, "confirmed": True}, method="DELETE")
            assert b"x-omp-gui-custom-owner" not in model_config.read_bytes()
            print("PASS Windows OMP discovered without a fallback, verified inference, and rolled back empty discovery", flush=True)
            unavailable = host.request(provider_route, {
                **scope, "confirmed": True, "base_url": f"http://127.0.0.1:{model.server_port}/missing-catalog",
                "model_id": "backup-when-unavailable", "context_window": 8192, "max_tokens": 1024,
                "no_auth": True, "discover_models": True,
            })
            assert "omp-gui-custom/backup-when-unavailable" in {item["selector"] for item in unavailable["models"]}
            host.request(provider_route, {**scope, "confirmed": True}, method="DELETE")
            print("PASS Windows OMP retained the configured fallback when the discovery endpoint returned 404", flush=True)
            round_trip_cli(host, omp, env, extra, workspace, right)
            session = host.request("/v1/sessions", {
                "workspace_id": workspace["id"], "root_id": left["id"], "name": "Verified native OMP",
                "context_root_ids": [right["id"]],
            })
            base = "/v1/sessions/" + session["id"]
            draft = base + "/draft"
            assert host.request(draft) == {"text": "", "revision": 0}
            draft_update = {"text": "A draft saved before restart", "expected": 0}
            saved = host.request(draft, draft_update, method="PATCH")
            assert saved == {"text": draft_update["text"], "revision": 1}
            assert host.request(draft, draft_update, method="PATCH") == saved
            try:
                host.request(draft, {"text": "Conflicting edit", "expected": 0}, method="PATCH")
                raise AssertionError("A stale draft edit overwrote saved text")
            except urllib.error.HTTPError as error:
                assert error.code == 409
            files = f"/v1/workspaces/{workspace['id']}/roots/{right['id']}/files"
            assert host.request(files + "?path=marker.txt")["text"] == "Synthetic context root"
            mention = host.request(files + "?" + urlencode({"path": mention_name}))["omp_mention"]
            assert Path(mention[2:-1]).samefile(extra / mention_name)

            def send(kind, data=None, request_id=None):
                request_id = request_id or str(uuid.uuid4())
                return host.request(base + "/actions", {"id": request_id, "action": kind, "data": data or {}})

            def find_event(predicate):
                return next((item["event"] for item in host.request(base + "/events")["events"] if predicate(item["event"])), None)

            def primary_session():
                return next(item for item in host.request("/v1/sessions") if item["id"] == session["id"])

            first_id = str(uuid.uuid4())
            prompt = {"message": "Use the ask tool to display the fixture form, then answer."}
            referenced_prompt = {"message": prompt["message"] + "\n" + mention}
            assert send("prompt", referenced_prompt, first_id)["accepted"]
            dialog = wait_for(lambda: next(iter(host.request(base + "/events")["pending"]), None), "OMP interactive form")
            assert dialog["method"] == "form"
            included = wait_for(lambda: find_event(lambda e: e.get("type") == "message_end"
                                and e.get("message", {}).get("role") == "fileMention"),
                                "OMP expanded the selected file reference")
            referenced, = included["message"]["files"]
            assert "Selected context root reference marker" in referenced["content"]
            assert "Wrong root reference marker" not in referenced["content"]
            print("PASS OMP expanded the quoted file reference from the intended same-basename root", flush=True)
            protocol = wait_for(lambda: find_event(lambda e: e.get("id") == "host:protocol-v2"), "OMP v2 negotiation")
            assert protocol["success"] and protocol["data"]["protocolVersion"] == 2
            try:
                send("extension_ui_response", {"id": dialog["id"], "confirmed": True})
                raise AssertionError("A confirmation was accepted for an OMP form")
            except urllib.error.HTTPError as error:
                assert error.code == 400
            assert host.request(base + "/events")["pending"][0]["id"] == dialog["id"]
            queued_text = "Temporary queued fixture; remove before delivery"
            assert send("follow_up", {"message": queued_text})["accepted"]
            wait_for(lambda: find_event(lambda e: e.get("type") == "queue_update"
                                       and queued_text in e.get("followUp", [])), "queued follow-up")
            remove_id = str(uuid.uuid4())
            removal = {"message": queued_text, "queue": "followUp"}
            assert send("remove_queued_message", removal, remove_id)["accepted"]
            removed = wait_for(lambda: find_event(lambda e: e.get("id") == remove_id
                               and e.get("type") == "response"), "removed queued follow-up")
            assert removed["success"] and removed["data"]["removed"]
            assert send("remove_queued_message", removal, remove_id)["duplicate"]
            independent = host.request("/v1/sessions", {
                "workspace_id": second_workspace["id"], "root_id": independent_root["id"], "name": "Independent root",
            })
            independent_route = "/v1/sessions/" + independent["id"]
            assert os.path.samefile(independent["cwd"], extra)
            assert os.path.samefile(session["cwd"], primary)
            independent_id = str(uuid.uuid4())
            assert host.request(independent_route + "/actions",
                {"id": independent_id, "action": "prompt", "data": prompt})["accepted"]
            other_dialog = wait_for(lambda: next(iter(host.request(independent_route + "/events")["pending"]), None),
                                    "independent OMP interactive form")
            assert host.request(independent_route + "/actions", {
                "id": str(uuid.uuid4()), "action": "extension_ui_response",
                "data": {"id": other_dialog["id"], "data": {"answer": "separate session"}},
            })["accepted"]
            wait_for(lambda: any(item["event"]["type"] == "session_settled"
                                 for item in host.request(independent_route + "/events")["events"]), "independent session settlement")
            assert host.request(base + "/events")["pending"][0]["id"] == dialog["id"]
            def independent_file():
                return next(row["omp_file"] for row in host.request("/v1/sessions") if row["id"] == independent["id"])

            original = wait_for(independent_file, "independent canonical history")
            fork_id = str(uuid.uuid4())
            request = {"id": fork_id, "action": "fork", "data": {}}
            assert host.request(independent_route + "/actions", request)["accepted"]
            def fork_notice():
                for item in host.request(independent_route + "/events")["events"]:
                    event = item["event"]
                    if event["type"] == "host_fork_error" or (
                        event.get("id") == fork_id and event["type"] == "response"
                        and (not event.get("success") or event.get("data", {}).get("cancelled"))
                    ):
                        raise AssertionError(f"OMP fork failed: {event}")
                    if event["type"] == "host_session_forked":
                        return event["session"]

            forked = wait_for(fork_notice, "canonical OMP fork")
            assert forked["id"] == fork_id and independent_file() == original
            assert not os.path.samefile(forked["omp_file"], original)
            assert not host.request(independent_route + "/events")["attached"]
            assert host.request(independent_route + "/actions", request)["duplicate"]
            fork_route = "/v1/sessions/" + fork_id

            def fork_action(command, data):
                request_id = str(uuid.uuid4())
                assert host.request(fork_route + "/actions",
                                    {"id": request_id, "action": command, "data": data})["accepted"]
                frame = wait_for(lambda: next((
                    row["event"] for row in host.request(fork_route + "/events")["events"]
                    if row["event"].get("id") == request_id and row["event"]["type"] == "response"
                ), None), command)
                assert frame["success"], frame
                return frame["data"]

            tree = fork_action("get_tree", {})
            nodes = list(tree["tree"])
            while nodes:
                node = nodes.pop()
                if node["entry"].get("message", {}).get("role") == "user":
                    break
                nodes.extend(node["children"])
            else:
                raise AssertionError("Forked OMP tree has no user entry")
            moved = fork_action("navigate_tree", {"entryId": node["entry"]["id"]})
            assert moved["cancelled"] is False and moved["editorText"] == prompt["message"]
            assert fork_action("get_tree", {})["leafId"] != tree["leafId"]
            assert fork_action("get_messages_page", {"limit": 16})["totalMessages"] == 0
            assert host.request(fork_route + "/detach", {})["detached"]
            print("PASS: pinned OMP branch navigation returned an editor draft and rewound the canonical transcript")

            def answer(value):
                try:
                    send("extension_ui_response", {"id": dialog["id"], "data": {"answer": value}})
                    return 200
                except urllib.error.HTTPError as error:
                    return error.code

            with ThreadPoolExecutor(max_workers=2) as pool:
                assert sorted(pool.map(answer, ["left", "right"])) == [200, 409]
            result = wait_for(lambda: find_event(lambda event: event["type"] == "prompt_result" and event.get("id") == first_id), "prompt result")
            assert result["status"] == "completed", result["status"]
            wait_for(lambda: find_event(lambda event: event["type"] == "session_settled"), "session settlement")
            assert send("prompt", referenced_prompt, first_id)["duplicate"]
            wait_for(lambda: primary_session()["omp_file"], "canonical history path")
            page_id = str(uuid.uuid4())
            assert send("get_messages_page", {"limit": 1}, page_id)["accepted"]
            page = wait_for(lambda: find_event(lambda e: e.get("id") == page_id and e["type"] == "response"), "first OMP history page")
            assert page["success"] and len(page["data"]["messages"]) == 1
            assert page["data"]["totalMessages"] > 1 and page["data"]["nextCursor"]
            next_id = str(uuid.uuid4())
            assert send("get_messages_page", {"cursor": page["data"]["nextCursor"], "limit": 1}, next_id)["accepted"]
            following = wait_for(lambda: find_event(lambda e: e.get("id") == next_id and e["type"] == "response"), "next OMP history page")
            assert following["success"] and following["data"]["messages"] != page["data"]["messages"]
            listing = host.request(f"/v1/workspaces/{workspace['id']}/roots/{left['id']}/sessions")
            assert any(row["imported_id"] == session["id"] for row in listing["sessions"]), (primary_session()["omp_file"], listing)
            assert all(row["imported_id"] != independent["id"] for row in listing["sessions"])
            exported = host.request(base + "/export", {})
            payload = exported["html"].split('<script id="session-data" type="application/json">', 1)[1].split("</script>", 1)[0]
            assert exported["filename"].endswith(".html") and b"Synthetic answer received." in base64.b64decode(payload)
            assert host.request(base + "/detach", {})["detached"]
            rejects(409, lambda: send("get_messages_page", {"limit": 32}))
            rejects(409, lambda: send("get_messages"))
            events = host.request(base + "/events")
            assert events["attached"] is False and events["has_saved_history"] is True
            saved_page = host.request(base + "/saved-history", {"limit": 32})
            saved_reference, = [message for message in saved_page["messages"] if message["role"] == "fileMention"]
            assert saved_reference["files"] == [{"path": referenced["path"], "skippedReason": None}]
            assert "Selected context root reference marker" not in json.dumps(saved_reference)

            # A direct OMP process can read the canonical history after GUI detach.
            path = Path(primary_session()["omp_file"])
            assert path.is_file()
            cli = subprocess.run([omp, "--mode", "rpc", "--session", path],
                input='{"type":"get_messages","id":"cli"}\n', cwd=primary, env=env, capture_output=True,
                text=True, encoding="utf-8", timeout=20)
            frames = [json.loads(line) for line in cli.stdout.splitlines() if line.startswith("{")]
            assert any(frame.get("id") == "cli" and frame.get("success") and "Synthetic answer received." in json.dumps(frame)
                       for frame in frames), (cli.returncode, [frame.get("type") for frame in frames])

            if args.terminal:
                request = {"id": str(uuid.uuid4()), "session_id": session["id"], "rows": 35, "cols": 120}
                terminal = host.request("/v1/terminals/resume", request)
                assert terminal["session_id"] == session["id"]
                assert host.request("/v1/terminals/resume", request) == terminal
                rejects(409, lambda: host.request("/v1/terminals/resume", {**request, "id": str(uuid.uuid4())}))
                rejects(409, lambda: send("get_state"))
                rejects(409, lambda: host.request(base, {"archived": True}, method="PATCH"))
                terminal_route = "/v1/terminals/" + terminal["id"]
                position, screen, cursor_answered = 0, bytearray(), False

                def read_resume():
                    nonlocal position, cursor_answered
                    page = host.request(f"{terminal_route}?after={position}")
                    position = page["cursor"]
                    screen.extend(page["bytes"])
                    if not cursor_answered and b"\x1b[6n" in screen:
                        host.request(terminal_route + "/input", {"text": "\x1b[1;1R"})
                        cursor_answered = True
                    return page

                wait_for(lambda: read_resume() and b"Synthetic answer received." in screen, "saved history rendered in real OMP TUI")
                host.request(terminal_route + "/input", {"text": "/fixture-tui\r"})
                wait_for(lambda: read_resume() and b"Fixture terminal control. Press q." in screen,
                         "custom OMP terminal extension rendered")
                host.request(terminal_route + "/input", {"text": "q"})
                wait_for(lambda: read_resume() and b"Fixture terminal control handled q" in screen,
                         "custom OMP extension handled terminal input")
                host.request(terminal_route + "/input", {"text": "/rename Fixture TUI handoff\r"})
                wait_for(lambda: read_resume() and "Fixture TUI handoff" in path.read_text(encoding="utf-8"),
                         "OMP TUI writes to the same canonical history")
                host.request(terminal_route + "/input", {"text": "/quit\r"})
                wait_for(lambda: (page := read_resume())["closed"] and page["exit_code"] is not None, "OMP terminal exits")
                assert host.request(terminal_route, method="DELETE")["closed"]
                assert Path(primary_session()["omp_file"]).samefile(path)
                print("PASS: canonical history handoff, custom OMP extension control, and exclusive ownership", flush=True)

            # Kill the host while another real OMP turn awaits input. Recovery must never replay it.
            second_id = str(uuid.uuid4())
            try:
                assert send("prompt", prompt, second_id)["accepted"]
            except urllib.error.HTTPError as error:
                header = path.read_text(encoding="utf-8").splitlines()[0]
                raise AssertionError((error.read().decode(), header, str(primary))) from error
            wait_for(lambda: host.request(base + "/events")["pending"], "second form")
            old_epoch = host.request("/v1/hello")["epoch"]
            def boot_marker():
                with sqlite3.connect(Path(env["OMP_GUI_DATA_DIR"]) / "workbench.db") as db:
                    return db.execute("SELECT value FROM settings WHERE key='host_boot'").fetchone()

            previous_boot = boot_marker()
            host.kill()
            host = Host(executable, env, root)
            restored = primary_session()
            assert restored["status"] == "interrupted"
            current_boot = boot_marker()
            if previous_boot and current_boot:
                assert previous_boot == current_boot, "Windows changed boots during a single fixture run"
                expected_reason = "host_exit"
            else:
                expected_reason = "host_restart_unknown"
            assert restored["interruption_reason"] == expected_reason, restored
            assert host.request(draft) == saved
            assert host.request(base + "/events?epoch=" + old_epoch)["gap"]
            assert send("prompt", prompt, second_id)["duplicate"]
            assert not host.request(base + "/events")["attached"]
            assert send("get_state")["accepted"]
            history = wait_for(lambda: find_event(lambda event: event.get("id") == "host:history"), "resumed OMP history")
            assert history["success"] and "Synthetic answer received." in json.dumps(history)
            before_resume = host.request(base + "/events")["cursor"]
            resume_id = str(uuid.uuid4())
            assert send("resume", request_id=resume_id)["accepted"]
            assert send("resume", request_id=resume_id)["duplicate"]
            def resume_events():
                page = host.request(f"{base}/events?after={before_resume}")
                return page, [row["event"] for row in page["events"]]

            result = wait_for(
                lambda: next((event for event in resume_events()[1]
                              if event.get("id") == resume_id and event["type"] == "response"), None),
                "explicit OMP resume acknowledgement",
            )
            assert result["command"] == "resume" and result["success"], result
            def continued_or_waiting():
                page, events = resume_events()
                if page["pending"]:
                    return page
                if any(event["type"] == "agent_start" for event in events) and any(
                    event["type"] == "session_settled" for event in events
                ):
                    return page

            resumed = wait_for(continued_or_waiting, "actual upstream continuation")
            if resumed["pending"]:
                rejects(409, lambda: host.request(base + "/detach", {}))
                pending = resumed["pending"][0]
                assert send("extension_ui_response", {"id": pending["id"], "data": {"answer": "resumed"}})["accepted"]
            wait_for(lambda: host.request(base + "/events")["status"] == "idle", "resumed turn settles")
            assert Path(primary_session()["omp_file"]).samefile(path)
            print("PASS: explicit OMP resume continues the same history and does not replay a retried action")
            empty = host.request("/v1/sessions", {
                "workspace_id": workspace["id"], "root_id": left["id"], "name": "Empty resume fixture",
            })
            empty_route = f"/v1/sessions/{empty['id']}"
            empty_resume = str(uuid.uuid4())
            assert host.request(empty_route + "/actions", {
                "id": empty_resume, "action": "resume", "data": {},
            })["accepted"]
            def rejected_resume():
                page = host.request(empty_route + "/events")
                return page["status"] == "idle" and any(
                    row["event"].get("id") == empty_resume
                    and row["event"].get("command") == "resume"
                    and row["event"].get("success") is False for row in page["events"]
                )

            wait_for(rejected_resume, "OMP rejects continuation of an empty history and returns to idle")
            assert host.request(empty_route + "/detach", {})["detached"]
            shutdown_id = str(uuid.uuid4())
            assert send("prompt", prompt, shutdown_id)["accepted"]
            wait_for(lambda: host.request(base + "/events")["pending"], "form before confirmed shutdown")
            host.close()
            host = Host(executable, env, root)
            recovered = host.request(base + "/events")
            assert recovered["status"] == "interrupted"
            assert recovered["interruption_reason"] == "host_shutdown"
            assert not recovered["pending"] and not recovered["attached"]
            assert send("prompt", prompt, shutdown_id)["duplicate"]
            if args.terminal:
                terminal = host.request("/v1/terminals", {"id": str(uuid.uuid4()),
                    "workspace_id": workspace["id"], "root_id": left["id"], "shell": "omp", "rows": 30, "cols": 110})
                assert terminal["environment"] == "windows"
                assert terminal in host.request("/v1/terminals")
                assert terminal in host.request("/v1/shutdown", {})["terminals"]
                route = "/v1/terminals/" + terminal["id"]
                cursor, transcript, answered = 0, bytearray(), False

                def output():
                    nonlocal cursor, answered
                    page = host.request(route + "?after=" + str(cursor))
                    cursor = page["cursor"]
                    transcript.extend(page["bytes"])
                    if not answered and b"\x1b[6n" in transcript:
                        host.request(route + "/input", {"text": "\x1b[1;1R"})
                        answered = True
                    return page

                def setup_ready():
                    page = output()
                    if page["exit_code"] is not None:
                        raise AssertionError(f"Interactive OMP exited during startup ({page['exit_code']})")
                    return b"Ctrl+C exit setup" in transcript and b"ChatGPT Plus/Pro" in transcript

                wait_for(setup_ready, "real OMP first-run provider picker")
                before = len(transcript)
                host.request(route + "/input", {"text": "\x1b[B"})
                selected = "❯ Anthropic".encode()
                wait_for(lambda: output() and selected in transcript[before:], "provider selection moved")
                print("PASS: separate real OMP ConPTY and first-run provider picker navigation")
                login = {"id": str(uuid.uuid4()), "workspace_id": workspace["id"], "root_id": left["id"],
                         "rows": 26, "cols": 100}
                rejects(400, lambda: host.request("/v1/terminals", {**login, "shell": "omp-login"}))
                provider_terminal = host.request("/v1/terminals/provider-login", login)
                assert host.request("/v1/terminals/provider-login", login) == provider_terminal
                assert provider_terminal["shell"] == "omp-login" and provider_terminal["session_id"] is None
                assert provider_terminal["environment"] == "windows"
                route = "/v1/terminals/" + provider_terminal["id"]
                cursor, transcript, answered = 0, bytearray(), False
                wait_for(lambda: output() and b"Select a provider:" in transcript and b"Enter number" in transcript,
                         "dedicated upstream provider login chooser")
                host.request(route + "/input", {"text": "0\r"})
                wait_for(lambda: (page := output())["closed"] and page["exit_code"] == 1,
                         "provider login exits after an invalid selection")
                assert b"Invalid selection" in transcript
                assert host.request(route, method="DELETE")["closed"]
                print("PASS: provider sign-in PTY reaches the upstream OAuth chooser without signing in")
            second = next(row for row in host.request("/v1/workspaces") if row["id"] == second_workspace["id"])
            relocated = host.request("/v1/workspaces/" + second["id"], {
                "expected": second["revision"], "roots": [independent_root | {"path": str(primary)}],
            }, method="PATCH")
            assert relocated["roots"][0]["id"] == independent_root["id"]
            prior = next(row for row in host.request("/v1/sessions") if row["id"] == independent["id"])
            assert prior["root_registered"] and prior["execution_block"] == "root_relocated"
            assert os.path.samefile(prior["cwd"], extra)
            rejects(409, lambda: host.request(independent_route + "/actions", {
                "id": str(uuid.uuid4()), "action": "get_state", "data": {},
            }))
            rejects(409, lambda: host.request("/v1/terminals/resume", {
                "id": str(uuid.uuid4()), "session_id": independent["id"], "rows": 30, "cols": 80,
            }))
            saved = host.request(independent_route + "/saved-history", {"limit": 32})
            assert "Synthetic answer received." in json.dumps(saved["messages"])
            print("PASS: relocating a registered root preserved and protected the original OMP session target")
            assert host.request("/v1/workspaces/" + second["id"], {
                "expected": relocated["revision"], "roots": [{"path": str(primary), "environment": "windows"}],
            }, method="PATCH")["roots"][0]["id"] != independent_root["id"]
            retired = host.request(independent_route + "/events")
            assert retired["root_registered"] is False and retired["attached"] is False
            rejects(409, lambda: host.request(independent_route + "/actions", {
                "id": str(uuid.uuid4()), "action": "get_state", "data": {},
            }))
            saved = host.request(independent_route + "/saved-history", {"limit": 32})
            assert "Synthetic answer received." in json.dumps(saved["messages"])
            assert Path(original).is_file() and extra.is_dir()
            print("PASS: removed root kept its real saved transcript read-only beside a different checkout")
            current = next(row for row in host.request("/v1/workspaces") if row["id"] == workspace["id"])
            replacement = root / "replacement context"
            replacement.mkdir()
            moved_context = host.request("/v1/workspaces/" + current["id"], {
                "expected": current["revision"], "roots": [left, right | {"path": str(replacement)}, folder],
            }, method="PATCH")
            assert host.request(base + "/events")["execution_block"] == "context_changed"
            rejects(409, lambda: send("get_state"))
            assert "Synthetic answer received." in json.dumps(host.request(base + "/saved-history", {"limit": 32}))
            host.request("/v1/workspaces/" + current["id"], {
                "expected": moved_context["revision"], "roots": [left, right, folder],
            }, method="PATCH")
            assert host.request(base + "/events")["execution_block"] is None
            print("PASS: a relocated context root never replaced the session's original context implicitly")
            print("PASS: concurrent actual OMP tool calls, isolated dialogs, one dialog answer, settlement, CLI history, and crash recovery")
        finally:
            if host is not None:
                try:
                    host.close()
                finally:
                    host.kill()
            model.shutdown()
            worker.join()


if __name__ == "__main__":
    main()
