#!/usr/bin/env python3
"""
Reproducible live demo for the Windows 10/11 DuoPointer backend (`duopointer-windows`).

Starts `duopointer-windows.exe` (with the click-through Win32 HUD overlay), opens
`tests/web-testbed/index.html` in real Google Chrome / Edge, and drives simultaneous
AI cursors without moving the user's physical mouse.

Usage:
    python tools/windows_demo.py                # 2 simultaneous AI cursors (slider + drag card)
    python tools/windows_demo.py --dual-window  # 2 separate Chrome windows dragged in parallel
    python tools/windows_demo.py --agents 6     # 6 simultaneous cursors (requires Win11 3/4-finger touch gestures OFF)
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
TESTBED_URL = (REPO_ROOT / "tests" / "web-testbed" / "index.html").as_uri()
COLORS = ["#22c55e", "#38bdf8", "#f97316", "#a855f7", "#ec4899", "#eab308"]


def find_browser() -> str:
    candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    for path in candidates:
        if os.path.exists(path):
            return path
    for name in ("chrome", "msedge"):
        found = shutil.which(name)
        if found:
            return found
    raise FileNotFoundError("Could not find Chrome or Edge. Pass --browser <path>.")


def find_daemon() -> Path:
    for profile in ("release", "debug"):
        p = REPO_ROOT / "windows" / "target" / profile / "duopointer-windows.exe"
        if p.exists():
            return p
    raise FileNotFoundError(
        "duopointer-windows.exe not found. Build it first:\n  cd windows && cargo build --release"
    )


class GatewayClient:
    def __init__(self, host: str, port: int) -> None:
        self.sock = socket.create_connection((host, port), timeout=5.0)
        self.reader = self.sock.makefile("r", encoding="utf-8")

    def send(self, payload: dict) -> dict:
        self.sock.sendall((json.dumps(payload) + "\n").encode("utf-8"))
        line = self.reader.readline()
        if not line:
            raise ConnectionError("Gateway closed connection")
        return json.loads(line)

    def close(self) -> None:
        try:
            self.reader.close()
        finally:
            self.sock.close()


def get_cursor_pos() -> tuple[int, int]:
    class POINT(ctypes.Structure):
        _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]

    pt = POINT()
    ctypes.windll.user32.GetCursorPos(ctypes.byref(pt))
    return pt.x, pt.y


def run_single_window(gw: GatewayClient, browser: str, agents: int, duration: float) -> None:
    prof = tempfile.mkdtemp(prefix="duopointer-win-demo-")
    br = subprocess.Popen(
        [
            browser,
            f"--user-data-dir={prof}",
            "--window-position=100,100",
            "--window-size=1100,720",
            "--no-first-run",
            "--no-default-browser-check",
            f"--app={TESTBED_URL}",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        time.sleep(2.0)
        # Approximate DPR scaling from primary monitor
        hdc = ctypes.windll.user32.GetDC(0)
        dpi = ctypes.windll.gdi32.GetDeviceCaps(hdc, 88)  # LOGPIXELSX
        ctypes.windll.user32.ReleaseDC(0, hdc)
        dpr = max(dpi / 96.0, 1.0)

        # Window viewport origin for --app at (100, 100)
        vx = (100 + 7) * dpr
        vy = (100 + 30) * dpr

        # Targets inside tests/web-testbed/index.html: 4 sliders + 2 drag boxes
        raw_targets = [
            (98, 163, 300, 163),
            (476, 158, 596, 205),
            (98, 235, 300, 235),
            (98, 306, 300, 306),
            (98, 378, 300, 378),
            (612, 158, 720, 205),
        ][: max(1, min(agents, 6))]

        targets = [(vx + x1 * dpr, vy + y1 * dpr, vx + x2 * dpr, vy + y2 * dpr) for x1, y1, x2, y2 in raw_targets]
        p0 = get_cursor_pos()

        for i, (x1, y1, _, _) in enumerate(targets, 1):
            gw.send({"cmd": "create_agent", "id": i, "name": f"AI {i:02d}", "color": COLORS[i - 1], "x": x1, "y": y1})

        for i in range(1, len(targets) + 1):
            gw.send({"cmd": "button", "id": i, "button": "left", "pressed": True})
            time.sleep(0.025)

        steps = max(10, int(duration * 45))
        for step in range(1, steps + 1):
            t = step / float(steps)
            for i, (x1, y1, x2, y2) in enumerate(targets, 1):
                gw.send({"cmd": "move", "id": i, "x": x1 + (x2 - x1) * t, "y": y1 + (y2 - y1) * t})
            time.sleep(duration / steps)

        for i in range(1, len(targets) + 1):
            gw.send({"cmd": "button", "id": i, "button": "left", "pressed": False})
            time.sleep(0.025)

        p1 = get_cursor_pos()
        print(f"[demo] finished {len(targets)} simultaneous AI drags (your physical mouse moved {p1[0]-p0[0]}x{p1[1]-p0[1]} px freely)")
        time.sleep(1.5)
    finally:
        br.terminate()


def run_dual_window(gw: GatewayClient, browser: str, duration: float) -> None:
    prof1 = tempfile.mkdtemp(prefix="duopointer-win-d1-")
    prof2 = tempfile.mkdtemp(prefix="duopointer-win-d2-")
    br1 = subprocess.Popen(
        [
            browser,
            f"--user-data-dir={prof1}",
            "--window-position=40,80",
            "--window-size=780,640",
            "--no-first-run",
            "--no-default-browser-check",
            f"--app={TESTBED_URL}",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    br2 = subprocess.Popen(
        [
            browser,
            f"--user-data-dir={prof2}",
            "--window-position=840,80",
            "--window-size=780,640",
            "--no-first-run",
            "--no-default-browser-check",
            f"--app={TESTBED_URL}",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        time.sleep(2.2)
        hdc = ctypes.windll.user32.GetDC(0)
        dpi = ctypes.windll.gdi32.GetDeviceCaps(hdc, 88)
        ctypes.windll.user32.ReleaseDC(0, hdc)
        dpr = max(dpi / 96.0, 1.0)

        t1 = ((40 + 7 + 63) * dpr, (80 + 30 + 182) * dpr, (40 + 7 + 168) * dpr, (80 + 30 + 182) * dpr)
        t2 = ((840 + 7 + 63) * dpr, (80 + 30 + 182) * dpr, (840 + 7 + 168) * dpr, (80 + 30 + 182) * dpr)

        gw.send({"cmd": "create_agent", "id": 1, "name": "AI 01", "color": COLORS[0], "x": t1[0], "y": t1[1]})
        gw.send({"cmd": "create_agent", "id": 2, "name": "AI 02", "color": COLORS[1], "x": t2[0], "y": t2[1]})
        gw.send({"cmd": "button", "id": 1, "button": "left", "pressed": True})
        time.sleep(0.03)
        gw.send({"cmd": "button", "id": 2, "button": "left", "pressed": True})
        time.sleep(0.03)

        steps = max(10, int(duration * 45))
        for step in range(1, steps + 1):
            f = step / float(steps)
            gw.send({"cmd": "move", "id": 1, "x": t1[0] + (t1[2] - t1[0]) * f, "y": t1[1]})
            gw.send({"cmd": "move", "id": 2, "x": t2[0] + (t2[2] - t2[0]) * f, "y": t2[1]})
            time.sleep(duration / steps)

        gw.send({"cmd": "button", "id": 1, "button": "left", "pressed": False})
        time.sleep(0.03)
        gw.send({"cmd": "button", "id": 2, "button": "left", "pressed": False})
        print("[demo] finished dual-window simultaneous drag across 2 independent Chrome windows")
        time.sleep(1.5)
    finally:
        br1.terminate()
        br2.terminate()


def main() -> int:
    if sys.platform != "win32":
        print("tools/windows_demo.py is intended for Windows 10/11. On Linux use tools/agent_swarm_demo.py.", file=sys.stderr)
        return 1

    try:
        ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    parser = argparse.ArgumentParser(description="Live Windows multi-cursor demo for DuoPointer")
    parser.add_argument("--agents", type=int, default=2, help="Simultaneous AI cursors (default: 2; 3-6 requires Win11 3/4-finger touch gestures OFF)")
    parser.add_argument("--dual-window", action="store_true", help="Drag sliders simultaneously across two separate browser windows")
    parser.add_argument("--port", type=int, default=17420, help="Gateway TCP port (default: 17420)")
    parser.add_argument("--duration", type=float, default=1.4, help="Drag duration in seconds")
    parser.add_argument("--browser", type=str, default=None, help="Path to chrome.exe or msedge.exe")
    args = parser.parse_args()

    daemon_bin = find_daemon()
    browser = args.browser or find_browser()

    dp = subprocess.Popen(
        [str(daemon_bin), "--listen", f"127.0.0.1:{args.port}", "--max-pointers", str(max(args.agents, 6))],
    )
    time.sleep(0.6)
    gw = GatewayClient("127.0.0.1", args.port)
    try:
        if args.dual_window:
            run_dual_window(gw, browser, args.duration)
        else:
            run_single_window(gw, browser, args.agents, args.duration)
    finally:
        gw.close()
        dp.terminate()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
