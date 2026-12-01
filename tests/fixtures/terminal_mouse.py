"""Report mouse input from a disposable terminal with SGR tracking enabled."""

import os
import re
import select
import termios
import time
import tty


saved = termios.tcgetattr(0)
pending = b""
seen = set()
deadline = time.monotonic() + 180
try:
    tty.setraw(0)
    os.write(1, b"\x1b[?1002h\x1b[?1006h" + b"MOUSE " + b"ready\r\n")
    while seen != {"press", "release", "wheel"}:
        if not select.select([0], [], [], max(0, deadline - time.monotonic()))[0]:
            raise SystemExit("Mouse fixture timed out")
        chunk = os.read(0, 128)
        if not chunk or b"\x03" in chunk or b"q" in chunk:
            raise SystemExit("Mouse fixture cancelled")
        pending += chunk
        end = 0
        for match in re.finditer(rb"\x1b\[<(\d+);(\d+);(\d+)([Mm])", pending):
            code, column, row = map(int, match.groups()[:3])
            kind = ("release" if match[4] == b"m" else "wheel" if code & 64
                    else "motion" if code & 32 else "press")
            os.write(1, f"MOUSE {kind} {column} {row}\r\n".encode())
            if kind != "motion":
                seen.add(kind)
            end = match.end()
        pending = pending[end:][-64:]
finally:
    os.write(1, b"\x1b[?1006l\x1b[?1002l")
    termios.tcsetattr(0, termios.TCSANOW, saved)
