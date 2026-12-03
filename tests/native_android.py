"""Drive an installed APK against a fresh remote_lan_fixture.py directory."""

import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
import xml.etree.ElementTree as ET
from pathlib import Path

root = Path(sys.argv[1])
fixture = json.loads((root / "ready.json").read_text())
host = json.loads((root / "gui/host.json").read_text())
adb = Path(os.environ["LOCALAPPDATA"]) / "Android/Sdk/platform-tools/adb.exe"


def local(path, data=None, method=None):
    request = urllib.request.Request(
        host["url"] + "/v1/" + path,
        None if data is None else json.dumps(data).encode(),
        headers={
            "Authorization": "Bearer " + host["token"],
            "Content-Type": "application/json",
        },
        method=method,
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def shell(cmd):
    return subprocess.check_output([adb, "-e", "shell", cmd]).decode("utf8")


def screen():
    raw = shell(
        "uiautomator dump /sdcard/native.xml >/dev/null; if [ -f /sdcard/native.xml ]; then cat /sdcard/native.xml; rm /sdcard/native.xml; fi"
    )
    if not raw.strip():
        return []
    return [
        (label, list(map(int, re.findall(r"\d+", e.get("bounds")))))
        for e in ET.fromstring(raw).iter("node")
        for label in (e.get("text"), e.get("content-desc"))
        if label
    ]


def locate(label):
    for _ in range(6):
        for text, (x, y, right, bottom) in sorted(screen(), key=lambda row: row[0] != label):
            if text == label or (label != "Connect" and text.startswith(label)):
                return f"input tap {(x + right) // 2} {(y + bottom) // 2}"
    raise AssertionError(label)


def tap(label, value=None):
    shell(locate(label))
    if value:
        shell(
            "sleep .35; input text '"
            + value.replace(" ", "%s")
            + "'; sleep .3; input keyevent BACK"
        )


def pair(scopes=None):
    tap("Invitation", local("remote/invites", {})["url"])
    tap("Connect")
    locate("Approve on Windows")
    code = next(text for text, _ in screen() if re.fullmatch("[A-Z0-9]{8}", text))
    remote = local("remote")
    local(
        "remote/pairings/" + remote["pairings"][0]["id"] + "/approve",
        {"code": code, "scopes": scopes or remote["scopes"]},
    )
    locate("Workspace")


def start():
    w = local("workspaces")[0]
    s = local(
        "sessions",
        {
            "workspace_id": w["id"],
            "root_id": w["roots"][0]["id"],
            "name": "Handoff",
            "model": "fixture/fixture-model",
        },
    )
    local(
        "sessions/" + s["id"] + "/actions",
        {"id": str(uuid.uuid4()), "action": "get_state", "data": {}},
    )
    shell("am start -n dev.omp.lan/.Main")
    pair()
    tap("Handoff")
    tap("Message", "Show the fixture form using the ask tool, then answer.")
    shell("cmd uimode night yes")
    locate("Show the fixture form")
    (root / "drop-action-ack").touch()
    tap("Send")
    locate("Reply")
    assert not (root / "drop-action-ack").exists()
    shell("input swipe 580 1210 580 460 300")
    tap("Send")
    locate("Message")
    print("PASS pairing, retry after lost prompt acknowledgement and real OMP form")


def handoff():
    import psutil
    from remote_e2e import close_desktop

    desktop = psutil.Process(fixture["pid"])
    env = desktop.environ()
    exe = desktop.exe()
    path = "sessions/" + local("sessions")[0]["id"]

    def events():
        return local(path + "/events")

    pending = events()["pending"][0]
    close_desktop(desktop, env, root)
    shell("cmd connectivity airplane-mode enable; svc wifi disable")
    try:
        locate("Host unreachable")
    finally:
        shell("cmd connectivity airplane-mode disable; svc wifi enable")
    shell("am force-stop dev.omp.lan; am start -n dev.omp.lan/.Main")
    locate("Reply")
    assert events()["pending"][0]["id"] == pending["id"]
    tap("Answer", "phone")
    shell("cmd uimode night no")
    locate("phone")
    print("PASS system theme changes preserved draft and pending answer")
    button = locate("Reply")
    shell(button + "; " + button)
    try:
        local(
            path + "/actions",
            {
                "id": str(uuid.uuid4()),
                "action": "extension_ui_response",
                "data": {"id": pending["id"], "data": {"answer": "desktop"}},
            },
        )
        winner = "desktop"
    except urllib.error.HTTPError as error:
        assert error.code == 409
        winner = "phone"
    locate("Synthetic answer received.")
    assert not events()["pending"]

    def history():
        request = str(uuid.uuid4())
        local(path + "/history-page", {"id": request, "limit": 128})
        for _ in range(100):
            for row in events()["events"]:
                if row["event"].get("id") == "view-history:" + request:
                    return row["event"]["data"]["messages"]
            time.sleep(0.1)
        raise AssertionError("history")

    cursor = events()["cursor"]
    (root / "stale-event-epoch").touch()
    for _ in range(100):
        fresh = local(path + "/events?after=" + str(cursor))
        if any(
            str(row["event"].get("id")).startswith("view-history:")
            for row in fresh["events"]
        ):
            break
        time.sleep(0.15)
    else:
        raise AssertionError("missing fresh history after replay gap")
    assert not (root / "stale-event-epoch").exists()
    locate("Synthetic answer received.")
    print("PASS stale epoch, fresh live history after host replay gap")
    before = history()
    assert sum(m["role"] == "user" for m in before) == 1
    tools = [m for m in before if m["role"] == "toolResult"]
    assert len(tools) == 1 and winner in json.dumps(tools)
    reopened = subprocess.Popen([exe], env=env, cwd=root / "workspace")
    try:
        time.sleep(2)
        assert reopened.poll() is None and before == history()
    finally:
        close_desktop(reopened, env, root)
    print(
        "PASS desktop close, network outage, process restart, one winning answer ("
        + winner
        + "), canonical history on reopen"
    )


def switch(current, next_tab):
    if current == "Diagnostics":
        tap(current)
    elif next_tab not in ("Chat", "Sessions", "Files"):
        tap("More")
    tap(next_tab)


def files():
    switch("Chat", "Files")
    tap("check.txt")
    locate("Android review marker")
    tap("Reference in message")
    assert any("check.txt" in t for t, b in screen())
    switch("Chat", "Review")
    tap("check.txt")
    tap("Stage")
    tap("Confirm")
    w = local("workspaces")[0]
    route = "workspaces/" + w["id"] + "/roots/" + w["roots"][0]["id"] + "/review"
    try:
        locate("check.txt A")
    except AssertionError:
        # Check the index before retrying a write whose response may have been lost.
        tap("Changes")
        if "Android review marker" not in local(route)["staged"]:
            tap("check.txt")
            tap("Stage")
            tap("Confirm")
        locate("check.txt A")
    assert "Android review marker" in local(route)["staged"]
    print("PASS preview, file mention and Git stage")


def terminal():
    switch("Review", "Terminal")
    tap("Start")
    tap("Confirm")
    tap("Terminal input", "echo ([Console]::WindowHeight -gt 5)")
    tap("Enter")
    tap("Terminal input", "exit")
    tap("Enter")
    locate("Exited 0")
    record = local("terminals")[0]
    output = bytes(local("terminals/" + record["id"])["bytes"])
    assert b"True" in output, "PowerShell must have room for multiple rows"
    tap("Remove terminal")
    print("PASS PowerShell input, window height, exit and removal")


def account():
    switch("Terminal", "Manage")
    switch("Diagnostics", "Accounts")
    tap("Provider", "fixture-android-account")
    tap("List accounts")
    tap("Remove ")
    tap("Confirm")
    for _ in range(6):
        if any('"removed"' in label for label, b in screen()):
            break
    w = local("workspaces")[0]
    assert not local(
        "providers/accounts",
        {
            "workspace_id": w["id"],
            "root_id": w["roots"][0]["id"],
            "action": "list",
            "provider": "fixture-android-account",
        },
    )["accounts"]
    print("PASS synthetic credential removed")


def revoke():
    switch("Manage", "Chat")
    shell(
        "settings put system accelerometer_rotation 0; settings put system user_rotation 1"
    )
    time.sleep(1)
    shell("input swipe 730 540 730 180 300")
    tap("Message")
    shell("sleep .5; input keyevent KEYCODE_MOVE_END; sleep .4")
    for char in " Android stream probe":
        shell("input text " + ("%s" if char == " " else char))
    assert "mInputShown=true" in shell(
        "dumpsys input_method"
    ) or "isInputViewShown=true" in shell("dumpsys input_method")
    shell("input keyevent BACK; settings put system user_rotation 0")
    time.sleep(1)
    assert any("Android stream probe" in t for t, b in screen())
    path = "sessions/" + local("sessions")[0]["id"]
    cursor = local(path + "/events")["cursor"]
    button = locate("Send")
    shell(button + "; " + button)
    for _ in range(150):
        page = local(path + "/events?after=" + str(cursor))
        if "Stream3" in json.dumps(page):
            break
        time.sleep(0.15)
    else:
        raise AssertionError("stream")
    assert page["status"] == "working"
    device = local("remote")["devices"][0]["id"]
    local("remote/devices/" + device, method="DELETE")
    locate("Connect to OMP")
    assert all("Stream" not in t and "Handoff" not in t for t, b in screen())
    print("PASS landscape keyboard, rotation and mid-stream revocation")
    pair(["view"])
    tap("Handoff")
    locate("History")
    assert all(t not in ("Message", "Send", "Controls") for t, b in screen())
    local(path + "/detach", {})
    tap("History")
    time.sleep(1)
    saved = local(path + "/saved-history", {"limit": 128})["messages"]
    assert sum(m["role"] == "user" for m in saved) == 2
    assert "Stream59" in json.dumps(saved)
    assert any("Stream59" in t for t, b in screen())
    assert not local(path + "/events")["attached"]
    print(
        "PASS View-only controls, saved OMP branch, no duplicate turn or engine attachment"
    )


def extra(untrusted):
    local("remote/devices/" + local("remote")["devices"][0]["id"], method="DELETE")
    locate("Connect to OMP")
    url = json.loads((untrusted / "ready.json").read_text())["origin"]
    tap("Invitation", url)
    tap("Connect")
    locate("Certificate or HTTPS trust failed")
    print("PASS unknown CA rejected")
    shell("am force-stop dev.omp.lan; am start -n dev.omp.lan/.Main")
    pair()
    tap("New session")
    tap("Session name", "Native")
    tap("Provider/model", "fixture/fixture-model")
    tap("Create")
    locate("Message")
    assert any(s["name"] == "Native" for s in local("sessions"))
    print("PASS Android session creation")
    switch("Chat", "Manage")
    switch("Diagnostics", "Resources")
    tap("Name", "native.md")
    tap("Content", "Android template")
    tap("Create")
    tap("Confirm")
    path = root / "workspace/.omp/prompts/native.md"
    for _ in range(30):
        if path.exists():
            break
        time.sleep(0.3)
    assert "Android template" in path.read_text()
    tap("Open resource")
    tap("Delete")
    tap("Confirm")
    time.sleep(2)
    assert not path.exists()
    print("PASS create, read and revision-checked removal of project template")


if __name__ == "__main__":
    assert fixture["account_fixture"] and fixture["pid"]
    assert (root / "workspace" / ".git").is_dir()
    (root / "workspace" / "check.txt").write_text("Android review marker\n")
    start()
    handoff()
    files()
    terminal()
    account()
    revoke()
    if len(sys.argv) > 2:
        extra(Path(sys.argv[2]))
