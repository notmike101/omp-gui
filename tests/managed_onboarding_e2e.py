"""Opt-in Windows first-run acceptance against a sealed OMP GUI host executable."""
import argparse
from contextlib import ExitStack
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import uuid

from host_e2e import Host, SyntheticModel, rejects, wait_for


VERSION = "19.3.0"
MODEL_ID = "fixture-model"
SELECTOR = f"omp-gui-custom/{MODEL_ID}"
PROMPT = "Use the ask tool to display the fixture form, then answer."
ANSWER = "Managed onboarding fixture answer"
KEY = "synthetic-managed-onboarding-key"


def install(host):
    # The official package is hundreds of MB. Keep the normal helper's
    # request timeout for the other API calls.
    request = Request(
        host.endpoint["url"] + "/v1/engine/install",
        data=b'{"confirmed":true}',
        headers={"Authorization": "Bearer " + host.endpoint["token"],
                 "Content-Type": "application/json"},
    )
    with urlopen(request, timeout=680) as response:
        assert response.status == 200
        return json.load(response)["engine"]


def run(host_exe, root, model, rollback):
    home = root / "home"
    agent = home / "agent"
    project = root / "workspace with spaces"
    data = root / "gui"
    agent.mkdir(parents=True)
    project.mkdir()
    assert not any(agent.iterdir()) and not data.exists()

    # Use no inherited OMP paths, profile selection, provider auth, or remote binding.
    baseline = {"SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
    env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
    env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
    env.update(PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               TEMP=str(root), TMP=str(root), OMP_GUI_DATA_DIR=str(data),
               PI_CODING_AGENT_DIR=str(agent), PI_NO_TITLE="1", PI_NO_SPOTLIGHT="1")

    with ExitStack() as processes:
        def start():
            host = Host(host_exe, env, root)
            processes.callback(host.kill)
            return host

        host = start()
        status = host.request("/v1/engine")
        assert status["engine"]["source"] == "none", status["engine"]
        assert status["engine"]["path"] is None and status["engine"]["version"] is None
        assert not any(agent.iterdir())
        pinned = status["pinned"]
        assert pinned["version"] == VERSION
        assert pinned["url"] == (
            f"https://github.com/can1357/oh-my-pi/releases/download/v{VERSION}/{pinned['asset']}"
        )
        workspace = host.request("/v1/workspaces", {
            "project": "Synthetic onboarding", "name": "Managed fixture", "paths": [str(project)],
        })
        target = {"workspace_id": workspace["id"], "root_id": workspace["roots"][0]["id"]}
        providers = "/v1/providers?" + urlencode(target)
        rejects(409, lambda: host.request(providers))
        print("Fresh profile empty, no engine detected, workspace registered, providers unavailable", flush=True)

        managed = install(host)
        assert managed["source"] == "app-managed" and managed["version"] == VERSION
        assert managed["error"] is None
        executable = Path(managed["path"]).resolve(strict=True)
        assert executable.parent.parent.samefile(data / "managed-omp")
        assert executable.parent.name == f"v{VERSION}-{pinned['sha256']}"
        assert executable.stat().st_size == pinned["size"]
        with executable.open("rb") as binary:
            assert hashlib.file_digest(binary, "sha256").hexdigest() == pinned["sha256"]
        print(f"Installed and probed {pinned['asset']} {VERSION}; exact size and SHA-256 matched", flush=True)

        empty = host.request(providers)
        assert Path(empty["agent_dir"]).samefile(agent)
        assert empty["models"] == [] and not (agent / "models.yml").exists()
        configured = host.request("/v1/providers/custom", {
            **target, "confirmed": True, "base_url": f"http://127.0.0.1:{model.server_port}/v1",
            "model_id": MODEL_ID, "context_window": 32768, "max_tokens": 1024, "api_key": KEY,
        })
        assert configured["custom_provider_id"] == "omp-gui-custom"
        assert [model["selector"] for model in configured["models"]] == [SELECTOR]
        assert host.request(providers) == configured
        assert KEY not in json.dumps(configured)
        print("Provider catalog began empty; API created the GUI-owned loopback provider", flush=True)

        session = host.request("/v1/sessions", {
            **target, "name": "Managed real-engine transcript", "model": SELECTOR,
        })
        base = f"/v1/sessions/{session['id']}"

        def view():
            return host.request(base + "/events")

        def event(predicate):
            return next((item["event"] for item in view()["events"] if predicate(item["event"])), None)

        def action(kind, payload=None):
            command_id = str(uuid.uuid4())
            assert host.request(base + "/actions", {
                "id": command_id, "action": kind, "data": payload or {},
            })["accepted"]
            return command_id

        def response(command_id):
            reply = wait_for(lambda: event(lambda frame: frame.get("id") == command_id
                             and frame["type"] == "response"), "correlated OMP response")
            assert reply["success"], reply.get("error")
            return reply["data"]

        prompt = action("prompt", {"message": PROMPT})
        dialog = wait_for(lambda: next(iter(view()["pending"]), None), "real OMP form")
        assert dialog["method"] == "form"
        action("extension_ui_response", {"id": dialog["id"], "data": {"answer": ANSWER}})
        settled = wait_for(lambda: event(lambda frame: frame["type"] == "prompt_result"
                           and frame.get("id") == prompt), "prompt result")
        assert settled["status"] == "completed"
        wait_for(lambda: event(lambda frame: frame["type"] == "session_settled"), "session settlement")
        tool = wait_for(lambda: event(lambda frame: frame["type"] == "tool_execution_end"
                       and frame.get("toolName") == "ask"), "ask tool settlement")
        assert not tool.get("isError")
        print("Real OMP prompt completed, ask form answered, and the session settled", flush=True)

        def session_file():
            return next(row["omp_file"] for row in host.request("/v1/sessions")
                        if row["id"] == session["id"])

        path = Path(wait_for(session_file, "canonical OMP transcript registration")).resolve(strict=True)
        assert any(parent.samefile(home) for parent in path.parents)
        assert host.request(base + "/detach", {})["detached"]
        saved = path.read_text(encoding="utf-8")
        assert all(marker in saved for marker in (PROMPT, ANSWER, "Synthetic answer received."))
        assert KEY not in saved
        epoch = host.request("/v1/hello")["epoch"]
        host.close()
        host = start()
        assert host.request("/v1/hello")["epoch"] != epoch
        assert Path(host.request("/v1/engine")["engine"]["path"]).samefile(executable)
        assert Path(session_file()).samefile(path)
        persisted_model = response(action("get_state"))["model"]
        assert persisted_model["provider"] == "omp-gui-custom" and persisted_model["id"] == MODEL_ID
        persisted = json.dumps(response(action("get_messages"))["messages"])
        assert all(marker in persisted for marker in (PROMPT, ANSWER, "Synthetic answer received."))
        assert KEY not in persisted
        assert host.request(base + "/detach", {})["detached"]
        print("Canonical OMP transcript and model selection survived a clean host restart", flush=True)

        before_repair = path.read_bytes()
        host.close()
        executable.write_bytes(b"synthetic damaged managed binary")
        host = start()
        broken = host.request("/v1/engine")["engine"]
        assert broken["source"] == "app-managed" and "SHA-256" in broken["error"]
        rejects(409, lambda: host.request(providers))
        repaired = install(host)
        assert repaired == managed
        with executable.open("rb") as binary:
            assert hashlib.file_digest(binary, "sha256").hexdigest() == pinned["sha256"]
        assert path.read_bytes() == before_repair
        assert KEY not in json.dumps(host.request(providers))
        print("Repaired the damaged managed binary while preserving the canonical transcript and provider",
              flush=True)

        if rollback:
            # A scoped external copy avoids probing or selecting a real user's OMP.
            external = root / "selected installation" / "bin" / "omp.exe"
            external.parent.mkdir(parents=True)
            shutil.copyfile(executable, external)
            (external.parents[1] / "manager.json").write_text('{"name":"Fixture selected manager"}', encoding="utf-8")
            chosen = host.request("/v1/engine/path", {"path": str(external), "confirmed": True})["engine"]
            assert Path(chosen["path"]).samefile(external)
            assert chosen["version"] == VERSION
            assert Path(install(host)["path"]).samefile(executable)
            assert host.request("/v1/engine")["rollback_to_existing"]
            restored = host.request("/v1/engine/rollback", {"confirmed": True})["engine"]
            assert restored["source"] == "configured path" and restored["version"] == VERSION
            assert Path(restored["path"]).samefile(external) and executable.exists()
            print("Selected a disposable external copy, reused the managed pin, and rolled back to the copy", flush=True)

            # OMP's own update command resolves PATH independently of its running file.
            path_install = root / "different PATH installation" / "bin" / "omp.exe"
            path_install.parent.mkdir(parents=True)
            shutil.copyfile(executable, path_install)
            (path_install.parents[1] / "manager.json").write_text('{"name":"Different PATH manager"}', encoding="utf-8")
            host.close()
            env["PATH"] = str(path_install.parent) + os.pathsep + env["PATH"]
            host = start()
            release = host.request("/v1/engine/releases")
            assert release["installed"] == VERSION and not release["probe_error"]
            assert Path(release["path"]).samefile(external)
            owner = release["external_installation"]
            assert Path(owner["resolved_path"]).samefile(external)
            assert owner["owner"] == "Fixture selected manager" and not release.get("external_check")
            external.rename(external.with_suffix(".saved"))
            unavailable = host.request("/v1/engine/releases")
            assert unavailable["installed"] is None and unavailable["probe_error"]
            assert unavailable["external_installation"]["resolved_path"] is None
            for route in ("/v1/engine", "/v1/hello"):
                assert host.request(route)["engine"] == unavailable["engine"]
            rejects(409, lambda: action("get_state"))
            rejects(409, lambda: host.request("/v1/terminals", {
                **target, "id": str(uuid.uuid4()), "shell": "omp", "cols": 80, "rows": 24,
            }))
            assert not view()["attached"] and Path(path_install).is_file()
            print("Release inspection used the selected executable and owner despite another OMP on PATH. New launches refused a removed external executable.", flush=True)
        host.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path, help="sealed Windows omp-host.exe")
    parser.add_argument("--rollback", action="store_true", help="also verify rollback to a disposable external copy")
    location = parser.add_mutually_exclusive_group()
    location.add_argument("--fixture-parent", type=Path, default=Path(r"C:\Users\Public"))
    location.add_argument("--fixture-root", type=Path, help="A new directory retained for an enclosing installer test to verify and remove")
    args = parser.parse_args()
    host_exe = args.host.resolve(strict=True)
    with ExitStack() as fixtures:
        if args.fixture_root:
            scratch = args.fixture_root
            scratch.mkdir()
        else:
            scratch = Path(fixtures.enter_context(tempfile.TemporaryDirectory(prefix="omp-onboarding-", dir=args.fixture_parent)))
        model = fixtures.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel))
        worker = threading.Thread(target=model.serve_forever, daemon=True)
        worker.start()
        try:
            run(host_exe, scratch, model, args.rollback)
        finally:
            model.shutdown()
            worker.join()


if __name__ == "__main__":
    main()
