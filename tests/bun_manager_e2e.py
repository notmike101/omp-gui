"""Exercise exact-pin updates in a disposable Windows x64 Bun installation."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.request

from host_e2e import Host, rejects

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("bun", type=Path, help="Windows x64 bun.exe, version 1.4.4 or newer")
parser.add_argument("--host", type=Path, help="also exercise the real host's confirmed Bun update")
args = parser.parse_args()
bun = args.bun.resolve(strict=True)
if sys.platform != "win32" or platform.machine().lower() not in {"amd64", "x86_64"}:
    raise SystemExit("This fixture requires Windows x64")

with tempfile.TemporaryDirectory(prefix="omp-bun-manager-fixture-") as scratch:
    root = Path(scratch)
    packages, bins, cache, configs, agent = [root / name for name in ("global", "bin", "cache", "xdg", "omp agent")]
    for path in (packages, bins, cache, configs, agent):
        path.mkdir()
    (packages / "package.json").write_text('{"name":"omp-manager-fixture","private":true}', encoding="utf-8")
    npmrc = configs / "fixture.npmrc"
    npmrc.write_text("", encoding="utf-8")
    agent_marker = agent / "fixture.txt"
    agent_marker.write_text("Preserve synthetic agent data\n", encoding="utf-8")
    agent_before = hashlib.sha256(agent_marker.read_bytes()).digest()
    base = {"SYSTEMROOT", "WINDIR", "COMSPEC", "SYSTEMDRIVE", "PATHEXT"}
    env = {key: value for key, value in os.environ.items() if key.upper() in base}
    env.update(BUN_INSTALL_GLOBAL_DIR=str(packages), BUN_INSTALL_BIN=str(bins),
               BUN_INSTALL_CACHE_DIR=str(cache), XDG_CONFIG_HOME=str(configs),
               NPM_CONFIG_USERCONFIG=str(npmrc), PI_CODING_AGENT_DIR=str(agent),
               TEMP=str(root), TMP=str(root),
               PATH=os.pathsep.join((str(bins), str(bun.parent), str(Path(os.environ["SystemRoot"]) / "System32"))))

    def command(executable, *args, timeout=150):
        return subprocess.run([executable, *args], env=env, cwd=root, capture_output=True,
                              text=True, timeout=timeout, encoding="utf-8", errors="replace")

    runtime = command(bun, "--version", timeout=10)
    version_parts = runtime.stdout.strip().split(".")
    assert (runtime.returncode == 0 and len(version_parts) == 3
            and all(part.isdecimal() for part in version_parts)
            and tuple(map(int, version_parts)) >= (1, 4, 4)), "Use Bun 1.4.4 or newer"
    global_bin = command(bun, "pm", "bin", "-g", timeout=10)
    assert global_bin.returncode == 0 and Path(global_bin.stdout.strip()).samefile(bins), global_bin
    names = ("pi-coding-agent", "pi-natives", "pi-natives-win32-x64")

    def install(version):
        return command(bun, "install", "-g", "--no-cache", "--ignore-scripts", "--registry=https://registry.npmjs.org/",
                       *(f"@oh-my-pi/{name}@{version}" for name in names))

    launcher, sidecar = bins / "omp.exe", bins / "omp.bunx"

    def check(version):
        result = command(launcher, "--version", timeout=15)
        assert result.returncode == 0 and result.stdout.strip() == f"omp/{version}", result
        assert sidecar.is_file()
        for name in names:
            package = packages / "node_modules" / "@oh-my-pi" / name / "package.json"
            assert json.loads(package.read_text(encoding="utf-8"))["version"] == version

    for version in (("19.2.0",) if args.host else ("19.2.0", "19.3.0")):
        result = install(version)
        assert result.returncode == 0, result.stderr[-1600:]
        check(version)
        print(f"PASS isolated Bun-managed launcher reports omp/{version} with a Bun sidecar.", flush=True)
    if args.host:
        env.update(OMP_GUI_DATA_DIR=str(root / "app data"), OMP_GUI_OMP=str(launcher))
        host = Host(args.host.resolve(strict=True), env, root)
        update = "/v1/engine/bun-update"
        try:
            preview = host.request("/v1/engine/releases")["bun_update"]
            assert preview["installed"] == "19.2.0" and preview["target"] == "19.3.0"
            assert Path(preview["launcher"]).samefile(launcher) and Path(preview["manager"]).samefile(bun)
            request = {"confirmation": preview["confirmation"], "confirmed": True}
            rejects(400, lambda: host.request(update, {**request, "confirmed": False}))
            # Changing the sidecar invalidates the one-time preview. A separate
            # recheck is required even if the original launcher is restored.
            original = sidecar.read_bytes()
            sidecar.write_bytes(original + b"\0")
            try:
                rejects(409, lambda: host.request(update, request))
            finally:
                sidecar.write_bytes(original)
            check("19.2.0")
            rejects(409, lambda: host.request(update, request))
            preview = host.request("/v1/engine/releases")["bun_update"]
            request["confirmation"] = preview["confirmation"]
            payload = json.dumps(request).encode()
            url = host.endpoint["url"] + update
            headers = {"Authorization": "Bearer " + host.endpoint["token"], "Content-Type": "application/json"}
            ready = threading.Barrier(2, timeout=10)

            def confirm_update():
                ready.wait()
                try:
                    with urllib.request.urlopen(urllib.request.Request(url, payload, headers), timeout=180) as response:
                        assert json.load(response)["engine"]["version"] == "19.3.0"
                        return response.status
                except urllib.error.HTTPError as error:
                    return error.code

            with ThreadPoolExecutor(max_workers=2) as clients:
                results = list(clients.map(lambda _: confirm_update(), range(2)))
            assert sorted(results) == [200, 409], results
            check("19.3.0")
            rejects(409, lambda: host.request(update, request))
            assert host.request("/v1/engine/releases")["bun_update"] is None
            print("PASS real host reviewed the exact Bun launcher, rejected stale and repeated confirmations, and upgraded to 19.3.0.", flush=True)
            host.close()
        finally:
            host.kill()
    failed = install("0.0.0-omp-gui-absent-fixture")
    assert failed.returncode != 0
    check("19.3.0")
    print("PASS failed exact-version install preserved the pinned Bun launcher.", flush=True)
    rollback = install("19.2.0")
    assert rollback.returncode == 0, rollback.stderr[-1600:]
    check("19.2.0")
    assert hashlib.sha256(agent_marker.read_bytes()).digest() == agent_before
    print("PASS Bun rollback returned the disposable launcher to 19.2.0 and preserved synthetic OMP profile data.", flush=True)
