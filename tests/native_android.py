"""Drive an installed APK against a fresh remote_lan_fixture.py directory."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import urllib.request
import urllib.error
import uuid
import xml.etree.ElementTree as ET

root = Path(sys.argv[1])
fixture = json.loads((root / "ready.json").read_text())
host = json.loads((root / "gui/host.json").read_text())
adb = Path(os.environ["LOCALAPPDATA"]) / "Android/Sdk/platform-tools/adb.exe"


def local(path, data=None, method=None):
    request = urllib.request.Request(host["url"]+"/v1/"+path,
        None if data is None else json.dumps(data).encode(),
        headers={"Authorization":"Bearer "+host["token"], "Content-Type":"application/json"}, method=method)
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def shell(cmd):
    return subprocess.check_output([adb,"-e","shell",cmd]).decode("utf8")


def screen():
    raw = shell("uiautomator dump /sdcard/native.xml >/dev/null; cat /sdcard/native.xml; rm /sdcard/native.xml")
    return [(e.get("text"), list(map(int,re.findall(r"\d+",e.get("bounds")))))
            for e in ET.fromstring(raw).iter("node") if e.get("text")]


def locate(label):
    for _ in range(6):
        for text,(x,y,right,bottom) in screen():
            if text == label or (label != 'Connect' and text.startswith(label)):
                return f"input tap {(x+right)//2} {(y+bottom)//2}"
    raise AssertionError(label)


def tap(label, value=None):
    shell(locate(label))
    if value:
        shell("sleep .35; input text '"+value.replace(" ","%s")+"'; sleep .3; input keyevent BACK")


def pair(scopes=None):
    tap("Invitation",local("remote/invites",{})["url"])
    tap("Connect")
    locate("Approve on Windows")
    code=next(text for text,_ in screen() if re.fullmatch("[A-Z0-9]{8}",text))
    remote=local("remote")
    local("remote/pairings/"+remote["pairings"][0]["id"]+"/approve",
          {"code":code,"scopes":scopes or remote["scopes"]})
    locate("Workspace")


def start():
    w=local("workspaces")[0]
    s=local("sessions",dict(workspace_id=w["id"],root_id=w["roots"][0]["id"],
        name="Handoff",model="fixture/fixture-model"))
    local("sessions/"+s["id"]+"/actions",dict(id=str(uuid.uuid4()),action="get_state",data={}))
    shell("am start -n dev.omp.lan/.Main")
    pair()
    tap("Handoff")
    tap("Message","Show the fixture form using the ask tool, then answer.")
    tap("Send")
    locate("Reply")
    print("PASS pairing, session and real OMP form")


if __name__=="__main__":
    start()
