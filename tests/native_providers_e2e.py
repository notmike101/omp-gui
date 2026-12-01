"""Drive the packaged OMP GUI with UI Automation on an inactive Win32 desktop."""

import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import uuid

import pywintypes
import win32con
import win32event
import win32gui
import win32process
import win32service

from host_e2e import Host, SyntheticModel, wait_for


def input_desktop_name():
    current = win32service.OpenInputDesktop(0, False, 1)
    try:
        return win32service.GetUserObjectInformation(current, 2)
    finally:
        current.CloseDesktop()


def launch(application, args, name, cwd, env):
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = name
    process, thread, pid, _ = win32process.CreateProcess(
        str(application), subprocess.list2cmdline([str(application), *args]), None, None,
        False, win32con.CREATE_NO_WINDOW, env, str(cwd), startup,
    )
    thread.Close()
    return process, pid


def find_window(desktop, pid):
    try:
        windows = desktop.EnumDesktopWindows()
    except pywintypes.error as error:
        if error.winerror != 0:
            raise
        return None
    return next((int(hwnd) for hwnd in windows if win32process.GetWindowThreadProcessId(hwnd)[1] == pid
                 and win32gui.GetWindowText(hwnd) == "OMP GUI"), None)


def close_process(process):
    if win32process.GetExitCodeProcess(process) == win32con.STILL_ACTIVE:
        win32process.TerminateProcess(process, 1)
        win32event.WaitForSingleObject(process, 5000)
    process.Close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path, help="packaged omp-gui.exe beside omp-host.exe")
    parser.add_argument("omp", type=Path, help="pinned upstream Windows OMP executable")
    args = parser.parse_args()
    exe, omp = args.desktop.resolve(strict=True), args.omp.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-native-provider-", ignore_cleanup_errors=True) as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel) as model:
        scratch = Path(tmp)
        workspace = scratch / "Provider acceptance workspace"
        agent = scratch / "home" / "agent"
        agent.mkdir(parents=True)
        workspace.mkdir()
        (agent / "models.yml").write_text(json.dumps({"providers": {"fixture": {
            "baseUrl": f"http://127.0.0.1:{model.server_port}/v1", "api": "openai-completions",
            "apiKey": "unused-fixture", "models": [{"id": "fixture-model", "name": "Fixture Model",
                                                    "contextWindow": 8192, "maxTokens": 1024}],
        }}}), encoding="utf-8")
        env = {key: value for key, value in os.environ.items() if key.upper() in {
            "SYSTEMROOT", "WINDIR", "PATH", "TEMP", "TMP", "COMSPEC", "PATHEXT", "SYSTEMDRIVE",
        }}
        env.update({key: str(agent.parent) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        env.update(PI_CODING_AGENT_DIR=str(agent), OMP_GUI_DATA_DIR=str(scratch / "gui"), OMP_GUI_OMP=str(omp))
        env["GIT_CONFIG_NOSYSTEM"] = "1"
        powershell = Path(env["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        review_file = workspace / "review fixture.txt"
        review_file.write_text("Original fixture line\n", encoding="utf-8")
        for arguments in (["init", "--template="], ["add", "--", review_file.name],
                          ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                           "commit", "--no-gpg-sign", "-m", "Synthetic baseline"]):
            subprocess.run(["git", *arguments], cwd=workspace, env=env, check=True,
                           capture_output=True, timeout=15)
        review_file.write_text("Modified fixture line\n", encoding="utf-8")
        credentials = scratch / "synthetic-credentials.json"
        credentials.write_text(json.dumps({"version": 1, "credentials": [{
            "provider": "fixture-native-account", "credential": {"type": "api_key", "key": "fixture-disposable"},
        }]}), encoding="utf-8")
        subprocess.run([omp, "auth", "import", credentials], cwd=workspace, env=env,
                       check=True, capture_output=True, timeout=15)
        threading.Thread(target=model.serve_forever, daemon=True).start()
        original_input = input_desktop_name()
        name = "OmpGuiAcceptance-" + uuid.uuid4().hex
        desktop = win32service.CreateDesktop(name, 0, 0x01ff, None)
        host = None
        try:
            assert input_desktop_name() == original_input and original_input != name
            host = Host(exe.with_name("omp-host.exe"), env, workspace)
            created = host.request("/v1/workspaces", {"project": "Native acceptance", "name": "Synthetic workspace",
                                                       "paths": [str(workspace)]})
            scope = {"workspace_id": created["id"], "root_id": created["roots"][0]["id"]}
            account_query = {**scope, "action": "list", "provider": "fixture-native-account"}
            account, = host.request("/v1/providers/accounts", account_query)["accounts"]
            process, pid = launch(exe, [], name, workspace, env)
            try:
                hwnd = wait_for(lambda: find_window(desktop, pid), "native window on inactive Win32 desktop")
                output = scratch / "uia-result.txt"
                script = Path(__file__).resolve().parent / "fixtures/native_providers.ps1"
                worker, _ = launch(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                    "-File", str(script), "-Window", str(hwnd), "-BaseUrl", f"http://127.0.0.1:{model.server_port}/fixture-catalog",
                    "-AccountLabel", account["label"], "-ReviewFile", review_file.name,
                    "-OutputFile", str(output)], name, workspace, env)
                try:
                    assert win32event.WaitForSingleObject(worker, 120000) == win32con.WAIT_OBJECT_0, "UI Automation timed out"
                    result = output.read_text(encoding="utf-8-sig").strip()
                    assert win32process.GetExitCodeProcess(worker) == 0, result
                    print(result, flush=True)
                finally:
                    close_process(worker)
                assert host.request("/v1/providers/accounts", account_query) == {"accounts": []}
                assert review_file.read_text(encoding="utf-8") == "Modified fixture line\n"
                assert input_desktop_name() == original_input
                win32gui.PostMessage(hwnd, win32con.WM_CLOSE, 0, 0)
                assert win32event.WaitForSingleObject(process, 10000) == win32con.WAIT_OBJECT_0
            finally:
                close_process(process)
        finally:
            if host is not None:
                try:
                    host.close()
                finally:
                    host.kill()
            desktop.CloseDesktop()
            model.shutdown()


if __name__ == "__main__":
    main()
