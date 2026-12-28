//! 结果插入：优先 SendInput Unicode（不污染剪贴板），失败时回退到剪贴板粘贴并尽量恢复原内容。
//!
//! 仅在主线程消息循环中调用（不在键盘钩子回调里做这些事）。

use core::ffi::c_void;
use core::mem::size_of;
use windows::core::BOOL;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GLOBAL_ALLOC_FLAGS,
    GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Threading::Sleep;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

use crate::win::util::wide;
use crate::AppState;

// 剪贴板标准格式固定值（CF_UNICODETEXT=13, CF_HDROP=15）
const CF_UNICODETEXT_U: u32 = 13;
const CF_HDROP_U: u32 = 15;

pub const INJECT_MAGIC: usize = 0x4551_434C; // "EQCL"：标记自身注入，钩子必须忽略
const CLIP_RESTORE_TIMER: usize = 20;
const CLIP_RESTORE_DELAY_MS: u32 = 320;

#[derive(Default)]
pub struct ClipboardBackup {
    pub text: Option<Vec<u16>>,
    pub files: Vec<Vec<u16>>,
}

fn open_clipboard_retry() -> bool {
    for _ in 0..8 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        unsafe { Sleep(8) };
    }
    false
}

/// Lock a `CF_UNICODETEXT` clipboard handle and copy its NUL-terminated UTF-16 content.
unsafe fn read_global_utf16(handle: HANDLE) -> Option<Vec<u16>> {
    let hg = HGLOBAL(handle.0);
    let ptr = GlobalLock(hg) as *const u16;
    if ptr.is_null() {
        return None;
    }
    let units = GlobalSize(hg) / 2;
    let mut v = Vec::new();
    for i in 0..units {
        let c = *ptr.add(i);
        if c == 0 {
            break;
        }
        v.push(c);
    }
    let _ = GlobalUnlock(hg);
    Some(v)
}

unsafe fn read_clipboard() -> Option<ClipboardBackup> {
    if !open_clipboard_retry() {
        return None;
    }
    let mut backup = ClipboardBackup::default();
    if IsClipboardFormatAvailable(CF_UNICODETEXT_U).is_ok() {
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_U) {
            backup.text = read_global_utf16(handle);
        }
    }
    if IsClipboardFormatAvailable(CF_HDROP_U).is_ok() {
        if let Ok(handle) = GetClipboardData(CF_HDROP_U) {
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                buf.truncate(got.min(len));
                backup.files.push(buf);
            }
        }
    }
    let _ = CloseClipboard();
    Some(backup)
}

unsafe fn alloc_global(bytes: &[u8]) -> Option<HGLOBAL> {
    let flags = GLOBAL_ALLOC_FLAGS(GMEM_MOVEABLE.0 | GMEM_ZEROINIT.0);
    let hg = GlobalAlloc(flags, bytes.len().max(1)).ok()?;
    let p = GlobalLock(hg) as *mut u8;
    if p.is_null() {
        let _ = GlobalFree(Some(hg));
        return None;
    }
    if !bytes.is_empty() {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    }
    let _ = GlobalUnlock(hg);
    Some(hg)
}

unsafe fn set_clipboard_utf16(bytes: &[u8]) {
    if let Some(hg) = alloc_global(bytes) {
        if SetClipboardData(CF_UNICODETEXT_U, Some(HANDLE(hg.0))).is_err() {
            let _ = GlobalFree(Some(hg));
        }
    }
}

unsafe fn set_clipboard_files(files: &[Vec<u16>]) {
    if files.is_empty() {
        return;
    }
    let mut list: Vec<u16> = Vec::new();
    for f in files {
        list.extend_from_slice(f);
        list.push(0);
    }
    list.push(0);
    let header = size_of::<DROPFILES>();
    let total = header + list.len() * 2;
    let flags = GLOBAL_ALLOC_FLAGS(GMEM_MOVEABLE.0 | GMEM_ZEROINIT.0);
    let Ok(hg) = GlobalAlloc(flags, total) else {
        return;
    };
    let p = GlobalLock(hg) as *mut u8;
    if p.is_null() {
        let _ = GlobalFree(Some(hg));
        return;
    }
    let df = p as *mut DROPFILES;
    (*df).pFiles = header as u32;
    (*df).pt = POINT { x: 0, y: 0 };
    (*df).fNC = BOOL(0);
    (*df).fWide = BOOL(1);
    core::ptr::copy_nonoverlapping(
        list.as_ptr() as *const u8,
        p.add(header),
        list.len() * 2,
    );
    let _ = GlobalUnlock(hg);
    if SetClipboardData(CF_HDROP_U, Some(HANDLE(hg.0))).is_err() {
        let _ = GlobalFree(Some(hg));
    }
}

unsafe fn write_clipboard_text(text: &str) -> bool {
    if !open_clipboard_retry() {
        return false;
    }
    let mut ok = false;
    if EmptyClipboard().is_ok() {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let bytes = core::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2);
        if let Some(hg) = alloc_global(bytes) {
            if SetClipboardData(CF_UNICODETEXT_U, Some(HANDLE(hg.0))).is_ok() {
                ok = true;
            } else {
                let _ = GlobalFree(Some(hg));
            }
        }
    }
    let _ = CloseClipboard();
    ok
}

unsafe fn restore_clipboard(backup: &ClipboardBackup) -> bool {
    if !open_clipboard_retry() {
        return false;
    }
    let mut ok = false;
    if EmptyClipboard().is_ok() {
        ok = true;
        if let Some(text) = &backup.text {
            let mut units = text.clone();
            units.push(0);
            let bytes = core::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2);
            set_clipboard_utf16(bytes);
        }
        if !backup.files.is_empty() {
            set_clipboard_files(&backup.files);
        }
    }
    let _ = CloseClipboard();
    ok
}

fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECT_MAGIC,
            },
        },
    }
}

fn send_ctrl_v() -> bool {
    let inputs = [
        key_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        key_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        key_input(VK_V, KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

/// 主插入入口：在 UI 线程调用。返回是否尝试并成功发送。
pub fn insert_text(app: &mut AppState, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    // 1) SendInput Unicode 文本（不碰剪贴板）
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut inputs: Vec<INPUT> = Vec::with_capacity(units.len() * 2);
    for u in units {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: u,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: INJECT_MAGIC,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: u,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: INJECT_MAGIC,
                },
            },
        });
    }
    // 开发/测试：EQUALCALC_FORCE_CLIPBOARD=1 可强制走剪贴板回退路径（用于验证保存/恢复）
    let force_clipboard = std::env::var_os("EQUALCALC_FORCE_CLIPBOARD").is_some();
    if !force_clipboard {
        app.injecting = true;
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        app.injecting = false;
        if sent == inputs.len() as u32 {
            return true;
        }
    }

    // 2) 回退：保存剪贴板 → 写入结果 → Ctrl+V → 延迟恢复
    let backup = match unsafe { read_clipboard() } {
        Some(b) => b,
        None => return false,
    };
    if !unsafe { write_clipboard_text(text) } {
        let _ = unsafe { restore_clipboard(&backup) };
        return false;
    }
    app.injecting = true;
    let pasted = send_ctrl_v();
    app.injecting = false;
    if !pasted {
        let _ = unsafe { restore_clipboard(&backup) };
        return false;
    }
    app.clipboard_backup = Some(backup);
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SetTimer(
            Some(app.host_hwnd),
            CLIP_RESTORE_TIMER,
            CLIP_RESTORE_DELAY_MS,
            None,
        );
    }
    true
}

/// Read the current clipboard text (`CF_UNICODETEXT`) without modifying the clipboard.
/// Returns None when the clipboard cannot be opened or holds no text; used by the host
/// window to feed keyboard-pasted text into the tracker (never call this in the hook).
pub fn read_clipboard_text() -> Option<String> {
    unsafe {
        if !open_clipboard_retry() {
            return None;
        }
        let mut out = None;
        if IsClipboardFormatAvailable(CF_UNICODETEXT_U).is_ok() {
            if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_U) {
                if let Some(v) = read_global_utf16(handle) {
                    out = Some(String::from_utf16_lossy(&v));
                }
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// 定时恢复剪贴板（由宿主窗口 WM_TIMER 调用）。
pub fn on_restore_timer(app: &mut AppState) {
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
            Some(app.host_hwnd),
            CLIP_RESTORE_TIMER,
        );
    }
    if let Some(backup) = app.clipboard_backup.take() {
        let _ = unsafe { restore_clipboard(&backup) };
    }
}

/// 退出前若尚有未恢复的剪贴板，立即恢复。
pub fn restore_pending_now(app: &mut AppState) {
    if let Some(backup) = app.clipboard_backup.take() {
        let _ = unsafe { restore_clipboard(&backup) };
    }
}

/// 小工具：供测试/调试检查路径宽字符串。
#[allow(dead_code)]
pub fn to_wide(s: &str) -> Vec<u16> {
    wide(s)
}

#[allow(dead_code)]
fn _unused(_: *mut c_void) {}
