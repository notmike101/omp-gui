"""Exercise real host review and search against synthetic Windows checkouts."""

import _winapi
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from urllib.parse import urlencode

sys.dont_write_bytecode = True
from checkouts_e2e import connect


def exercise(request, route, other, repo, git):
    review = route + "/review"

    def file(path, status=200):
        return request(review + "/file?" + urlencode({"path": path}), status=status)

    def mutate(kind, path, token, status=200, **extra):
        return request(review, {"kind": kind, "path": path, "token": token, **extra},
                       status=status)

    git("mv", "old.txt", "renamed.txt")
    (repo / "binary").write_bytes(b"\x00new")
    original = "".join(f"line {number:02d}\n" for number in range(30))
    first = original.replace("line 01", "first edit")
    both = first.replace("line 27", "second edit")
    (repo / "patch.txt").write_bytes(both.encode())
    (repo / "unrelated.txt").write_bytes(b"untouched change\n")
    (repo / "-literal [x].txt").write_bytes(b"first untracked\n")
    (repo / "nested").mkdir()
    (repo / "nested/needle.txt").write_bytes(b"intro\nfound needle\n")
    (repo / ".git/private-fixture").write_bytes(b"found needle")
    initial = request(review)
    rows = {row["path"]: row for row in initial["files"]}
    assert rows["renamed.txt"]["old_path"] == "old.txt"
    assert rows["renamed.txt"]["index"] == "R" and rows["renamed.txt"]["worktree"] == " "
    assert rows["binary"]["binary"] is True
    assert rows["-literal [x].txt"]["index"] == "?"
    assert "rename from old.txt" in file("renamed.txt")["staged"]
    assert "Binary files" in file("binary")["diff"]
    assert "+first untracked" in file("-literal [x].txt")["diff"]
    file("nested", 404)

    latest = file("patch.txt")
    assert "first edit" in latest["diff"] and "untouched change" not in latest["diff"]
    first_hunk, second_hunk = latest["hunks"]
    assert first_hunk["side"] == second_hunk["side"] == "worktree"
    mutate("stage", "patch.txt", latest["token"], 422, hunk="unknown")
    mutate("stage", "patch.txt", latest["token"], hunk=first_hunk["id"])
    assert git("show", ":patch.txt") == first.rstrip()
    mutate("stage", "patch.txt", latest["token"], 409, hunk=first_hunk["id"])
    latest = file("patch.txt")
    staged = next(hunk for hunk in latest["hunks"] if hunk["side"] == "index")
    mutate("unstage", "patch.txt", latest["token"], hunk=staged["id"])
    assert git("show", ":patch.txt") == original.rstrip()
    latest = file("patch.txt")
    mutate("discard", "patch.txt", latest["token"], 400, hunk=second_hunk["id"])
    assert (repo / "patch.txt").read_bytes() == both.encode()
    mutate("discard", "patch.txt", latest["token"], hunk=second_hunk["id"], confirmed=True)
    assert (repo / "patch.txt").read_bytes() == first.encode()
    assert (repo / "unrelated.txt").read_bytes() == b"untouched change\n"
    mutate("stage", "patch.txt", file("patch.txt")["token"])
    (repo / "patch.txt").write_bytes(both.encode())
    latest = file("patch.txt")
    mutate("discard", "patch.txt", latest["token"], 422, confirmed=True,
           hunk=next(hunk["id"] for hunk in latest["hunks"] if hunk["side"] == "index"))
    mutate("discard", "patch.txt", latest["token"], confirmed=True)
    assert (repo / "patch.txt").read_bytes() == first.encode()
    assert git("show", ":patch.txt") == first.rstrip()
    assert (repo / "unrelated.txt").read_bytes() == b"untouched change\n"

    binary = file("binary")
    (repo / "binary").write_bytes(b"\x00bad")
    mutate("discard", "binary", binary["token"], 409, confirmed=True)
    mutate("discard", "binary", file("binary")["token"], confirmed=True)
    assert (repo / "binary").read_bytes() == b"\x00old"
    (repo / "binary").unlink()
    assert file("binary")["file"]["worktree"] == "D"
    mutate("discard", "binary", file("binary")["token"], confirmed=True)
    assert (repo / "binary").read_bytes() == b"\x00old"

    untracked = file("-literal [x].txt")
    (repo / "-literal [x].txt").write_bytes(b"next untracked\n")
    mutate("stage", "-literal [x].txt", untracked["token"], 409)
    mutate("stage", "-literal [x].txt", initial["token"], 409)
    mutate("stage", "../other/outside.txt", request(review)["token"], 422)
    mutate("stage", "-literal [x].txt", file("-literal [x].txt")["token"])
    assert git("show", ":-literal [x].txt") == "next untracked"
    mutate("unstage", "renamed.txt", file("renamed.txt")["token"])
    assert git("show", ":old.txt") == "original rename contents"
    assert "renamed.txt" not in git("ls-files").splitlines()
    mutate("discard", "renamed.txt", file("renamed.txt")["token"], 422, confirmed=True)
    assert (repo / "renamed.txt").is_file()
    git("mv", "collision", "moved-collision")
    (repo / "collision").mkdir()
    (repo / "collision/child.txt").write_bytes(b"keep staged child\n")
    git("add", "--", "collision/child.txt")
    file("moved-collision", 422)
    mutate("unstage", "moved-collision", request(review)["token"], 422)
    assert git("show", ":collision/child.txt") == "keep staged child"
    (repo / "large.txt").write_bytes(b"x" * (1024 * 1024 + 1))
    large = file("large.txt")
    assert large["truncated"] and large["token"] and not large["hunks"]
    staged_large = mutate("stage", "large.txt", large["token"])
    assert staged_large["truncated"] and not staged_large["token"]
    assert git("cat-file", "-s", ":large.txt") == "1048577"
    print("PASS Windows file and hunk actions, rename scope and patch limits", flush=True)

    def search(root, status=200, **params):
        return request(root + "/search?" + urlencode({"q": "needle", **params}), status=status)

    _winapi.CreateJunction(str(repo.parent / "other"), str(repo / "outside"))
    _winapi.CreateJunction(str(repo / ".git"), str(repo / "metadata-alias"))
    _winapi.CreateJunction(str(repo), str(repo / "cycle"))
    matches = [{"path": "nested/needle.txt", "line": 2, "text": "found needle"}]
    assert search(route) == {"matches": matches, "truncated": False}
    assert search(route, path="nested")["matches"] == matches
    assert search(other)["matches"] == [{"path": "outside.txt", "line": 1, "text": "outside needle"}]
    for path in ("..", ".git", "outside", "metadata-alias", "cycle"):
        search(route, 403, path=path)
    (repo / "nested/limit.txt").write_bytes(b"needle\n" * 300)
    capped = search(route)
    assert len(capped["matches"]) == 200 and capped["truncated"]
    (repo / "nested/limit.txt").unlink()
    (repo / "nested/oversized.txt").write_bytes(b"needle" + b"x" * 600_000)
    (repo / "nested/binary").write_bytes(b"needle\x00")
    assert search(route)["matches"] == matches
    safe_review = request(review)
    assert all(not row["path"].startswith(("outside/", "metadata-alias/", "cycle/"))
               for row in safe_review["files"])
    assert "outside.txt" not in safe_review["status"] and "private-fixture" not in safe_review["status"]


def exercise_wsl(request, distro):
    """Use only a caller-provided disposable distribution with Git installed."""
    command = ["wsl.exe", "--distribution", distro, "--exec"]
    fixture = subprocess.check_output(
        command + ["mktemp", "-d", "/tmp/omp-review-XXXXXX"], timeout=20, text=True,
    ).strip()
    assert fixture.startswith("/tmp/omp-review-") and "/" not in fixture.removeprefix("/tmp/")
    try:
        setup = """
            set -eu
            cd "$1"
            mkdir repo outside
            printf 'outside needle\\n' > outside/secret.txt
            cd repo
            git init --initial-branch=main --template=
            git config user.name Fixture
            git config user.email fixture@example.invalid
            mkdir nested
            printf 'initial\\n' > nested/marker.txt
            git add .
            git commit -m Fixture
            printf 'inside needle\\n' > nested/marker.txt
            ln -s ../outside escape
            ln -s .git metadata
            ln -s . cycle
            ln -s ../outside/secret.txt leaf
        """
        subprocess.run(command + ["/bin/sh", "-c", setup, "fixture", fixture],
                       timeout=20, check=True, capture_output=True)
        workspace = request("/v1/workspaces", {"project": "Fixture", "name": "WSL Review",
                            "roots": [{"path": fixture + "/repo", "environment": "wsl:" + distro}]})
        route = f"/v1/workspaces/{workspace['id']}/roots/{workspace['roots'][0]['id']}"
        expected = [{"path": "nested/marker.txt", "line": 1, "text": "inside needle"}]
        assert request(route + "/search?q=needle") == {"matches": expected, "truncated": False}
        for path in ("escape", "metadata", "cycle", "leaf", "../outside"):
            request(route + "/search?" + urlencode({"q": "needle", "path": path}), status=403)
        relative = "nested/marker.txt"
        review = route + "/review"
        detail = request(review + "/file?" + urlencode({"path": relative}))
        assert "+inside needle" in detail["diff"]
        hunk, = detail["hunks"]
        request(review, {"kind": "stage", "path": relative, "token": detail["token"],
                         "hunk": hunk["id"]})
        assert subprocess.check_output(command + [
            "git", "-C", fixture + "/repo", "show", ":" + relative,
        ], timeout=20) == b"inside needle\n"
    finally:
        subprocess.run(command + ["rm", "-rf", "--", fixture], timeout=20, check=True)
    print("PASS disposable WSL checkout search, symlink isolation, review and hunk staging")


def main():
    host = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/omp-host.exe").resolve(strict=True)
    assert os.name == "nt" and __debug__
    system_keys = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE", "PROGRAMFILES"}
    env = {key: value for key, value in os.environ.items() if key.upper() in system_keys}
    git_exe = shutil.which("git.exe", path=env["PATH"])
    assert git_exe, "Git for Windows must be on PATH"
    with tempfile.TemporaryDirectory(prefix="omp-review-") as scratch:
        root = Path(scratch).resolve()
        repo, other, home, data = [root / name for name in ("repo", "other", "home", "data")]
        for directory in (repo, other, home):
            directory.mkdir()
        env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        env.update(TEMP=str(root), TMP=str(root), OMP_GUI_DATA_DIR=str(data), GIT_CONFIG_NOSYSTEM="1")

        def git(*args):
            result = subprocess.run([git_exe, *args], cwd=repo, env=env, timeout=15,
                                    capture_output=True, encoding="utf-8", check=True)
            return result.stdout.strip()

        git("init", "--initial-branch=main", "--template=")
        git("config", "user.name", "Review fixture")
        git("config", "user.email", "review@example.invalid")
        git("config", "core.autocrlf", "false")
        (repo / "old.txt").write_bytes(b"original rename contents\n")
        (repo / "collision").write_bytes(b"directory collision fixture\n")
        (repo / "unrelated.txt").write_bytes(b"base\n")
        (repo / "binary").write_bytes(b"\x00old")
        (repo / "patch.txt").write_bytes("".join(f"line {i:02d}\n" for i in range(30)).encode())
        (other / "outside.txt").write_bytes(b"outside needle\n")
        git("add", ".")
        git("commit", "-m", "Synthetic baseline")
        executable = shutil.copy2(host, root / "omp-host.exe")
        process = subprocess.Popen([executable], cwd=root, env=env)
        try:
            request = connect(process, data)
            workspace = request("/v1/workspaces", {"project": "Fixture", "name": "Review",
                                                   "paths": [str(repo), str(other)]})
            routes = [f"/v1/workspaces/{workspace['id']}/roots/{item['id']}"
                      for item in workspace["roots"]]
            exercise(request, *routes, repo, git)
            if len(sys.argv) > 2:
                exercise_wsl(request, sys.argv[2])
            assert request("/v1/shutdown", {"confirmed": True})["stopping"]
            assert process.wait(timeout=15) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=15)
    print("PASS synthetic Git review and recursive search")


if __name__ == "__main__":
    main()
