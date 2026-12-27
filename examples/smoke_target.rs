//! 冒烟测试用目标窗口：一个带 EDIT 控件的普通 Win32 窗口，强制使用美式英文键盘布局。
//! 仅测试用，不属于产品功能。
#![windows_subsystem = "windows"]

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, UpdateWindow, DEFAULT_GUI_FONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, LoadKeyboardLayoutW, SetFocus, HKL, KLF_ACTIVATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MoveWindow,
    PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW, ShowWindow, TranslateMessage,
    SetForegroundWindow, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CREATE,
    WM_DESTROY, WM_INPUTLANGCHANGEREQUEST, WM_SETFOCUS, WM_SETFONT, WM_SIZE, WNDCLASSEXW,
    WS_BORDER, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

const CLASS_NAME: &str = "EqualCalcSmokeTarget";
static mut EDIT: HWND = HWND(core::ptr::null_mut());

fn set_layout(klid: windows::core::PCWSTR) -> HKL {
    unsafe {
        if let Ok(hkl) = LoadKeyboardLayoutW(klid, KLF_ACTIVATE) {
            if let Ok(_) = ActivateKeyboardLayout(hkl, KLF_ACTIVATE) {
                return hkl;
            }
            return hkl;
        }
    }
    HKL(0x04090409 as *mut core::ffi::c_void)
}

fn set_us_layout() -> HKL {
    set_layout(w!("00000409"))
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let style = WINDOW_STYLE(
                WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | WS_VSCROLL.0,
            );
            let es_multiline = windows::Win32::UI::WindowsAndMessaging::ES_MULTILINE as u32;
            let es_autovscroll = windows::Win32::UI::WindowsAndMessaging::ES_AUTOVSCROLL as u32;
            let es_wantreturn = windows::Win32::UI::WindowsAndMessaging::ES_WANTRETURN as u32;
            let edit = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                w!(""),
                WINDOW_STYLE(style.0 | es_multiline | es_autovscroll | es_wantreturn),
                0,
                0,
                900,
                160,
                Some(hwnd),
                None,
                None,
                None,
            )
            .unwrap();
            let font = GetStockObject(DEFAULT_GUI_FONT);
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            EDIT = edit;
            LRESULT(0)
        }
        WM_SIZE => {
            if !EDIT.0.is_null() {
                let w = (lp.0 & 0xffff) as i32;
                let h = ((lp.0 >> 16) & 0xffff) as i32;
                let _ = MoveWindow(EDIT, 0, 0, w.max(10), h.max(10), true);
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if !EDIT.0.is_null() {
                let _ = SetFocus(Some(EDIT));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    let zh_en = std::env::var_os("SMOKE_ZH_EN").is_some();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hkl = if zh_en { set_layout(w!("00000804")) } else { set_us_layout() };
        let hinst = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or(HINSTANCE(core::ptr::null_mut()));
        let class = windows::core::HSTRING::from(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
            hCursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR(core::ptr::null_mut()),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(core::ptr::null_mut()),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class.as_ptr()),
            hIconSm: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
        };
        RegisterClassExW(&wc);
        let title = windows::core::HSTRING::from("EqualCalc Smoke Target");
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            120,
            160,
            1000,
            360,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            return;
        };
        let _ = PostMessageW(Some(hwnd), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize));
        let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if !EDIT.0.is_null() {
            let _ = SetFocus(Some(EDIT));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
