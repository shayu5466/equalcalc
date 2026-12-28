//! 气泡窗口：Win32 Layered Window + Direct2D/DirectWrite 渲染，Per-Monitor DPI，淡入/上浮动画。
//!
//! v0.2.0: single-line result capsule (per the HTML mockup), caret
//! positioning with a UI Automation fallback for self-drawn editors.

use core::ffi::c_void;
use core::mem::size_of;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows_numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HKL, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, GetWindowThreadProcessId, KillTimer, LoadCursorW,
    RegisterClassExW, SetTimer, SetWindowPos, ShowWindow, UpdateLayeredWindow, GUITHREADINFO, HCURSOR,
    HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, ULW_ALPHA, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use equalcalc::tracker::Payload;
use crate::win::theme;
use crate::win::uia;
use crate::win::util::{point_in_rect, wide};

pub const TIMER_ANIM: usize = 1;
pub const TIMER_TIMEOUT: usize = 2;
const ANIM_MS: f32 = 150.0;
const ANIM_RISE: f32 = 2.0;
const TIMEOUT_MS: u32 = 10_000;

// Layout constants from the design mockup, in logical px (scaled by DPI).
const CAPSULE_H: f32 = 28.0;
const CAPSULE_PAD_X: f32 = 10.0;
const CAPSULE_RADIUS: f32 = 8.0;
const TEXT_SIZE: f32 = 13.0;
const HINT_SIZE: f32 = 10.0;
const HINT_GAP: f32 = 6.0;
const MAX_W: f32 = 320.0;
// Mockup shadow: 0 4px 12px -> offset 4, spread 12 (padded symmetrically).
const SHADOW_OFFSET_Y: f32 = 4.0;
const SHADOW_BLUR: f32 = 12.0;
// Vertical gap below the caret (logical px), tightened from 8 to 5 (4..6).
const CARET_GAP: f32 = 5.0;
/// First-use hint shown right of the result on the first bubble of the
/// process lifetime (in-memory only, never written anywhere).
const HINT_TEXT: &str = "空格";

pub const CLASS_NAME: &str = "EqualCalcBubble";

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

#[derive(Clone, Copy)]
struct BubblePalette {
    bg: D2D1_COLOR_F,
    bg_hover: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    hint: D2D1_COLOR_F,
    /// Combined opacity of the stacked shadow layers.
    shadow_alpha: f32,
}

/// Design tokens translated 1:1 from the HTML mockup. Success and error
/// share the exact same capsule (error renders `null`); no accent colors.
fn palette(dark: bool) -> BubblePalette {
    if dark {
        BubblePalette {
            bg: rgba(32.0 / 255.0, 32.0 / 255.0, 36.0 / 255.0, 0.96),
            bg_hover: rgba(42.0 / 255.0, 42.0 / 255.0, 48.0 / 255.0, 1.0),
            border: rgba(1.0, 1.0, 1.0, 0.10),
            text: rgba(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 1.0),
            hint: rgba(156.0 / 255.0, 163.0 / 255.0, 175.0 / 255.0, 1.0),
            shadow_alpha: 0.45,
        }
    } else {
        BubblePalette {
            bg: rgba(1.0, 1.0, 1.0, 0.96),
            bg_hover: rgba(246.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 1.0),
            border: rgba(0.0, 0.0, 0.0, 0.08),
            text: rgba(31.0 / 255.0, 35.0 / 255.0, 40.0 / 255.0, 1.0),
            hint: rgba(107.0 / 255.0, 114.0 / 255.0, 128.0 / 255.0, 1.0),
            shadow_alpha: 0.10,
        }
    }
}

pub const ERROR_RESULT_TEXT: &str = "null";

/// Result capsule text: the result on success, exactly `null` on error
/// (no error reason is ever shown).
fn result_text(payload: Payload) -> String {
    match payload {
        Payload::Success(r) => r.as_str().to_string(),
        Payload::Error(_) => ERROR_RESULT_TEXT.to_string(),
    }
}

/// Single-line capsule layout math (pure, unit-testable).
struct CapsuleMetrics {
    capsule_w: i32,
    capsule_h: i32,
    /// Width budget for the result layout before ellipsis trimming kicks in.
    result_limit: f32,
}

fn capsule_metrics(result_w: f32, hint_w: f32, show_hint: bool, scale: f32) -> CapsuleMetrics {
    let pad = CAPSULE_PAD_X * scale;
    let hint_block = if show_hint { HINT_GAP * scale + hint_w } else { 0.0 };
    // The first-use hint only appears with short results, so only the result
    // text is trimmed; the hint itself never is.
    let result_limit = (MAX_W * scale - 2.0 * pad - hint_block).max(16.0 * scale);
    let result_w = result_w.min(result_limit);
    let capsule_w = (2.0 * pad + result_w + hint_block).round() as i32;
    let capsule_h = (CAPSULE_H * scale).round() as i32;
    CapsuleMetrics { capsule_w, capsule_h, result_limit }
}

/// In-memory one-shot flag for the first-use "空格" hint. Shown exactly once
/// per process lifetime; never persisted to any file.
#[derive(Debug)]
struct FirstHint {
    pending: bool,
}

impl FirstHint {
    const fn new() -> Self {
        FirstHint { pending: true }
    }

    /// Returns true exactly once per process.
    fn take(&mut self) -> bool {
        let shown = self.pending;
        self.pending = false;
        shown
    }
}

pub struct Bubble {
    pub hwnd: HWND,
    pub visible: bool,
    /// 卡片区域（屏幕坐标，物理像素），用于命中测试与鼠标钩子判断。
    pub card_rect: RECT,
    pub payload: Option<Payload>,
    // D2D/DWrite
    factory: Option<ID2D1Factory>,
    dwrite: Option<IDWriteFactory>,
    rt: Option<ID2D1DCRenderTarget>,
    memdc: HDC,
    dib: Option<HBITMAP>,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    bmp_w: i32,
    bmp_h: i32,
    // 布局
    card_w: i32,
    card_h: i32,
    shadow_pad: i32,
    win_w: i32,
    win_h: i32,
    final_pos: POINT,
    anchor_pt: POINT,
    caret_rect: Option<RECT>,
    dpi: u32,
    dark: bool,
    reduced_motion: bool,
    // v0.2: hover + first-use hint
    hover: bool,
    tracking_leave: bool,
    first_hint: FirstHint,
    show_hint: bool,
    // 动画
    anim_start: Option<Instant>,
    anim_timer: bool,
    timeout_timer: bool,
}

impl Bubble {
    pub const fn new() -> Self {
        Bubble {
            hwnd: HWND(core::ptr::null_mut()),
            visible: false,
            card_rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            payload: None,
            factory: None,
            dwrite: None,
            rt: None,
            memdc: HDC(core::ptr::null_mut()),
            dib: None,
            old_obj: HGDIOBJ(core::ptr::null_mut()),
            bits: core::ptr::null_mut(),
            bmp_w: 0,
            bmp_h: 0,
            card_w: 0,
            card_h: 0,
            shadow_pad: 0,
            win_w: 0,
            win_h: 0,
            final_pos: POINT { x: 0, y: 0 },
            anchor_pt: POINT { x: 0, y: 0 },
            caret_rect: None,
            dpi: 96,
            dark: true,
            reduced_motion: false,
            hover: false,
            tracking_leave: false,
            first_hint: FirstHint::new(),
            show_hint: false,
            anim_start: None,
            anim_timer: false,
            timeout_timer: false,
        }
    }

    /// 窗口类注册（只注册一次）。
    pub unsafe fn register_class(hinstance: HINSTANCE) -> bool {
        let cursor = LoadCursorW(None, IDC_HAND).unwrap_or(HCURSOR(core::ptr::null_mut()));
        let class_name = wide(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
            lpfnWndProc: Some(bubble_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
            hCursor: cursor,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(core::ptr::null_mut()),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
        };
        RegisterClassExW(&wc) != 0
    }

    pub unsafe fn create_window(hinstance: HINSTANCE) -> Option<HWND> {
        let class_name = wide(CLASS_NAME);
        let title = wide("EqualCalcBubble");
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        CreateWindowExW(
            ex,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance),
            None,
        )
        .ok()
    }

    fn ensure_gfx(&mut self) -> bool {
        unsafe {
            if self.factory.is_none() {
                match D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
                    Ok(f) => self.factory = Some(f),
                    Err(_) => return false,
                }
            }
            if self.rt.is_none() {
                let Some(f) = &self.factory else { return false };
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                match f.CreateDCRenderTarget(&props) {
                    Ok(rt) => self.rt = Some(rt),
                    Err(_) => return false,
                }
            }
            if self.dwrite.is_none() {
                match DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) {
                    Ok(dw) => self.dwrite = Some(dw),
                    Err(_) => return false,
                }
            }
            if self.memdc.0.is_null() {
                let dc = CreateCompatibleDC(None);
                if dc.0.is_null() {
                    return false;
                }
                self.memdc = HDC(dc.0);
            }
            true
        }
    }

    unsafe fn ensure_surface(&mut self, w: i32, h: i32) -> bool {
        if self.dib.is_some() && self.bmp_w == w && self.bmp_h == h {
            return true;
        }
        if let Some(old) = self.dib.take() {
            if !self.memdc.0.is_null() {
                SelectObject(self.memdc, self.old_obj);
            }
            let _ = DeleteObject(old.into());
            self.old_obj = HGDIOBJ(core::ptr::null_mut());
            self.bits = core::ptr::null_mut();
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (w * h * 4) as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = core::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return false;
        };
        if bits.is_null() {
            let _ = DeleteObject(dib.into());
            return false;
        }
        let prev = SelectObject(self.memdc, dib.into());
        self.old_obj = prev;
        self.dib = Some(dib);
        self.bits = bits as *mut u8;
        self.bmp_w = w;
        self.bmp_h = h;
        true
    }

    /// 释放 GDI/D2D 资源（保留窗口句柄，可复用）。
    pub fn release_gfx(&mut self) {
        unsafe {
            self.rt = None;
            if let Some(old) = self.dib.take() {
                if !self.memdc.0.is_null() {
                    SelectObject(self.memdc, self.old_obj);
                }
                let _ = DeleteObject(old.into());
                self.old_obj = HGDIOBJ(core::ptr::null_mut());
            }
            self.bits = core::ptr::null_mut();
            self.bmp_w = 0;
            self.bmp_h = 0;
            if !self.memdc.0.is_null() {
                let _ = DeleteDC(self.memdc);
                self.memdc = HDC(core::ptr::null_mut());
            }
            self.dwrite = None;
            self.factory = None;
        }
    }

    unsafe fn update_layered(&self, alpha: u8, y_offset: i32) {
        if self.hwnd.0.is_null() || self.memdc.0.is_null() || self.win_w <= 0 || self.win_h <= 0 {
            return;
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dst = POINT {
            x: self.final_pos.x,
            y: self.final_pos.y + y_offset,
        };
        let size = SIZE {
            cx: self.win_w,
            cy: self.win_h,
        };
        let src = POINT { x: 0, y: 0 };
        let screen_dc = GetDC(None);
        let _ = UpdateLayeredWindow(
            self.hwnd,
            Some(screen_dc),
            Some(&dst),
            Some(&size),
            Some(self.memdc),
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = ReleaseDC(None, screen_dc);
    }

    fn measure_caret(fg: HWND) -> (Option<RECT>, POINT) {
        unsafe {
            let mut caret_rect: Option<RECT> = None;
            let tid = GetWindowThreadProcessId(fg, None);
            if tid != 0 {
                let mut gti = GUITHREADINFO {
                    cbSize: size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                if GetGUIThreadInfo(tid, &mut gti).is_ok()
                    && !gti.hwndCaret.0.is_null()
                    && gti.rcCaret.bottom > gti.rcCaret.top
                    && gti.rcCaret.right >= gti.rcCaret.left
                {
                    let rc = gti.rcCaret;
                    let mut tl = POINT { x: rc.left, y: rc.top };
                    let mut br = POINT { x: rc.left, y: rc.bottom };
                    let ok1 = ClientToScreen(gti.hwndCaret, &mut tl).as_bool();
                    let ok2 = ClientToScreen(gti.hwndCaret, &mut br).as_bool();
                    if ok1 && ok2 {
                        // 迟滞：过滤明显异常（离屏或超高）的插入符
                        let h = (br.y - tl.y).abs();
                        if h > 0 && h <= 300 && br.x > -30000 && br.y > -30000 && br.x < 30000 && br.y < 30000 {
                            caret_rect = Some(RECT {
                                left: tl.x,
                                top: tl.y,
                                right: tile(br.x, tl.x),
                                bottom: br.y,
                            });
                        }
                    }
                }
            }
            // Self-drawn editors (Chrome/Edge/VSCode/Electron/Qt) expose no
            // Win32 caret: ask the caret worker chain (UIA TextPattern on
            // the focused element, then MSAA OBJID_CARET for Chromium/
            // Electron, then the Qt chat-editor geometry estimate; bounded
            // wait, any failure silently falls through).
            if caret_rect.is_none() {
                caret_rect = uia::focused_caret_rect(fg);
            }
            let mut caret_pt = POINT { x: 0, y: 0 };
            if let Some(cr) = caret_rect {
                caret_pt = POINT { x: cr.left, y: cr.bottom };
            } else {
                // 回退：鼠标附近（再由 place() 退到活动窗口右下）
                let mut cur = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut cur).is_ok() {
                    caret_pt = cur;
                }
            }
            (caret_rect, caret_pt)
        }
    }

    fn monitor_info_at(pt: POINT) -> (RECT, u32) {
        unsafe {
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let mut work = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
            if !mon.0.is_null() && GetMonitorInfoW(mon, &mut mi).as_bool() {
                work = mi.rcWork;
            }
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if !mon.0.is_null()
                && GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                && dpi_x >= 72
            {
                (work, dpi_x)
            } else {
                (work, 96)
            }
        }
    }

    fn clamp_pos(x: i32, y: i32, w: i32, h: i32, work: RECT, margin: i32) -> (i32, i32) {
        let min_x = work.left + margin;
        let min_y = work.top + margin;
        let max_x = (work.right - margin - w).max(min_x);
        let max_y = (work.bottom - margin - h).max(min_y);
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }

    /// 根据插入符/鼠标/活动窗口计算胶囊最终位置，并设定窗口最终位置。
    fn place(&mut self, fg: HWND, work: RECT, scale: f32) {
        let gap = (CARET_GAP * scale).round() as i32;
        let margin = self.shadow_pad + (4.0 * scale).round() as i32;
        let (mut x, mut y);
        if let Some(cr) = self.caret_rect {
            // Caret path (system caret or UIA): horizontal x = caret left
            // (= text cursor position right after '='), vertically below the
            // caret with a tight gap; flip above if it does not fit.
            x = cr.left;
            let below = cr.bottom + gap;
            if below + self.card_h <= work.bottom - margin {
                y = below;
            } else {
                y = cr.top - gap - self.card_h;
            }
            let (cx, cy) = Self::clamp_pos(x, y, self.card_w, self.card_h, work, margin);
            x = cx;
            y = cy;
        } else {
            // 回退 1：鼠标附近；回退 2：活动窗口右下角
            let cur = self.anchor_pt;
            let near_cursor = cur.x != 0 || cur.y != 0;
            if near_cursor && point_in_rect(cur, work) {
                x = cur.x + (14.0 * scale).round() as i32;
                y = cur.y + (20.0 * scale).round() as i32;
            } else if !fg.0.is_null() {
                let mut wr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if unsafe { GetWindowRect(fg, &mut wr) }.is_ok() {
                    x = wr.right - self.card_w - (32.0 * scale).round() as i32;
                    y = wr.bottom - self.card_h - (72.0 * scale).round() as i32;
                } else {
                    x = work.right - self.card_w - margin;
                    y = work.bottom - self.card_h - margin;
                }
            } else {
                x = work.right - self.card_w - margin;
                y = work.bottom - self.card_h - margin;
            }
            let (cx, cy) = Self::clamp_pos(x, y, self.card_w, self.card_h, work, margin);
            x = cx;
            y = cy;
        }
        self.final_pos = POINT {
            x: x - self.shadow_pad,
            y: y - self.shadow_pad,
        };
        self.card_rect = RECT {
            left: x,
            top: y,
            right: x + self.card_w,
            bottom: y + self.card_h,
        };
    }

    /// 渲染单行结果胶囊到 DIB，计算 win/card 尺寸。
    unsafe fn render(&mut self, payload: Payload, scale: f32) -> bool {
        if !self.ensure_gfx() {
            return false;
        }
        let Some(dwrite) = self.dwrite.clone() else { return false };
        let Some(rt) = self.rt.clone() else { return false };
        let text = result_text(payload);
        let dark = self.dark;
        let pal = palette(dark);

        let shadow_pad_f = ((SHADOW_BLUR + SHADOW_OFFSET_Y) * scale).round();
        let radius = CAPSULE_RADIUS * scale;
        let fam = wide("Microsoft YaHei UI");

        let mk_fmt = |size: f32, weight| -> Option<IDWriteTextFormat> {
            let fmt = dwrite
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )
                .ok()?;
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            Some(fmt)
        };
        // Result: 13px / weight 500 (medium). Hint: 10px regular.
        let Some(fmt_result) = mk_fmt(TEXT_SIZE * scale, DWRITE_FONT_WEIGHT_MEDIUM) else { return false };
        let hint_needed = self.show_hint;
        let fmt_hint = if hint_needed {
            match mk_fmt(HINT_SIZE * scale, DWRITE_FONT_WEIGHT_REGULAR) {
                Some(f) => Some(f),
                None => return false,
            }
        } else {
            None
        };

        let mk_layout = |fmt: &IDWriteTextFormat, text: &str, max_w: f32, max_h: f32, ellipsis: bool| -> Option<IDWriteTextLayout> {
            let units: Vec<u16> = text.encode_utf16().collect();
            let layout = dwrite.CreateTextLayout(&units, fmt, max_w, max_h).ok()?;
            if ellipsis {
                if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(fmt) {
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = layout.SetTrimming(&trimming, &sign);
                }
            }
            Some(layout)
        };

        let measure = |fmt: &IDWriteTextFormat, s: &str| -> Option<f32> {
            let layout = mk_layout(fmt, s, 100000.0, 1000.0, false)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return None;
            }
            Some(m.width)
        };
        let Some(result_nat) = measure(&fmt_result, &text) else { return false };
        let hint_nat = match &fmt_hint {
            Some(f) => match measure(f, HINT_TEXT) {
                Some(v) => v,
                None => return false,
            },
            None => 0.0,
        };
        let m = capsule_metrics(result_nat, hint_nat, hint_needed, scale);
        let CapsuleMetrics { capsule_w, capsule_h, result_limit } = m;

        let shadow_pad = shadow_pad_f as i32;
        let win_w = capsule_w + 2 * shadow_pad;
        let win_h = capsule_h + 2 * shadow_pad;

        if !self.ensure_surface(win_w, win_h) {
            return false;
        }
        self.card_w = capsule_w;
        self.card_h = capsule_h;
        self.shadow_pad = shadow_pad;
        self.win_w = win_w;
        self.win_h = win_h;

        let cap_left = shadow_pad as f32;
        let cap_top = shadow_pad as f32;
        let cap_right = cap_left + capsule_w as f32;
        let cap_bottom = cap_top + capsule_h as f32;

        let Some(result_layout) = mk_layout(&fmt_result, &text, result_limit, capsule_h as f32, true)
        else { return false };
        // tabular-nums (tnum): equal-width digits as in the mockup.
        if let Ok(typo) = dwrite.CreateTypography() {
            let feature = DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            };
            if typo.AddFontFeature(feature).is_ok() {
                let _ = result_layout.SetTypography(
                    &typo,
                    DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX },
                );
            }
        }
        let hint_layout = match &fmt_hint {
            Some(f) => match mk_layout(f, HINT_TEXT, hint_nat.max(1.0), capsule_h as f32, false) {
                Some(l) => Some(l),
                None => return false,
            },
            None => None,
        };

        let bind_rect = RECT { left: 0, top: 0, right: win_w, bottom: win_h };
        if rt.BindDC(self.memdc, &bind_rect).is_err() {
            return false;
        }
        rt.BeginDraw();
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let transparent = rgba(0.0, 0.0, 0.0, 0.0);
        rt.Clear(Some(&transparent));

        // Soft shadow (mockup: 0 4px 12px): stacked low-alpha rounded rects,
        // per-layer alpha derived from the combined target opacity so the
        // stack reads as one soft shadow of the right strength.
        let layers = 10.0f32;
        let per_layer = 1.0 - (1.0 - pal.shadow_alpha).powf(1.0 / layers);
        let shadow_dy = SHADOW_OFFSET_Y * scale;
        for k in (1..=layers as i32).rev() {
            let t = k as f32 / layers;
            let grow = shadow_pad_f * t;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cap_left - grow,
                    top: cap_top - grow,
                    right: cap_right + grow,
                    bottom: cap_bottom + grow + shadow_dy * t,
                },
                radiusX: radius + grow,
                radiusY: radius + grow,
            };
            if let Ok(brush) = rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, per_layer), None) {
                rt.FillRoundedRectangle(&rr, &brush);
            }
        }

        // Capsule body: bg switches to the hover color while hovered.
        let cap_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cap_left,
                top: cap_top,
                right: cap_right,
                bottom: cap_bottom,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let body = if self.hover { pal.bg_hover } else { pal.bg };
        if let Ok(brush) = rt.CreateSolidColorBrush(&body, None) {
            rt.FillRoundedRectangle(&cap_rr, &brush);
        }
        // 1px border
        if let Ok(brush) = rt.CreateSolidColorBrush(&pal.border, None) {
            rt.DrawRoundedRectangle(&cap_rr, &brush, 1.0 * scale, None);
        }

        // Result text, vertically centered in the capsule.
        if let Ok(brush) = rt.CreateSolidColorBrush(&pal.text, None) {
            rt.DrawTextLayout(
                Vector2 { X: cap_left + CAPSULE_PAD_X * scale, Y: cap_top },
                &result_layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }

        // First-use "空格" hint right of the result (muted, ~0.65 opacity).
        if let (Some(layout), Some(_)) = (&hint_layout, &fmt_hint) {
            let hint_color = D2D1_COLOR_F { a: 0.65, ..pal.hint };
            let x = cap_left + CAPSULE_PAD_X * scale
                + result_nat.min(result_limit).ceil()
                + HINT_GAP * scale;
            if let Ok(brush) = rt.CreateSolidColorBrush(&hint_color, None) {
                rt.DrawTextLayout(
                    Vector2 { X: x, Y: cap_top },
                    layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }

        let _ = rt.EndDraw(None, None);
        true
    }

    /// 显示气泡（payload 已由状态机/平台层给出）。返回是否成功显示。
    pub fn show(&mut self, payload: Payload) -> bool {
        unsafe {
            if self.hwnd.0.is_null() {
                return false;
            }
            let fg = GetForegroundWindow();
            self.dark = !theme::apps_use_light_theme();
            self.reduced_motion = !theme::animations_enabled();
            // First bubble of the process lifetime carries the space hint.
            self.show_hint = self.first_hint.take();
            self.hover = false;
            self.tracking_leave = false;
            let (caret_rect, anchor_pt) = Self::measure_caret(fg);
            self.caret_rect = caret_rect;
            self.anchor_pt = anchor_pt;
            let monitor_pt = if let Some(cr) = caret_rect {
                POINT { x: cr.left, y: cr.bottom }
            } else {
                anchor_pt
            };
            let (work, dpi) = Self::monitor_info_at(monitor_pt);
            self.dpi = dpi;
            let scale = dpi as f32 / 96.0;
            if !self.render(payload, scale) {
                return false;
            }
            self.place(fg, work, scale);
            self.payload = Some(payload);
            self.visible = true;

            // Initial state: fade in from transparent + 2px below (150ms).
            let start_alpha = if self.reduced_motion { 255 } else { 0 };
            let start_dy = if self.reduced_motion { 0 } else { (ANIM_RISE * scale).round() as i32 };
            self.update_layered(start_alpha, start_dy);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.final_pos.x,
                self.final_pos.y + start_dy,
                self.win_w,
                self.win_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            if self.timeout_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_TIMEOUT);
            }
            SetTimer(Some(self.hwnd), TIMER_TIMEOUT, TIMEOUT_MS, None);
            self.timeout_timer = true;

            if self.reduced_motion {
                if self.anim_timer {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                    self.anim_timer = false;
                }
                self.anim_start = None;
            } else {
                self.anim_start = Some(Instant::now());
                if self.anim_timer {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                }
                SetTimer(Some(self.hwnd), TIMER_ANIM, 15, None);
                self.anim_timer = true;
            }
            true
        }
    }

    /// DPI / 主题变化时重绘（不重置超时计时）。
    pub fn refresh(&mut self) {
        let Some(payload) = self.payload else { return };
        unsafe {
            self.dark = !theme::apps_use_light_theme();
            let fg = GetForegroundWindow();
            let monitor_pt = if let Some(cr) = self.caret_rect {
                POINT { x: cr.left, y: cr.bottom }
            } else {
                self.anchor_pt
            };
            let (work, dpi) = Self::monitor_info_at(monitor_pt);
            self.dpi = dpi;
            let scale = dpi as f32 / 96.0;
            if self.render(payload, scale) {
                self.place(fg, work, scale);
                self.anim_start = None;
                if self.anim_timer {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                    self.anim_timer = false;
                }
                self.update_layered(255, 0);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    self.final_pos.x,
                    self.final_pos.y,
                    self.win_w,
                    self.win_h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            if self.anim_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                self.anim_timer = false;
            }
            if self.timeout_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_TIMEOUT);
                self.timeout_timer = false;
            }
            self.anim_start = None;
            if !self.hwnd.0.is_null() && self.visible {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            self.payload = None;
            self.hover = false;
            self.tracking_leave = false;
            self.show_hint = false;
            self.card_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        }
    }

    /// 鼠标移入/移出胶囊：切换 hover 底色（点击等行为不变）。
    pub fn on_mouse_move(&mut self, pt: POINT) {
        if !self.visible {
            return;
        }
        let inside = point_in_rect(pt, self.card_rect);
        if inside != self.hover {
            self.hover = inside;
            self.repaint();
        }
        if inside && !self.tracking_leave {
            self.tracking_leave = true;
            unsafe {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
        }
    }

    /// WM_MOUSELEAVE：恢复常态底色。
    pub fn on_mouse_leave(&mut self) {
        self.tracking_leave = false;
        if self.hover {
            self.hover = false;
            self.repaint();
        }
    }

    /// Re-render the current payload (hover color switch) and push it out.
    fn repaint(&mut self) {
        if let Some(payload) = self.payload {
            let scale = self.dpi as f32 / 96.0;
            unsafe {
                if self.render(payload, scale) {
                    self.update_layered(255, 0);
                }
            }
        }
    }

    /// 动画帧（由气泡窗口 WM_TIMER 调用）。
    pub fn on_anim_tick(&mut self) {
        let Some(start) = self.anim_start else {
            if self.anim_timer {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                }
                self.anim_timer = false;
            }
            return;
        };
        let elapsed = start.elapsed().as_secs_f32() * 1000.0;
        let p = (elapsed / ANIM_MS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - p).powi(3);
        let alpha = (eased * 255.0).round() as u8;
        let scale = self.dpi as f32 / 96.0;
        let y_off = ((1.0 - eased) * ANIM_RISE * scale).round() as i32;
        unsafe {
            self.update_layered(alpha.min(255), y_off);
        }
        if p >= 1.0 {
            self.anim_start = None;
            if self.anim_timer {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                }
                self.anim_timer = false;
            }
            unsafe {
                self.update_layered(255, 0);
            }
        }
    }

    pub fn hit_card(&self, pt: POINT) -> bool {
        self.visible && point_in_rect(pt, self.card_rect)
    }

    pub fn destroy(&mut self) {
        self.hide();
        self.release_gfx();
    }
}

impl Drop for Bubble {
    fn drop(&mut self) {
        self.release_gfx();
    }
}

/// 辅助：让卡片右边至少比左坐标大 2px（插入符宽度）
fn tile(x: i32, left: i32) -> i32 {
    if x <= left {
        left + 2
    } else {
        x
    }
}

unsafe extern "system" fn bubble_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(_a) = crate::app_opt() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            let a = crate::app();
            if a.bubble.hit_card(POINT { x, y }) {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_MOUSEMOVE => {
            // Client coords -> screen coords (WS_POPUP: client == window rect).
            let a = crate::app();
            let x = (lparam.0 & 0xffff) as i16 as i32 + a.bubble.final_pos.x;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32 + a.bubble.final_pos.y;
            a.bubble.on_mouse_move(POINT { x, y });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let a = crate::app();
            a.bubble.on_mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let a = crate::app();
            crate::handle_bubble_click(a);
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let a = crate::app();
            crate::dismiss_bubble_and_clear(a);
            LRESULT(0)
        }
        WM_TIMER => {
            let id = wparam.0 as usize;
            let a = crate::app();
            if id == TIMER_ANIM {
                a.bubble.on_anim_tick();
            } else if id == TIMER_TIMEOUT {
                crate::dismiss_bubble_and_clear(a);
            }
            LRESULT(0)
        }
        WM_DPICHANGED | WM_SETTINGCHANGE => {
            let a = crate::app();
            if a.bubble.visible {
                a.bubble.refresh();
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let _ = DefWindowProcW(hwnd, msg, wparam, lparam);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use equalcalc::calc::FixedStr;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    fn color_eq(c: D2D1_COLOR_F, expected: D2D1_COLOR_F) -> bool {
        near(c.r, expected.r) && near(c.g, expected.g) && near(c.b, expected.b) && near(c.a, expected.a)
    }

    #[test]
    fn palette_matches_design_tokens() {
        // Light: bg rgba(255,255,255,.96) border rgba(0,0,0,.08) shadow .10
        //        text #1f2328 hover #f6f8fa hint #6b7280
        let p = palette(false);
        assert!(color_eq(p.bg, rgba(1.0, 1.0, 1.0, 0.96)), "light bg");
        assert!(color_eq(p.border, rgba(0.0, 0.0, 0.0, 0.08)), "light border");
        assert!(near(p.shadow_alpha, 0.10), "light shadow");
        assert!(
            color_eq(
                p.text,
                rgba(31.0 / 255.0, 35.0 / 255.0, 40.0 / 255.0, 1.0)
            ),
            "light text"
        );
        assert!(
            color_eq(
                p.bg_hover,
                rgba(246.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 1.0)
            ),
            "light hover"
        );
        assert!(
            color_eq(
                p.hint,
                rgba(107.0 / 255.0, 114.0 / 255.0, 128.0 / 255.0, 1.0)
            ),
            "light hint"
        );
        // Dark: bg rgba(32,32,36,.96) border rgba(255,255,255,.10) shadow .45
        //       text #e6e6e6 hover #2a2a30 hint #9ca3af
        let p = palette(true);
        assert!(
            color_eq(p.bg, rgba(32.0 / 255.0, 32.0 / 255.0, 36.0 / 255.0, 0.96)),
            "dark bg"
        );
        assert!(color_eq(p.border, rgba(1.0, 1.0, 1.0, 0.10)), "dark border");
        assert!(near(p.shadow_alpha, 0.45), "dark shadow");
        assert!(color_eq(p.text, rgba(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 1.0)), "dark text");
        assert!(
            color_eq(
                p.bg_hover,
                rgba(42.0 / 255.0, 42.0 / 255.0, 48.0 / 255.0, 1.0)
            ),
            "dark hover"
        );
        assert!(
            color_eq(
                p.hint,
                rgba(156.0 / 255.0, 163.0 / 255.0, 175.0 / 255.0, 1.0)
            ),
            "dark hint"
        );
    }

    #[test]
    fn hover_swaps_background_color() {
        for dark in [true, false] {
            let p = palette(dark);
            assert!(!color_eq(p.bg, p.bg_hover), "hover must differ: dark={dark}");
        }
    }

    #[test]
    fn single_line_capsule_layout() {
        // 96 DPI, no hint: w = text + 2*10, h = 28
        let m = capsule_metrics(16.0, 0.0, false, 1.0);
        assert_eq!(m.capsule_h, 28);
        assert_eq!(m.capsule_w, 36);
        assert!(near(m.result_limit, 300.0));
        // with the first-use hint: + gap(6) + hint width
        let m = capsule_metrics(16.0, 22.0, true, 1.0);
        assert_eq!(m.capsule_w, 64);
        assert_eq!(m.capsule_h, 28);
        assert!(near(m.result_limit, 300.0 - 28.0));
        // 150% DPI: everything scales physically
        let m = capsule_metrics(24.0, 0.0, false, 1.5);
        assert_eq!(m.capsule_h, 42);
        assert_eq!(m.capsule_w, 54); // 24 + 2*15
        assert!(near(m.result_limit, 480.0 - 30.0));
        // overlong result: capsule clamps to max width, result is trimmed
        let m = capsule_metrics(10000.0, 0.0, false, 1.0);
        assert_eq!(m.capsule_w, 320);
        assert!(near(m.result_limit, 300.0));
    }

    #[test]
    fn first_use_hint_shown_exactly_once() {
        let mut f = FirstHint::new();
        assert!(f.take(), "first bubble carries the hint");
        assert!(!f.take(), "second bubble does not");
        assert!(!f.take());
    }

    #[test]
    fn result_text_is_exact_null_for_errors() {
        assert_eq!(result_text(Payload::Error("除数不能为 0")), "null");
        assert_eq!(result_text(Payload::Error("括号不匹配")), "null");
        assert_eq!(result_text(Payload::Success(FixedStr::from_ascii("12"))), "12");
        assert_eq!(ERROR_RESULT_TEXT, "null");
    }
}

#[allow(dead_code)]
fn _keep(_: HKL) {}
