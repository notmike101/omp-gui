"""Exercise host-managed worktrees in an explicitly named disposable WSL distro."""

import argparse
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tempfile
import uuid

sys.dont_write_bytecode = True
from checkouts_e2e import connect


def exercise(request, linux, fixture, distro):
    repo = f"{fixture}/repo with spaces & punctuation"
    linux("mkdir", "--", repo)

    def git(path, *args):
        return linux("env", "GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=/dev/null",
                     "GIT_AUTHOR_NAME=Fixture", "GIT_AUTHOR_EMAIL=fixture@example.invalid",
                     "GIT_COMMITTER_NAME=Fixture", "GIT_COMMITTER_EMAIL=fixture@example.invalid",
                     "git", "-C", path, "-c", "commit.gpgSign=false", *args).strip()

    git(repo, "init", "--initial-branch=main", "--template=")
    linux("/bin/sh", "-c", 'printf "ignored.txt\\n" > "$1/.gitignore"', "fixture", repo)
    git(repo, "add", ".gitignore")
    git(repo, "commit", "-m", "Synthetic WSL baseline")
    environment = "wsl:" + distro
    workspace = request("/v1/workspaces", {
        "project": "Fixture", "name": "WSL worktree test",
        "roots": [{"path": repo, "environment": environment}],
    })
    source = workspace["roots"][0]["id"]
    route = f"/v1/workspaces/{workspace['id']}/roots/{source}/worktrees"
    identifier = str(uuid.uuid4())
    record = request(route, {"id": identifier})
    checkout = record["path"]
    assert record["environment"] == environment and record["source_root_id"] == source
    assert PurePosixPath(checkout).name == identifier and "\\" not in checkout
    assert ".omp-gui-worktrees" in PurePosixPath(checkout).parts
    assert record["merge_ref"] == "refs/heads/main"
    assert linux("stat", "-c", "%u:%a", str(PurePosixPath(checkout).parent)).strip() == (
        linux("id", "-u").strip() + ":700"
    )
    assert request(route, {"id": identifier}) == record
    assert request("/v1/worktrees") == [record]
    roots = request("/v1/workspaces")[0]["roots"]
    assert any(row["id"] == record["root_id"] and row["path"] == checkout
               and row["environment"] == environment for row in roots)
    assert git(checkout, "rev-parse", "HEAD") == git(repo, "rev-parse", "HEAD")
    assert git(checkout, "branch", "--show-current") == record["branch"]

    cleanup = f"/v1/worktrees/{identifier}/cleanup"
    guard = request("/v1/sessions", {"workspace_id": workspace["id"], "root_id": source,
                    "context_root_ids": [record["root_id"]], "name": "Worktree context"})
    assert "sessions and terminals" in request(cleanup, {}, status=409)["error"]
    request(f"/v1/sessions/{guard['id']}", {"archived": True}, method="PATCH")

    namespace = str(PurePosixPath(checkout).parent)
    linux("chmod", "755", namespace)
    assert "unsafe" in request(cleanup, {}, status=409)["error"]
    linux("chmod", "700", namespace)
    relocated = namespace + "/relocated"
    git(repo, "worktree", "move", checkout, relocated)
    linux("ln", "-s", relocated, checkout)
    assert "could not be verified" in request(cleanup, {}, status=409)["error"]
    linux("test", "-f", relocated + "/.git")
    linux("rm", "--", checkout)
    git(repo, "worktree", "move", relocated, checkout)

    preview = request(cleanup, {})
    linux("touch", checkout + "/ignored.txt")
    assert "contains changes" in request(cleanup, {"confirmation": preview["confirmation"]},
                                          status=409)["error"]
    linux("test", "-f", checkout + "/ignored.txt")
    linux("rm", "--", checkout + "/ignored.txt")
    git(checkout, "update-index", "--assume-unchanged", ".gitignore")
    assert "hidden index" in request(cleanup, {}, status=409)["error"]
    git(checkout, "update-index", "--no-assume-unchanged", ".gitignore")
    git(repo, "worktree", "lock", checkout)
    assert "locked" in request(cleanup, {}, status=409)["error"]
    git(repo, "worktree", "unlock", checkout)
    index = git(checkout, "rev-parse", "--absolute-git-dir") + "/index.lock"
    linux("ln", "-s", "missing", index)
    assert "Git operation" in request(cleanup, {}, status=409)["error"]
    linux("rm", "--", index)

    git(checkout, "commit", "--allow-empty", "-m", "Synthetic WSL worktree commit")
    assert "not merged" in request(cleanup, {}, status=409)["error"]
    git(repo, "merge", "--ff-only", record["branch"])
    assert "changed" in request(cleanup, {"confirmation": preview["confirmation"]},
                                  status=409)["error"]
    preview = request(cleanup, {})
    assert request(cleanup, {"confirmation": preview["confirmation"]}) == {
        "removed": True, "worktree": record,
    }
    linux("/bin/sh", "-c", '[ ! -e "$1" ]', "fixture", checkout)
    git(repo, "show-ref", "--verify", "refs/heads/" + record["branch"])
    assert request("/v1/worktrees") == []
    print("PASS WSL worktree environment, ownership, cleanup guards and merged removal")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("distro", help="Disposable WSL distribution with Git installed")
    args = parser.parse_args()
    if os.name != "nt" or not __debug__:
        parser.error("Run on Windows with Python assertions enabled")
    host = args.host.resolve(strict=True)

    def linux(*command):
        return subprocess.run(
            ["wsl.exe", "--distribution", args.distro, "--cd", "/", "--exec", *command],
            timeout=30, check=True, capture_output=True, encoding="utf-8",
        ).stdout

    fixture = linux("mktemp", "-d", "/tmp/omp-worktrees-XXXXXXXX").strip()
    assert re.fullmatch(r"/tmp/omp-worktrees-[A-Za-z0-9]{8}", fixture)
    try:
        with tempfile.TemporaryDirectory(prefix="omp-worktrees-wsl-") as scratch:
            root = Path(scratch)
            home, data = root / "home", root / "host data"
            home.mkdir()
            env = {key: value for key, value in os.environ.items()
                   if key.upper() in {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT",
                                      "SYSTEMDRIVE", "PROGRAMFILES"}}
            env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
            env.update(TEMP=scratch, TMP=scratch, OMP_GUI_DATA_DIR=str(data))
            executable = shutil.copy2(host, root / "omp-host.exe")
            process = subprocess.Popen([executable], cwd=root, env=env)
            try:
                request = connect(process, data)
                exercise(request, linux, fixture, args.distro)
                assert request("/v1/shutdown", {"confirmed": True})["stopping"]
                assert process.wait(timeout=15) == 0
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=15)
    finally:
        linux("rm", "-rf", "--", fixture)


if __name__ == "__main__":
    main()
