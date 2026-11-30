"""Windows checkout smoke. Run with py -3 tests/checkouts_e2e.py [host.exe]."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import ProxyHandler, Request, build_opener
import uuid


def connect(process, data):
    location = data / "host.json"
    deadline = time.monotonic() + 15
    while not location.is_file():
        assert process.poll() is None, f"Host exited during startup ({process.returncode})"
        assert time.monotonic() < deadline, "Timed out waiting for host.json"
        time.sleep(0.05)
    endpoint = json.loads(location.read_text(encoding="utf-8"))
    opener = build_opener(ProxyHandler({}))

    def request(route, body=None, status=200, method=None):
        query = Request(endpoint["url"] + route,
                        data=None if body is None else json.dumps(body).encode(),
                        method=method,
                        headers={"Authorization": "Bearer " + endpoint["token"],
                                 "Content-Type": "application/json"})
        try:
            with opener.open(query, timeout=20) as response:
                actual, raw = response.status, response.read()
        except HTTPError as error:
            with error:
                actual, raw = error.code, error.read()
        assert actual == status, (route, status, actual, raw)
        return json.loads(raw)

    assert request("/v1/hello")["version"] == 1
    return request


def worktree_smoke(request, git, left, data, routes):
    identifier = str(uuid.uuid4())
    record = request(routes[0] + "/worktrees", {"id": identifier})
    checkout = data / "worktrees" / identifier
    assert record["id"] == identifier and Path(record["path"]) == checkout, record
    assert record["source_root_id"] == routes[0].rsplit("/", 1)[1], record
    assert record["merge_ref"] == "refs/heads/main", record
    assert request("/v1/worktrees") == [record]
    assert git(checkout, "branch", "--show-current") == record["branch"]
    assert git(checkout, "rev-parse", "HEAD") == git(left, "rev-parse", "HEAD")
    checkout_route = routes[0].rsplit("/", 1)[0] + "/" + record["root_id"]
    assert request(checkout_route + "/review")["branch"] == record["branch"]

    cleanup = f"/v1/worktrees/{identifier}/cleanup"
    dirt = checkout / "untracked.txt"
    dirt.write_text("keep this fixture\n", encoding="utf-8")
    assert "contains changes" in request(cleanup, {}, status=409)["error"]
    assert dirt.read_text(encoding="utf-8") == "keep this fixture\n"
    dirt.unlink()
    preview = request(cleanup, {})
    assert preview["removed"] is False and preview["worktree"] == record, preview
    dirt.write_text("appeared after preview\n", encoding="utf-8")
    confirm = {"confirmation": preview["confirmation"]}
    assert "contains changes" in request(cleanup, confirm, status=409)["error"]
    assert dirt.read_text(encoding="utf-8") == "appeared after preview\n"
    assert request("/v1/worktrees") == [record]
    dirt.unlink()
    preview = request(cleanup, {})
    assert request(cleanup, {"confirmation": preview["confirmation"]}) == {
        "removed": True, "worktree": record,
    }
    assert not checkout.exists()
    assert len(git(left, "worktree", "list", "--porcelain").splitlines()) == 3
    assert request("/v1/worktrees") == []
    request(checkout_route + "/review", status=404)
    print("PASS worktree creation, dirty preview and confirmation denied, clean recovery", flush=True)


def review_smoke(request, git, left, right, routes, relative):
    (left / relative).write_text("left unstaged\n", encoding="utf-8")
    (right / relative).write_text("right staged\n", encoding="utf-8")
    git(right, "add", "--", relative)
    (right / relative).write_text("right unstaged\n", encoding="utf-8")
    left_route, right_route = (route + "/review" for route in routes[:2])
    left_review, right_review = request(left_route), request(right_route)
    assert left_review["status"].rstrip() == f" M {relative}", left_review
    assert "+left unstaged" in left_review["diff"] and not left_review["staged"], left_review
    assert right_review["status"].rstrip() == f"MM {relative}", right_review
    assert "+right unstaged" in right_review["diff"], right_review
    assert "+right staged" in right_review["staged"], right_review

    stage = {"kind": "stage", "path": relative, "token": right_review["token"]}
    request(left_route, stage, status=409)
    stage["token"] = left_review["token"]
    staged = request(left_route, stage)
    assert "+left unstaged" in staged["staged"] and not staged["diff"], staged
    assert git(left, "show", f":{relative}") == "left unstaged"
    assert git(right, "show", f":{relative}") == "right staged"
    assert request(right_route) == right_review

    unstaged = request(right_route, {"kind": "unstage", "path": relative,
                                     "token": right_review["token"]})
    assert "+right unstaged" in unstaged["diff"] and not unstaged["staged"], unstaged
    assert git(right, "show", f":{relative}") == "right base"
    assert request(left_route) == staged
    print("PASS staged and unstaged review targeting for same-basename checkouts", flush=True)


def folder_smoke(request, route, normal):
    query = "?" + urlencode({"path": "nested folder"})
    entries = request(route + "/files" + query)["entries"]
    assert entries == [{"name": "marker.txt", "path": str(Path("nested folder/marker.txt")),
                        "directory": False}], entries
    query = "?" + urlencode({"path": "nested folder/marker.txt"})
    assert request(route + "/files" + query)["text"] == "plain folder fixture\n"
    request(route + "/files?path=missing", status=404)
    review = request(route + "/review", status=422)
    assert review["error"] == "Git review needs an accessible checkout. Use Files to browse this folder.", review
    normal.rename(normal.with_name("moved folder"))
    request(route + "/files", status=422)
    print("PASS ordinary folder browsing, missing subfolder and missing registered folder", flush=True)


def editor_fixture(root):
    source = root / "editor.rs"
    binary = root / "fixture editor.exe"
    source.write_text("""
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    std::fs::write(std::env::var_os("OMP_GUI_EDITOR_RESULT").unwrap(), args.join("\\n")).unwrap();
}
""", encoding="utf-8")
    subprocess.run(["rustc", "--crate-name", "fixture_editor", source, "-o", binary],
                   cwd=Path(__file__).resolve().parents[1], timeout=30, check=True)
    return binary


def editor_smoke(request, route, normal, result):
    assert request(route + "/editor", {"path": "nested folder/marker.txt", "line": 7})["opened"]
    deadline = time.monotonic() + 10
    while not result.is_file():
        assert time.monotonic() < deadline, "Editor did not record its arguments"
        time.sleep(0.05)
    assert result.read_text(encoding="utf-8").splitlines() == [
        "--goto", f"{normal / 'nested folder' / 'marker.txt'}:7",
    ]
    request(route + "/editor", {"path": "../outside.txt", "line": 1}, status=403)
    print("PASS editor argument boundary for a spaced path and qualified line", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", nargs="?", type=Path,
                        default=Path(__file__).resolve().parents[1] / "target/release/omp-host.exe")
    args = parser.parse_args()
    if os.name != "nt" or not __debug__:
        parser.error("Run on Windows with Python assertions enabled")
    host = args.host.resolve(strict=True)
    system_keys = {"SYSTEMROOT", "WINDIR", "PATH", "COMSPEC", "PATHEXT", "SYSTEMDRIVE", "PROGRAMFILES"}
    env = {key: value for key, value in os.environ.items() if key.upper() in system_keys}
    git_exe = shutil.which("git.exe", path=env["PATH"])
    if not git_exe:
        parser.error("git.exe must be available on PATH")

    with tempfile.TemporaryDirectory(prefix="omp-checkouts-") as scratch:
        root = Path(scratch).resolve()
        executable = Path(shutil.copy2(host, root / "omp-host.exe"))
        home, data = root / "home", root / "app data"
        home.mkdir()
        env.update({key: str(home) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        env.update(TEMP=str(root), TMP=str(root), OMP_GUI_DATA_DIR=str(data), GIT_CONFIG_NOSYSTEM="1")
        editor_result = root / "editor-args.txt"
        env.update(OMP_GUI_EDITOR=str(editor_fixture(root)), OMP_GUI_EDITOR_RESULT=str(editor_result))

        def git(repo, *args):
            result = subprocess.run([git_exe, *args], cwd=repo, env=env, timeout=15,
                                    capture_output=True, encoding="utf-8")
            assert result.returncode == 0, (repo, args, result.stderr)
            return result.stdout.strip()

        left, right = root / "left checkout" / "repo", root / "right checkout" / "repo"
        normal = root / "plain folder"
        relative = "nested/shared.txt"
        for repo, label in ((left, "left"), (right, "right")):
            (repo / relative).parent.mkdir(parents=True)
            git(repo, "init", "--initial-branch=main", "--template=")
            git(repo, "config", "--local", "user.name", "Checkout Smoke")
            git(repo, "config", "--local", "user.email", "checkout-smoke@example.invalid")
            git(repo, "config", "--local", "core.autocrlf", "false")
            (repo / relative).write_text(f"{label} base\n", encoding="utf-8", newline="\n")
            git(repo, "add", "--", relative)
            git(repo, "commit", "-m", "Synthetic fixture")
        (normal / "nested folder").mkdir(parents=True)
        (normal / "nested folder/marker.txt").write_text("plain folder fixture\n", encoding="utf-8", newline="\n")

        process = subprocess.Popen([executable], cwd=root, env=env)
        try:
            request = connect(process, data)
            workspace = request("/v1/workspaces", {"project": "Smoke", "name": "Checkouts",
                                                   "paths": [str(left), str(right), str(normal)]})
            assert [Path(item["path"]) for item in workspace["roots"]] == [left, right, normal]
            routes = [f"/v1/workspaces/{workspace['id']}/roots/{item['id']}" for item in workspace["roots"]]
            worktree_smoke(request, git, left, data, routes)
            review_smoke(request, git, left, right, routes, relative)
            editor_smoke(request, routes[2], normal, editor_result)
            folder_smoke(request, routes[2], normal)
            current = request("/v1/workspaces")[0]
            relocated = current["roots"][2] | {"path": str(normal.with_name("moved folder"))}
            workspace_route = "/v1/workspaces/" + current["id"]
            changed = request(workspace_route, {"expected": current["revision"], "name": "Relocated",
                              "roots": [relocated, current["roots"][1]]}, method="PATCH")
            assert [item["id"] for item in changed["roots"]] == [relocated["id"], current["roots"][1]["id"]]
            assert left.is_dir(), "Removing a root reference touched files"
            request(workspace_route, {"expected": current["revision"], "name": "Stale"}, status=409, method="PATCH")
            nested = "?" + urlencode({"path": "nested folder/marker.txt"})
            assert request(routes[2] + "/files" + nested)["text"] == "plain folder fixture\n"
            print("PASS workspace relocation, reorder, remove reference, and stale revision rejection", flush=True)
            assert request("/v1/shutdown", {"confirmed": True})["stopping"]
            assert process.wait(timeout=15) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=15)


if __name__ == "__main__":
    main()
