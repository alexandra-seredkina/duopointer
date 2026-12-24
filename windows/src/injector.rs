use crate::protocol::{parse_hex_color, AgentSnapshot};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::path::Path;

const MAX_TRAIL_POINTS: usize = 16;

#[derive(Debug, Clone)]
pub struct AgentCursor {
    pub id: u32,
    pub name: String,
    pub color_hex: String,
    pub rgb: (u8, u8, u8),
    pub x: f64,
    pub y: f64,
    pub pressed: bool,
    pub trail: VecDeque<(f64, f64)>,
}

impl AgentCursor {
    pub fn new(id: u32, name: String, color_hex: String, x: f64, y: f64) -> Self {
        let rgb = parse_hex_color(&color_hex);
        Self {
            id,
            name,
            color_hex,
            rgb,
            x,
            y,
            pressed: false,
            trail: VecDeque::with_capacity(MAX_TRAIL_POINTS),
        }
    }

    pub fn push_trail(&mut self, x: f64, y: f64) {
        if self.trail.len() >= MAX_TRAIL_POINTS {
            self.trail.pop_front();
        }
        self.trail.push_back((x, y));
    }

    pub fn snapshot(&self) -> AgentSnapshot {
        AgentSnapshot {
            id: self.id,
            name: self.name.clone(),
            color: self.color_hex.clone(),
            x: self.x,
            y: self.y,
            pressed: self.pressed,
        }
    }
}

/// Maps common Linux evdev keycodes (used by DuoPointer's gateway & MCP server)
/// to Win32 Virtual-Key codes so agent scripts work identically across Linux and Windows.
pub fn evdev_to_vk(evdev: u32) -> Option<u16> {
    match evdev {
        1 => Some(0x1B),  // KEY_ESC -> VK_ESCAPE
        2 => Some(0x31),  // KEY_1
        3 => Some(0x32),  // KEY_2
        4 => Some(0x33),  // KEY_3
        5 => Some(0x34),  // KEY_4
        6 => Some(0x35),  // KEY_5
        7 => Some(0x36),  // KEY_6
        8 => Some(0x37),  // KEY_7
        9 => Some(0x38),  // KEY_8
        10 => Some(0x39), // KEY_9
        11 => Some(0x30), // KEY_0
        14 => Some(0x08), // KEY_BACKSPACE -> VK_BACK
        15 => Some(0x09), // KEY_TAB -> VK_TAB
        16 => Some(b'Q' as u16),
        17 => Some(b'W' as u16),
        18 => Some(b'E' as u16),
        19 => Some(b'R' as u16),
        20 => Some(b'T' as u16),
        21 => Some(b'Y' as u16),
        22 => Some(b'U' as u16),
        23 => Some(b'I' as u16),
        24 => Some(b'O' as u16),
        25 => Some(b'P' as u16),
        28 => Some(0x0D), // KEY_ENTER -> VK_RETURN
        29 => Some(0x11), // KEY_LEFTCTRL -> VK_CONTROL
        30 => Some(b'A' as u16),
        31 => Some(b'S' as u16),
        32 => Some(b'D' as u16),
        33 => Some(b'F' as u16),
        34 => Some(b'G' as u16),
        35 => Some(b'H' as u16),
        36 => Some(b'J' as u16),
        37 => Some(b'K' as u16),
        38 => Some(b'L' as u16),
        42 => Some(0x10), // KEY_LEFTSHIFT -> VK_SHIFT
        44 => Some(b'Z' as u16),
        45 => Some(b'X' as u16),
        46 => Some(b'C' as u16),
        47 => Some(b'V' as u16),
        48 => Some(b'B' as u16),
        49 => Some(b'N' as u16),
        50 => Some(b'M' as u16),
        56 => Some(0x12), // KEY_LEFTALT -> VK_MENU
        57 => Some(0x20), // KEY_SPACE -> VK_SPACE
        103 => Some(0x26), // KEY_UP
        105 => Some(0x25), // KEY_LEFT
        106 => Some(0x27), // KEY_RIGHT
        108 => Some(0x28), // KEY_DOWN
        111 => Some(0x2E), // KEY_DELETE
        _ => None,
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{GetLastError, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, ScreenToClient, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, SRCCOPY,
    };
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    };
    use windows_sys::Win32::UI::Input::Pointer::{
        InitializeTouchInjection, InjectTouchInput, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
        POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO,
        POINTER_TOUCH_INFO,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, PostMessageW, WindowFromPoint, PT_TOUCH, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, TOUCH_FLAG_NONE,
        TOUCH_MASK_CONTACTAREA, TOUCH_MASK_NONE, TOUCH_MASK_ORIENTATION, TOUCH_MASK_PRESSURE,
        WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    const TOUCH_FEEDBACK_NONE: u32 = 0x0000_0003;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ContactPhase {
        Down,
        Update,
        Up,
    }

    pub struct WindowsPointerEngine {
        max_pointers: u32,
        pub agents: BTreeMap<u32, AgentCursor>,
        active_contacts: BTreeMap<u32, (i32, i32)>,
        pub virtual_x: i32,
        pub virtual_y: i32,
        pub virtual_w: i32,
        pub virtual_h: i32,
    }

    impl WindowsPointerEngine {
        pub fn new(max_pointers: u32) -> Result<Self, String> {
            unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            let capped = max_pointers.clamp(1, 256);
            let ok = unsafe { InitializeTouchInjection(capped, TOUCH_FEEDBACK_NONE) };
            if ok == 0 {
                return Err(
                    "InitializeTouchInjection failed (requires Windows 8+ / Windows 10 / Windows 11)"
                        .to_string(),
                );
            }
            let (vx, vy, vw, vh) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
                )
            };
            Ok(Self {
                max_pointers: capped,
                agents: BTreeMap::new(),
                active_contacts: BTreeMap::new(),
                virtual_x: vx,
                virtual_y: vy,
                virtual_w: vw,
                virtual_h: vh,
            })
        }

        pub fn create_agent(&mut self, id: u32, name: String, color: String, x: f64, y: f64) -> Result<(), String> {
            if id == 0 {
                return Err("agent id 0 is reserved for the physical human mouse".to_string());
            }
            if !self.agents.contains_key(&id) && self.agents.len() as u32 >= self.max_pointers {
                return Err(format!("max concurrent synthetic pointers ({}) reached", self.max_pointers));
            }
            let cx = self.clamp_x(x);
            let cy = self.clamp_y(y);
            self.agents.insert(id, AgentCursor::new(id, name, color, cx, cy));
            Ok(())
        }

        pub fn remove_agent(&mut self, id: u32) -> Result<(), String> {
            if self.active_contacts.contains_key(&id) {
                let _ = self.set_button(id, "left", false);
            }
            self.agents.remove(&id);
            Ok(())
        }

        pub fn move_agent(&mut self, id: u32, x: f64, y: f64) -> Result<(), String> {
            let cx = self.clamp_x(x);
            let cy = self.clamp_y(y);
            let is_pressed = {
                let agent = self
                    .agents
                    .get_mut(&id)
                    .ok_or_else(|| format!("unknown agent id {}", id))?;
                agent.x = cx;
                agent.y = cy;
                agent.push_trail(cx, cy);
                agent.pressed
            };
            if is_pressed {
                self.active_contacts.insert(id, (cx.round() as i32, cy.round() as i32));
                self.inject_frame(None)?;
            }
            Ok(())
        }

        pub fn set_button(&mut self, id: u32, button: &str, pressed: bool) -> Result<(), String> {
            let (ix, iy, was_pressed) = {
                let agent = self
                    .agents
                    .get_mut(&id)
                    .ok_or_else(|| format!("unknown agent id {}", id))?;
                let prev = agent.pressed;
                if button.eq_ignore_ascii_case("left") {
                    agent.pressed = pressed;
                }
                (agent.x.round() as i32, agent.y.round() as i32, prev)
            };

            if button.eq_ignore_ascii_case("right") {
                // Deliver non-hijacking right-click directly to the target HWND without moving the human cursor.
                self.post_right_click_message(ix, iy, pressed);
                return Ok(());
            }

            if pressed {
                let phase = if was_pressed && self.active_contacts.contains_key(&id) {
                    ContactPhase::Update
                } else {
                    ContactPhase::Down
                };
                self.active_contacts.insert(id, (ix, iy));
                self.inject_frame(Some((id, phase)))
            } else if self.active_contacts.contains_key(&id) {
                self.active_contacts.insert(id, (ix, iy));
                let res = self.inject_frame(Some((id, ContactPhase::Up)));
                self.active_contacts.remove(&id);
                res
            } else {
                Ok(())
            }
        }

        pub fn scroll_agent(&self, id: u32, dx: f64, dy: f64) -> Result<(), String> {
            let agent = self
                .agents
                .get(&id)
                .ok_or_else(|| format!("unknown agent id {}", id))?;
            let ix = agent.x.round() as i32;
            let iy = agent.y.round() as i32;
            unsafe {
                let hwnd = WindowFromPoint(POINT { x: ix, y: iy });
                if !hwnd.is_null() {
                    let lparam = ((iy as u32 & 0xFFFF) << 16) | (ix as u32 & 0xFFFF);
                    if dy.abs() > 0.01 {
                        // Positive dy in DuoPointer = scroll down; Win32 WM_MOUSEWHEEL negative = down.
                        let wheel_delta = ((-dy * 120.0).round() as i32).clamp(-3600, 3600) as i16;
                        let wparam = ((wheel_delta as u16) as usize) << 16;
                        let _ = PostMessageW(hwnd, WM_MOUSEWHEEL, wparam, lparam as isize);
                    }
                    if dx.abs() > 0.01 {
                        let wheel_delta = ((dx * 120.0).round() as i32).clamp(-3600, 3600) as i16;
                        let wparam = ((wheel_delta as u16) as usize) << 16;
                        let _ = PostMessageW(hwnd, WM_MOUSEHWHEEL, wparam, lparam as isize);
                    }
                }
            }
            Ok(())
        }

        pub fn send_key(&self, _id: u32, evdev_keycode: u32, pressed: bool) -> Result<(), String> {
            let vk = evdev_to_vk(evdev_keycode)
                .ok_or_else(|| format!("unmapped evdev keycode {}", evdev_keycode))?;
            unsafe {
                let input = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: vk,
                            wScan: 0,
                            dwFlags: if pressed { 0 } else { KEYEVENTF_KEYUP },
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                if SendInput(1, &input, size_of::<INPUT>() as i32) == 0 {
                    return Err("SendInput(INPUT_KEYBOARD) failed".to_string());
                }
            }
            Ok(())
        }

        pub fn capture_ppm(&self, path: &str) -> Result<(), String> {
            unsafe {
                let hdc_screen = GetDC(std::ptr::null_mut());
                if hdc_screen.is_null() {
                    return Err("GetDC(NULL) failed".to_string());
                }
                let hdc_mem = CreateCompatibleDC(hdc_screen);
                let hbmp = CreateCompatibleBitmap(hdc_screen, self.virtual_w, self.virtual_h);
                let old = SelectObject(hdc_mem, hbmp);
                let ok = BitBlt(
                    hdc_mem,
                    0,
                    0,
                    self.virtual_w,
                    self.virtual_h,
                    hdc_screen,
                    self.virtual_x,
                    self.virtual_y,
                    SRCCOPY,
                );

                let mut bmi: BITMAPINFO = zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.virtual_w,
                    biHeight: -self.virtual_h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                };
                let mut bgra = vec![0u8; (self.virtual_w as usize) * (self.virtual_h as usize) * 4];
                if ok != 0 {
                    GetDIBits(
                        hdc_mem,
                        hbmp,
                        0,
                        self.virtual_h as u32,
                        bgra.as_mut_ptr() as *mut c_void,
                        &mut bmi,
                        DIB_RGB_COLORS,
                    );
                }

                SelectObject(hdc_mem, old);
                DeleteObject(hbmp);
                DeleteDC(hdc_mem);
                ReleaseDC(std::ptr::null_mut(), hdc_screen);

                if ok == 0 {
                    return Err("BitBlt screen capture failed".to_string());
                }

                if let Some(parent) = Path::new(path).parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                let mut file = File::create(path).map_err(|e| format!("create screenshot failed: {}", e))?;
                write!(file, "P6\n{} {}\n255\n", self.virtual_w, self.virtual_h)
                    .map_err(|e| format!("write header failed: {}", e))?;
                let mut rgb = Vec::with_capacity((self.virtual_w as usize) * (self.virtual_h as usize) * 3);
                for px in bgra.chunks_exact(4) {
                    rgb.push(px[2]);
                    rgb.push(px[1]);
                    rgb.push(px[0]);
                }
                file.write_all(&rgb)
                    .map_err(|e| format!("write pixels failed: {}", e))?;
            }
            Ok(())
        }

        pub fn snapshots(&self) -> Vec<AgentSnapshot> {
            self.agents.values().map(AgentCursor::snapshot).collect()
        }

        pub fn has_active_contacts(&self) -> bool {
            !self.active_contacts.is_empty()
        }

        pub fn active_contact_points(&self) -> Vec<(i32, i32)> {
            self.active_contacts.values().copied().collect()
        }

        fn post_right_click_message(&self, x: i32, y: i32, pressed: bool) {
            unsafe {
                let hwnd = WindowFromPoint(POINT { x, y });
                if hwnd.is_null() {
                    return;
                }
                let mut pt = POINT { x, y };
                if ScreenToClient(hwnd, &mut pt) != 0 {
                    let lparam = ((pt.y as u32 & 0xFFFF) << 16) | (pt.x as u32 & 0xFFFF);
                    let msg = if pressed { WM_RBUTTONDOWN } else { WM_RBUTTONUP };
                    let wparam = if pressed { 0x0002usize } else { 0usize }; // MK_RBUTTON
                    let _ = PostMessageW(hwnd, msg, wparam, lparam as isize);
                }
            }
        }

        /// Atomically injects ALL active touch contacts in a single Win32 `InjectTouchInput` frame.
        /// Windows requires every currently-held contact to be included in each call so multi-agent
        /// drags happen simultaneously across single or multi-monitor desktops without moving the human mouse.
        fn inject_frame(&self, transition: Option<(u32, ContactPhase)>) -> Result<(), String> {
            if self.active_contacts.is_empty() {
                return Ok(());
            }
            let mut batch: Vec<POINTER_TOUCH_INFO> = Vec::with_capacity(self.active_contacts.len());
            for (&agent_id, &(px, py)) in &self.active_contacts {
                let phase = match transition {
                    Some((tid, p)) if tid == agent_id => p,
                    _ => ContactPhase::Update,
                };
                let flags = match phase {
                    ContactPhase::Down => POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                    ContactPhase::Update => POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                    ContactPhase::Up => POINTER_FLAG_UP,
                };
                let mut touch: POINTER_TOUCH_INFO = unsafe { zeroed() };
                touch.pointerInfo = POINTER_INFO {
                    pointerType: PT_TOUCH,
                    pointerId: agent_id,
                    frameId: 0,
                    pointerFlags: flags,
                    sourceDevice: std::ptr::null_mut(),
                    hwndTarget: std::ptr::null_mut(),
                    ptPixelLocation: POINT { x: px, y: py },
                    ptHimetricLocation: POINT { x: 0, y: 0 },
                    ptPixelLocationRaw: POINT { x: 0, y: 0 },
                    ptHimetricLocationRaw: POINT { x: 0, y: 0 },
                    dwTime: 0,
                    historyCount: 0,
                    InputData: 0,
                    dwKeyStates: 0,
                    PerformanceCount: 0,
                    ButtonChangeType: 0,
                };
                touch.touchFlags = TOUCH_FLAG_NONE;
                touch.touchMask = if phase == ContactPhase::Up {
                    TOUCH_MASK_NONE
                } else {
                    TOUCH_MASK_CONTACTAREA | TOUCH_MASK_ORIENTATION | TOUCH_MASK_PRESSURE
                };
                touch.rcContact = RECT {
                    left: px - 2,
                    top: py - 2,
                    right: px + 2,
                    bottom: py + 2,
                };
                touch.rcContactRaw = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                touch.orientation = 90;
                touch.pressure = if phase == ContactPhase::Up { 0 } else { 512 };
                batch.push(touch);
            }

            let ok = unsafe { InjectTouchInput(batch.len() as u32, batch.as_ptr()) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(format!(
                    "InjectTouchInput failed (Win32 error {}; target window may be elevated/UIPI)",
                    err
                ));
            }
            Ok(())
        }

        fn clamp_x(&self, x: f64) -> f64 {
            let min = self.virtual_x as f64;
            let max = (self.virtual_x + self.virtual_w - 1) as f64;
            x.clamp(min, max)
        }

        fn clamp_y(&self, y: f64) -> f64 {
            let min = self.virtual_y as f64;
            let max = (self.virtual_y + self.virtual_h - 1) as f64;
            y.clamp(min, max)
        }
    }

    impl Drop for WindowsPointerEngine {
        fn drop(&mut self) {
            // Release any held contacts cleanly on shutdown.
            let held: Vec<u32> = self.active_contacts.keys().copied().collect();
            for id in held {
                let _ = self.set_button(id, "left", false);
            }
        }
    }
    /// Returns `true` when Windows 11's system-level 3- and 4-finger touchscreen gesture
    /// recognizer (`HKCU\Control Panel\Desktop\TouchGestureSetting`) is enabled (default `1` or unset).
    /// When enabled, Windows Shell intercepts 3+ simultaneous `InjectTouchInput` contacts and sends
    /// `POINTER_FLAG_CANCEL` (`pointercancel`) to apps; 1-2 simultaneous AI pointers + the physical
    /// human mouse work out-of-the-box regardless.
    pub fn win11_multifinger_gestures_enabled() -> bool {
        let subkey: Vec<u16> = "Control Panel\\Desktop\0".encode_utf16().collect();
        let value_name: Vec<u16> = "TouchGestureSetting\0".encode_utf16().collect();
        let mut data: u32 = 1;
        let mut data_size: u32 = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32) as *mut c_void,
                &mut data_size,
            )
        };
        if status == 0 {
            data != 0
        } else {
            // Unset on Windows 11 defaults to enabled (1).
            true
        }
    }
}

#[cfg(windows)]
pub use win32::{win11_multifinger_gestures_enabled, WindowsPointerEngine};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_evdev_keycodes_to_win32_vk() {
        assert_eq!(evdev_to_vk(1), Some(0x1B)); // Esc
        assert_eq!(evdev_to_vk(28), Some(0x0D)); // Enter
        assert_eq!(evdev_to_vk(57), Some(0x20)); // Space
        assert_eq!(evdev_to_vk(30), Some(b'A' as u16));
        assert_eq!(evdev_to_vk(9999), None);
    }

    #[test]
    fn agent_cursor_bounds_motion_trail() {
        let mut c = AgentCursor::new(1, "AI 01".into(), "#22c55e".into(), 10.0, 20.0);
        for i in 0..30 {
            c.push_trail(i as f64, i as f64);
        }
        assert_eq!(c.trail.len(), MAX_TRAIL_POINTS);
        assert_eq!(c.rgb, (0x22, 0xc5, 0x5e));
    }
}
