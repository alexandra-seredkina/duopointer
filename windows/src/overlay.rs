//! Pure Win32 transparent, permanently click-through per-agent cursor HUD sprites.
//!
//! Instead of spanning a single full-desktop layered window over the user's mouse cursor
//! (which forces DWM to re-compose the entire virtual screen on every frame), each AI agent
//! gets its own tiny `112x56` `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`
//! sprite window (~25 KB ARGB DIB). Moving an agent simply repositions its tiny sprite via
//! `SetWindowPos` without touching pixels anywhere near the human user's physical mouse cursor.
//!
//! Because Windows 8/10/11 automatically suppresses the hardware mouse cursor (`CURSOR_SUPPRESSED`)
//! and may warp the logical cursor position onto a primary `PT_TOUCH` down point, we also maintain
//! a tiny `64x64` click-through `HumanCursorSprite` backed by Raw Input (`WM_INPUT`) and live
//! `HCURSOR` cloning (`GetIconInfo` + `GetDIBits`). This keeps the user's exact real cursor shape
//! (`IDC_ARROW`, `IDC_HAND`, `IDC_IBEAM`, custom cursors) rock-solid at their true physical mouse
//! position with zero flicker, zero disappearing when stationary, and zero warp toward AI contacts.

#[cfg(windows)]
mod win32_hud {
    use crate::injector::AgentCursor;
    use std::cell::Cell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetObjectW, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorInfo,
        GetIconInfo, LoadCursorW, PeekMessageW, RegisterClassW, SetCursorPos, SetWindowPos,
        ShowWindow, TranslateMessage, UpdateLayeredWindow, CURSORINFO, CURSOR_SHOWING,
        CURSOR_SUPPRESSED, HCURSOR, HTTRANSPARENT, HWND_TOPMOST, ICONINFO, IDC_ARROW, MSG,
        PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
        SW_SHOWNOACTIVATE,
        ULW_ALPHA, WM_INPUT, WM_NCHITTEST, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const SPRITE_W: i32 = 112;
    const SPRITE_H: i32 = 56;
    const HOTSPOT_X: i32 = 18;
    const HOTSPOT_Y: i32 = 18;
    const HUMAN_W: i32 = 64;
    const HUMAN_H: i32 = 64;
    const STATIONARY_THRESHOLD: Duration = Duration::from_millis(35);

    thread_local! {
        static RAW_MOUSE_SEQ: Cell<u64> = const { Cell::new(0) };
        static LAST_RAW_MOUSE_AT: Cell<Option<Instant>> = const { Cell::new(None) };
        static RAW_MOUSE_DX: Cell<i32> = const { Cell::new(0) };
        static RAW_MOUSE_DY: Cell<i32> = const { Cell::new(0) };
        static RAW_MOUSE_TRAVEL: Cell<i32> = const { Cell::new(0) };
    }

    fn record_raw_mouse_activity(dx: i32, dy: i32) {
        RAW_MOUSE_SEQ.with(|c| c.set(c.get().wrapping_add(1)));
        LAST_RAW_MOUSE_AT.with(|c| c.set(Some(Instant::now())));
        RAW_MOUSE_DX.with(|c| c.set(c.get().saturating_add(dx)));
        RAW_MOUSE_DY.with(|c| c.set(c.get().saturating_add(dy)));
        RAW_MOUSE_TRAVEL.with(|c| c.set(c.get().saturating_add(dx.abs()).saturating_add(dy.abs())));
    }

    fn take_raw_mouse_delta() -> (i32, i32, i32) {
        let dx = RAW_MOUSE_DX.with(|c| c.replace(0));
        let dy = RAW_MOUSE_DY.with(|c| c.replace(0));
        let travel = RAW_MOUSE_TRAVEL.with(|c| c.replace(0));
        (dx, dy, travel)
    }

    fn raw_mouse_seq() -> u64 {
        RAW_MOUSE_SEQ.with(|c| c.get())
    }

    fn raw_mouse_moved_within(dur: Duration) -> bool {
        LAST_RAW_MOUSE_AT.with(|c| c.get().map_or(false, |t| t.elapsed() <= dur))
    }

    fn is_near_any_contact(x: i32, y: i32, contacts: &[(i32, i32)], radius: i32) -> bool {
        contacts
            .iter()
            .any(|&(cx, cy)| (x - cx).abs() <= radius && (y - cy).abs() <= radius)
    }

    /// Tiny 64x64 click-through mirror of the human user's actual Windows system cursor.
    ///
    /// Tracks real physical HID mouse movement via `WM_INPUT` (`RIDEV_INPUTSINK`), clones the
    /// live `HCURSOR` shape and hotspot via `GetIconInfo` + `GetDIBits`, guards against Win32
    /// touch-down cursor warps (`SetCursorPos` restoration), and seamlessly stays visible when
    /// Windows enters `CURSOR_SUPPRESSED` during or right after `InjectTouchInput`.
    struct HumanCursorSprite {
        hwnd: HWND,
        hdc_mem: HDC,
        hbmp: HBITMAP,
        pixels: *mut u8,
        shown: bool,
        last_win_x: i32,
        last_win_y: i32,
        hot_x: i32,
        hot_y: i32,
        cached_hcursor: HCURSOR,
        last_human_pos: Option<(i32, i32)>,
        last_seen_raw_seq: u64,
    }

    impl HumanCursorSprite {
        fn new(class_name: *const u16) -> Result<Self, String> {
            unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name,
                    class_name,
                    WS_POPUP,
                    0,
                    0,
                    HUMAN_W,
                    HUMAN_H,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    return Err("CreateWindowExW failed for human cursor sprite".to_string());
                }

                // Register Raw Input mouse listener so we know with kernel certainty when
                // the physical human mouse actually moved vs when Win32 warped GetCursorPos().
                let rid = RAWINPUTDEVICE {
                    usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
                    usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: hwnd,
                };
                let _ = RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);

                let hdc_screen = GetDC(std::ptr::null_mut());
                let hdc_mem = CreateCompatibleDC(hdc_screen);
                let mut bmi: BITMAPINFO = zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: HUMAN_W,
                    biHeight: -HUMAN_H,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                };
                let mut bits: *mut c_void = std::ptr::null_mut();
                let hbmp = CreateDIBSection(
                    hdc_screen,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits,
                    std::ptr::null_mut(),
                    0,
                );
                ReleaseDC(std::ptr::null_mut(), hdc_screen);
                if hbmp.is_null() || bits.is_null() {
                    DeleteDC(hdc_mem);
                    DestroyWindow(hwnd);
                    return Err("CreateDIBSection failed for human cursor sprite".to_string());
                }
                SelectObject(hdc_mem, hbmp);
                ShowWindow(hwnd, SW_HIDE);

                let mut ci: CURSORINFO = zeroed();
                ci.cbSize = size_of::<CURSORINFO>() as u32;
                let init_pos = if GetCursorInfo(&mut ci) != 0 {
                    Some((ci.ptScreenPos.x, ci.ptScreenPos.y))
                } else {
                    None
                };

                let mut sprite = Self {
                    hwnd,
                    hdc_mem,
                    hbmp,
                    pixels: bits as *mut u8,
                    shown: false,
                    last_win_x: i32::MIN,
                    last_win_y: i32::MIN,
                    hot_x: 0,
                    hot_y: 0,
                    cached_hcursor: std::ptr::null_mut(),
                    last_human_pos: init_pos,
                    last_seen_raw_seq: raw_mouse_seq(),
                };

                // Always clone the system's native IDC_ARROW (exact OS DPI & theme) so
                // touch-target cursor shapes from Chrome (e.g. ew-resize slider / I-beam)
                // never pollute the user's fallback cursor sprite.
                let arrow_hc = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
                if !sprite.clone_hcursor(arrow_hc) {
                    sprite.draw_fallback_arrow();
                }

                Ok(sprite)
            }
        }

        fn upload_layered(&mut self, win_x: i32, win_y: i32) {
            unsafe {
                let hdc_screen = GetDC(std::ptr::null_mut());
                let dst = POINT { x: win_x, y: win_y };
                let size = SIZE {
                    cx: HUMAN_W,
                    cy: HUMAN_H,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    hdc_screen,
                    &dst,
                    &size,
                    self.hdc_mem,
                    &src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                ReleaseDC(std::ptr::null_mut(), hdc_screen);
            }
            self.last_win_x = win_x;
            self.last_win_y = win_y;
        }

        fn draw_fallback_arrow(&mut self) {
            let total = (HUMAN_W as usize) * (HUMAN_H as usize) * 4;
            let buf = unsafe { std::slice::from_raw_parts_mut(self.pixels, total) };
            buf.fill(0);
            draw_human_cursor_arrow(buf, HUMAN_W, HUMAN_H, 0, 0);
            self.hot_x = 0;
            self.hot_y = 0;
            let (wx, wy) = self
                .last_human_pos
                .unwrap_or((0, 0));
            self.upload_layered(wx, wy);
        }

        /// Clones a real Win32 `HCURSOR` (both color ARGB and monochrome AND/XOR masks)
        /// into our `64x64` premultiplied BGRA DIB with exact hotspot alignment.
        fn clone_hcursor(&mut self, hcursor: HCURSOR) -> bool {
            if hcursor.is_null() {
                return false;
            }
            if hcursor == self.cached_hcursor {
                return true;
            }
            unsafe {
                let mut ii: ICONINFO = zeroed();
                if GetIconInfo(hcursor, &mut ii) == 0 {
                    return false;
                }
                let ok = self.render_iconinfo_to_dib(&ii);
                if !ii.hbmMask.is_null() {
                    DeleteObject(ii.hbmMask);
                }
                if !ii.hbmColor.is_null() {
                    DeleteObject(ii.hbmColor);
                }
                if ok {
                    self.hot_x = (ii.xHotspot as i32).clamp(0, HUMAN_W - 1);
                    self.hot_y = (ii.yHotspot as i32).clamp(0, HUMAN_H - 1);
                    self.cached_hcursor = hcursor;
                    let (hx, hy) = self.last_human_pos.unwrap_or((0, 0));
                    self.upload_layered(hx - self.hot_x, hy - self.hot_y);
                }
                ok
            }
        }

        unsafe fn render_iconinfo_to_dib(&mut self, ii: &ICONINFO) -> bool {
            if ii.hbmMask.is_null() {
                return false;
            }
            let total = (HUMAN_W as usize) * (HUMAN_H as usize) * 4;
            let dst = std::slice::from_raw_parts_mut(self.pixels, total);
            dst.fill(0);

            let hdc_screen = GetDC(std::ptr::null_mut());
            let mut rendered_any = false;

            if !ii.hbmColor.is_null() {
                let mut bm: BITMAP = zeroed();
                if GetObjectW(
                    ii.hbmColor,
                    size_of::<BITMAP>() as i32,
                    (&mut bm as *mut BITMAP) as *mut c_void,
                ) != 0
                {
                    let cw = bm.bmWidth.clamp(1, HUMAN_W);
                    let ch = bm.bmHeight.abs().clamp(1, HUMAN_H);
                    let color_px = read_bitmap_bgra(hdc_screen, ii.hbmColor, bm.bmWidth, bm.bmHeight.abs());
                    let mask_px = read_bitmap_bgra(hdc_screen, ii.hbmMask, bm.bmWidth, bm.bmHeight.abs());
                    if let Some(cpx) = color_px {
                        let has_alpha = cpx.chunks_exact(4).any(|p| p[3] != 0);
                        for y in 0..ch {
                            for x in 0..cw {
                                let si = ((y as usize) * (bm.bmWidth as usize) + (x as usize)) * 4;
                                let di = ((y as usize) * (HUMAN_W as usize) + (x as usize)) * 4;
                                if si + 3 >= cpx.len() {
                                    continue;
                                }
                                let b = cpx[si];
                                let g = cpx[si + 1];
                                let r = cpx[si + 2];
                                let a = if has_alpha {
                                    cpx[si + 3]
                                } else if let Some(ref mpx) = mask_px {
                                    if si < mpx.len() && mpx[si] == 0 { 255 } else { 0 }
                                } else {
                                    255
                                };
                                if a > 0 {
                                    let a32 = a as u32;
                                    dst[di] = ((b as u32 * a32) / 255) as u8;
                                    dst[di + 1] = ((g as u32 * a32) / 255) as u8;
                                    dst[di + 2] = ((r as u32 * a32) / 255) as u8;
                                    dst[di + 3] = a;
                                    rendered_any = true;
                                }
                            }
                        }
                    }
                }
            } else {
                // Monochrome cursor (standard Windows ARROW, HAND, IBEAM, SIZENS, etc.):
                // hbmMask is double-height: top half = AND mask, bottom half = XOR mask.
                let mut bm: BITMAP = zeroed();
                if GetObjectW(
                    ii.hbmMask,
                    size_of::<BITMAP>() as i32,
                    (&mut bm as *mut BITMAP) as *mut c_void,
                ) != 0
                {
                    let mw = bm.bmWidth;
                    let mh_total = bm.bmHeight.abs();
                    let ch = (mh_total / 2).clamp(1, HUMAN_H);
                    let cw = mw.clamp(1, HUMAN_W);
                    if let Some(mpx) = read_bitmap_bgra(hdc_screen, ii.hbmMask, mw, mh_total) {
                        let mut invert_pts: Vec<(i32, i32)> = Vec::new();
                        for y in 0..ch {
                            for x in 0..cw {
                                let and_idx = ((y as usize) * (mw as usize) + (x as usize)) * 4;
                                let xor_idx =
                                    (((y + ch) as usize) * (mw as usize) + (x as usize)) * 4;
                                if xor_idx + 3 >= mpx.len() {
                                    continue;
                                }
                                let and_bit = mpx[and_idx] > 127;
                                let xor_bit = mpx[xor_idx] > 127;
                                let di = ((y as usize) * (HUMAN_W as usize) + (x as usize)) * 4;
                                match (and_bit, xor_bit) {
                                    (false, false) => {
                                        // Solid black outline
                                        dst[di] = 10;
                                        dst[di + 1] = 10;
                                        dst[di + 2] = 12;
                                        dst[di + 3] = 255;
                                        rendered_any = true;
                                    }
                                    (false, true) => {
                                        // Solid white fill
                                        dst[di] = 255;
                                        dst[di + 1] = 255;
                                        dst[di + 2] = 255;
                                        dst[di + 3] = 255;
                                        rendered_any = true;
                                    }
                                    (true, true) => {
                                        // Inverted XOR pixel (e.g. IDC_IBEAM stem): render with
                                        // dark halo + crisp white core so it stays visible on both
                                        // white and dark surfaces.
                                        invert_pts.push((x, y));
                                        rendered_any = true;
                                    }
                                    (true, false) => {
                                        // Transparent
                                    }
                                }
                            }
                        }
                        for &(ix, iy) in &invert_pts {
                            for dy in -1..=1 {
                                for dx in -1..=1 {
                                    if dx == 0 && dy == 0 {
                                        continue;
                                    }
                                    let nx = ix + dx;
                                    let ny = iy + dy;
                                    if nx >= 0 && ny >= 0 && nx < HUMAN_W && ny < HUMAN_H {
                                        let di =
                                            ((ny as usize) * (HUMAN_W as usize) + (nx as usize)) * 4;
                                        if dst[di + 3] == 0 {
                                            dst[di] = 14;
                                            dst[di + 1] = 16;
                                            dst[di + 2] = 20;
                                            dst[di + 3] = 220;
                                        }
                                    }
                                }
                            }
                        }
                        for &(ix, iy) in &invert_pts {
                            let di = ((iy as usize) * (HUMAN_W as usize) + (ix as usize)) * 4;
                            dst[di] = 255;
                            dst[di + 1] = 255;
                            dst[di + 2] = 255;
                            dst[di + 3] = 255;
                        }
                    }
                }
            }

            ReleaseDC(std::ptr::null_mut(), hdc_screen);
            rendered_any
        }

        fn show_at(&mut self, hx: i32, hy: i32) {
            let win_x = hx - self.hot_x;
            let win_y = hy - self.hot_y;
            let needs_show = !self.shown;
            let moved = self.last_win_x != win_x || self.last_win_y != win_y;
            if needs_show {
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        win_x,
                        win_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                self.shown = true;
                self.last_win_x = win_x;
                self.last_win_y = win_y;
            } else if moved {
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        std::ptr::null_mut(),
                        win_x,
                        win_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.last_win_x = win_x;
                self.last_win_y = win_y;
            }
        }

        fn hide(&mut self) {
            if self.shown {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                self.shown = false;
            }
        }

        /// Called immediately BEFORE `InjectTouchInput` fires.
        /// If the human mouse is stationary, proactively presents the pixel-matched
        /// `HumanCursorSprite` before Windows suppresses the hardware cursor plane,
        /// eliminating any 1-frame dark blink on high-refresh-rate monitors.
        fn before_touch_inject(&mut self, active_contacts: &[(i32, i32)]) {
            let mut ci: CURSORINFO = unsafe { zeroed() };
            ci.cbSize = size_of::<CURSORINFO>() as u32;
            if unsafe { GetCursorInfo(&mut ci) } != 0 {
                let raw_seq = raw_mouse_seq();
                let raw_moved = raw_seq != self.last_seen_raw_seq;
                let (raw_dx, raw_dy, raw_travel) = if raw_moved {
                    self.last_seen_raw_seq = raw_seq;
                    take_raw_mouse_delta()
                } else {
                    (0, 0, 0)
                };
                let warped = self.is_warped_to_contact(
                    ci.ptScreenPos.x,
                    ci.ptScreenPos.y,
                    active_contacts,
                    raw_travel,
                );
                if warped {
                    if let Some((hx, hy)) = self.last_human_pos {
                        let nx = hx + raw_dx;
                        let ny = hy + raw_dy;
                        self.last_human_pos = Some((nx, ny));
                        unsafe {
                            let _ = SetCursorPos(nx, ny);
                        }
                    }
                } else {
                    self.last_human_pos = Some((ci.ptScreenPos.x, ci.ptScreenPos.y));
                }
            }
            if !raw_mouse_moved_within(STATIONARY_THRESHOLD) {
                if let Some((hx, hy)) = self.last_human_pos {
                    self.show_at(hx, hy);
                }
            }
        }

        fn is_warped_to_contact(
            &self,
            x: i32,
            y: i32,
            active_contacts: &[(i32, i32)],
            raw_travel: i32,
        ) -> bool {
            if active_contacts.is_empty() {
                return false;
            }
            if !is_near_any_contact(x, y, active_contacts, 40) {
                return false;
            }
            match self.last_human_pos {
                Some((hx, hy)) => {
                    let jump = (hx - x).abs() + (hy - y).abs();
                    // A genuine mouse move cannot instantaneously teleport onto an AI touch
                    // contact far beyond its actual raw HID travel distance.
                    jump > raw_travel.saturating_mul(4).saturating_add(56)
                }
                None => false,
            }
        }

        fn sync(&mut self, touch_active: bool, active_contacts: &[(i32, i32)]) {
            let mut ci: CURSORINFO = unsafe { zeroed() };
            ci.cbSize = size_of::<CURSORINFO>() as u32;
            if unsafe { GetCursorInfo(&mut ci) } == 0 {
                return;
            }

            let raw_seq = raw_mouse_seq();
            let raw_moved = raw_seq != self.last_seen_raw_seq;
            let (raw_dx, raw_dy, raw_travel) = if raw_moved {
                self.last_seen_raw_seq = raw_seq;
                take_raw_mouse_delta()
            } else {
                (0, 0, 0)
            };

            // Guard against Windows warping GetCursorPos() onto a PT_TOUCH contact — even if
            // the human nudged their physical mouse on the exact same tick.
            if touch_active
                && self.is_warped_to_contact(
                    ci.ptScreenPos.x,
                    ci.ptScreenPos.y,
                    active_contacts,
                    raw_travel,
                )
            {
                if let Some((hx, hy)) = self.last_human_pos {
                    let nx = hx + raw_dx;
                    let ny = hy + raw_dy;
                    self.last_human_pos = Some((nx, ny));
                    unsafe {
                        let _ = SetCursorPos(nx, ny);
                    }
                    self.show_at(nx, ny);
                }
                return;
            }

            let is_showing = (ci.flags & CURSOR_SHOWING) != 0 && !ci.hCursor.is_null();
            let is_suppressed = (ci.flags & CURSOR_SUPPRESSED) != 0 || !is_showing;

            // Update true human mouse position whenever physical mouse moved or touch is inactive.
            if raw_moved || !touch_active {
                self.last_human_pos = Some((ci.ptScreenPos.x, ci.ptScreenPos.y));
            } else if is_showing && !is_near_any_contact(ci.ptScreenPos.x, ci.ptScreenPos.y, active_contacts, 28) {
                self.last_human_pos = Some((ci.ptScreenPos.x, ci.ptScreenPos.y));
            }

            let (hx, hy) = self
                .last_human_pos
                .unwrap_or((ci.ptScreenPos.x, ci.ptScreenPos.y));

            // Keep HumanCursorSprite visible when:
            // 1. Windows has suppressed/hidden the hardware cursor (even right after touch lifts), OR
            // 2. Touch is actively injecting while the human mouse is stationary.
            // The moment the human is actively moving the physical mouse and the hardware cursor
            // is showing, hide our sprite immediately for zero-lag native hardware tracking.
            if is_suppressed {
                self.show_at(hx, hy);
            } else if touch_active && !raw_mouse_moved_within(STATIONARY_THRESHOLD) {
                self.show_at(hx, hy);
            } else {
                self.hide();
            }
        }
    }

    unsafe fn read_bitmap_bgra(hdc: HDC, hbmp: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
        if w <= 0 || h <= 0 || w > 256 || h > 512 {
            return None;
        }
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h as u32,
            buf.as_mut_ptr() as *mut c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if lines == 0 {
            None
        } else {
            Some(buf)
        }
    }

    impl Drop for HumanCursorSprite {
        fn drop(&mut self) {
            unsafe {
                if !self.hbmp.is_null() {
                    DeleteObject(self.hbmp);
                }
                if !self.hdc_mem.is_null() {
                    DeleteDC(self.hdc_mem);
                }
                if !self.hwnd.is_null() {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }

    struct AgentSprite {
        hwnd: HWND,
        hdc_mem: HDC,
        hbmp: HBITMAP,
        pixels: *mut u8,
        last_x: i32,
        last_y: i32,
        last_pressed: Option<bool>,
        last_rgb: (u8, u8, u8),
    }

    impl AgentSprite {
        fn new(class_name: *const u16, id: u32, x: i32, y: i32, rgb: (u8, u8, u8), pressed: bool) -> Result<Self, String> {
            unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name,
                    class_name,
                    WS_POPUP,
                    x - HOTSPOT_X,
                    y - HOTSPOT_Y,
                    SPRITE_W,
                    SPRITE_H,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    return Err(format!("CreateWindowExW failed for agent sprite {}", id));
                }

                let hdc_screen = GetDC(std::ptr::null_mut());
                let hdc_mem = CreateCompatibleDC(hdc_screen);
                let mut bmi: BITMAPINFO = zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: SPRITE_W,
                    biHeight: -SPRITE_H, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                };
                let mut bits: *mut c_void = std::ptr::null_mut();
                let hbmp = CreateDIBSection(
                    hdc_screen,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits,
                    std::ptr::null_mut(),
                    0,
                );
                ReleaseDC(std::ptr::null_mut(), hdc_screen);
                if hbmp.is_null() || bits.is_null() {
                    DeleteDC(hdc_mem);
                    DestroyWindow(hwnd);
                    return Err(format!("CreateDIBSection failed for agent sprite {}", id));
                }
                SelectObject(hdc_mem, hbmp);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);

                let mut sprite = Self {
                    hwnd,
                    hdc_mem,
                    hbmp,
                    pixels: bits as *mut u8,
                    last_x: x,
                    last_y: y,
                    last_pressed: None,
                    last_rgb: rgb,
                };
                sprite.redraw_bitmap(id, x, y, rgb, pressed);
                Ok(sprite)
            }
        }

        fn update(&mut self, id: u32, x: i32, y: i32, rgb: (u8, u8, u8), pressed: bool) {
            let appearance_changed = self.last_pressed != Some(pressed) || self.last_rgb != rgb;
            let moved = self.last_x != x || self.last_y != y;
            if appearance_changed {
                self.redraw_bitmap(id, x, y, rgb, pressed);
            } else if moved {
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        std::ptr::null_mut(),
                        x - HOTSPOT_X,
                        y - HOTSPOT_Y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.last_x = x;
                self.last_y = y;
            }
        }

        fn redraw_bitmap(&mut self, id: u32, x: i32, y: i32, rgb: (u8, u8, u8), pressed: bool) {
            let total_bytes = (SPRITE_W as usize) * (SPRITE_H as usize) * 4;
            let buf = unsafe { std::slice::from_raw_parts_mut(self.pixels, total_bytes) };
            buf.fill(0);

            let (r, g, b) = rgb;
            if pressed {
                draw_ring(buf, SPRITE_W, SPRITE_H, HOTSPOT_X, HOTSPOT_Y, 15, 2, r, g, b, 235);
                draw_filled_circle(buf, SPRITE_W, SPRITE_H, HOTSPOT_X, HOTSPOT_Y, 12, r, g, b, 55);
            }
            draw_pointer_arrow(buf, SPRITE_W, SPRITE_H, HOTSPOT_X, HOTSPOT_Y, r, g, b);
            draw_badge_pill(
                buf,
                SPRITE_W,
                SPRITE_H,
                HOTSPOT_X + 16,
                HOTSPOT_Y + 18,
                id,
                r,
                g,
                b,
            );

            unsafe {
                let hdc_screen = GetDC(std::ptr::null_mut());
                let dst = POINT {
                    x: x - HOTSPOT_X,
                    y: y - HOTSPOT_Y,
                };
                let size = SIZE {
                    cx: SPRITE_W,
                    cy: SPRITE_H,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    hdc_screen,
                    &dst,
                    &size,
                    self.hdc_mem,
                    &src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                ReleaseDC(std::ptr::null_mut(), hdc_screen);
            }
            self.last_x = x;
            self.last_y = y;
            self.last_pressed = Some(pressed);
            self.last_rgb = rgb;
        }
    }

    impl Drop for AgentSprite {
        fn drop(&mut self) {
            unsafe {
                if !self.hbmp.is_null() {
                    DeleteObject(self.hbmp);
                }
                if !self.hdc_mem.is_null() {
                    DeleteDC(self.hdc_mem);
                }
                if !self.hwnd.is_null() {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }

    pub struct MultiCursorOverlay {
        class_name: Vec<u16>,
        sprites: BTreeMap<u32, AgentSprite>,
        human_sprite: Option<HumanCursorSprite>,
    }

    impl MultiCursorOverlay {
        pub fn new(_origin_x: i32, _origin_y: i32, _width: i32, _height: i32) -> Result<Self, String> {
            let class_name: Vec<u16> = "DuoPointerAgentSprite\0".encode_utf16().collect();
            unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                };
                let _ = RegisterClassW(&wc);
            }
            let human_sprite = HumanCursorSprite::new(class_name.as_ptr()).ok();
            Ok(Self {
                class_name,
                sprites: BTreeMap::new(),
                human_sprite,
            })
        }

        pub fn before_touch_inject(&mut self, active_contacts: &[(i32, i32)]) {
            if let Some(ref mut hs) = self.human_sprite {
                hs.before_touch_inject(active_contacts);
            }
        }

        pub fn sync_human_cursor(&mut self, touch_active: bool, active_contacts: &[(i32, i32)]) {
            if let Some(ref mut hs) = self.human_sprite {
                hs.sync(touch_active, active_contacts);
            }
        }

        pub fn pump_messages(&self) {
            unsafe {
                let mut msg: MSG = zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        pub fn render(&mut self, agents: &BTreeMap<u32, AgentCursor>) {
            let active_ids: BTreeSet<u32> = agents.keys().copied().collect();
            self.sprites.retain(|id, _| active_ids.contains(id));

            for (&id, agent) in agents {
                let ix = agent.x.round() as i32;
                let iy = agent.y.round() as i32;
                if let Some(sprite) = self.sprites.get_mut(&id) {
                    sprite.update(id, ix, iy, agent.rgb, agent.pressed);
                } else if let Ok(sprite) =
                    AgentSprite::new(self.class_name.as_ptr(), id, ix, iy, agent.rgb, agent.pressed)
                {
                    self.sprites.insert(id, sprite);
                }
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCHITTEST {
            return HTTRANSPARENT as LRESULT;
        }
        if msg == WM_INPUT {
            let mut raw: RAWINPUT = zeroed();
            let mut size = size_of::<RAWINPUT>() as u32;
            let got = GetRawInputData(
                lparam as HRAWINPUT,
                RID_INPUT,
                (&mut raw as *mut RAWINPUT) as *mut c_void,
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if got != u32::MAX
                && raw.header.dwType == RIM_TYPEMOUSE
                && !raw.header.hDevice.is_null()
            {
                let mouse = raw.data.mouse;
                if mouse.lLastX != 0 || mouse.lLastY != 0 || mouse.Anonymous.Anonymous.usButtonFlags != 0 {
                    record_raw_mouse_activity(mouse.lLastX, mouse.lLastY);
                }
            }
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[inline]
    fn blend_px(buf: &mut [u8], w: i32, h: i32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
        if x < 0 || y < 0 || x >= w || y >= h || a == 0 {
            return;
        }
        let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
        let sa = a as u32;
        let inv = 255 - sa;
        let pb = (b as u32 * sa) / 255;
        let pg = (g as u32 * sa) / 255;
        let pr = (r as u32 * sa) / 255;

        let db = buf[idx] as u32;
        let dg = buf[idx + 1] as u32;
        let dr = buf[idx + 2] as u32;
        let da = buf[idx + 3] as u32;

        buf[idx] = (pb + (db * inv) / 255).min(255) as u8;
        buf[idx + 1] = (pg + (dg * inv) / 255).min(255) as u8;
        buf[idx + 2] = (pr + (dr * inv) / 255).min(255) as u8;
        buf[idx + 3] = (sa + (da * inv) / 255).min(255) as u8;
    }

    fn draw_filled_circle(
        buf: &mut [u8],
        w: i32,
        h: i32,
        cx: i32,
        cy: i32,
        radius: i32,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    ) {
        let r2 = radius * radius;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy <= r2 {
                    blend_px(buf, w, h, cx + dx, cy + dy, r, g, b, a);
                }
            }
        }
    }

    fn draw_ring(
        buf: &mut [u8],
        w: i32,
        h: i32,
        cx: i32,
        cy: i32,
        radius: i32,
        thickness: i32,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    ) {
        let outer2 = radius * radius;
        let inner = (radius - thickness).max(0);
        let inner2 = inner * inner;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let d2 = dx * dx + dy * dy;
                if d2 <= outer2 && d2 >= inner2 {
                    blend_px(buf, w, h, cx + dx, cy + dy, r, g, b, a);
                }
            }
        }
    }

    /// Draws a sharp 20px triangular cursor arrow with a high-contrast white border.
    fn draw_pointer_arrow(buf: &mut [u8], w: i32, h: i32, ox: i32, oy: i32, r: u8, g: u8, b: u8) {
        for row in 0..20 {
            let max_col = if row < 14 {
                row
            } else {
                (14 - (row - 14) * 2).max(2)
            };
            for col in 0..=max_col {
                let is_edge = col == 0 || col == max_col || row == 0 || row == 19;
                if is_edge {
                    blend_px(buf, w, h, ox + col, oy + row, 255, 255, 255, 250);
                } else {
                    blend_px(buf, w, h, ox + col, oy + row, r, g, b, 245);
                }
            }
        }
    }

    /// Fallback Windows-style crisp white cursor arrow with dark outline (hotspot at 0,0).
    fn draw_human_cursor_arrow(buf: &mut [u8], w: i32, h: i32, ox: i32, oy: i32) {
        for row in 0..19 {
            let max_col = if row < 13 {
                row
            } else {
                (13 - (row - 13) * 2).max(2)
            };
            for col in 0..=max_col {
                let is_edge = col == 0 || col == max_col || row == 0 || row == 18;
                if is_edge {
                    blend_px(buf, w, h, ox + col, oy + row, 12, 16, 22, 255);
                } else {
                    blend_px(buf, w, h, ox + col, oy + row, 255, 255, 255, 255);
                }
            }
        }
        for row in 13..21 {
            let cx = 5 + (row - 13) / 2;
            for dx in -1..=2 {
                let is_edge = dx == -1 || dx == 2 || row == 20;
                if is_edge {
                    blend_px(buf, w, h, ox + cx + dx, oy + row, 12, 16, 22, 255);
                } else {
                    blend_px(buf, w, h, ox + cx + dx, oy + row, 255, 255, 255, 255);
                }
            }
        }
    }

    /// Draws a compact dark pill badge with a glowing agent-colored dot and 5x7 bitmap agent ID.
    fn draw_badge_pill(buf: &mut [u8], w: i32, h: i32, ox: i32, oy: i32, id: u32, r: u8, g: u8, b: u8) {
        let label = format!("AI {:02}", id);
        let pill_w = 14 + (label.len() as i32) * 6 + 6;
        let pill_h = 16;
        for dy in 0..pill_h {
            for dx in 0..pill_w {
                let corner = (dx == 0 || dx == pill_w - 1) && (dy == 0 || dy == pill_h - 1);
                if corner {
                    continue;
                }
                let border = dx == 0 || dx == pill_w - 1 || dy == 0 || dy == pill_h - 1;
                if border {
                    blend_px(buf, w, h, ox + dx, oy + dy, r, g, b, 200);
                } else {
                    blend_px(buf, w, h, ox + dx, oy + dy, 12, 16, 24, 232);
                }
            }
        }
        draw_filled_circle(buf, w, h, ox + 7, oy + 8, 3, r, g, b, 255);
        let mut cursor_x = ox + 14;
        for ch in label.chars() {
            draw_glyph_5x7(buf, w, h, cursor_x, oy + 5, ch, 240, 248, 255, 255);
            cursor_x += 6;
        }
    }

    fn draw_glyph_5x7(buf: &mut [u8], w: i32, h: i32, ox: i32, oy: i32, ch: char, r: u8, g: u8, b: u8, a: u8) {
        let rows: [u8; 7] = match ch {
            'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
            'I' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111],
            '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
            '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
            '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
            '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
            '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
            '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
            '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
            '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
            '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
            '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
            _ => [0; 7],
        };
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 != 0 {
                    blend_px(buf, w, h, ox + rx, oy + ry as i32, r, g, b, a);
                }
            }
        }
    }
}

#[cfg(windows)]
pub use win32_hud::MultiCursorOverlay;
