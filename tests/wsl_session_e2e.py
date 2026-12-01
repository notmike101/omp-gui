"""Run the real OMP session acceptance in an explicitly named disposable WSL distro."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path, PurePosixPath
import queue
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlencode, urlsplit
from urllib.request import ProxyHandler, Request, build_opener
import uuid

sys.dont_write_bytecode = True
from checkouts_e2e import connect, editor_fixture
from host_e2e import wait_for

VERSION = "19.3.0"
MODEL = "fixture/fixture-model"
ANSWER = "Synthetic answer received."
PROMPT = "Use the ask tool to display the WSL fixture form, then answer."
MODEL_SOURCE = Path(__file__).resolve().parent / "fixtures/omp/probe.py"
ECHO_SOURCE = Path(__file__).resolve().parent / "fixtures/mcp_echo.py"
OAUTH_SOURCE = Path(__file__).resolve().parent / "fixtures/mcp_oauth.py"
PROVIDER_OAUTH_SOURCE = OAUTH_SOURCE.parent / "omp/provider-oauth.ts"
PLUGIN_SOURCE = Path(__file__).resolve().parent / "fixtures/omp/fixture-tui.ts"
MCP_SERVER = "wsl-fixture"
MCP_OAUTH_SERVER = "wsl-oauth-fixture"

MODEL_SERVER = """
import http.server
import io
import json
from pathlib import Path
import runpy
import sys
import threading

handler = runpy.run_path(sys.argv[1])["SyntheticModel"]
requests = Path(sys.argv[2])

class RecordedModel(handler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        request = json.loads(body)
        messages = request["messages"]
        prompt_index = next((index for index in range(len(messages) - 1, -1, -1)
                             if messages[index]["role"] == "user"
                             and "Use the ask tool to display the WSL fixture form"
                             in json.dumps(messages[index])), -1)
        kind = "auxiliary"
        if any(m["role"] == "user" and "Synthetic login check" in json.dumps(m) for m in messages):
            if self.headers.get("Authorization") != "Bearer fixture-access-1":
                self.send_error(401)
                return
            kind = "authenticated-provider"
        if prompt_index >= 0:
            kind = "tool-result" if any(m["role"] == "tool" for m in messages[prompt_index + 1:]) else "tool-request"
        self.rfile = io.BytesIO(body)
        super().do_POST()
        with requests.open("a", encoding="utf-8") as log:
            log.write(kind + "\\n")

with http.server.ThreadingHTTPServer(("127.0.0.1", 0), RecordedModel) as server:
    def stop_on_input():
        sys.stdin.readline()
        server.shutdown()

    deadline = threading.Timer(240, server.shutdown)
    deadline.daemon = True
    deadline.start()
    threading.Thread(target=stop_on_input, daemon=True).start()
    print(server.server_port, flush=True)
    server.serve_forever()
    deadline.cancel()
"""


def guest_args(distro, *command):
    return ["wsl.exe", "--distribution", distro, "--cd", "/", "--exec", *command]


def cleanup_windows_fixture(directory):
    def removed():
        try:
            directory.cleanup()
            return True
        except PermissionError:
            return False

    # A WSL or ConPTY helper can briefly retain a profile handle after the host has exited.
    wait_for(removed, "Windows WSL fixture cleanup", timeout=15)


def launcher(fixture, executable):
    return f"""#!/bin/sh
set -eu
fixture={shlex.quote(fixture)}
if [ "${{1:-}}" = --mode ] && [ "${{2:-}}" = rpc-ui ]; then
    printf '%s\\n' engine-start "$@" >> "$fixture/launches"
fi
exec /usr/bin/env -i PATH="$fixture/bin:$PATH" HOME="$fixture/home" \\
    XDG_CONFIG_HOME="$fixture/home" XDG_CACHE_HOME="$fixture/home" \\
    XDG_DATA_HOME="$fixture/home" XDG_STATE_HOME="$fixture/home" \\
    PI_CODING_AGENT_DIR="$fixture/agent" NO_COLOR=1 PI_NO_TITLE=1 PI_NO_SPOTLIGHT=1 \\
    {shlex.quote(executable)} "$@"
"""


def models(port):
    return f"""providers:
  fixture:
    baseUrl: http://127.0.0.1:{port}/v1
    api: openai-completions
    apiKey: fixture-only
    models:
      - id: fixture-model
        name: Fixture Model
        contextWindow: 32768
        maxTokens: 1024
"""


@contextmanager
def model_server(command):
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               text=True, encoding="utf-8")
    ready = queue.Queue()
    reader = threading.Thread(target=lambda: ready.put(process.stdout.readline()), daemon=True)
    reader.start()
    try:
        try:
            line = ready.get(timeout=15).strip()
        except queue.Empty as error:
            raise RuntimeError("Synthetic model startup timed out") from error
        assert line.isascii() and line.isdecimal() and 0 < int(line) <= 65535, (
            "Synthetic model did not report a loopback port", line,
        )
        yield int(line)
    finally:
        if process.poll() is None:
            try:
                process.stdin.close()
                process.wait(timeout=8)
            except (OSError, subprocess.TimeoutExpired):
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=8)
        reader.join(timeout=2)
        if not reader.is_alive():
            process.stdout.close()


@contextmanager
def host_process(executable, scratch, env, data):
    # A prior host leaves host.json behind. Wait for the restarted host's new endpoint.
    (data / "host.json").unlink(missing_ok=True)
    process = subprocess.Popen([executable], cwd=scratch, env=env)
    try:
        request = connect(process, data)
        yield request
        preview = request("/v1/shutdown", {})
        assert request("/v1/shutdown", {
            "confirmed": True,
            "sessions": [row["id"] for row in preview["affected"]],
            "terminals": [row["id"] for row in preview["terminals"]],
        })["stopping"]
        assert process.wait(timeout=15) == 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=15)


def action(request, base, kind, data=None):
    identifier = str(uuid.uuid4())
    assert request(base + "/actions", {
        "id": identifier, "action": kind, "data": data or {},
    })["accepted"]
    return identifier


def event(request, base, predicate):
    return next((row["event"] for row in request(base + "/events")["events"]
                 if predicate(row["event"])), None)


def session_row(request, identifier):
    return next(row for row in request("/v1/sessions") if row["id"] == identifier)


def terminal_smoke(request, scope, repo, distro):
    record = request("/v1/terminals", {"id": str(uuid.uuid4()), **scope,
                     "shell": "wsl", "cols": 180, "rows": 30})
    assert record["cwd"] == repo
    assert record["environment"] == f"wsl:{distro}" and record["shell"] == "wsl"
    route = "/v1/terminals/" + record["id"]
    cursor, output = 0, bytearray()
    answered = False

    def poll():
        nonlocal cursor, answered
        page = request(f"{route}?after={cursor}")
        assert not page["gap"], page
        cursor = page["cursor"]
        output.extend(page["bytes"])
        if not answered and b"\x1b[6n" in output:
            request(route + "/input", {"text": "\x1b[1;1R"})
            answered = True
        return page

    poll()
    probe = (Path(__file__).resolve().parent / "fixtures/terminal_mouse.py").read_text(encoding="utf-8")
    request(route + "/input", {"text": "python3 -c " + shlex.quote(f"exec({probe!r})") + "\r"})

    def saw(frame):
        poll()
        return frame in output

    wait_for(lambda: saw(b"MOUSE ready"), "WSL mouse tracking announcement")
    assert b"\x1b[?1002h" in output and b"\x1b[?1006h" in output
    request(route + "/input", {"bytes": list(b"\x1b[<0;4;3M\x1b[<32;5;3M\x1b[<0;5;3m\x1b[<64;5;3M")})
    wait_for(lambda: saw(b"MOUSE wheel 5 3"), "WSL mouse input")
    for frame in (b"MOUSE press 4 3", b"MOUSE motion 5 3", b"MOUSE release 5 3"):
        assert frame in output
    wait_for(lambda: saw(b"\x1b[?1006l"), "WSL mouse tracking reset")

    request(route + "/input", {
        "text": 'printf "%s%s:%s\\n" OMP_WSL_ TERMINAL_OK "$(pwd -P)"; exit 0\r',
    })

    def finished():
        page = poll()
        return page if page["closed"] and page["exit_code"] is not None else None

    assert wait_for(finished, "WSL terminal exit")["exit_code"] == 0
    assert ("OMP_WSL_TERMINAL_OK:" + repo).encode() in output, bytes(output[-1000:])
    assert request(route, method="DELETE")["closed"]
    print("PASS WSL terminal SGR mouse, keyboard input, canonical cwd, exit and removal", flush=True)


def fresh_omp_terminal(request, scope):
    spec = {**scope, "id": str(uuid.uuid4()), "shell": "omp", "model": MODEL, "cols": 140, "rows": 32}
    request("/v1/terminals", {**spec, "shell": "wsl"}, status=400)
    terminal = request("/v1/terminals", spec)
    route = "/v1/terminals/" + terminal["id"]
    cursor, screen, answered = 0, bytearray(), False

    def poll():
        nonlocal cursor, answered
        page = request(f"{route}?after={cursor}")
        cursor = page["cursor"]
        screen.extend(page["bytes"])
        if not page["closed"] and not answered and b"\x1b[6n" in screen:
            request(route + "/input", {"text": "\x1b[1;1R"})
            answered = True
        return page

    try:
        assert terminal.get("model") == MODEL and terminal["session_id"] is None, terminal
        assert request("/v1/terminals", spec) == terminal
        request("/v1/terminals", {**spec, "model": "fixture/another"}, status=409)
        try:
            wait_for(lambda: poll() and answered and (b"Fixture Model" in screen or b"fixture-model" in screen),
                     "fresh OMP terminal model")
        except AssertionError as error:
            visible = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", screen)
            raise AssertionError(visible[-1600:].decode("utf-8", errors="replace")) from error
        request(route + "/input", {"text": "/mcp help\r"})
        wait_for(lambda: poll() and b"/mcp reauth" in screen, "fresh OMP terminal command")
        assert ANSWER.encode() not in screen
        request(route + "/input", {"text": "/quit\r"})
        assert wait_for(lambda: (page := poll())["closed"] and page, "exit new OMP terminal")["exit_code"] == 0
    finally:
        if not poll()["closed"]:
            request(route + "/terminate", {"confirmed": True})
            wait_for(lambda: poll()["closed"], "stop fresh terminal")
        assert request(route, method="DELETE")["closed"]
    print("PASS new WSL OMP terminal used the selected model and accepted a command independently", flush=True)


def provider_oauth(request, scope, linux, fixture, repo, selected):
    spec = {**scope, "id": str(uuid.uuid4()), "cols": 140, "rows": 32}
    endpoint = "/v1/terminals/provider-login"
    route = ""
    cursor, screen, answered = 0, bytearray(), False

    def poll():
        nonlocal cursor, answered
        page = request(f"{route}?after={cursor}")
        cursor = page["cursor"]
        screen.extend(page["bytes"])
        if not page["closed"] and not answered and b"\x1b[6n" in screen:
            request(route + "/input", {"text": "\x1b[1;1R"})
            answered = True
        return page

    def choice_prompt():
        page = poll()
        visible = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", screen)
        assert not page["closed"], visible[-2400:].decode("utf-8", errors="replace")
        if b"Enter number" in visible:
            choice = re.search(rb"(\d+)\. Fixture Loopback Login", visible)
            assert choice, visible[-2400:].decode("utf-8", errors="replace")
            return choice

    def close_terminal():
        if not poll()["closed"]:
            request(route + "/terminate", {"confirmed": True})
            wait_for(lambda: poll()["closed"], "stop provider OAuth terminal")
        assert request(route, method="DELETE")["closed"]

    def sign_in(targeted=False):
        nonlocal route, cursor, screen, answered
        payload = {**spec, "id": str(uuid.uuid4())}
        if targeted:
            payload.update(provider="fixture-oauth", expected_path=repo,
                           expected_environment=scope_environment)
            request(endpoint, {**payload, "provider": "--help"}, status=400)
            request(endpoint, {**payload, "expected_path": fixture}, status=409)
        terminal = request(endpoint, payload)
        assert terminal["shell"] == "omp-login" and terminal["session_id"] is None
        assert request(endpoint, payload) == terminal
        if targeted:
            assert terminal["provider"] == "fixture-oauth"
            request(endpoint, {**payload, "provider": "another-fixture"}, status=409)
        else:
            assert "provider" not in terminal
        route = "/v1/terminals/" + terminal["id"]
        cursor, screen, answered = 0, bytearray(), False
        try:
            if not targeted:
                choice = wait_for(choice_prompt, "provider chooser")
                request(route + "/input", {"text": choice[1].decode() + "\r"})
            result = wait_for(lambda: (page := poll())["closed"] and page, "provider OAuth completion")
            assert result["exit_code"] == 0 and b"Credentials saved to" in screen
            assert b"fixture-access-" not in screen
            if targeted:
                assert b"Select a provider:" not in screen
                print("PASS targeted WSL provider sign-in skipped the chooser and saved a new OAuth grant", flush=True)
        except AssertionError as error:
            raise AssertionError(f"{error}: {bytes(screen[-2400:])!r}") from error
        finally:
            close_terminal()

    sign_in()

    try:
        inference = linux("/bin/sh", "-c", 'cd -- "$1"; shift; exec "$@"', "fixture", repo, selected,
                          "--model", "fixture-oauth/fixture-model", "--no-session", "--tools", "read",
                          "-p", "Synthetic login check")
    except subprocess.CalledProcessError as error:
        raise AssertionError(error.stderr.decode("utf-8", errors="replace")) from error
    assert ANSWER in inference
    assert "authenticated-provider" in linux("cat", "--", fixture + "/model requests").splitlines()
    print("PASS WSL provider sign-in stored a loopback OAuth grant consumed by a new OMP process", flush=True)

    terminal = request("/v1/terminals", {**spec, "id": str(uuid.uuid4()), "shell": "omp", "model": MODEL})
    route = "/v1/terminals/" + terminal["id"]
    cursor, screen, answered = 0, bytearray(), False
    try:
        wait_for(lambda: poll() and answered and (b"Fixture Model" in screen or b"fixture-model" in screen),
                 "OMP terminal for provider logout")
        request(route + "/input", {"text": "/logout fixture-oauth\r"})
        wait_for(lambda: poll() and b"account to log out" in screen, "OMP account picker")
        request(route + "/input", {"text": "\r"})
        wait_for(lambda: poll() and b"Credential removed from" in screen, "OMP credential removal")
    except AssertionError as error:
        visible = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", screen)
        raise AssertionError(f"{error}: {visible[-2400:].decode('utf-8', errors='replace')}") from error
    finally:
        close_terminal()

    # This launcher confines credential export to the disposable test profile.
    stored = json.loads(linux(selected, "auth", "export"))
    assert not any(row["provider"] == "fixture-oauth" for row in stored["credentials"])
    print("PASS WSL OMP account picker removed the credential from the guest profile", flush=True)

    scope_environment = terminal["environment"]
    sign_in(targeted=True)
    account_route = "/v1/providers/accounts"
    catalog = request(account_route, {**scope, "action": "providers"})["providers"]
    provider, = [item for item in catalog if item["id"] == "fixture-oauth"]
    assert provider["authenticated"] and provider["available"], provider
    listing = {**scope, "action": "list", "provider": "fixture-oauth"}
    account, = request(account_route, listing)["accounts"]
    assert set(account) == {"credentialId", "label", "type", "active", "revision"}, account
    assert account["type"] == "oauth" and "fixture-access-" not in json.dumps(account)
    removal = {**listing, "action": "remove", "credential_id": account["credentialId"], "confirmed": True,
               "expected_path": repo, "expected_environment": terminal["environment"], "revision": account["revision"]}
    request(account_route, {**removal, "confirmed": False}, status=400)
    request(account_route, {**removal, "expected_path": fixture}, status=409)
    alternate = fixture + "/alternate-agent"
    linux("cp", "-a", "--", fixture + "/agent", alternate)
    launch_script = linux("cat", "--", selected)

    def write_launcher(content):
        linux("/bin/sh", "-c", 'cat > "$1"', "fixture", selected, payload=content)

    try:
        write_launcher(launch_script.replace('PI_CODING_AGENT_DIR="$fixture/agent"',
                                             'PI_CODING_AGENT_DIR="$fixture/alternate-agent"'))
        other, = request(account_route, listing)["accounts"]
        assert other["credentialId"] == account["credentialId"] and other["revision"] != account["revision"], other
        request(account_route, removal, status=409)
        assert len(request(account_route, listing)["accounts"]) == 1
    finally:
        write_launcher(launch_script)
    assert request(account_route, removal) == {"removed": True, "still_authenticated": False, "disconnect_failed": False}
    assert request(account_route, listing) == {"accounts": []}
    request(account_route, removal, status=409)
    print("PASS private provider API preserved a matching account in another WSL profile and removed the reviewed one", flush=True)


def mcp_oauth(request, session, management, repo, linux, fixture, port):
    name = MCP_OAUTH_SERVER
    origin = f"http://127.0.0.1:{port}"

    def observe():
        return json.loads(linux("/usr/bin/python3", "-c",
            "import sys,urllib.request; print(urllib.request.urlopen(sys.argv[1],timeout=3).read().decode())",
            origin + "/observations"))

    callback = observe()["callback_port"]
    definition = {"type": "http", "url": origin + "/mcp", "oauth": {
        "clientId": "omp-oauth-fixture", "scope": "fixture:read",
        "redirectUri": f"http://127.0.0.1:{callback}/omp-fixture-callback",
    }}
    config = {"scope": "project", "kind": "mcp", "key": name, "confirmed": True}
    assert request(management + "/config", {**config, "value": definition}) == {"ok": True}
    path = repo + "/.omp/mcp.json"
    original = linux("cat", "--", path)
    assert observe()["grants"] == 0
    terminal = request("/v1/terminals/resume", {
        "session_id": session["id"], "id": str(uuid.uuid4()), "cols": 160, "rows": 36,
    })
    route = "/v1/terminals/" + terminal["id"]
    cursor, screen, answered = 0, bytearray(), False

    def poll():
        nonlocal cursor, answered
        page = request(f"{route}?after={cursor}")
        cursor = page["cursor"]
        screen.extend(page["bytes"])
        if not answered and b"\x1b[6n" in screen:
            request(route + "/input", {"text": "\x1b[1;1R"})
            answered = True
        return page

    def command(text, expected):
        offset = len(screen)
        request(route + "/input", {"text": text + "\r"})
        try:
            wait_for(lambda: poll() and expected in screen[offset:], text, timeout=20)
        except AssertionError as error:
            # Never include the authorization URL or its state in failure logs.
            markers = (b"Failed to reauthorize", b"Server connection succeeded", b"not found",
                       b"Reauthorizing", b"Waiting for authorization", b"Authorization completed",
                       b"oauth", b"401", b"authorize", b"Reauthorized")
            observed = [marker.decode() for marker in markers if marker in screen[offset:]]
            raise AssertionError(f"{text} did not finish, {observe()}, output markers {observed}") from error

    try:
        wait_for(lambda: poll() and answered and ANSWER.encode() in screen,
                 "saved OMP history in OAuth fixture terminal", timeout=20)
        command("/mcp list", name.encode())
        for grants in (1, 2):
            command(f"/mcp reauth {name}", f'Reauthorized "{name}"'.encode())
            snapshot = observe()
            assert snapshot["grants"] == grants and snapshot["authenticated_lists"] >= grants
            assert linux("cat", "--", path) == original
        command(f"/mcp unauth {name}", f'Cleared auth for "{name}"'.encode())
        lists = observe()["authenticated_lists"]
        command(f"/mcp test {name}", b"401")
        assert observe()["authenticated_lists"] == lists and observe()["grants"] == 2
        assert json.loads(linux("cat", "--", path))["mcpServers"][name] == definition
        assert linux("test", "!", "-e", fixture + "/agent/mcp.json") == ""
        request(route + "/input", {"text": "/quit\r"})
        assert wait_for(lambda: (page := poll())["closed"] and page, "exit OAuth terminal")["exit_code"] == 0
    finally:
        if not poll()["closed"]:
            request(route + "/terminate", {"confirmed": True})
            wait_for(lambda: poll()["closed"], "stop OAuth fixture terminal")
        assert request(route, method="DELETE")["closed"]
    print("PASS WSL OMP OAuth authorization, PKCE exchange, credential rotation and removal", flush=True)


def exercise(executable, scratch, env, data, linux, distro, fixture, selected, repo, port, terminal, managed, upgrade,
             oauth_port, test_provider_oauth):
    with host_process(executable, scratch, env, data) as request:
        windows = request("/v1/engine")["engine"]
        assert windows["environment"] == "windows"
        assert Path(windows["path"]) == Path(env["OMP_GUI_OMP"])
        if Path(env["OMP_GUI_OMP"]).is_file():
            assert windows["version"] == VERSION and windows["error"] is None
        else:
            assert windows["error"], windows
        workspace = request("/v1/workspaces", {
            "project": "Fixture", "name": "WSL session",
            "roots": [{"path": fixture + "/source alias", "environment": "wsl:" + distro}],
        })
        root, = workspace["roots"]
        assert root["path"] == repo and root["environment"] == "wsl:" + distro
        scope = {"workspace_id": workspace["id"], "root_id": root["id"]}
        engine_route = "/v1/engine?" + urlencode(scope)
        if upgrade:
            legacy = request(engine_route)["engine"]
            assert legacy["path"] == "omp" and legacy["version"] == "19.2.0" and legacy["error"]
            managed_engine = request("/v1/engine/install", {**scope, "confirmed": True})["engine"]
            assert managed_engine["source"] == "app-managed"
            assert managed_engine["environment"] == legacy["environment"]
            assert managed_engine["version"] == VERSION and managed_engine["error"] is None
            assert request(engine_route)["engine"] == managed_engine
            assert request("/v1/engine")["engine"] == windows
            assert linux("omp", "--version").strip() == "omp/19.2.0"
            upgraded = request("/v1/sessions", {**scope, "name": "WSL managed upgrade fixture", "model": MODEL})
            upgraded_route = "/v1/sessions/" + upgraded["id"]
            snapshot = action(request, upgraded_route, "get_state")
            reply = wait_for(lambda: event(request, upgraded_route, lambda frame:
                             frame.get("id") == snapshot and frame["type"] == "response"),
                             "new RPC session on the managed Linux engine")
            assert reply["success"] and reply["data"]["sessionId"]
            assert linux("/bin/sh", "-c",
                         'for path in /proc/[0-9]*/exe; do '
                         '[ "$(readlink -- "$path" 2>/dev/null)" = "$1" ] && { echo yes; exit; }; '
                         'done', "fixture", managed_engine["path"]).strip() == "yes"
            rejected = request("/v1/engine/rollback", {**scope, "confirmed": True}, status=409)
            assert "19.2.0" in rejected["error"]
            assert request(engine_route)["engine"] == managed_engine
            assert request(upgraded_route + "/events")["attached"]
            assert request(upgraded_route + "/detach", {})["detached"]
            print("PASS WSL 19.2.0 switched to managed 19.3.0; incompatible rollback was rejected",
                  flush=True)
        chosen = request("/v1/engine/path", {**scope, "path": selected, "confirmed": True})["engine"]
        assert chosen["path"] == selected and chosen["environment"] == "wsl:" + distro
        assert chosen["version"] == VERSION and chosen["error"] is None
        assert request(engine_route)["engine"] == chosen
        assert request("/v1/engine")["engine"] == windows
        if test_provider_oauth:
            provider_oauth(request, scope, linux, fixture, repo, selected)
            return
        releases = request("/v1/engine/releases?" + urlencode(scope))
        assert releases["environment"] == "wsl:" + distro and releases["installed"] == VERSION
        assert releases["external_installation"]["resolved_path"] == selected
        assert releases["external_installation"]["owner"] == "Guest fixture manager"
        assert not releases.get("external_check")

        provider_route = "/v1/providers/custom"
        catalog_route = "/v1/providers?" + urlencode(scope)
        baseline = request(catalog_route)
        custom = "omp-gui-custom/fixture-model"
        configuration = fixture + "/agent/models.yml"
        keys = ("synthetic-wsl-initial", "synthetic-wsl-rotated")
        for credential in keys:
            saved = request(provider_route, {
                **scope, "confirmed": True, "base_url": f"http://127.0.0.1:{port}/v1",
                "model_id": "fixture-model", "context_window": 32768, "max_tokens": 1024,
                "api_key": credential,
            })
            assert any(model["selector"] == custom for model in saved["models"])
            assert all(key not in json.dumps(saved) for key in keys)
            assert credential in linux("cat", "--", configuration)
        assert keys[0] not in linux("cat", "--", configuration)
        assert request("/v1/providers/check", {**scope, "confirmed": True, "model": custom}) == {
            "ok": True, "model": custom,
        }
        removed = request(provider_route, {**scope, "confirmed": True}, method="DELETE")
        assert removed == baseline and request(catalog_route) == baseline
        assert all(key not in linux("cat", "--", configuration) for key in keys)
        print("PASS WSL provider create, rotate, check and removal returned the original guest catalog", flush=True)

        saved = request(provider_route, {
            **scope, "confirmed": True, "base_url": f"http://127.0.0.1:{port}/fixture-catalog",
            "no_auth": True, "discover_models": True,
        })
        assert saved["custom"]["model_id"] == "" and saved["custom"]["context_window"] is None, saved
        assert request(catalog_route)["custom"] == saved["custom"]
        assert custom in {model["selector"] for model in saved["models"]}, saved
        assert request("/v1/providers/check", {**scope, "confirmed": True, "model": custom}) == {
            "ok": True, "model": custom,
        }
        assert request(provider_route, {**scope, "confirmed": True}, method="DELETE") == baseline
        assert "x-omp-gui-custom-owner" not in linux("cat", "--", configuration)
        print("PASS WSL opened the configured /models catalog and used a discovered model without a fallback or API key", flush=True)

        if managed:
            alternate = fixture + "/slow engine"
            started, release = fixture + "/probe started", fixture + "/release probe"
            script = (f"#!/bin/sh\nset -eu\n: > {shlex.quote(started)}\n"
                      f"until [ -e {shlex.quote(release)} ]; do sleep 0.1; done\n"
                      f"exec {shlex.quote(selected)} \"$@\"\n")
            linux("/bin/sh", "-c", 'cat > "$1" && chmod 700 "$1"', "fixture", alternate, payload=script)
            workspace_route = "/v1/workspaces/" + workspace["id"]
            with ThreadPoolExecutor(max_workers=1) as pool:
                pending = pool.submit(request, "/v1/engine/path",
                                      {**scope, "confirmed": True, "path": alternate}, status=409)
                try:
                    wait_for(lambda: linux("/bin/sh", "-c", 'test -f "$1" && echo yes || :',
                                           "fixture", started).strip() == "yes", "WSL version probe began")
                    tracked = request("/v1/engine/change")["change"]
                    assert tracked["environment"] == "wsl:" + distro and tracked["state"] == "running"
                    request("/v1/engine/path", {**scope, "confirmed": True, "path": selected}, status=409)
                    relocated = request(workspace_route, {"expected": workspace["revision"],
                                         "roots": [{"id": root["id"], "path": str(scratch), "environment": "windows"}]},
                                        method="PATCH")
                finally:
                    linux("touch", "--", release)
                assert "moved" in pending.result()["error"]
                failed = request("/v1/engine/change")["change"]
                assert failed["id"] == tracked["id"] and failed["state"] == "failed"
                assert "moved" in failed["error"]
            request(workspace_route, {"expected": relocated["revision"], "roots": [root]}, method="PATCH")
            assert request(engine_route)["engine"] == chosen
            print("PASS concurrent WSL mutations and a stale workspace root were rejected", flush=True)

            linux("rm", "--", started, release)
            endpoint = json.loads((data / "host.json").read_text(encoding="utf-8"))
            address = urlsplit(endpoint["url"])
            connection = HTTPConnection(address.hostname, address.port, timeout=5)
            tracked_request = {**scope, "confirmed": True, "path": alternate, "request_id": str(uuid.uuid4())}
            try:
                connection.request("POST", "/v1/engine/path", json.dumps(tracked_request), {
                    "Authorization": "Bearer " + endpoint["token"], "Content-Type": "application/json",
                })
                wait_for(lambda: linux("/bin/sh", "-c", 'test -f "$1" && echo yes || :',
                                       "fixture", started).strip() == "yes", "detached WSL version probe")
                connection.close()
                tracked = request("/v1/engine/change")["change"]
                assert tracked["id"] == tracked_request["request_id"] and tracked["state"] == "running"
                preview = request("/v1/shutdown", {"confirmed": True, "sessions": [], "terminals": []})
                assert not preview["stopping"] and preview["engine_change"] == tracked
                request("/v1/engine/path", tracked_request, status=409)
            finally:
                connection.close()
                linux("touch", "--", release)

            def completed_change():
                report = request("/v1/engine/change")["change"]
                assert report["id"] == tracked_request["request_id"]
                assert report["state"] != "failed", report
                return report["state"] == "completed"

            wait_for(completed_change, "detached WSL selection completed")
            assert request(engine_route)["engine"]["path"] == alternate
            assert request("/v1/engine/path", {**scope, "confirmed": True, "path": selected})["engine"] == chosen
            assert request("/v1/engine/path", tracked_request)["engine"]["path"] == alternate
            assert request(engine_route)["engine"] == chosen
            assert request("/v1/shutdown", {})["engine_change"] is None
            print("PASS shutdown waited for the disconnected WSL change, and retries replayed its result", flush=True)

        root_route = f"/v1/workspaces/{workspace['id']}/roots/{root['id']}"
        review = request(root_route + "/review")
        assert review["branch"] == "fixture" and not review["staged"]
        assert any(row["path"] == "marker.txt" and row["worktree"] == "M"
                   for row in review["files"])
        patch = request(root_route + "/review/file?path=marker.txt")["diff"]
        assert "-baseline fixture" in patch and "+changed fixture" in patch
        preview = request(root_route + "/files?path=marker.txt")
        assert preview["text"] == "changed fixture\n"
        assert preview["omp_mention"] == f'@"{repo}/marker.txt"'
        assert request(root_route + "/editor", {"path": "marker.txt", "line": 7})["opened"]
        editor_result = Path(env["OMP_GUI_EDITOR_RESULT"])
        wait_for(editor_result.is_file, "WSL editor probe output")
        switch, destination = editor_result.read_text(encoding="utf-8").splitlines()
        file, separator, line = destination.rpartition(":")
        expected = Path(f"//wsl.localhost/{distro}{repo}/marker.txt")
        assert switch == "--goto" and separator and line == "7"
        assert Path(file).is_absolute() and Path(file).samefile(expected)
        print("PASS WSL UNC preview and editor launch with one qualified file-and-line argument", flush=True)

        management = root_route + "/management"

        def plugin_edit(action_name, target="fixture-plugin@fixture-market", plugin_scope="project"):
            assert request(management + "/plugin", {
                "action": action_name, "target": target, "scope": plugin_scope, "confirmed": True,
            }) == {"ok": True}

        def installed_plugins():
            return request(management)["plugins"]["marketplace"]

        def plugin_commands():
            check = action(request, base, "get_commands")
            result = wait_for(lambda: event(request, base, lambda item:
                              item["type"] == "response" and item.get("id") == check), "guest commands")
            assert result["success"], result
            return {command["name"] for command in result["data"]["commands"]}

        plugin_edit("marketplace_add", "./marketplace", "user")
        plugin_edit("install")
        plugin, = installed_plugins()
        assert plugin["scope"] == "project" and plugin["entries"][0].get("enabled", True) is True
        plugin_edit("disable")
        assert not installed_plugins()[0]["entries"][0]["enabled"]
        plugin_edit("enable")
        assert installed_plugins()[0]["entries"][0].get("enabled", True) is True

        def mcp_config(value):
            assert request(management + "/config", {
                "scope": "project", "kind": "mcp", "key": MCP_SERVER, "value": value, "confirmed": True,
            }) == {"ok": True}

        def echo_sources():
            return [(source, server) for source in request(management)["mcp"]
                    for server in source["servers"] if server["name"] == MCP_SERVER]

        trace = fixture + "/mcp requests"
        mcp_config({"type": "stdio", "command": "/usr/bin/python3", "args": [fixture + "/mcp echo.py", trace]})
        (source, server), = echo_sources()
        assert source["scope"] == "project" and source["path"] == repo + "/.omp/mcp.json"
        assert source["editable"] and server["enabled"]
        assert linux("/bin/sh", "-c", 'test ! -e "$1" && test ! -e "$2" && echo yes',
                     "fixture", trace, fixture + "/agent/mcp.json").strip() == "yes"
        resource = {"scope": "project", "kind": "template", "name": "wsl-verify.md"}
        assert request(management + "/resource", {**resource, "content": "Synthetic WSL template\n",
                                                   "confirmed": True}) == {"ok": True}
        saved_resource = request(management + "?" + urlencode(resource))
        assert saved_resource["content"] == "Synthetic WSL template\n"
        request(management + "/resource", {**resource, "content": "Stale fixture edit",
                                            "revision": "0" * 64, "confirmed": True}, status=409)
        assert request(management + "?" + urlencode(resource)) == saved_resource
        assert request(management + "/resource", {**resource, "content": None, "confirmed": True,
                                                   "revision": saved_resource["revision"]}) == {"ok": True}

        session = request("/v1/sessions", {**scope, "name": "WSL prompt and resume", "model": MODEL})
        base = "/v1/sessions/" + session["id"]
        prompt = action(request, base, "prompt", {"message": PROMPT + "\n" + preview["omp_mention"]})
        dialog = wait_for(lambda: next(iter(request(base + "/events")["pending"]), None),
                          "real OMP fixture form")
        assert dialog["method"] == "form"
        mention = wait_for(lambda: event(request, base, lambda item: item.get("type") == "message_end"
                                         and item.get("message", {}).get("role") == "fileMention"),
                           "OMP expanded a Linux-path file reference")
        referenced, = mention["message"]["files"]
        assert "changed fixture" in referenced["content"]
        if managed:
            request("/v1/engine/path", {**scope, "confirmed": True, "path": fixture + "/missing omp"}, status=409)
            assert request(engine_route)["engine"] == chosen
            activation = request("/v1/engine/install", {**scope, "confirmed": True})["engine"]
            assert activation["source"] == "app-managed" and activation["version"] == VERSION
            assert activation["environment"] == "wsl:" + distro and activation["path"] != selected
            assert request(engine_route)["engine"] == activation and request("/v1/engine")["engine"] == windows
            assert request(base + "/events")["pending"][0]["id"] == dialog["id"]
            assert request("/v1/engine/rollback", {**scope, "confirmed": True})["engine"] == chosen
            assert request(engine_route)["engine"] == chosen
            assert request(base + "/events")["pending"][0]["id"] == dialog["id"]
            print("PASS live WSL failure, managed activation and rollback left the existing OMP turn attached",
                  flush=True)
        action(request, base, "extension_ui_response",
               {"id": dialog["id"], "data": {"answer": "WSL fixture"}})
        result = wait_for(lambda: event(request, base, lambda item:
                          item["type"] == "prompt_result" and item.get("id") == prompt),
                          "correlated OMP prompt result")
        assert result["status"] == "completed", result
        wait_for(lambda: event(request, base, lambda item: item["type"] == "session_settled"),
                 "OMP session settlement")
        assert "fixture-tui" in plugin_commands()
        check = action(request, base, "mcp_check", {"server": MCP_SERVER})
        checked = wait_for(lambda: event(request, base, lambda item:
                           item["type"] == "response" and item.get("id") == check), "guest MCP connection")
        assert checked["success"] and checked["data"]["status"] == "connected"
        assert checked["data"]["tools"] == ["echo"]
        calls = [json.loads(line)["method"] for line in linux("cat", "--", trace).splitlines()]
        assert "initialize" in calls and "tools/list" in calls

        def settled_history():
            row = session_row(request, session["id"])
            return row["omp_file"] if row["status"] == "idle" else None

        history = wait_for(settled_history, "settled canonical history")
        assert PurePosixPath(history).is_relative_to(PurePosixPath(fixture) / "agent")
        assert history.endswith(".jsonl") and linux("readlink", "-f", "--", history).strip() == history
        records = [json.loads(line) for line in linux("head", "-n", "2", "--", history).splitlines()]
        # OMP can reserve a title record before the canonical session header.
        header = records[1] if records[0]["type"] == "title" else records[0]
        assert header["type"] == "session" and header["cwd"] == repo and header["id"], (
            f"OMP recorded working directory {header.get('cwd')!r}, expected {repo!r}")
        assert request(base + "/detach", {})["detached"]
        assert not request(base + "/events")["attached"]
        if oauth_port:
            mcp_oauth(request, session, management, repo, linux, fixture, oauth_port)
        plugin_edit("uninstall")
        plugin_edit("marketplace_remove", "fixture-market", "user")
        assert not installed_plugins()
        mcp_config({"enabled": False})
        (_, disabled), = echo_sources()
        assert not disabled["enabled"]
        disabled_trace = linux("cat", "--", trace)
        def completed_requests():
            rows = linux("cat", "--", fixture + "/model requests").splitlines()
            return rows if "tool-result" in rows else None

        count = wait_for(completed_requests, "recorded guest session requests")
        assert [kind for kind in count if kind != "auxiliary"] == ["tool-request", "tool-result"], count
        print("PASS exact WSL OMP selection, Linux Git review, real prompt and settlement", flush=True)

    with host_process(executable, scratch, env, data) as request:
        assert request("/v1/engine")["engine"] == windows
        assert request(engine_route)["engine"] == chosen
        assert session_row(request, session["id"])["omp_file"] == history
        identifier = action(request, base, "get_state")
        state = wait_for(lambda: event(request, base, lambda item:
                         item["type"] == "response" and item.get("id") == identifier),
                         "resumed OMP state")
        assert state["success"] and state["data"]["sessionId"] == header["id"]
        assert state["data"]["sessionFile"] == history
        assert "fixture-tui" not in plugin_commands()
        print("PASS WSL project plugin lifecycle and live extension command discovery", flush=True)
        assert all(not tool["name"].endswith("_echo") for tool in state["data"]["dumpTools"])
        assert linux("cat", "--", trace) == disabled_trace
        if oauth_port:
            check = action(request, base, "mcp_check", {"server": MCP_OAUTH_SERVER})
            checked = wait_for(lambda: event(request, base, lambda item:
                item.get("command") == "mcp_check" and item.get("id") == check), "structured MCP authentication failure")
            result = checked["data"]
            assert checked["success"] and result["status"] == "authentication_failed", result
            assert result["reauth_command"] == f"/mcp reauth {MCP_OAUTH_SERVER}"
            assert set(result) == {"status", "message", "server", "reauth_command"}
            assert not any(row["event"]["type"] == "command_output"
                           for row in request(base + "/events")["events"])
            assert request(management + "/config", {
                "scope": "project", "kind": "mcp", "key": MCP_OAUTH_SERVER, "value": None, "confirmed": True,
            }) == {"ok": True}
            print("PASS WSL MCP check classified HTTP 401 without publishing raw OAuth diagnostics", flush=True)
        mcp_config(None)
        assert not echo_sources()
        print("PASS WSL project template revisions and scoped MCP lifecycle with a real guest connection", flush=True)
        restored = wait_for(lambda: event(request, base, lambda item:
                            item["type"] == "response" and item.get("id") == "host:history"),
                            "resumed OMP transcript")
        messages = json.dumps(restored["data"]["messages"])
        assert restored["success"] and PROMPT in messages and ANSWER in messages
        assert session_row(request, session["id"])["omp_file"] == history
        assert linux("cat", "--", fixture + "/model requests").splitlines() == count
        launches = linux("cat", "--", fixture + "/launches").splitlines()
        assert launches.count("engine-start") == 2 and f"--session={history}" in launches, launches
        assert request(base + "/detach", {})["detached"]
        print("PASS host restart resumed the same canonical OMP ID, file and transcript without replay",
              flush=True)
        if terminal:
            terminal_smoke(request, scope, repo, distro)
            fresh_omp_terminal(request, scope)
        prior = next(row for row in request("/v1/workspaces") if row["id"] == workspace["id"])
        relocated = request("/v1/workspaces/" + workspace["id"], {
            "expected": prior["revision"],
            "roots": [{"id": root["id"], "path": str(scratch), "environment": "windows"}],
        }, method="PATCH")
        assert relocated["roots"][0]["id"] == root["id"]
        retained = session_row(request, session["id"])
        assert retained["cwd"] == repo and retained["environment"] == "wsl:" + distro
        assert retained["root_registered"] and retained["execution_block"] == "root_relocated"
        rejected = request(base + "/actions", {"id": str(uuid.uuid4()), "action": "get_state", "data": {}}, status=409)
        assert "original root" in rejected["error"]
        saved = request(base + "/saved-history", {"limit": 32})
        assert ANSWER in json.dumps(saved["messages"])
        assert retained["omp_file"] == history
        print("PASS WSL history kept its Linux cwd and transcript after the root was relocated to Windows", flush=True)


def local_check():
    distro = "Disposable distro with spaces"
    guest = "/tmp/fixture profile/omp's binary"
    assert guest_args(distro, guest, "--session=/tmp/history & one.jsonl") == [
        "wsl.exe", "--distribution", distro, "--cd", "/", "--exec",
        guest, "--session=/tmp/history & one.jsonl",
    ]
    assert shlex.split(launcher("/tmp/fixture & data", guest).splitlines()[2][len("fixture="):]) == [
        "/tmp/fixture & data",
    ]
    assert shlex.split(launcher("/tmp/fixture & data", guest).splitlines()[-1]) == [guest, "$@"]
    with tempfile.TemporaryDirectory(prefix="omp-wsl-fixture-check-") as scratch:
        log = Path(scratch) / "requests"
        opener = build_opener(ProxyHandler({}))
        with model_server([sys.executable, "-u", "-c", MODEL_SERVER, str(MODEL_SOURCE), str(log)]) as port:
            assert f"http://127.0.0.1:{port}/v1" in models(port)
            payload = {"model": "fixture-model", "messages": [{"role": "user", "content": PROMPT}],
                       "tools": [{"function": {"name": "ask"}}]}
            for expected in ("call_fixture_0", ANSWER):
                query = Request(f"http://127.0.0.1:{port}/v1/chat/completions",
                                data=json.dumps(payload).encode(),
                                headers={"Content-Type": "application/json"})
                with opener.open(query, timeout=5) as response:
                    assert expected in response.read().decode()
                payload["messages"].append({"role": "tool", "content": "fixture"})
            assert wait_for(lambda: log.exists() and len(log.read_text().splitlines()) == 2,
                            "two synthetic completions", timeout=5)
    print("PASS local fixture argument preprocessing and synthetic model tool/answer responses")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path, nargs="?")
    parser.add_argument("distro", nargs="?", help="Explicitly named disposable WSL distro")
    parser.add_argument("--linux-omp", default="/usr/local/bin/omp", help="Pinned Linux OMP path in the distro")
    parser.add_argument("--managed", action="store_true", help="activate the pinned managed WSL engine and roll back")
    parser.add_argument("--upgrade-from-19-2", action="store_true",
                        help="start with official OMP 19.2.0 on the disposable distro's PATH")
    parser.add_argument("--windows-omp", type=Path, help="Optional independent native OMP executable")
    parser.add_argument("--terminal", action="store_true")
    oauth = parser.add_mutually_exclusive_group()
    oauth.add_argument("--mcp-oauth", action="store_true", help="also test MCP OAuth with a guest loopback issuer")
    oauth.add_argument("--provider-oauth", action="store_true", help="test provider sign-in with a guest loopback issuer")
    parser.add_argument("--check", action="store_true", help="Validate fixture preparation locally without WSL")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Run with Python assertions enabled")
    if args.check:
        local_check()
        return
    if os.name != "nt" or not args.host or not args.distro:
        parser.error("Provide a Windows host executable and a named disposable WSL distro")
    if args.distro.strip() != args.distro or args.distro.startswith("-") or any(
            ord(char) < 32 for char in args.distro):
        parser.error("Provide the exact registered distro name")
    if not args.linux_omp.startswith("/") or args.linux_omp.startswith("//") or (
            any(ord(char) < 32 for char in args.linux_omp)):
        parser.error("--linux-omp must be an absolute Linux path")
    host = args.host.resolve(strict=True)
    native = args.windows_omp.resolve(strict=True) if args.windows_omp else None

    def linux(*command, payload=None, timeout=20):
        # Text-mode stdin on Windows can turn the Linux launcher shebang into CRLF.
        result = subprocess.run(guest_args(args.distro, *command), timeout=timeout, check=True,
                                input=None if payload is None else payload.encode("utf-8"),
                                capture_output=True)
        return result.stdout.decode("utf-8")

    try:
        linux("/bin/true", timeout=8)
    except subprocess.TimeoutExpired:
        raise SystemExit(f"BLOCKED: WSL launch in {args.distro!r} timed out after 8 seconds")

    fixture = linux("mktemp", "-d", "/tmp/omp-session-XXXXXXXX").strip()
    assert re.fullmatch(r"/tmp/omp-session-[A-Za-z0-9]{8}", fixture), fixture
    assert linux("readlink", "-f", "--", fixture).strip() == fixture
    try:
        repo, selected = fixture + "/repo & space", fixture + "/selected install/bin/selected OMP"
        linux("mkdir", "--", repo, fixture + "/home", fixture + "/agent")
        linux("mkdir", "-p", "--", fixture + "/selected install/bin")
        linux("ln", "-s", "--", repo, fixture + "/source alias")

        def put(path, text):
            linux("/bin/sh", "-c", 'umask 077; cat > "$1"', "fixture", path, payload=text)

        put(selected, launcher(fixture, args.linux_omp))
        put(fixture + "/selected install/manager.json", '{"name":"Guest fixture manager"}')
        linux("chmod", "700", selected)
        assert linux(selected, "--version").strip() == "omp/" + VERSION
        put(fixture + "/model.py", MODEL_SOURCE.read_text(encoding="utf-8"))
        put(fixture + "/mcp echo.py", ECHO_SOURCE.read_text(encoding="utf-8"))
        market = repo + "/marketplace"
        linux("mkdir", "-p", "--", market + "/.omp-plugin", market + "/package")
        put(market + "/.omp-plugin/marketplace.json", json.dumps({
            "name": "fixture-market", "owner": {"name": "Fixture"},
            "plugins": [{"name": "fixture-plugin", "source": "./package", "version": "1.0.0"}],
        }))
        put(market + "/package/package.json", json.dumps({
            "name": "fixture-plugin", "version": "1.0.0", "omp": {"extensions": ["./index.ts"]},
        }))
        put(market + "/package/index.ts", PLUGIN_SOURCE.read_text(encoding="utf-8"))

        def git(*command):
            return linux("/usr/bin/env", "-i", "PATH=/usr/bin:/bin", "HOME=" + fixture + "/home",
                         "GIT_CONFIG_NOSYSTEM=1", "GIT_AUTHOR_NAME=Fixture",
                         "GIT_AUTHOR_EMAIL=fixture@example.invalid", "GIT_COMMITTER_NAME=Fixture",
                         "GIT_COMMITTER_EMAIL=fixture@example.invalid",
                         "git", "-C", repo, "-c", "commit.gpgSign=false", *command)

        git("init", "--initial-branch=fixture", "--template=")
        put(repo + "/marker.txt", "baseline fixture\n")
        git("add", "--", "marker.txt")
        git("commit", "-m", "Synthetic WSL checkout")
        put(repo + "/marker.txt", "changed fixture\n")

        model_command = guest_args(args.distro, "python3", "-u", "-c", MODEL_SERVER,
                                   fixture + "/model.py", fixture + "/model requests")
        with ExitStack() as stack:
            temp = tempfile.TemporaryDirectory(prefix="omp-wsl-session-")
            stack.callback(cleanup_windows_fixture, temp)
            port = stack.enter_context(model_server(model_command))
            oauth_port = None
            if args.mcp_oauth or args.provider_oauth:
                program = fixture + "/mcp-oauth.py"
                put(program, OAUTH_SOURCE.read_text(encoding="utf-8"))
                oauth_port = stack.enter_context(model_server(guest_args(args.distro, "/usr/bin/python3", "-u", program)))
                linux("mkdir", "--", fixture + "/bin")
                put(fixture + "/bin/xdg-open",
                    f'#!/bin/sh\nexec /usr/bin/python3 {shlex.quote(program)} http://127.0.0.1:{oauth_port} "$1"\n')
                linux("chmod", "700", fixture + "/bin/xdg-open")
            if args.provider_oauth:
                observation = linux("/usr/bin/python3", "-c",
                                    "from urllib.request import urlopen; print(urlopen(__import__('sys').argv[1]).read().decode())",
                                    f"http://127.0.0.1:{oauth_port}/observations")
                extension = PROVIDER_OAUTH_SOURCE.read_text(encoding="utf-8")
                extension = extension.replace("__ISSUER_ORIGIN__", f"http://127.0.0.1:{oauth_port}")
                extension = extension.replace("__MODEL_ORIGIN__", f"http://127.0.0.1:{port}")
                extension = extension.replace("__CALLBACK_PORT__", str(json.loads(observation)["callback_port"]))
                linux("mkdir", "--", fixture + "/agent/extensions")
                put(fixture + "/agent/extensions/provider-oauth.ts", extension)
            put(fixture + "/agent/models.yml", models(port))
            scratch = Path(temp.name).resolve()
            home, data = scratch / "home", scratch / "app data"
            home.mkdir()
            baseline = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
            env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
            env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
            env.update(TEMP=temp.name, TMP=temp.name, OMP_GUI_DATA_DIR=str(data),
                       OMP_GUI_OMP=str(native or scratch / "unavailable Windows OMP.exe"))
            if args.upgrade_from_19_2:
                env.update(WSLENV="PI_CODING_AGENT_DIR/u", PI_CODING_AGENT_DIR=fixture + "/agent")
            env.update(OMP_GUI_EDITOR=str(editor_fixture(scratch)),
                       OMP_GUI_EDITOR_RESULT=str(scratch / "editor-args.txt"))
            executable = shutil.copy2(host, scratch / "omp-host.exe")
            exercise(executable, scratch, env, data, linux, args.distro, fixture, selected, repo,
                     port, args.terminal, args.managed, args.upgrade_from_19_2,
                     oauth_port if args.mcp_oauth else None, args.provider_oauth)
    finally:
        assert linux("readlink", "-f", "--", fixture).strip() == fixture
        linux("rm", "-rf", "--", fixture)


if __name__ == "__main__":
    main()
