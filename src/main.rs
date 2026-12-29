//! 等号计算：Windows 全局算式气泡工具（纯 Rust + Win32 原生，无 WebView）。
//!
//! 架构：`equalcalc` 库（calc / decimal / tracker 纯逻辑，可单测）+ 本文件与 `win` 模块（Win32 平台层）。

#![windows_subsystem = "windows"]

mod win;

use core::sync::atomic::{AtomicPtr, Ordering};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HWND,
    LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SetProcessDPIAware, SetTimer, TranslateMessage,
    HHOOK, MSG, WS_POPUP, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW,
};

use equalcalc::calc::FixedStr;
use equalcalc::tracker::{Event, Payload, Session};
use win::bubble::Bubble;
use win::insert::ClipboardBackup;
use win::util::wide;

pub const WM_SHOW: u32 = WM_APP + 1;
pub const WM_HIDE: u32 = WM_APP + 2;
pub const WM_INSERT: u32 = WM_APP + 3;
pub const WM_TRAY: u32 = WM_APP + 4;
pub const WM_PASTE: u32 = WM_APP + 5;

const TIMER_POLL: usize = 10;
const POLL_INTERVAL_MS: u32 = 120;
const HOST_CLASS: &str = "EqualCalcHost";

static APP_PTR: AtomicPtr<AppState> = AtomicPtr::new(core::ptr::null_mut());

pub struct AppState {
    pub host_hwnd: HWND,
    pub session: Session,
    pub bubble: Bubble,
    pub enabled: bool,
    /// Accept injected keyboard/mouse events (remote desktop / cloud PC / KVM /
    /// on-screen keyboard etc. often mark their synthetic input with
    /// `LLKHF_INJECTED`). Own injections are still filtered out via
    /// `INJECT_MAGIC`, `VK_PACKET` and the `injecting` guard.
    pub allow_injected: bool,
    pub injecting: bool,
    pub swallow_space_up: bool,
    pub kbd_hook: Option<HHOOK>,
    pub mouse_hook: Option<HHOOK>,
    pub win_hook: Option<HWINEVENTHOOK>,
    pub last_foreground: HWND,
    pub tray_icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    pub tray_added: bool,
    pub taskbar_created: u32,
    pub clipboard_backup: Option<ClipboardBackup>,
    pub pending_insert: Option<FixedStr>,
    pub mutex: HANDLE,
    pub poll_timer: bool,
    pub demo_mode: bool,
    /// 钩子维护的修饰键状态位：SHIFT=1 CTRL=2 ALT=4 WIN=8
    pub mods: u8,
}

impl AppState {
    fn new() -> Self {
        AppState {
            host_hwnd: HWND(core::ptr::null_mut()),
            session: Session::new(),
            bubble: Bubble::new(),
            enabled: true,
            allow_injected: true,
            injecting: false,
            swallow_space_up: false,
            kbd_hook: None,
            mouse_hook: None,
            win_hook: None,
            last_foreground: HWND(core::ptr::null_mut()),
            tray_icon: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
            tray_added: false,
            taskbar_created: 0,
            clipboard_backup: None,
            pending_insert: None,
            mutex: HANDLE(core::ptr::null_mut()),
            poll_timer: false,
            demo_mode: false,
            mods: 0,
        }
    }

    pub fn set_pending_insert(&mut self, r: FixedStr) {
        self.pending_insert = Some(r);
    }
}

pub fn app_opt() -> Option<&'static mut AppState> {
    let p = APP_PTR.load(Ordering::Relaxed);
    if p.is_null() {
        None
    } else {
        Some(unsafe { &mut *p })
    }
}

pub fn app() -> &'static mut AppState {
    unsafe { &mut *APP_PTR.load(Ordering::Relaxed) }
}

fn post(hwnd: HWND, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
    }
}

/// 前台窗口变化：清空缓冲并关闭气泡。
pub fn on_foreground_changed(app: &mut AppState, fg: HWND) {
    app.last_foreground = fg;
    if app.demo_mode {
        return;
    }
    if app.session.is_bubble_active() || !app.session.buffer().is_empty() {
        let t = app.session.on_event(Event::Clear);
        if t.hide {
            post(app.host_hwnd, WM_HIDE);
        }
    }
}

/// 关闭气泡并清空（超时 / 右键 / 失焦等），在 UI 线程调用。
pub fn dismiss_bubble_and_clear(app: &mut AppState) {
    let _ = app.session.on_event(Event::Clear);
    app.bubble.hide();
}

/// 左键点击气泡：成功插入并关闭，错误仅关闭；均不抢焦点。
pub fn handle_bubble_click(app: &mut AppState) {
    let t = app.session.on_event(Event::ClickBubble);
    app.bubble.hide();
    if let Some(r) = t.insert {
        app.set_pending_insert(r);
        post(app.host_hwnd, WM_INSERT);
    }
}

fn tray_tip(enabled: bool) -> &'static str {
    if enabled {
        "等号计算 · 输入 = 计算"
    } else {
        "等号计算（已暂停）"
    }
}

fn set_poll_timer(app: &mut AppState, on: bool) {
    unsafe {
        if on && !app.poll_timer {
            SetTimer(Some(app.host_hwnd), TIMER_POLL, POLL_INTERVAL_MS, None);
            app.poll_timer = true;
        } else if !on && app.poll_timer {
            let _ = KillTimer(Some(app.host_hwnd), TIMER_POLL);
            app.poll_timer = false;
        }
    }
}

fn pause_or_resume(app: &mut AppState, enable: bool) {
    if enable == app.enabled {
        return;
    }
    app.enabled = enable;
    if enable {
        win::hook::install(app);
        set_poll_timer(app, true);
    } else {
        win::hook::uninstall(app);
        set_poll_timer(app, false);
        let _ = app.session.on_event(Event::Clear);
        app.bubble.hide();
    }
    if app.tray_added {
        win::tray::update_tip(app.host_hwnd, tray_tip(enable));
    }
}

fn on_tray_command(app: &mut AppState, cmd: usize) {
    match cmd {
        win::tray::CMD_PAUSE => {
            let enable = !app.enabled;
            pause_or_resume(app, enable);
        }
        win::tray::CMD_AUTOSTART => {
            let cur = win::tray::autostart_is_enabled();
            let _ = win::tray::set_autostart(!cur);
        }
        win::tray::CMD_EXIT => {
            cleanup_and_quit(app);
        }
        _ => {}
    }
}

fn on_tray_event(app: &mut AppState, lparam: isize) {
    let ev = (lparam & 0xffff) as u32;
    if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU || ev == WM_LBUTTONUP {
        // 打开菜单前关闭气泡、清空缓冲
        let _ = app.session.on_event(Event::Clear);
        app.bubble.hide();
        let enabled = app.enabled;
        let autostart = win::tray::autostart_is_enabled();
        if let Some(cmd) = win::tray::show_menu(app.host_hwnd, enabled, autostart) {
            // 菜单期间 app 指针有效；重新借用
            on_tray_command(app, cmd);
        }
    }
}

fn on_poll_tick(app: &mut AppState) {
    if !app.enabled || app.demo_mode {
        return;
    }
    unsafe {
        // 兜底检测前台窗口变化（WinEvent 钩子之外的保险），清除缓冲并关闭气泡
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && fg != app.last_foreground {
            on_foreground_changed(app, fg);
        }
    }
}

fn add_tray_icon(app: &mut AppState) {
    if app.tray_added {
        return;
    }
    if app.tray_icon.0.is_null() {
        match win::tray::create_icon() {
            Some(icon) => app.tray_icon = icon,
            None => {
                // 兜底系统图标
                if let Ok(icon) = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                        None,
                        windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION,
                    )
                } {
                    app.tray_icon = icon;
                }
            }
        }
    }
    if !app.tray_icon.0.is_null() {
        let ok = win::tray::add_tray(app.host_hwnd, app.tray_icon, tray_tip(app.enabled));
        if ok {
            app.tray_added = true;
        }
    }
}

fn cleanup_and_quit(app: &mut AppState) {
    if app.tray_added {
        win::tray::remove_tray(app.host_hwnd);
        app.tray_added = false;
    }
    win::hook::uninstall(app);
    set_poll_timer(app, false);
    win::insert::restore_pending_now(app);
    if !app.tray_icon.0.is_null() {
        win::tray::destroy_icon(app.tray_icon);
        app.tray_icon = windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut());
    }
    app.bubble.destroy();
    if !app.bubble.hwnd.0.is_null() {
        let _ = unsafe { DestroyWindow(app.bubble.hwnd) };
        app.bubble.hwnd = HWND(core::ptr::null_mut());
    }
    if !app.host_hwnd.0.is_null() {
        let _ = unsafe { DestroyWindow(app.host_hwnd) };
    }
    if !app.mutex.0.is_null() {
        unsafe {
            let _ = CloseHandle(app.mutex);
        }
        app.mutex = HANDLE(core::ptr::null_mut());
    }
    unsafe { PostQuitMessage(0) };
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(a) = app_opt() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_SHOW => {
            if let Some(payload) = a.session.bubble() {
                if !a.bubble.show(payload) {
                    a.session.clear_all();
                    a.bubble.hide();
                }
            }
            LRESULT(0)
        }
        WM_HIDE => {
            a.bubble.hide();
            LRESULT(0)
        }
        WM_INSERT => {
            a.bubble.hide();
            if let Some(r) = a.pending_insert.take() {
                let fg = GetForegroundWindow();
                if fg == a.last_foreground || a.last_foreground.0.is_null() {
                    let text = r.as_str().to_string();
                    // On success, seed the tracking buffer so it mirrors the
                    // screen text: `prefix + '=' + inserted result` (e.g.
                    // `7/7=1`), letting backspace keep it in sync with what is
                    // on screen (the prefix snapshot is armed in `activate`).
                    // `insert_text` reports both the SendInput path and the
                    // clipboard fallback; if it fails (or the foreground
                    // changed above and we never inserted), `abort_insert`
                    // clears the armed prefix: no phantom continuation when
                    // nothing is on screen.
                    if win::insert::insert_text(a, &text) {
                        a.session.seed_buffer(&text);
                    } else {
                        a.session.abort_insert();
                    }
                } else {
                    a.session.abort_insert();
                }
            }
            LRESULT(0)
        }
        WM_PASTE => {
            // Keyboard paste seen by the hook: read the clipboard here, never inside the
            // hook callback, and feed the text into the tracker. Missing or non-text
            // clipboard content is silently ignored; the clipboard is left untouched.
            if a.enabled {
                if let Some(text) = win::insert::read_clipboard_text() {
                    let t = a.session.on_paste(&text);
                    if t.hide {
                        a.bubble.hide();
                    }
                }
            }
            LRESULT(0)
        }
        WM_TRAY => {
            on_tray_event(a, lparam.0);
            LRESULT(0)
        }
        WM_TIMER => {
            let id = wparam.0 as usize;
            if id == TIMER_POLL {
                on_poll_tick(a);
            } else if id == 20 {
                win::insert::on_restore_timer(a);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            cleanup_and_quit(a);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            if a.taskbar_created != 0 && msg == a.taskbar_created {
                a.tray_added = false;
                add_tray_icon(a);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn register_host_class(hinstance: windows::Win32::Foundation::HINSTANCE) -> bool {
    let class_name = wide(HOST_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
        style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
        lpfnWndProc: Some(host_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
        hCursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR(core::ptr::null_mut()),
        hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(core::ptr::null_mut()),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hIconSm: windows::Win32::UI::WindowsAndMessaging::HICON(core::ptr::null_mut()),
    };
    unsafe { RegisterClassExW(&wc) != 0 }
}

fn main() {
    // Per-Monitor V2 DPI 感知（Win10 1703+；失败则退回系统 DPI 感知）
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDPIAware();
        }
    }

    // 参数解析：--demo[=success|error|long] 仅开发调试；--allow-injected 兼容保留（默认已允许注入输入）
    let mut demo: Option<String> = None;
    let mut allow_injected = true;
    for arg in std::env::args().skip(1) {
        if arg == "--allow-injected" {
            allow_injected = true;
        } else if arg == "--demo" {
            demo = Some("success".to_string());
        } else if let Some(v) = arg.strip_prefix("--demo=") {
            demo = Some(v.to_string());
        }
    }

    // 单实例：命名互斥量；已存在则直接退出
    let mutex = unsafe {
        let _ = SetLastError(ERROR_SUCCESS);
        CreateMutexW(None, false, w!("Local\\EqualCalc.SingleInstance"))
    };
    let mutex = match mutex {
        Ok(h) => {
            let last = unsafe { GetLastError() };
            if last == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(h);
                }
                return;
            }
            h
        }
        Err(_) => HANDLE(core::ptr::null_mut()),
    };

    let hinst = unsafe {
        GetModuleHandleW(None)
            .map(|m| windows::Win32::Foundation::HINSTANCE(m.0))
            .unwrap_or(windows::Win32::Foundation::HINSTANCE(core::ptr::null_mut()))
    };

    let mut app_box = Box::new(AppState::new());
    app_box.mutex = mutex;
    app_box.allow_injected = allow_injected;
    let app_ptr: *mut AppState = &mut *app_box;
    APP_PTR.store(app_ptr, Ordering::Relaxed);

    if !register_host_class(hinst) {
        return;
    }
    if !unsafe { Bubble::register_class(hinst) } {
        return;
    }

    let host_class = wide(HOST_CLASS);
    let host_title = wide("EqualCalcHost");
    let host = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(host_class.as_ptr()),
            PCWSTR(host_title.as_ptr()),
            WS_POPUP,
            -32000,
            -32000,
            2,
            2,
            None,
            None,
            Some(hinst),
            None,
        )
    };
    let Ok(host) = host else {
        return;
    };
    {
        let st = app();
        st.host_hwnd = host;

        match unsafe { Bubble::create_window(hinst) } {
            Some(hwnd) => st.bubble.hwnd = hwnd,
            None => {
                cleanup_and_quit(st);
                return;
            }
        }

        // 托盘（TaskbarCreated 用于 Explorer 重启后自动恢复图标）
        st.taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        add_tray_icon(st);

        win::hook::install(st);
        set_poll_timer(st, true);

        // --demo：启动后立即弹出示例气泡（不影响正常钩子/托盘；演示期间不因 IME 轮询自动关闭）
        if let Some(kind) = demo {
            st.demo_mode = true;
            let payload = match kind.as_str() {
                "error" => Payload::Error("除数不能为 0"),
                "long" => Payload::Success(FixedStr::from_ascii(
                    "1234567890123456789012345678901234567890",
                )),
                _ => Payload::Success(FixedStr::from_ascii("12")),
            };
            st.session.set_bubble(payload);
            let _ = unsafe { PostMessageW(Some(host), WM_SHOW, WPARAM(0), LPARAM(0)) };
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // 消息循环退出后清理残留（幂等）
    let st = app();
    win::hook::uninstall(st);
    st.bubble.destroy();
    drop(app_box);
}
