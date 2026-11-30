"""Windows host acceptance with real OMP and a deterministic loopback model."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid

sys.path.insert(0, str(Path(__file__).parent / "fixtures" / "omp"))
from probe import SyntheticModel


def wait_for(predicate, label, timeout=35):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.12)
    raise AssertionError(f"Timed out waiting for {label}")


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

    def request(self, route, body=None, endpoint=None):
        config = endpoint or self.endpoint
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(config["url"] + route, data, headers={
            "Authorization": "Bearer " + config["token"],
            "Content-Type": "application/json",
        })
        with urllib.request.urlopen(req, timeout=15) as response:
            return json.load(response)

    def close(self):
        if self.process.poll() is None:
            preview = self.request("/v1/shutdown", {})
            ids = [session["id"] for session in preview["affected"]]
            assert self.request("/v1/shutdown", {"confirmed": True, "sessions": ids})["stopping"]
            assert self.process.wait(timeout=15) == 0

    def kill(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=15)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("omp", type=Path)
    args = parser.parse_args()
    executable = args.host.resolve(strict=True)
    omp = args.omp.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-gui-host-e2e-", ignore_cleanup_errors=True) as scratch, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel) as model:
        root = Path(scratch)
        home = root / "home"
        agent = home / "agent"
        agent.mkdir(parents=True)
        primary, extra = root / "workspace Ω" / "repo", root / "extra" / "repo"
        for folder in [primary, extra]:
            folder.mkdir(parents=True)
        (extra / "marker.txt").write_text("Synthetic context root", encoding="utf-8")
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
        worker = threading.Thread(target=model.serve_forever, daemon=True)
        worker.start()
        host = None
        try:
            host = Host(executable, env, root)
            workspace = host.request("/v1/workspaces", {
                "project": "Synthetic", "name": "Unicode", "paths": [str(primary), str(extra)],
            })
            left, right = workspace["roots"]
            session = host.request("/v1/sessions", {
                "workspace_id": workspace["id"], "root_id": left["id"], "name": "Verified native OMP",
                "context_root_ids": [right["id"]],
            })
            base = "/v1/sessions/" + session["id"]
            files = f"/v1/workspaces/{workspace['id']}/roots/{right['id']}/files"
            assert host.request(files + "?path=marker.txt")["text"] == "Synthetic context root"

            def send(kind, data=None, request_id=None):
                request_id = request_id or str(uuid.uuid4())
                return host.request(base + "/actions", {"id": request_id, "action": kind, "data": data or {}})

            def find_event(predicate):
                return next((item["event"] for item in host.request(base + "/events")["events"] if predicate(item["event"])), None)

            first_id = str(uuid.uuid4())
            prompt = {"message": "Use the ask tool to display the fixture form, then answer."}
            assert send("prompt", prompt, first_id)["accepted"]
            dialog = wait_for(lambda: next(iter(host.request(base + "/events")["pending"]), None), "OMP interactive form")
            assert dialog["method"] == "form"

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
            assert send("prompt", prompt, first_id)["duplicate"]
            wait_for(lambda: host.request("/v1/sessions")[0]["omp_file"], "canonical history path")
            assert host.request(base + "/detach", {})["detached"]
            assert host.request(base + "/events")["attached"] is False

            # A direct OMP process can read the canonical history after GUI detach.
            path = Path(host.request("/v1/sessions")[0]["omp_file"])
            assert path.is_file()
            cli = subprocess.run([omp, "--mode", "rpc", "--session", path],
                input='{"type":"get_messages","id":"cli"}\n', cwd=primary, env=env, capture_output=True,
                text=True, encoding="utf-8", timeout=20)
            frames = [json.loads(line) for line in cli.stdout.splitlines() if line.startswith("{")]
            assert any(frame.get("id") == "cli" and frame.get("success") and "Synthetic answer received." in json.dumps(frame)
                       for frame in frames), (cli.returncode, [frame.get("type") for frame in frames])

            # Kill the host while another real OMP turn awaits input. Recovery must never replay it.
            second_id = str(uuid.uuid4())
            try:
                assert send("prompt", prompt, second_id)["accepted"]
            except urllib.error.HTTPError as error:
                header = path.read_text(encoding="utf-8").splitlines()[0]
                raise AssertionError((error.read().decode(), header, str(primary))) from error
            wait_for(lambda: host.request(base + "/events")["pending"], "second form")
            old_epoch = host.request("/v1/hello")["epoch"]
            host.kill()
            host = Host(executable, env, root)
            restored = host.request("/v1/sessions")[0]
            assert restored["status"] == "interrupted"
            assert host.request(base + "/events?epoch=" + old_epoch)["gap"]
            assert send("prompt", prompt, second_id)["duplicate"]
            assert not host.request(base + "/events")["attached"]
            assert send("get_state")["accepted"]
            history = wait_for(lambda: find_event(lambda event: event.get("id") == "host:history"), "resumed OMP history")
            assert history["success"] and "Synthetic answer received." in json.dumps(history)
            print("PASS: actual OMP tool call, one dialog answer, prompt settlement, CLI history, and crash recovery")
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
