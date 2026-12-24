# DuoPointer — N-Seat Multi-Cursor & Multi-Agent Wayland Stack

![DuoPointer Real Mozilla Firefox + Real Chromium Running 6 Simultaneous AI Cursors](media/duopointer-firefox-chromium.gif)

**6 simultaneous AI cursors (`AI 01`–`AI 06`) operating across REAL Mozilla Firefox (left) and REAL Chromium (right) at the exact same millisecond** inside `duopointer-compositor`:
* **Mozilla Firefox (left):** `AI 01` drags `AUTH FIX` (`TODO → DONE`), `AI 02` drags `API TEST` (`TODO → DONE`), and `AI 03` draws a live freehand curve simultaneously.
* **Chromium (right):** `AI 04` drags `BUILD CI` (`TODO → DONE`), `AI 05` drags `DEPLOY` (`TODO → DONE`), and `AI 06` draws a live freehand curve simultaneously — **impossible with a single mouse**.
* Full HD video: [media/duopointer-firefox-chromium.mp4](media/duopointer-firefox-chromium.mp4) | Screenshot: [media/duopointer-firefox-chromium.png](media/duopointer-firefox-chromium.png)

**DuoPointer** is a full-stack Linux (Wayland) initiative enabling **N independent parallel cursors (Human + multiple AI agents or multiple physical pointing devices)** on a single desktop — with **concurrent multi-window focus**, **simultaneous intra-window dragging**, and **upstream-first patches** for **GTK4**, **Qt6**, **Firefox**, and **Chromium**.

> **Mission:** Make concurrent multi-pointer & multi-agent input a first-class, standard capability in the Linux desktop ecosystem (Wayland + GTK4 + Qt6 + Browsers), rather than a fragile single-cursor hack.

---

## Why This Matters

Modern Linux desktops still assume **"1 user = 1 cursor = 1 focused window"**. This breaks three major workflows:
1. **Concurrent AI Computer-Use:** Today, when an AI agent operates your desktop, it hijacks your mouse and keyboard — you can't work alongside it, and you can't run 5 agents across 5 windows in parallel.
2. **Multi-Device / Two-Handed Workflows:** Using a trackpad + mouse (or two mice) simultaneously in editors, DAWs, and scientific tools without losing window focus.
3. **Real-Time Collaboration & Accessibility:** Multiple people sharing a display or remote Wayland session (`ext-transient-seat-v1`).

---

## Visual Proof (Live Demo)

![DuoPointer 8 AI Agents Screenshot](media/duopointer-8agents-dualwindow.png)

In the demo above (recorded directly from `duopointer-compositor` in nested mode):
* **2 independent Wayland windows** sit side-by-side — **both remain `ACTIVATED` simultaneously** (green header bars, zero focus-stealing).
* **8 colored AI agents (`AI 01`–`AI 08`)** + **1 `Human` cursor** move and drag all **8 interactive sliders simultaneously** across both windows via our **Agent Input Gateway** (`/tmp/duopointer-gateway.sock`).
* Full HD video: [media/duopointer-8agents-dualwindow.mp4](media/duopointer-8agents-dualwindow.mp4)

### Unmodified Chromium Running 6 Simultaneous AI Pointers (Live Video / GIF)

![DuoPointer Real Chromium 6 Active Pointers](media/duopointer-browser-testbed.gif)

Real unmodified **Chromium** (`--ozone-platform=wayland`) running full-width inside `duopointer-compositor` with `tests/web-testbed/index.html`: **6 concurrent AI agents** (`AI 01`–`AI 04` dragging all 4 HTML5 sliders + `AI 05`–`AI 06` dragging canvas cards simultaneously) while `Human` moves freely.
* Full HD video: [media/duopointer-browser-testbed.mp4](media/duopointer-browser-testbed.mp4) | Screenshot: [media/duopointer-browser-testbed.png](media/duopointer-browser-testbed.png)

---

## Architecture (4 Layers)

See [ARCHITECTURE.md](ARCHITECTURE.md) for the full design.

1. **Layer 1–2 — `duopointer-compositor` (Rust / `wayland-server`):**
   * Per-client virtualized `wl_seat` + simultaneous `xdg_toplevel.activated` across windows.
   * Hybrid `wl_pointer` → `wl_touch` translation when N cursors press/drag inside the same window (zero changes needed in legacy apps & web canvas apps).
   * **Agent Input Gateway** (Unix socket JSON API) + visual overlay (colored cursors, agent badges, smooth motion trails).
2. **Layer 3 — Systemic Toolkit Fixes (`GTK4` & `Qt6`):**
   * Small, atomic upstream-ready bugfixes to `GdkSeat` / `GdkDevice` (GTK4) and `QPointingDevice` / `qtwayland` (Qt6) for native multi-seat grabs, hover, and popups.
3. **Layer 4 — Browser Integration (`Firefox` & `Chromium`):**
   * Mapping multiple Wayland `wl_seat` pointers to distinct W3C `PointerEvent` `pointerId`s (`pointerType: "mouse"`), aligning browser Wayland backends with the W3C Pointer Events spec.

---

## Upstream Ecosystem Tracker

| Project | Target Platform | Scope | Status |
| :--- | :--- | :--- | :--- |
| **Wayland (`wayland-devel`)** | freedesktop.org | Multi-seat focus & concurrent computer-use RFC + demo | **RFC sent** ([RFC-wayland-devel.md](RFC-wayland-devel.md)) |
| **GTK 4** | GitLab GNOME | Atomic `GdkSeat` / `GdkDevice` multi-seat grab & titlebar fixes | **MR open** ([gtk!10891](https://gitlab.gnome.org/GNOME/gtk/-/merge_requests/10891), fixes [#8652](https://gitlab.gnome.org/GNOME/gtk/-/work_items/8652), [#8653](https://gitlab.gnome.org/GNOME/gtk/-/work_items/8653)) |
| **Qt 6 (`qtbase/wayland`)** | Qt Bug Tracker / Gerrit | Per-seat mouse `QPointingDevice` registration | **Filed & build-verified** ([QTBUG-154103](https://qt-project.atlassian.net/browse/QTBUG-154103), 803/803 Ninja targets, 0 warnings — [patch](patches/qt6/GERRIT-0001-description.md)) |
| **Firefox** | Bugzilla / Phabricator | `widget/gtk/nsWindow.cpp` per-`GdkDevice` W3C `PointerEvent` `pointerId` | **Filed** ([Bug 2109586](https://bugzilla.mozilla.org/show_bug.cgi?id=2109586)) |
| **Chromium** | Issue Tracker / Gerrit (`ozone/wayland`) | `WaylandConnection::seats_` + per-seat focus + Blink `PointerEventFactory` | **Triaged (`Available`, `Linux-Wayland`)** ([Issue 600090913](https://issues.chromium.org/issues/600090913)) |
| **Hyprland** | `hyprpm` Plugin | Native C++23 multi-cursor plugin + Agent Input Gateway (`hyprland-plugin/`) | **Ready** ([hyprland-plugin/README.md](hyprland-plugin/README.md)) |
| **XFCE / X11 & Linux WMs** | X11 MPX + WM Roadmap | 1-command X11 MPX CLI (`tools/xfce-mpx/`) + Sway/KWin/Mutter matrix | **Ready** ([docs/wm-matrix.md](docs/wm-matrix.md)) |
| **Windows 10 / 11** | Win32 `InjectTouchInput` + Layered HUD | Native Rust multi-pointer backend (`windows/`) + TCP Agent Gateway (`mcp/`) | **Ready** ([windows/README.md](windows/README.md)) |

---

## Quick Start

```bash
# 1. Build and run the N-cursor Wayland compositor (nested window)
cd compositor
cargo run -- --debug-dual-input

# 2. In another terminal, launch two native Wayland demo windows
WAYLAND_DISPLAY=duopointer-0 ./target/debug/demo_window "Window A" &
WAYLAND_DISPLAY=duopointer-0 ./target/debug/demo_window "Window B" &

# 3. Spawn 6+ concurrent AI agent cursors
python3 ../tools/agent_swarm_demo.py 30

# Or record the full-width 6-agent Chromium showcase (PNG + MP4 + GIF):
python3 ../tools/record_browser_demo.py
```

---

## Documentation, Plugins & Tools

* [ARCHITECTURE.md](ARCHITECTURE.md) — 4-layer architecture & data flow
* [RFC-wayland-devel.md](RFC-wayland-devel.md) — RFC posted to `wayland-devel@lists.freedesktop.org`
* [docs/wm-matrix.md](docs/wm-matrix.md) — Linux WM multi-seat audit & upstream roadmap (XFCE/X11, Hyprland, Sway/wlroots, KWin, Mutter)
* [hyprland-plugin/README.md](hyprland-plugin/README.md) — Native C++23 Hyprland multi-cursor plugin (`hyprpm.toml` + Agent Input Gateway)
* [tools/xfce-mpx/README.md](tools/xfce-mpx/README.md) — Safe 1-command X11 MPX dual-cursor CLI for XFCE / Xorg desktops
* [mcp/README.md](mcp/README.md) & [tools/install-local.sh](tools/install-local.sh) — Opt-in stdio MCP server (`duopointer_mcp.py`) and non-invasive `~/.local/bin` installer
* [windows/README.md](windows/README.md) & [tools/windows_demo.py](tools/windows_demo.py) — Native Windows 10/11 multi-pointer backend (`InjectTouchInput` + click-through Win32 HUD + TCP gateway)
* [toolkits/gtk4-multiseat-audit.md](toolkits/gtk4-multiseat-audit.md) — GTK 4 `gdk/wayland/` multi-seat audit
* [toolkits/qt6-multiseat-audit.md](toolkits/qt6-multiseat-audit.md) & [toolkits/verify-qt6-patch.sh](toolkits/verify-qt6-patch.sh) — Qt 6 `qtbase` Wayland audit & Docker build verifier
* [browser/browser-wayland-audit.md](browser/browser-wayland-audit.md) — Firefox & Chromium Wayland multi-seat audit
* [compositor/README.md](compositor/README.md) & [tools/vm/README.md](tools/vm/README.md) — Build, nested mode, and QEMU/KVM dual-mouse VM guide
