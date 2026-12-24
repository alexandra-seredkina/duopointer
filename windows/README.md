# DuoPointer — Windows 10/11 Native Multi-Pointer Backend (`duopointer-windows`)

A native Rust backend for **Windows 10 and Windows 11** that implements the exact same **Agent Input Gateway** JSON protocol as `compositor/` (`duopointer-compositor`) and works directly with `mcp/duopointer_mcp.py`.

Instead of teleporting or hijacking the user's physical mouse cursor (`SetCursorPos` / `SendInput(INPUT_MOUSE)`), `duopointer-windows` uses Windows' native multi-touch pointer injection pipeline (`InitializeTouchInjection` + `InjectTouchInput` with `PT_TOUCH`) paired with a pure Win32 click-through ARGB HUD overlay (`UpdateLayeredWindow`):

* **Zero mouse hijacking:** The human user's physical mouse cursor remains 100% free and independent while AI cursors click, drag sliders, move cards, and scroll in real unmodified browsers and desktop apps.
* **True simultaneous multi-pointer dragging:** All active AI contacts are submitted atomically in a single `InjectTouchInput` frame — supporting concurrent drags both inside a single window and across multiple separate windows at the same millisecond.
* **Multi-monitor & Per-Monitor DPI v2 aware:** Automatically spans the full virtual desktop (`SM_XVIRTUALSCREEN..SM_CXVIRTUALSCREEN`, including monitors positioned to the left of the primary display) and operates in physical screen pixels (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`).
* **Non-occluding Win32 HUD overlay:** Renders colored AI pointer arrows, `AI 01`–`AI NN` badges, active press rings, and fading motion trails on a permanently click-through `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` surface that never steals focus and never blocks injected touch or human mouse input.

---

## Architecture

| Component | Implementation | Purpose |
| :--- | :--- | :--- |
| `src/injector.rs` | `InitializeTouchInjection` + `InjectTouchInput` (`PT_TOUCH`) | Atomic multi-pointer frame injection without moving the physical mouse cursor; `WM_MOUSEWHEEL` / `WM_RBUTTONDOWN` targeted via `WindowFromPoint`; Linux evdev → Win32 VK keycode mapping; `BitBlt` virtual-desktop P6 PPM screenshots |
| `src/overlay.rs` | Win32 `UpdateLayeredWindow` + 32-bit premultiplied ARGB DIB | 60 FPS transparent click-through cursor HUD (`WM_NCHITTEST -> HTTRANSPARENT`, `height - 1` anti-occlusion guard) |
| `src/gateway.rs` | Loopback TCP (`127.0.0.1:17420`, newline-delimited JSON) | Protocol-compatible with Linux `compositor/src/gateway.rs` and `mcp/duopointer_mcp.py --socket tcp://127.0.0.1:17420` |
| `src/protocol.rs` | `serde_json` commands & replies | `create_agent`, `remove_agent`, `move`, `button`, `scroll`, `key`, `screenshot`, `record`, `list_state` |

---

## Build & Run

Requires Rust (`cargo`) on Windows 10/11 (no external SDKs or drivers needed):

```powershell
cd windows
cargo build --release

# Start the gateway (127.0.0.1:17420) + click-through HUD overlay
.\target\release\duopointer-windows.exe

# Optional flags:
#   --listen 127.0.0.1:17420   Gateway loopback bind address
#   --max-pointers 16          Max concurrent synthetic PT_TOUCH contacts (1..256)
#   --no-overlay               Disable the Win32 HUD overlay
```

> **Startup order for Chromium / Chrome:** Start `duopointer-windows.exe` **before** launching Chrome/Edge on non-touch desktop PCs so Chromium detects `navigator.maxTouchPoints > 0` during browser initialization.

### Connect the MCP Server on Windows

```powershell
python mcp\duopointer_mcp.py --socket tcp://127.0.0.1:17420
```

On Windows, `mcp/duopointer_mcp.py` defaults to `tcp://127.0.0.1:17420` automatically when `--socket` / `DUOPOINTER_SOCKET` is not specified.

### Run the Live Browser Demo

```powershell
# Simultaneous 2-agent drag (Channel 1 slider + Node A box) in real Chrome while your mouse stays free:
python tools\windows_demo.py

# Simultaneous drag across TWO separate Chrome windows side-by-side:
python tools\windows_demo.py --dual-window
```

---

## Windows 11 Note: 3+ Simultaneous Pointers (`TouchGestureSetting`)

* **1–2 simultaneous AI pointers + 1 physical human mouse (3 independent pointers total)** work **out-of-the-box** on stock Windows 10 and Windows 11, both inside a single window and across two separate browser windows simultaneously.
* **3–16+ simultaneous AI pointers** on Windows 11 are intercepted by Windows' built-in system gesture recognizer (*Three- and four-finger touch gestures*), which swallows 3+ simultaneous contacts and delivers `WM_POINTERCAPTURECHANGED` (`pointercancel`) to applications.
* To enable 3–16+ simultaneous AI pointers on Windows 11, turn off system multi-finger touch gestures:
  1. Open **Settings → Bluetooth & devices → Touch**, and set **Three- and four-finger touch gestures** to **Off** (or set `HKCU\Control Panel\Desktop\TouchGestureSetting` = `DWORD 0` and sign out/in).
  2. `duopointer-windows` checks this registry key read-only on startup and logs a reminder if `--max-pointers >= 3` while system 3/4-finger gestures are still active.

---

## Honest Platform Limitations on Windows

Unlike DuoPointer's Linux Wayland compositor (`compositor/`), Windows does not expose a multi-seat compositor API to user-mode applications, so a few OS-level constraints remain:

1. **No hover without contact (`PT_TOUCH`):** Synthetic touch pointers emit `pointerdown` / `pointermove` / `pointerup` while pressed; moving an unpressed agent updates the HUD arrow smoothly without emitting hover events (`mousemove`) to underlying apps.
2. **Single OS keyboard focus:** `SendInput(INPUT_KEYBOARD)` routes keyboard events to the currently focused Windows window (unlike Wayland's per-seat `wl_keyboard` focus).
3. **UIPI (User Interface Privilege Isolation):** Medium-integrity processes cannot inject pointer input into elevated (Administrator / UAC) windows. Run `duopointer-windows` at the same integrity level if targeting elevated apps.
4. **Right-click & scroll routing:** Delivered via targeted `WM_RBUTTONDOWN`/`WM_RBUTTONUP` and `WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL` to `WindowFromPoint` so the physical mouse cursor is never moved; some custom game/DirectInput surfaces ignore posted wheel messages.

---

## Verification

Tested live on **Windows 11 (125% DPI, dual-monitor virtual desktop `4480x1443` at `(-1920, 0)`)** against unmodified Google Chrome and `tests/web-testbed/index.html`:

* **Unit & MCP tests:** `cargo test` (`4/4` passing, 0 warnings) and `python mcp/test_mcp.py -v` (`5/5` passing on Windows, including live loopback TCP gateway transport).
* **Single-window concurrent drag with HUD overlay:** `AI 01` dragged `Channel 1` slider (`50% → 88%`) and `AI 02` dragged `Node A` (`(24px, 24px) → (134px, 65px)`) simultaneously (`cancels: 0`) while the human mouse moved freely (`delta (-436, 370)` px).
* **Dual-window concurrent drag with HUD overlay:** Two independent Chrome windows side-by-side — `AI 01` dragged Window 1's `Channel 1` (`50% → 86%`) and `AI 02` dragged Window 2's `Channel 1` (`50% → 86%`) at the exact same millisecond, with zero physical mouse interference.
