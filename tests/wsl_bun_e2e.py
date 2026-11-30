"""Verify WSL Bun ownership and host-confirmed updates in a disposable glibc distro."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import urlencode

from host_e2e import Host, rejects


PIN = "19.3.0"
PREVIOUS = "19.2.0"
BIN = "/usr/local/bin"
PACKAGES = ("pi-coding-agent", "pi-natives", "pi-natives-linux-x64")


@contextmanager
def bun_fixture(bun_exe, distro):
    base = ["wsl.exe", "--distribution", distro]

    def guest(*args, data=None, timeout=30, env=None):
        return subprocess.run([*base, "--exec", *args], input=data, env=env,
                              capture_output=True, timeout=timeout, check=True).stdout.decode("utf-8")

    assert guest("id", "-u").strip() == "0", "Use a disposable distro whose default user is root"
    assert guest("uname", "-m").strip() == "x86_64" and guest("getconf", "GNU_LIBC_VERSION").startswith("glibc ")
    for name in ("omp", "bun"):
        guest("/bin/sh", "-c", 'test ! -e "$1" && test ! -L "$1" && ! command -v "$2" >/dev/null',
              "fixture", f"{BIN}/{name}", name)

    home = guest("mktemp", "-d", "/var/tmp/omp-bun-XXXXXXXX").strip()
    assert re.fullmatch(r"/var/tmp/omp-bun-[A-Za-z0-9]{8}", home)
    fixture_env = {
        "BUN_INSTALL_GLOBAL_DIR": home + "/global", "BUN_INSTALL_BIN": BIN,
        "BUN_INSTALL_CACHE_DIR": home + "/cache", "XDG_CONFIG_HOME": home + "/config",
        "NPM_CONFIG_USERCONFIG": home + "/config/npmrc", "PI_CODING_AGENT_DIR": home + "/agent",
    }
    env = {key: value for key, value in os.environ.items()
           if key.upper() in {"SYSTEMROOT", "WINDIR", "COMSPEC", "SYSTEMDRIVE", "PATH", "PATHEXT", "TEMP", "TMP"}}
    env.update(fixture_env, WSLENV=":".join(f"{name}/u" for name in fixture_env))
    package_dir = f"{home}/global/node_modules/@oh-my-pi/pi-coding-agent"
    marker = home + "/agent/fixture.txt"

    def verify(version):
        assert guest("omp", "--version", env=env).strip() == f"omp/{version}"
        for package in PACKAGES:
            manifest = guest("cat", "--", f"{home}/global/node_modules/@oh-my-pi/{package}/package.json")
            assert json.loads(manifest)["version"] == version
        assert guest("cat", "--", marker) == "Keep this synthetic OMP profile\n"

    def install(version):
        guest("bun", "install", "-g", "--no-cache", "--ignore-scripts",
              "--registry=https://registry.npmjs.org/",
              *(f"@oh-my-pi/{name}@{version}" for name in PACKAGES), env=env, timeout=180)
        verify(version)

    try:
        guest("mkdir", "--", *(home + "/" + name for name in ("global", "cache", "config", "agent", "workspace", "other")))
        put = 'umask 077; cat > "$1" && chmod 700 "$1"'
        guest("/bin/sh", "-c", put, "fixture", home + "/bun.real", data=bun_exe.read_bytes())
        wrapper = b'''#!/bin/sh
dir=$(dirname -- "$(readlink -f -- "$0")")
if [ "$1" = install ] && [ -f "$dir/fail-install" ]; then exit 42; fi
exec "$dir/bun.real" "$@"
'''
        guest("/bin/sh", "-c", put, "fixture", home + "/bun", data=wrapper)
        guest("ln", "-sT", "--", home + "/bun", BIN + "/bun")
        guest("touch", "--", fixture_env["NPM_CONFIG_USERCONFIG"])
        guest("/bin/sh", "-c", 'printf "%s\\n" "$2" > "$1"', "fixture", marker, "Keep this synthetic OMP profile")
        assert guest("bun", "--version", env=env).strip() == "1.4.4"
        install(PREVIOUS)
        yield home, env, guest, install, verify
    finally:
        for name, target in (("omp", package_dir + "/"), ("bun", home + "/bun")):
            guest("/bin/sh", "-c", 'if [ -L "$1" ]; then case "$(readlink -f -- "$1")" in "$2"*) rm -- "$1";; esac; fi',
                  "fixture", f"{BIN}/{name}", target)
        assert guest("readlink", "-f", "--", home).strip() == home
        guest("rm", "-rf", "--", home)


def exercise(host_exe, bun_exe, distro):
    base = ["wsl.exe", "--distribution", distro]

    @contextmanager
    def launch(scratch, name, variables):
        host = Host(host_exe, {**variables, "OMP_GUI_DATA_DIR": str(scratch / name)}, scratch)
        try:
            yield host
        finally:
            try:
                host.close()
            finally:
                host.kill()

    with bun_fixture(bun_exe, distro) as (home, env, guest, install, verify):
        def releases(host, name="WSL Bun"):
            workspace = host.request("/v1/workspaces", {"project": "Fixture", "name": name, "roots": [
                {"path": home + "/workspace", "environment": f"wsl:{distro}"},
            ]})
            scope = {"workspace_id": workspace["id"], "root_id": workspace["roots"][0]["id"]}
            path = "/v1/engine/releases?" + urlencode(scope)
            return scope, path, host.request(path)

        entry = guest("readlink", "-f", "--", BIN + "/omp").strip()
        assert entry.startswith(home + "/global/node_modules/@oh-my-pi/pi-coding-agent/"), entry
        with tempfile.TemporaryDirectory(prefix="omp-wsl-bun-host-") as temp:
            scratch = Path(temp)
            with launch(scratch, "mismatched", {**env, "BUN_INSTALL_GLOBAL_DIR": home + "/other"}) as host:
                _, _, status = releases(host)
                assert status["installed"] == PREVIOUS
                assert status["external_installation"]["owner"] is None, status["external_installation"]
                assert status["bun_update"] is None
            with launch(scratch, "bound", env) as host:
                scope, route, status = releases(host)
                assert status["installed"] == PREVIOUS
                info = status["external_installation"]
                assert info["owner"] == "Bun" and info["manager_path"] == home + "/bun", info
                assert info["launcher_path"] == BIN + "/omp" and info["resolved_path"] == entry, info
                assert f"@oh-my-pi/pi-natives-linux-x64@{PIN}" in info["remediation"], info
                print("PASS WSL release check bound the launcher to the original Bun tree and rejected a mismatched tree.", flush=True)
                endpoint = "/v1/engine/bun-update"
                review = status["bun_update"]
                assert review["environment"] == f"wsl:{distro}" and review["target"] == PIN, review
                assert review["packages_dir"] == home + "/global/node_modules", review
                assert review["packages"] == [f"@oh-my-pi/{name}@{PIN}" for name in PACKAGES]
                mutation = {"confirmed": True, "confirmation": review["confirmation"], **scope}
                rejects(400, lambda: host.request(endpoint, {**mutation, "confirmed": False}))
                other, _, _ = releases(host, "Other WSL workspace")
                rejects(409, lambda: host.request(endpoint, {**mutation, **other}))
                verify(PREVIOUS)
                guard = 'exec 9<"$1" && flock -n 9 && printf "locked\n" && read -r release'
                with subprocess.Popen([*base, "--exec", "timeout", "30", "/bin/sh", "-c", guard,
                                       "fixture", home + "/global"],
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE) as lock:
                    assert lock.stdout.readline() == b"locked\n"
                    try:
                        token = host.request(route)["bun_update"]["confirmation"]
                        rejects(409, lambda: host.request(endpoint, {**mutation, "confirmation": token}))
                        assert host.request(route)["installed"] == PREVIOUS
                    finally:
                        lock.communicate(b"release\n", timeout=10)
                assert lock.returncode == 0
                token = host.request(route)["bun_update"]["confirmation"]
                result = host.request(endpoint, {**mutation, "confirmation": token})
                assert result["engine"]["version"] == PIN and result["engine"]["environment"] == f"wsl:{distro}", result
                rejects(409, lambda: host.request(endpoint, {**mutation, "confirmation": token}))
                verify(PIN)
                refreshed = host.request(route)
                assert refreshed["installed"] == PIN and refreshed["probe_error"] is None, refreshed
                assert refreshed["external_installation"]["resolved_path"] == entry
                print("PASS host-confirmed WSL Bun update rejected wrong scope, lock contention and replay, then updated in place.", flush=True)
                install(PREVIOUS)
                guest("touch", "--", home + "/fail-install")
                retry = host.request(route)["bun_update"]["confirmation"]
                rejects(409, lambda: host.request(endpoint, {**mutation, "confirmation": retry}))
                assert "needs verification" in host.request(route)["probe_error"]
            with launch(scratch, "bound", env) as host:
                assert "needs verification" in host.request(route)["probe_error"]
                verify(PREVIOUS)
                guest("rm", "--", home + "/fail-install")
                install(PIN)
                recovered = host.request(route)
                assert recovered["installed"] == PIN and recovered["probe_error"] is None, recovered
                print("PASS WSL update failure survived host restart and cleared after a verified original-manager repair.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("bun", type=Path, help="Verified Bun 1.4.4 Linux x64 glibc executable on Windows")
    parser.add_argument("distro", help="Disposable x64 glibc distro with no OMP or Bun on PATH")
    args = parser.parse_args()
    exercise(args.host.resolve(strict=True), args.bun.resolve(strict=True), args.distro)
