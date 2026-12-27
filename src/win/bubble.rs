//! 气泡窗口：Win32 Layered Window + Direct2D/DirectWrite 渲染，Per-Monitor DPI，淡入/上浮动画。

use core::ffi::c_void;
use core::mem::size_of;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows_numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, GetWindowThreadProcessId, KillTimer, LoadCursorW,
    RegisterClassExW, SetTimer, SetWindowPos, ShowWindow, UpdateLayeredWindow, GUITHREADINFO, HCURSOR,
    HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, ULW_ALPHA, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use equalcalc::tracker::Payload;
use crate::win::theme;
use crate::win::util::{point_in_rect, wide};

pub const TIMER_ANIM: usize = 1;
pub const TIMER_TIMEOUT: usize = 2;
const ANIM_MS: f32 = 130.0;
const TIMEOUT_MS: u32 = 10_000;

pub const CLASS_NAME: &str = "EqualCalcBubble";

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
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
                    pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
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
            let mut caret_rect = None;
            let mut caret_pt = POINT { x: 0, y: 0 };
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
                            caret_pt = POINT { x: tl.x, y: br.y };
                        }
                    }
                }
            }
            if caret_rect.is_none() {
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

    /// 根据插入符/鼠标/活动窗口计算卡片最终位置，并设定窗口最终位置。
    fn place(&mut self, fg: HWND, work: RECT, scale: f32) {
        let gap = (8.0 * scale).round() as i32;
        let margin = self.shadow_pad + (4.0 * scale).round() as i32;
        let (mut x, mut y);
        if let Some(cr) = self.caret_rect {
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

    /// 渲染当前 payload 到 DIB，计算 win/card 尺寸。
    unsafe fn render(&mut self, payload: Payload, scale: f32) -> bool {
        if !self.ensure_gfx() {
            return false;
        }
        let Some(dwrite) = self.dwrite.clone() else { return false };
        let Some(rt) = self.rt.clone() else { return false };
        let (is_ok, text): (bool, String) = match payload {
            Payload::Success(s) => (true, s.as_str().to_string()),
            Payload::Error(msg) => (false, msg.to_string()),
        };
        let dark = self.dark;
        let card_h_f = (44.0 * scale).round();
        let shadow_pad_f = (14.0 * scale).round();
        let pad_in = 12.0 * scale;
        let icon_sz = 22.0 * scale;
        let icon_gap = 9.0 * scale;
        let hint_gap = 10.0 * scale;
        let max_card = 320.0 * scale;
        let min_card = 104.0 * scale;
        let fam = wide("Microsoft YaHei UI");

        let mk_fmt = |size: f32, weight, align_center: bool| -> Option<IDWriteTextFormat> {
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
            let _ = fmt.SetTextAlignment(if align_center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            Some(fmt)
        };
        let Some(fmt_text) = mk_fmt(15.0 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, false) else { return false };
        let Some(fmt_hint) = mk_fmt(11.0 * scale, DWRITE_FONT_WEIGHT_REGULAR, false) else { return false };
        let Some(fmt_icon) = mk_fmt(14.0 * scale, DWRITE_FONT_WEIGHT_BOLD, true) else { return false };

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

        let hint_str = if is_ok { "空格插入" } else { "Esc 关闭" };
        let Some(hint_layout) = mk_layout(&fmt_hint, hint_str, 140.0 * scale, card_h_f, false) else { return false };
        let mut hm = DWRITE_TEXT_METRICS::default();
        if hint_layout.GetMetrics(&mut hm).is_err() {
            return false;
        }
        let hint_w = hm.width.ceil();

        let content_max = (max_card - 2.0 * pad_in - icon_sz - icon_gap - hint_gap - hint_w).max(48.0 * scale);
        let Some(text_layout) = mk_layout(&fmt_text, &text, content_max, card_h_f, true) else { return false };
        let mut tm = DWRITE_TEXT_METRICS::default();
        if text_layout.GetMetrics(&mut tm).is_err() {
            return false;
        }
        let text_w = tm.width;

        let card_w_f = (pad_in + icon_sz + icon_gap + text_w + hint_gap + hint_w + pad_in)
            .clamp(min_card, max_card);
        let card_w = card_w_f.ceil() as i32;
        let card_h = card_h_f as i32;
        let shadow_pad = shadow_pad_f as i32;
        let win_w = card_w + 2 * shadow_pad;
        let win_h = card_h + 2 * shadow_pad;

        if !self.ensure_surface(win_w, win_h) {
            return false;
        }
        self.card_w = card_w;
        self.card_h = card_h;
        self.shadow_pad = shadow_pad;
        self.win_w = win_w;
        self.win_h = win_h;

        let pad_x = shadow_pad as f32;
        let pad_y = shadow_pad as f32;
        let card_left = pad_x;
        let card_top = pad_y;
        let card_right = pad_x + card_w as f32;
        let card_bottom = pad_y + card_h as f32;
        let radius = 12.0 * scale;

        let bind_rect = RECT { left: 0, top: 0, right: win_w, bottom: win_h };
        if rt.BindDC(self.memdc, &bind_rect).is_err() {
            return false;
        }
        rt.BeginDraw();
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let transparent = rgba(0.0, 0.0, 0.0, 0.0);
        rt.Clear(Some(&transparent));

        // 柔和阴影：10 层由外到内叠加的低透明度圆角矩形
        let layers = 10;
        let base_a = if dark { 0.038 } else { 0.024 };
        for k in (1..=layers).rev() {
            let t = k as f32 / layers as f32;
            let grow = shadow_pad_f * t;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: card_left - grow,
                    top: card_top - grow + (1.5 * scale + grow * 0.12),
                    right: card_right + grow,
                    bottom: card_bottom + grow + (1.5 * scale + grow * 0.12),
                },
                radiusX: radius + grow * 0.6,
                radiusY: radius + grow * 0.6,
            };
            if let Ok(brush) = rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, base_a), None) {
                rt.FillRoundedRectangle(&rr, &brush);
            }
        }

        // 卡片渐变底色
        let (top_c, bottom_c) = if dark {
            (rgba(0.180, 0.180, 0.204, 0.965), rgba(0.102, 0.102, 0.122, 0.965))
        } else {
            (rgba(1.0, 1.0, 1.0, 0.972), rgba(0.957, 0.957, 0.969, 0.972))
        };
        let card_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card_left,
                top: card_top,
                right: card_right,
                bottom: card_bottom,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: top_c },
            D2D1_GRADIENT_STOP { position: 1.0, color: bottom_c },
        ];
        if let Ok(coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: 0.0, Y: card_top },
                endPoint: Vector2 { X: 0.0, Y: card_bottom },
            };
            if let Ok(brush) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                rt.FillRoundedRectangle(&card_rr, &brush);
            }
        }

        // 细边框
        let border = if dark {
            rgba(1.0, 1.0, 1.0, 0.11)
        } else {
            rgba(0.0, 0.0, 0.0, 0.09)
        };
        if let Ok(brush) = rt.CreateSolidColorBrush(&border, None) {
            rt.DrawRoundedRectangle(&card_rr, &brush, 1.0 * scale, None);
        }

        // 强调色
        let accent = if is_ok {
            if dark {
                rgba(0.45, 0.68, 1.0, 1.0)
            } else {
                rgba(0.145, 0.388, 0.922, 1.0)
            }
        } else if dark {
            rgba(1.0, 0.49, 0.45, 1.0)
        } else {
            rgba(0.82, 0.23, 0.24, 1.0)
        };
        let accent_bg = rgba(accent.r, accent.g, accent.b, if is_ok { 0.17 } else { 0.14 });
        let text_color = if dark {
            rgba(0.96, 0.96, 0.97, 1.0)
        } else {
            rgba(0.10, 0.10, 0.12, 1.0)
        };
        let hint_color = if dark {
            rgba(0.62, 0.62, 0.67, 1.0)
        } else {
            rgba(0.47, 0.47, 0.52, 1.0)
        };

        let icon_x = card_left + pad_in;
        let icon_y = card_top + (card_h_f - icon_sz) / 2.0;
        let icon_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: icon_x,
                top: icon_y,
                right: icon_x + icon_sz,
                bottom: icon_y + icon_sz,
            },
            radiusX: 7.0 * scale,
            radiusY: 7.0 * scale,
        };
        if let Ok(brush) = rt.CreateSolidColorBrush(&accent_bg, None) {
            rt.FillRoundedRectangle(&icon_rr, &brush);
        }
        let glyph = if is_ok { "=" } else { "!" };
        if let Some(gl) = mk_layout(&fmt_icon, glyph, icon_sz, icon_sz, false) {
            if let Ok(brush) = rt.CreateSolidColorBrush(&accent, None) {
                rt.DrawTextLayout(
                    Vector2 { X: icon_x, Y: icon_y - 0.5 * scale },
                    &gl,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }

        // 结果 / 错误文字
        let text_x = icon_x + icon_sz + icon_gap;
        if let Ok(brush) = rt.CreateSolidColorBrush(&text_color, None) {
            rt.DrawTextLayout(
                Vector2 { X: text_x, Y: card_top },
                &text_layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        // 右侧提示
        let hint_x = card_right - pad_in - hint_w;
        if let Ok(brush) = rt.CreateSolidColorBrush(&hint_color, None) {
            rt.DrawTextLayout(
                Vector2 { X: hint_x, Y: card_top },
                &hint_layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }

        let _ = rt.EndDraw(None, None);
        true
    }

    /// 显示气泡（payload 已由 Session 给出）。返回是否成功显示。
    pub fn show(&mut self, payload: Payload) -> bool {
        unsafe {
            if self.hwnd.0.is_null() {
                return false;
            }
            let fg = GetForegroundWindow();
            self.dark = !theme::apps_use_light_theme();
            self.reduced_motion = !theme::animations_enabled();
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

            // 初始状态：动画从透明 + 略微下沉开始
            let start_alpha = if self.reduced_motion { 255 } else { 0 };
            let start_dy = if self.reduced_motion { 0 } else { (6.0 * scale).round() as i32 };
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
            self.card_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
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
        let y_off = ((1.0 - eased) * 6.0 * scale).round() as i32;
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

#[allow(dead_code)]
fn _keep(_: HKL) {}
