//! 实机冒烟驱动（开发/验收用）：启动目标窗口与 equalcalc --allow-injected，
//! 用 SendInput 模拟真实按键与鼠标点击，检查气泡显示/隐藏、空格/点击插入、错误分支。
//!
//! 用法：cargo run --example smoke_driver -- <smoke_target.exe> <equalcalc.exe>

use core::mem::size_of;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GLOBAL_ALLOC_FLAGS, GMEM_MOVEABLE,
    GMEM_ZEROINIT,
};

const CF_UNICODETEXT_U: u32 = 13;
const CF_HDROP_U: u32 = 15;
const CLIP_TEST_FILE: &str = "C:\\Windows\\win.ini";
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetGuiResources, GetProcessHandleCount, OpenProcess, GR_GDIOBJECTS, GR_USEROBJECTS,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
    KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEINPUT, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_INSERT,
    VK_SHIFT, VK_SPACE, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, SendMessageTimeoutW, SendMessageW, SetCursorPos, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, WM_CLOSE, WM_GETTEXT, WM_GETTEXTLENGTH, WM_IME_CONTROL,
    WM_INPUTLANGCHANGEREQUEST, WM_SETTEXT,
};

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn key_event(vk: u16, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_keys(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, size_of::<INPUT>() as i32);
    }
}

fn send_vk(vk: u16) {
    send_keys(&[key_event(vk, false), key_event(vk, true)]);
}

fn send_modified(modifier: u16, vk: u16) {
    send_keys(&[key_event(modifier, false)]);
    ms(25);
    send_keys(&[key_event(vk, false)]);
    ms(20);
    send_keys(&[key_event(vk, true)]);
    ms(25);
    send_keys(&[key_event(modifier, true)]);
}

fn send_ascii_key(c: char) {
    // 美式布局映射
    let (shift, vk): (bool, u16) = match c {
        '0'..='9' => (false, 0x30 + (c as u16 - '0' as u16)),
        'a'..='z' => (false, 0x41 + (c as u16 - 'a' as u16)),
        'A'..='Z' => (true, 0x41 + (c as u16 - 'A' as u16)),
        '=' => (false, 0xBB),
        '+' => (true, 0xBB),
        '-' => (false, 0xBD),
        '*' => (true, 0x38),
        '/' => (false, 0xBF),
        '.' => (false, 0xBE),
        '(' => (true, 0x39),
        ')' => (true, 0x30),
        '^' => (true, 0x36),
        '%' => (true, 0x35),
        ' ' => (false, 0x20),
        _ => panic!("unsupported char {c}"),
    };
    if shift {
        send_modified(VK_SHIFT.0, vk);
    } else {
        send_vk(vk);
    }
    ms(22);
}

fn type_text(s: &str) {
    for c in s.chars() {
        send_ascii_key(c);
    }
    ms(120);
}

fn click_at(x: i32, y: i32) {
    unsafe {
        let _ = SetCursorPos(x, y);
    }
    ms(80);
    let down = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_LEFTDOWN,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let up = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_LEFTUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_keys(&[down]);
    ms(40);
    send_keys(&[up]);
    ms(180);
}

fn edit_text(edit: HWND) -> String {
    unsafe {
        let len = SendMessageW(edit, WM_GETTEXTLENGTH, None, None).0 as usize;
        let mut buf = vec![0u16; len + 2];
        SendMessageW(
            edit,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        );
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }
}

fn set_edit_text(edit: HWND, s: &str) {
    let w = wide(s);
    unsafe {
        SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(w.as_ptr() as isize)));
    }
    ms(30);
}

/// Start a case with a clean tracker buffer. Since v0.3.1 a successful insert
/// seeds the buffer with the inserted result (continuation), so cases must not
/// rely on the old "insert clears the buffer" side effect; Esc clears the
/// session buffer and is harmless to the EDIT control.
fn begin_case(edit: HWND) {
    set_edit_text(edit, "");
    send_vk(VK_ESCAPE.0);
    ms(60);
}

fn find_bubble() -> HWND {
    unsafe { FindWindowW(w!("EqualCalcBubble"), PCWSTR::null()).unwrap_or(HWND(core::ptr::null_mut())) }
}

fn bubble_visible() -> bool {
    let h = find_bubble();
    !h.0.is_null() && unsafe { IsWindowVisible(h).as_bool() }
}

fn bubble_rect() -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let h = find_bubble();
    if !h.0.is_null() {
        unsafe {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}

fn fg() -> HWND {
    unsafe { GetForegroundWindow() }
}

fn wait_until<F: FnMut() -> bool>(mut f: F, timeout_ms: u64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(timeout_ms) {
        if f() {
            return true;
        }
        ms(30);
    }
    false
}

const CLIP_SENTINEL: &str = "原始剪贴板-sentinel-123";

fn clipboard_set_text(s: &str) -> bool {
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let mut ok = false;
        if EmptyClipboard().is_ok() {
            let mut units: Vec<u16> = s.encode_utf16().collect();
            units.push(0);
            let bytes = units.len() * 2;
            let flags = GLOBAL_ALLOC_FLAGS(GMEM_MOVEABLE.0 | GMEM_ZEROINIT.0);
            if let Ok(hg) = GlobalAlloc(flags, bytes) {
                let p = GlobalLock(hg) as *mut u8;
                if !p.is_null() {
                    core::ptr::copy_nonoverlapping(units.as_ptr() as *const u8, p, bytes);
                    let _ = GlobalUnlock(hg);
                    if SetClipboardData(
                        CF_UNICODETEXT_U,
                        Some(HANDLE(hg.0)),
                    )
                    .is_ok()
                    {
                        ok = true;
                    } else {
                        let _ = GlobalFree(Some(hg));
                    }
                } else {
                    let _ = GlobalFree(Some(hg));
                }
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

fn clipboard_get_text() -> String {
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_U) {
            let hg = HGLOBAL(handle.0);
            let p = GlobalLock(hg) as *const u16;
            if !p.is_null() {
                let units = GlobalSize(hg) / 2;
                let mut v = Vec::new();
                for i in 0..units {
                    let c = *p.add(i);
                    if c == 0 {
                        break;
                    }
                    v.push(c);
                }
                let _ = GlobalUnlock(hg);
                out = String::from_utf16_lossy(&v);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

fn clipboard_set_files(files: &[&str]) -> bool {
    use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES};
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let mut ok = false;
        if EmptyClipboard().is_ok() {
            let mut list: Vec<u16> = Vec::new();
            for f in files {
                list.extend(f.encode_utf16());
                list.push(0);
            }
            list.push(0);
            let header = core::mem::size_of::<DROPFILES>();
            let total = header + list.len() * 2;
            let flags = GLOBAL_ALLOC_FLAGS(GMEM_MOVEABLE.0 | GMEM_ZEROINIT.0);
            if let Ok(hg) = GlobalAlloc(flags, total) {
                let p = GlobalLock(hg) as *mut u8;
                if !p.is_null() {
                    let df = p as *mut DROPFILES;
                    (*df).pFiles = header as u32;
                    (*df).pt = windows::Win32::Foundation::POINT { x: 0, y: 0 };
                    (*df).fNC = windows::core::BOOL(0);
                    (*df).fWide = windows::core::BOOL(1);
                    core::ptr::copy_nonoverlapping(
                        list.as_ptr() as *const u8,
                        p.add(header),
                        list.len() * 2,
                    );
                    let _ = GlobalUnlock(hg);
                    // 同时写入哨兵文本，验证文本+文件列表一起保存/恢复
                    let mut units: Vec<u16> = CLIP_SENTINEL.encode_utf16().collect();
                    units.push(0);
                    let tbytes = units.len() * 2;
                    let mut text_ok = false;
                    if let Ok(th) = GlobalAlloc(flags, tbytes) {
                        let tp = GlobalLock(th) as *mut u8;
                        if !tp.is_null() {
                            core::ptr::copy_nonoverlapping(units.as_ptr() as *const u8, tp, tbytes);
                            let _ = GlobalUnlock(th);
                            if SetClipboardData(CF_UNICODETEXT_U, Some(HANDLE(th.0))).is_ok() {
                                text_ok = true;
                            } else {
                                let _ = GlobalFree(Some(th));
                            }
                        }
                    }
                    if SetClipboardData(CF_HDROP_U, Some(HANDLE(hg.0))).is_ok() && text_ok {
                        ok = true;
                    } else {
                        let _ = GlobalFree(Some(hg));
                    }
                } else {
                    let _ = GlobalFree(Some(hg));
                }
            }
            let _ = DragQueryFileW;
        }
        let _ = CloseClipboard();
        ok
    }
}

fn clipboard_get_first_file() -> String {
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(handle) = GetClipboardData(CF_HDROP_U) {
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            if count > 0 {
                let len = DragQueryFileW(hdrop, 0, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                out = String::from_utf16_lossy(&buf[..got.min(len)]);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

struct Stats {
    gdi: u32,
    user: u32,
    handles: u32,
    private: usize,
    ws: usize,
}

fn proc_stats(pid: u32) -> Option<Stats> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let gdi = GetGuiResources(h, GR_GDIOBJECTS);
        let user = GetGuiResources(h, GR_USEROBJECTS);
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(h, &mut handles);
        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let _ = GetProcessMemoryInfo(h, &mut pmc, pmc.cb);
        let _ = CloseHandle(h);
        Some(Stats {
            gdi,
            user,
            handles,
            private: pmc.PagefileUsage,
            ws: pmc.WorkingSetSize,
        })
    }
}

fn fmt_stats(s: &Stats) -> String {
    format!(
        "gdi={} user={} handles={} private={:.2}MB ws={:.2}MB",
        s.gdi,
        s.user,
        s.handles,
        s.private as f64 / 1048576.0,
        s.ws as f64 / 1048576.0
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("用法: smoke_driver <smoke_target.exe> <equalcalc.exe> [--stress]");
        std::process::exit(2);
    }
    let stress_mode = args.iter().any(|a| a == "--stress");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut failures: Vec<String> = Vec::new();
    macro_rules! pass {
        ($cond:expr, $name:expr, $detail:expr $(,)?) => {{
            let cond: bool = $cond;
            let name: &str = $name;
            let detail: String = $detail;
            if cond {
                println!("PASS  {name}  {detail}");
            } else {
                println!("FAIL  {name}  {detail}");
                failures.push(name.to_string());
            }
        }};
    }

    // 启动目标窗口
    let mut target: Child = Command::new(&args[1]).spawn().expect("spawn target");
    let target_hwnd = match wait_until(
        || unsafe { FindWindowW(w!("EqualCalcSmokeTarget"), PCWSTR::null()).is_ok() },
        6000,
    ) {
        true => unsafe { FindWindowW(w!("EqualCalcSmokeTarget"), PCWSTR::null()).unwrap() },
        false => {
            eprintln!("目标窗口未出现");
            let _ = target.kill();
            std::process::exit(1);
        }
    };
    ms(300);

    // 强制目标窗口使用美式英文布局（SMOKE_ZH_EN=1 时保留目标自己设置的中文布局英文模式）
    let zh_en = std::env::var_os("SMOKE_ZH_EN").is_some();
    if !zh_en {
        unsafe {
            let _ = PostMessageW(
                Some(target_hwnd),
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(0),
                LPARAM(0x04090409usize as isize),
            );
        }
    }
    ms(300);

    // 点击标题栏让目标窗口成为前台（避免被 Windows 前台锁拦截）
    let mut tr = RECT::default();
    unsafe {
        let _ = GetWindowRect(target_hwnd, &mut tr);
    }
    let title_x = (tr.left + tr.right) / 2;
    let title_y = tr.top + 18;
    click_at(title_x, title_y);
    if fg() != target_hwnd {
        // 再点客户区空白
        click_at(tr.left + 80, tr.bottom - 40);
    }
    ms(250);
    let zh_cn = std::env::var_os("SMOKE_ZH_CN").is_some();
    if zh_en && !zh_cn && fg() == target_hwnd {
        // 模拟真实用户按 Shift 把微软拼音切到英文模式（清除 IME_CMODE_NATIVE），
        // 验证中文输入法布局下的英文输入能正常触发。SMOKE_ZH_CN=1 则保留中文模式。
        send_keys(&[key_event(VK_SHIFT.0, false)]);
        ms(80);
        send_keys(&[key_event(VK_SHIFT.0, true)]);
        ms(450);
        unsafe {
            let iw = ImmGetDefaultIMEWnd(target_hwnd);
            if !iw.0.is_null() {
                let mut conv: usize = 0;
                let _ = SendMessageTimeoutW(
                    iw,
                    WM_IME_CONTROL,
                    WPARAM(0x0001),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    200,
                    Some(&mut conv),
                );
                println!("zh_en ime conv=0x{:X} (native_cleared={})", conv, conv & 1 == 0);
            }
        }
    }
    let foreground_ok = fg() == target_hwnd;
    let tid = unsafe { GetWindowThreadProcessId(target_hwnd, None) };
    let layout = unsafe { GetKeyboardLayout(tid) };
    println!(
        "target hwnd={:?} fg={:?} foreground_ok={} layout=0x{:08X}",
        target_hwnd.0,
        fg().0,
        foreground_ok,
        layout.0 as usize
    );
    if !foreground_ok {
        eprintln!("无法将测试目标窗口切到前台，终止（避免误向其他窗口发送按键）");
        let _ = target.kill();
        std::process::exit(1);
    }

    let edit = unsafe {
        FindWindowExW(
            Some(target_hwnd),
            None,
            w!("EDIT"),
            PCWSTR::null(),
        )
        .expect("find edit")
    };

    // 可选的剪贴板回退验证：先写入哨兵文本，结束后应被恢复
    let clipboard_test = std::env::var_os("EQUALCALC_TEST_CLIPBOARD").is_some();
    let clipboard_files_test = std::env::var_os("EQUALCALC_TEST_CLIPBOARD_FILES").is_some();
    if clipboard_files_test {
        let ok = clipboard_set_files(&[CLIP_TEST_FILE]);
        pass!(ok, "clipboard_sentinel_set_files", String::new());
    } else if clipboard_test {
        let ok = clipboard_set_text(CLIP_SENTINEL);
        pass!(ok, "clipboard_sentinel_set", String::new());
    }

    // 启动 equalcalc（允许注入事件用于自动化）
    let mut app: Child = Command::new(&args[2])
        .arg("--allow-injected")
        .spawn()
        .expect("spawn equalcalc");
    ms(900);
    pass!(matches!(app.try_wait(), Ok(None)), "app_alive", format!("pid={}", app.id()));
    pass!(fg() == target_hwnd, "startup_no_focus_steal", format!("fg={:?}", fg().0));
    pass!(!bubble_visible(), "startup_bubble_hidden", String::new());

    // 单实例：第二个进程应直接退出，不影响已运行实例
    {
        let mut second = Command::new(&args[2]).arg("--demo").spawn().expect("spawn second");
        let exited = wait_until(
            || matches!(second.try_wait(), Ok(Some(_))),
            1800,
        );
        if !exited {
            let _ = second.kill();
        }
        pass!(exited, "single_instance_second_exits", String::new());
        pass!(fg() == target_hwnd && !bubble_visible(), "single_instance_first_alive", String::new());
    }

    // 1) 3*4= → 气泡显示，空格吞掉并插入 12
    begin_case(edit);
    type_text("3*4=");
    ms(250);
    let br = bubble_rect();
    pass!(bubble_visible(), "equals_shows_bubble", format!("rect={},{},{},{}", br.left, br.top, br.right, br.bottom));
    pass!(edit_text(edit) == "3*4=", "equals_passthrough", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(!bubble_visible(), "space_closes_bubble", String::new());
    pass!(edit_text(edit) == "3*4=12", "space_inserts_result", format!("text={:?}", edit_text(edit)));
    pass!(fg() == target_hwnd, "space_keeps_focus", String::new());

    // 2) 1/0= 错误气泡；空格只关闭不插入
    begin_case(edit);
    type_text("1/0=");
    ms(250);
    pass!(bubble_visible(), "error_shows_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(350);
    pass!(!bubble_visible(), "error_space_closes", String::new());
    pass!(edit_text(edit) == "1/0=", "error_no_insert", format!("text={:?}", edit_text(edit)));

    // 3) Esc 关闭；清空缓冲后单个 = 不再弹
    begin_case(edit);
    type_text("3*4=");
    ms(200);
    let vis_before_esc = bubble_visible();
    send_vk(VK_ESCAPE.0);
    ms(250);
    pass!(vis_before_esc && !bubble_visible(), "esc_closes_bubble", String::new());
    type_text("=");
    ms(250);
    pass!(!bubble_visible(), "esc_clears_buffer", format!("text={:?}", edit_text(edit)));

    // 4) 点击成功气泡：插入且不抢焦点
    begin_case(edit);
    type_text("3*4=");
    ms(250);
    let br = bubble_rect();
    click_at((br.left + br.right) / 2, (br.top + br.bottom) / 2);
    ms(450);
    pass!(!bubble_visible(), "click_closes_bubble", String::new());
    pass!(edit_text(edit) == "3*4=12", "click_inserts_result", format!("text={:?}", edit_text(edit)));
    pass!(fg() == target_hwnd, "click_keeps_focus", format!("fg={:?}", fg().0));

    // 5) 点击错误气泡：只关闭不插入
    begin_case(edit);
    type_text("3+=");
    ms(250);
    let br = bubble_rect();
    click_at((br.left + br.right) / 2, (br.top + br.bottom) / 2);
    ms(350);
    pass!(!bubble_visible(), "error_click_closes", String::new());
    pass!(edit_text(edit) == "3+=", "error_click_no_insert", format!("text={:?}", edit_text(edit)));
    pass!(fg() == target_hwnd, "error_click_keeps_focus", String::new());

    // 6) 退格：3*45 ← Backspace → 3*4=12
    begin_case(edit);
    type_text("3*45");
    send_vk(VK_BACK.0);
    ms(100);
    type_text("=");
    ms(250);
    pass!(bubble_visible(), "backspace_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(400);
    pass!(edit_text(edit) == "3*4=12", "backspace_inserts", format!("text={:?}", edit_text(edit)));

    // 7) x 边界：box3*4= → 12
    begin_case(edit);
    type_text("box3*4=");
    ms(250);
    pass!(bubble_visible(), "x_boundary_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(400);
    pass!(edit_text(edit) == "box3*4=12", "x_boundary_inserts", format!("text={:?}", edit_text(edit)));

    // 8) 连续两个 =：第二个关闭气泡且不再弹；随后空格正常输入
    begin_case(edit);
    type_text("3*4==");
    ms(250);
    pass!(!bubble_visible(), "double_equals_closes", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(250);
    pass!(edit_text(edit) == "3*4== ", "double_equals_space_passthrough", format!("text={:?}", edit_text(edit)));

    // 9) 鼠标点击气泡外清空缓冲
    begin_case(edit);
    type_text("3*4");
    click_at(tr.left + 90, tr.bottom - 45);
    ms(150);
    type_text("=");
    ms(250);
    pass!(!bubble_visible(), "outside_click_clears", format!("text={:?}", edit_text(edit)));

    // 10) 错误气泡仅显示原算式与 null 结果胶囊（成功/错误同版式同配色），视觉由 --demo=error 截图验证；这里再验证带空格表达式
    begin_case(edit);
    type_text("3 * 4 =");
    ms(250);
    pass!(bubble_visible(), "spaces_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(400);
    pass!(edit_text(edit) == "3 * 4 =12", "spaces_inserts", format!("text={:?}", edit_text(edit)));

    // 11) 键盘粘贴链路：剪贴板放 111，Ctrl+V 粘贴，手敲 *6= → 气泡 666，空格插入
    begin_case(edit);
    clipboard_set_text("111");
    send_modified(VK_CONTROL.0, VK_V.0);
    ms(300);
    pass!(edit_text(edit) == "111", "paste_ctrl_v_lands", format!("text={:?}", edit_text(edit)));
    type_text("*6=");
    ms(250);
    pass!(bubble_visible(), "paste_ctrl_v_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "111*6=666", "paste_ctrl_v_inserts", format!("text={:?}", edit_text(edit)));

    // 12) 粘贴保留粘贴前输入：手敲 12+ 再粘贴 111 再敲 *6= → 678
    begin_case(edit);
    type_text("12+");
    clipboard_set_text("111");
    send_modified(VK_CONTROL.0, VK_V.0);
    ms(300);
    type_text("*6=");
    ms(250);
    pass!(bubble_visible(), "paste_prefix_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "12+111*6=678", "paste_prefix_inserts", format!("text={:?}", edit_text(edit)));

    // 13) Shift+Insert 粘贴链路：剪贴板放 7，Shift+Insert，手敲 *3= → 21
    begin_case(edit);
    clipboard_set_text("7");
    send_modified(VK_SHIFT.0, VK_INSERT.0);
    ms(300);
    pass!(edit_text(edit) == "7", "paste_shift_insert_lands", format!("text={:?}", edit_text(edit)));
    type_text("*3=");
    ms(250);
    pass!(bubble_visible(), "paste_shift_insert_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "7*3=21", "paste_shift_insert_inserts", format!("text={:?}", edit_text(edit)));

    // 14) 插入接续：7/7= → 空格插入 1 → 续敲 -1= → 气泡 0 → 空格插入（7/7=1-1=0）
    begin_case(edit);
    type_text("7/7=");
    ms(250);
    pass!(bubble_visible(), "continuation_first_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "7/7=1", "continuation_first_inserts", format!("text={:?}", edit_text(edit)));
    type_text("-1=");
    ms(250);
    pass!(bubble_visible(), "continuation_follow_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "7/7=1-1=0", "continuation_follow_inserts", format!("text={:?}", edit_text(edit)));

    // 15) 插入后退格再续算（v0.3.2 用户复现链路）：3*3= → 空格插入 9（屏幕 3*3=9）→
    //     4 次退格删掉 *3=9（屏幕 3）→ 再敲 *3= → 气泡 9 → 空格插入（3*3=9）
    begin_case(edit);
    type_text("3*3=");
    ms(250);
    pass!(bubble_visible(), "repro_first_bubble", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "3*3=9", "repro_first_inserts", format!("text={:?}", edit_text(edit)));
    for _ in 0..4 {
        send_vk(VK_BACK.0);
        ms(60);
    }
    pass!(edit_text(edit) == "3", "repro_backspace_leaves_3", format!("text={:?}", edit_text(edit)));
    type_text("*3=");
    ms(250);
    pass!(bubble_visible(), "repro_backspace_then_equals_bubbles", format!("text={:?}", edit_text(edit)));
    send_vk(VK_SPACE.0);
    ms(450);
    pass!(edit_text(edit) == "3*3=9", "repro_backspace_then_equals_inserts", format!("text={:?}", edit_text(edit)));

    // 粘贴用例覆盖了剪贴板：按需恢复哨兵，供结尾的剪贴板恢复断言使用
    if clipboard_files_test {
        clipboard_set_files(&[CLIP_TEST_FILE]);
    } else if clipboard_test {
        clipboard_set_text(CLIP_SENTINEL);
    }

    // 资源压力测试（--stress）：反复触发/关闭气泡 100 次，检查 GDI/句柄/内存不增长
    if stress_mode {
        let pid = app.id();
        println!("--- stress: 100 cycles (show -> Esc) ---");
        let mut baseline: Option<Stats> = None;
        let mut last: Option<Stats> = None;
        let mut cycles_failed = 0;
        for i in 0..=100u32 {
            if i == 20 {
                baseline = proc_stats(pid);
                if let Some(b) = &baseline {
                    println!("  baseline@20  {}", fmt_stats(b));
                }
            }
            if i == 0 || i == 20 || i == 40 || i == 60 || i == 80 || i == 100 {
                if let Some(s) = proc_stats(pid) {
                    println!("  cycle {i:>3}  {}", fmt_stats(&s));
                    if i == 100 {
                        last = Some(s);
                    }
                }
            }
            if i == 100 {
                break;
            }
            begin_case(edit);
            type_text("3*4=");
            let shown = wait_until(bubble_visible, 600);
            send_vk(VK_ESCAPE.0);
            let hidden = wait_until(|| !bubble_visible(), 600);
            if !shown || !hidden {
                cycles_failed += 1;
            }
        }
        pass!(cycles_failed == 0, "stress_cycles", format!("failed_cycles={cycles_failed}"));
        if let (Some(b), Some(l)) = (&baseline, &last) {
            let gdi_delta = l.gdi as i64 - b.gdi as i64;
            let handles_delta = l.handles as i64 - b.handles as i64;
            let priv_delta = l.private as i64 - b.private as i64;
            pass!(
                gdi_delta <= 2 && handles_delta <= 8 && priv_delta <= 1024 * 1024,
                "stress_no_resource_growth",
                format!(
                    "gdi_delta={gdi_delta} handles_delta={handles_delta} private_delta={}KB",
                    priv_delta / 1024
                ),
            );
        }
    }

    if clipboard_test || clipboard_files_test {
        ms(700);
        let got = clipboard_get_text();
        pass!(
            got == CLIP_SENTINEL,
            "clipboard_restored",
            format!("text={got:?}")
        );
        if clipboard_files_test {
            let f = clipboard_get_first_file();
            pass!(
                f == CLIP_TEST_FILE,
                "clipboard_files_restored",
                format!("file={f:?}")
            );
        }
    }

    println!();
    if failures.is_empty() {
        println!("ALL PASS");
    } else {
        println!("FAILURES: {}", failures.join(", "));
    }

    // 优雅退出：向隐藏宿主窗口发 WM_CLOSE，应卸载钩子、删托盘、释放资源并在 2s 内退出
    unsafe {
        let host = FindWindowW(w!("EqualCalcHost"), PCWSTR::null()).unwrap_or(HWND(core::ptr::null_mut()));
        if !host.0.is_null() {
            let _ = PostMessageW(Some(host), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let graceful = wait_until(|| matches!(app.try_wait(), Ok(Some(_))), 2500);
    pass!(graceful, "graceful_exit", format!("alive_after_close={}", !graceful));
    if !graceful {
        let _ = app.kill();
    }
    unsafe {
        let _ = PostMessageW(Some(target_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let _ = wait_until(|| matches!(target.try_wait(), Ok(Some(_))), 1000);
    let _ = target.kill();
    let _ = HANDLE::default();
    if failures.is_empty() {
        std::process::exit(0);
    } else {
        std::process::exit(1);
    }
}
