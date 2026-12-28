//! 全局低层键盘/鼠标钩子 + 前台窗口 WinEvent 钩子。
//!
//! 键盘钩子回调只做轻量状态更新、把动作 PostMessage 给主窗口，不做插入/绘制/文件/网络/大分配。

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{
    SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK,
};
use windows::Win32::UI::Input::Ime::{ImmGetDefaultIMEWnd, IME_CMODE_NATIVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, ToUnicodeEx, HKL, VK_BACK,
    VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LCONTROL,
    VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_NUMLOCK, VK_PRIOR, VK_RCONTROL,
    VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
    VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW,
    SendMessageTimeoutW, SetWindowsHookExW, UnhookWindowsHookEx, EVENT_SYSTEM_FOREGROUND,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, MSLLHOOKSTRUCT, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_IME_CONTROL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
    WM_XBUTTONDOWN,
};

use equalcalc::tracker::Event;
use crate::{app_opt, WM_HIDE, WM_INSERT, WM_PASTE, WM_SHOW};

pub fn install(app: &mut crate::AppState) {
    unsafe {
        let hinst = GetModuleHandleW(None)
            .map(|m| HINSTANCE(m.0))
            .unwrap_or(HINSTANCE(core::ptr::null_mut()));
        if app.kbd_hook.is_none() {
            app.kbd_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), Some(hinst), 0).ok();
        }
        if app.mouse_hook.is_none() {
            app.mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(hinst), 0).ok();
        }
        if app.win_hook.is_none() {
            let wh = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if !wh.0.is_null() {
                app.win_hook = Some(wh);
            }
        }
        app.last_foreground = GetForegroundWindow();
    }
}

pub fn uninstall(app: &mut crate::AppState) {
    unsafe {
        if let Some(h) = app.kbd_hook.take() {
            let _ = UnhookWindowsHookEx(h);
        }
        if let Some(h) = app.mouse_hook.take() {
            let _ = UnhookWindowsHookEx(h);
        }
        if let Some(h) = app.win_hook.take() {
            let _ = UnhookWinEvent(h);
        }
        app.swallow_space_up = false;
    }
}

/// 判断键盘布局是否为输入法布局（按常见 CJK 输入法 KLID 判断）。
///
/// 不使用 ImmIsIME：在 Windows 11 TSF 输入法环境下实测它对美式布局 0x04090409 也返回 TRUE
/// （对日文布局反而返回 FALSE），无法用于区分；这里按布局 KLID 白名单 + IME 常见前缀判断，
/// 后续再结合前台窗口默认 IME 窗口的转换模式区分中/英文模式。
fn layout_has_ime(layout: HKL) -> bool {
    let klid = (layout.0 as usize) & 0xFFFF;
    matches!(
        klid,
        0x0404 | 0x0804 | 0x0C04 | 0x1004 | 0x1404 | 0x0411 | 0x0412 | 0x0413
    ) || (0xE000..=0xE5FF).contains(&klid)
}

/// 输入法处于中文模式/组合输入（通过前台窗口的默认 IME 窗口跨进程查询；无法判断时保守视为激活）。
///
/// 说明：ImmGetContext 跨进程会返回 NULL，因此改用 ImmGetDefaultIMEWnd + WM_IME_CONTROL
/// （SendMessageTimeout 带 20ms 超时，实测约 0.03ms/次），消息模式下转换模式含 IME_CMODE_NATIVE
/// 视为中文模式；英文模式（NATIVE 清除）或非 IME 布局放行。
pub unsafe fn ime_active(fg: HWND, _tid: u32, layout: HKL) -> bool {
    if !layout_has_ime(layout) {
        return false;
    }
    const IMC_GETCONVERSIONMODE: usize = 0x0001;
    const IMC_GETOPENSTATUS: usize = 0x0005;
    let ime_wnd = ImmGetDefaultIMEWnd(fg);
    if ime_wnd.0.is_null() {
        return true;
    }
    let flags = SMTO_ABORTIFHUNG | SMTO_BLOCK;
    let mut open: usize = 0;
    let r1 = SendMessageTimeoutW(
        ime_wnd,
        WM_IME_CONTROL,
        WPARAM(IMC_GETOPENSTATUS),
        LPARAM(0),
        flags,
        20,
        Some(&mut open),
    );
    if r1.0 == 0 {
        return true;
    }
    if open == 0 {
        return false;
    }
    let mut conv: usize = 0;
    let r2 = SendMessageTimeoutW(
        ime_wnd,
        WM_IME_CONTROL,
        WPARAM(IMC_GETCONVERSIONMODE),
        LPARAM(0),
        flags,
        20,
        Some(&mut conv),
    );
    if r2.0 == 0 {
        return true;
    }
    ((conv as u32) & IME_CMODE_NATIVE.0) != 0
}

const MOD_SHIFT: u8 = 1;
const MOD_CTRL: u8 = 2;
const MOD_ALT: u8 = 4;
const MOD_WIN: u8 = 8;

#[inline]
fn mod_bit(vk: u16) -> u8 {
    match vk {
        v if v == VK_SHIFT.0 || v == VK_LSHIFT.0 || v == VK_RSHIFT.0 => MOD_SHIFT,
        v if v == VK_CONTROL.0 || v == VK_LCONTROL.0 || v == VK_RCONTROL.0 => MOD_CTRL,
        v if v == VK_MENU.0 || v == VK_LMENU.0 || v == VK_RMENU.0 => MOD_ALT,
        v if v == VK_LWIN.0 || v == VK_RWIN.0 => MOD_WIN,
        _ => 0,
    }
}

#[inline]
fn post(hwnd: HWND, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
    }
}

#[inline]
fn is_modifier_key(vk: u16) -> bool {
    matches!(
        vk,
        v if v == VK_CONTROL.0
            || v == VK_LCONTROL.0
            || v == VK_RCONTROL.0
            || v == VK_MENU.0
            || v == VK_LMENU.0
            || v == VK_RMENU.0
            || v == VK_LWIN.0
            || v == VK_RWIN.0
    )
}

#[inline]
fn is_ignored_key(vk: u16) -> bool {
    matches!(
        vk,
        v if v == VK_SHIFT.0
            || v == VK_LSHIFT.0
            || v == VK_RSHIFT.0
            || v == VK_CAPITAL.0
            || v == VK_NUMLOCK.0
            || v == VK_SCROLL.0
    )
}

#[inline]
fn is_clear_key(vk: u16) -> bool {
    matches!(
        vk,
        v if v == VK_RETURN.0
            || v == VK_LEFT.0
            || v == VK_RIGHT.0
            || v == VK_UP.0
            || v == VK_DOWN.0
            || v == VK_HOME.0
            || v == VK_END.0
            || v == VK_PRIOR.0
            || v == VK_NEXT.0
            || v == VK_DELETE.0
            || v == VK_INSERT.0
    )
}

unsafe fn build_key_state(vk: u32, shift_down: bool) -> [u8; 256] {
    let mut ks = [0u8; 256];
    // 修饰键状态由钩子自己按 keydown/keyup 顺序维护，避免 GetAsyncKeyState 在本线程滞后
    if shift_down {
        ks[VK_SHIFT.0 as usize] = 0x80;
        ks[VK_LSHIFT.0 as usize] = 0x80;
    }
    if (GetKeyState(VK_CAPITAL.0 as i32) as u16 & 1) != 0 {
        ks[VK_CAPITAL.0 as usize] = 0x01;
    }
    if (GetKeyState(VK_NUMLOCK.0 as i32) as u16 & 1) != 0 {
        ks[VK_NUMLOCK.0 as usize] = 0x01;
    }
    ks[(vk & 0xff) as usize] |= 0x80;
    ks
}

unsafe extern "system" fn kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let Some(a) = app_opt() else {
        return CallNextHookEx(None, code, wparam, lparam);
    };
    let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    let msg = wparam.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let injected = kb.flags.contains(LLKHF_INJECTED) || kb.flags.contains(LLKHF_LOWER_IL_INJECTED);
    // 自身注入的 Unicode 包/按键（VK_PACKET=0xE7 或带 EQCL 标记）永不处理
    if kb.vkCode == 0 || kb.vkCode == 0xE7 || kb.dwExtraInfo == crate::win::insert::INJECT_MAGIC {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let vk = kb.vkCode as u16;
    // 自己维护修饰键按下状态（keydown/keyup 成对更新，不依赖可能滞后的 GetAsyncKeyState）
    let bit = mod_bit(vk);
    if !is_down {
        // keyup 先于注入过滤处理：即使此刻正在注入自身文本，也要清除按下状态并吞掉空格 keyup
        if bit != 0 {
            a.mods &= !bit;
        }
        if vk == VK_SPACE.0 && a.swallow_space_up {
            a.swallow_space_up = false;
            return LRESULT(1);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if injected && (!a.allow_injected || a.injecting) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if bit != 0 {
        a.mods |= bit;
    }
    if !a.enabled {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    // 空格自动重复：如果上一次空格已被吞掉，继续吞到 keyup
    if vk == VK_SPACE.0 && a.swallow_space_up {
        return LRESULT(1);
    }

    let fg = GetForegroundWindow();
    if fg != a.last_foreground {
        crate::on_foreground_changed(a, fg);
    }
    if fg.0.is_null() {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let tid = GetWindowThreadProcessId(fg, None);
    let layout = GetKeyboardLayout(tid);

    let ctrl = (a.mods & MOD_CTRL) != 0;
    let alt = (a.mods & MOD_ALT) != 0;
    let win = (a.mods & MOD_WIN) != 0;
    let shift = (a.mods & MOD_SHIFT) != 0;

    // Keyboard paste (Ctrl+V / Ctrl+Shift+V / Shift+Insert): keep the tracking buffer,
    // notify the host window to read the clipboard outside the hook callback (the
    // callback must stay lightweight), and let the key pass through to the target app.
    // Ctrl+Alt (AltGr) is excluded on purpose so AltGr layouts keep the original behavior.
    if (ctrl && !alt && !win && vk == VK_V.0)
        || (!ctrl && !alt && !win && shift && vk == VK_INSERT.0)
    {
        post(a.host_hwnd, WM_PASTE);
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // Alt/Win modifier keys and any of their combos: clear the buffer and pass through.
    if alt || win {
        let t = a.session.on_event(Event::Clear);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }
    // Bare modifier keydown (only Ctrl can reach this point): pass through without
    // clearing. Ctrl may be the prefix of a Ctrl+V paste; a bare Ctrl press used to
    // clear the buffer immediately, so pasted text could never continue an expression
    // typed before it (e.g. `12+`). Any real combo character keydown still clears in
    // the next branch, so Ctrl+C and friends behave exactly as before.
    if is_modifier_key(vk) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    // Remaining Ctrl combos (any character other than the paste keys): clear and pass.
    if ctrl {
        let t = a.session.on_event(Event::Clear);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if is_ignored_key(vk) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if vk == VK_SPACE.0 {
        let t = a.session.on_event(Event::Space);
        if t.swallow {
            a.swallow_space_up = true;
        }
        if let Some(r) = t.insert {
            a.set_pending_insert(r);
            post(a.host_hwnd, WM_INSERT);
        } else if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        if t.swallow {
            return LRESULT(1);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if vk == VK_BACK.0 {
        let t = a.session.on_event(Event::Backspace);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if vk == VK_ESCAPE.0 {
        let t = a.session.on_event(Event::Escape);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if vk == VK_TAB.0 {
        let t = a.session.on_event(Event::Tab);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if is_clear_key(vk) {
        let t = a.session.on_event(Event::Clear);
        if t.hide {
            post(a.host_hwnd, WM_HIDE);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // 输入法布局的中文模式：无法跨进程可靠读取组合串，保守处理为——
    // 字母键视为输入法组合输入（清空缓冲、不记录、不触发，正常放行）；
    // 数字/运算符/空格等照常跟踪，保证中文界面下直接输入 3*4= 仍可正常计算。
    let ime_native = ime_active(fg, tid, layout);

    // 其余按键翻译成字符（ToUnicodeEx 的 0x4 标志保证不改变死键状态；Win10 1607+）
    let ks = build_key_state(kb.vkCode, shift);
    let mut buf = [0u16; 8];
    let n = ToUnicodeEx(kb.vkCode, kb.scanCode, &ks, &mut buf, 0x4, Some(layout));
    let ch = if n > 0 {
        char::decode_utf16(buf[..(n as usize).min(buf.len())].iter().copied())
            .next()
            .and_then(|r| r.ok())
    } else {
        None
    };
    match ch {
        Some(c) if !c.is_control() => {
            let t = if ime_native && c.is_alphabetic() {
                // 中文输入法模式下字母进入组合输入：清空缓冲并关闭气泡，不记录
                a.session.on_event(Event::OtherKey)
            } else {
                a.session.on_event(Event::Char(c))
            };
            if let Some(_p) = t.show {
                post(a.host_hwnd, WM_SHOW);
            } else if t.hide {
                post(a.host_hwnd, WM_HIDE);
            }
            if t.swallow {
                return LRESULT(1);
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
        _ => {
            // 死键/无字符按键：按其他按键处理（关闭气泡并清空缓冲），正常放行
            let t = a.session.on_event(Event::OtherKey);
            if t.hide {
                post(a.host_hwnd, WM_HIDE);
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN || msg == WM_XBUTTONDOWN {
            if let Some(a) = app_opt() {
                let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                // 鼠标钩子：LLMHF_INJECTED = 0x01，LLMHF_LOWER_IL_INJECTED = 0x02
                let injected = (ms.flags & 0x01) != 0 || (ms.flags & 0x02) != 0;
                if a.enabled
                    && !a.injecting
                    && (!injected || a.allow_injected)
                    && (a.session.is_bubble_active() || !a.session.buffer().is_empty())
                {
                    let inside = a.bubble.hit_card(ms.pt);
                    if inside && msg == WM_LBUTTONDOWN {
                        // 让气泡窗口自己接收这次点击
                    } else {
                        let t = a.session.on_event(Event::Clear);
                        if t.hide {
                            post(a.host_hwnd, WM_HIDE);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND {
        if let Some(a) = app_opt() {
            let fg = GetForegroundWindow();
            if fg != a.last_foreground {
                crate::on_foreground_changed(a, fg);
            }
        }
    }
}

