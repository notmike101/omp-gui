"""Run the ignored engine test with a clean OMP profile and a synthetic local model."""

import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading


class SyntheticModel(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        if self.path != "/fixture-catalog/models":
            self.send_error(404)
            return
        if self.headers.get("Authorization") or self.headers.get("api-key"):
            self.send_error(401)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"object": "list", "data": [{"id": "fixture-model", "object": "model"}]}).encode())

    def do_POST(self):
        assert self.path in ("/v1/chat/completions", "/fixture-catalog/chat/completions")
        if self.path == "/fixture-catalog/chat/completions" and (self.headers.get("Authorization") or self.headers.get("api-key")):
            self.send_error(401)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["model"] == "fixture-model"
        messages = request["messages"]
        latest_user = next(
            (i for i in range(len(messages) - 1, -1, -1) if messages[i]["role"] == "user"),
            -1,
        )
        answered = any(message["role"] == "tool" for message in messages[latest_user + 1:])
        offers_ask = any(
            tool["function"]["name"] == "ask" for tool in request.get("tools", [])
        )
        if answered or not offers_ask:
            delta = {"role": "assistant", "content": "Synthetic answer received."}
            reason = "stop"
        else:
            controls = '<label>Fixture answer<input name="answer"></label>'
            prompt = json.dumps(messages[latest_user]["content"]) if latest_user >= 0 else ""
            if "Android handoff fixture" in prompt:
                controls = (
                    '<label>Fixture answer<input name="answer" required pattern="Android handoff fixture"></label>'
                    '<label>Fixture scope<input name="scope" readonly value="Synthetic Android workspace"></label>'
                    '<label>Fixture limit<input name="limit" type="number" required min="1" max="5"></label>'
                )
            elif "native pattern fixture" in prompt:
                controls = (r'<label>Code<input name="code" value="1AZ" '
                            r'pattern="[\p{ASCII}&amp;&amp;\p{Letter}]{2}" required></label>')
            delta = {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0, "id": f"call_fixture_{latest_user}", "type": "function",
                    "function": {
                        "name": "ask",
                        "arguments": json.dumps({
                            "html": f"<form>{controls}</form>",
                        }),
                    },
                }],
            }
            reason = "tool_calls"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if any("Android stream probe" in json.dumps(m.get("content")) for m in messages[-2:] if m["role"] == "user"):
            import time
            for i in range(60):
                chunk = {"index": 0, "delta": {"content": f"Stream{i} "}, "finish_reason": None}
                self.wfile.write(("data: " + json.dumps({"choices": [chunk]}) + "\n\n").encode())
                self.wfile.flush()
                time.sleep(0.3)
            delta, reason = {}, "stop"
        for choice in (
            {"index": 0, "delta": delta, "finish_reason": None},
            {"index": 0, "delta": {}, "finish_reason": reason},
        ):
            event = {
                "id": "fixture-completion", "object": "chat.completion.chunk", "created": 1,
                "model": "fixture-model", "choices": [choice],
            }
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("omp", type=Path, help="path to the OMP 19.3.0 executable")
    parser.add_argument("test", type=Path, help="compiled Rust test executable")
    parser.add_argument("--test-name", default="probe_pinned_omp", help="exact Rust test name")
    args = parser.parse_args()
    omp = args.omp.resolve(strict=True)
    test = args.test.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="omp-stdio-probe-") as scratch, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), SyntheticModel) as model:
        root = Path(scratch)
        for folder in ("home", "profile", "primary", "extra root"):
            (root / folder).mkdir()
        (root / "profile" / "config.yml").write_text("autoResume: true\n", encoding="utf-8")
        (root / "extra root" / "fixture.txt").write_text("Synthetic context.\n", encoding="utf-8")
        (root / "profile" / "models.yml").write_text(
            f"""providers:
  fixture:
    baseUrl: http://127.0.0.1:{model.server_port}/v1
    api: openai-completions
    apiKey: SYNTHETIC_MODEL_KEY
    models:
      - id: fixture-model
        name: Fixture Model
        contextWindow: 32768
        maxTokens: 1024
""", encoding="utf-8",
        )
        baseline = {"SYSTEMROOT", "WINDIR", "PATH", "TEMP", "TMP", "COMSPEC", "PATHEXT", "SYSTEMDRIVE"}
        env = {key: value for key, value in os.environ.items() if key.upper() in baseline}
        home = str(root / "home")
        env.update(
            HOME=home, USERPROFILE=home, APPDATA=home, LOCALAPPDATA=home,
            XDG_CONFIG_HOME=home, XDG_CACHE_HOME=home, XDG_DATA_HOME=home, XDG_STATE_HOME=home,
            PI_CODING_AGENT_DIR=str(root / "profile"), NO_COLOR="1",
            SYNTHETIC_MODEL_KEY="fixture-only", OMP_PROBE_EXE=str(omp), OMP_PROBE_ROOT=str(root),
        )
        version = subprocess.check_output([omp, "--version"], cwd=root, env=env, text=True, timeout=15)
        if version.strip() != "omp/19.3.0":
            raise SystemExit(f"Expected omp/19.3.0, got {version.strip()}")
        thread = threading.Thread(target=model.serve_forever, daemon=True)
        thread.start()
        try:
            subprocess.run(
                [test, "--ignored", "--exact", args.test_name, "--nocapture"],
                cwd=root / "primary", env=env, check=True, timeout=90,
            )
        finally:
            model.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
