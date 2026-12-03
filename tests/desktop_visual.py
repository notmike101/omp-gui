"""Capture synthetic OMP workbench scenes on a private, inactive Windows desktop."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid

from PIL import Image
import win32event
import win32process
import win32service

from native_providers_e2e import close_process, input_desktop_name, launch

ROOT = Path(__file__).resolve().parents[1]
TEST = "desktop::visual_fixture::capture_native"


def cases():
    for width, height in [(1280, 800), (820, 700), (1440, 900)]:
        for theme in ["light", "dark"]:
            for scale in (100, 125, 150):
                yield width, height, theme, "discussion", scale
            yield width, height, theme, "review", 100
            yield width, height, theme, "empty", 100
    for scene in ("files", "terminal", "settings"):
        yield 820, 700, "light", scene, 100
        yield 1280, 800, "dark", scene, 100
    yield 1280, 800, "dark", "contrast", 100


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "artifacts/desktop/workbench")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    build = subprocess.run(["cargo", "test", "--locked", "--offline", "--bin", "omp-gui",
                            "--no-run", "--message-format=json-render-diagnostics"], cwd=ROOT, stdout=subprocess.PIPE,
                           text=True, check=True)
    exe, = [item["executable"] for item in map(json.loads, build.stdout.splitlines())
            if item.get("executable") and item["target"]["name"] == "omp-gui" and item["profile"]["test"]]
    original = input_desktop_name()
    name = "OmpVisual-" + uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="omp-visual-") as tmp:
        scratch = Path(tmp)
        # Pin one build for the matrix while other workers continue compiling.
        capture_exe = shutil.copy2(exe, scratch / "workbench-fixture.exe")
        desktop = win32service.CreateDesktop(name, 0, 0x01ff, None)
        try:
            for width, height, theme, scene, scale in cases():
                stem = f"{scene}-{theme}-{width}x{height}-{scale}"
                ppm = scratch / (stem + ".ppm")
                config = dict(width=width, height=height, theme=theme, scene=scene,
                              scale=scale / 100, output=str(ppm))
                env = dict(os.environ, OMP_VISUAL_CASE=json.dumps(config), OMP_VISUAL_DESKTOP=name,
                           OMP_GUI_DATA_DIR=str(scratch / "unused"))
                if input_desktop_name() != original or name == original:
                    raise RuntimeError("Input desktop changed before capture")
                process, _ = launch(capture_exe, ["--ignored", "--exact", TEST], name, scratch, env)
                try:
                    if win32event.WaitForSingleObject(process, 30000) != win32event.WAIT_OBJECT_0:
                        raise TimeoutError(stem)
                    if win32process.GetExitCodeProcess(process):
                        raise RuntimeError(f"Native fixture failed for {stem}")
                finally:
                    close_process(process)
                if input_desktop_name() != original or (scratch / "unused").exists():
                    raise RuntimeError("Unexpected desktop or persistent state change")
                png = args.output / (stem + ".png")
                with Image.open(ppm) as image:
                    image.load()
                    expected = (width * scale // 100, height * scale // 100)
                    if image.size != expected or len(image.getcolors(image.width * image.height)) < 32:
                        raise ValueError(f"Unexpected image for {stem}: {image.size}")
                    image.save(png)
                print(png, flush=True)
        finally:
            desktop.CloseDesktop()


if __name__ == "__main__":
    main()
