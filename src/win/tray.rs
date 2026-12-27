//! 系统托盘图标、托盘菜单与开机自启（仅在用户点击菜单时写 HKCU Run 键）。

use core::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::core::BOOL;
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GdiFlush, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, PostMessageW,
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    ShowWindow, TrackPopupMenu, CreateIconIndirect, ICONINFO, SW_HIDE, SW_SHOWNOACTIVATE,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_NULL,
};

use crate::win::util::{copy_wide, wide};

pub const CMD_PAUSE: usize = 1;
pub const CMD_AUTOSTART: usize = 2;
pub const CMD_EXIT: usize = 3;

pub const TRAY_UID: u32 = 1;

fn tray_data(hwnd: HWND, hicon: Option<windows::Win32::UI::WindowsAndMessaging::HICON>, tip: &str) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { core::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_UID;
    if let Some(ic) = hicon {
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = crate::WM_TRAY;
        data.hIcon = ic;
    } else {
        data.uFlags = NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = crate::WM_TRAY;
    }
    copy_wide(&mut data.szTip, tip);
    data
}

pub fn add_tray(hwnd: HWND, hicon: windows::Win32::UI::WindowsAndMessaging::HICON, tip: &str) -> bool {
    let data = tray_data(hwnd, Some(hicon), tip);
    unsafe { Shell_NotifyIconW(NIM_ADD, &data).as_bool() }
}

pub fn update_tip(hwnd: HWND, tip: &str) -> bool {
    // NIM_MODIFY 只改提示文字，不传 hIcon（保留已有图标）
    let mut data = tray_data(hwnd, None, tip);
    data.uFlags = NIF_TIP;
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

pub fn remove_tray(hwnd: HWND) {
    let data = tray_data(hwnd, None, "");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

/// 弹出托盘菜单并返回选中的命令（CMD_*），取消返回 None。
pub fn show_menu(hwnd: HWND, enabled: bool, autostart: bool) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let pause_text = wide(if enabled { "暂停监听" } else { "恢复监听" });
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_PAUSE,
            PCWSTR(pause_text.as_ptr()),
        );
        let auto_text = wide(if autostart { "开机自启（已开启）" } else { "开机自启" });
        let auto_flags = MF_STRING | if autostart { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, auto_flags, CMD_AUTOSTART, PCWSTR(auto_text.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let exit_text = wide("退出");
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_text.as_ptr()));

        let mut pt = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut pt);
        // 托盘点击后本进程通常无前台权限：临时附加到当前前台线程再置前台，
        // 保证菜单能正常接收点击/ESC 并正确关闭。
        let fg = GetForegroundWindow();
        let fg_tid = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0
            && fg_tid != cur_tid
            && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        // 宿主窗口平时隐藏且位于屏幕外；弹出菜单期间短暂显示，菜单才能正常接收输入
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = DestroyMenu(menu);
        let id = cmd.0 as usize;
        if id == 0 {
            None
        } else {
            Some(id)
        }
    }
}

pub fn exe_path() -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    if n == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

pub fn autostart_is_enabled() -> bool {
    let mut buf = [0u16; 1024];
    let mut size: u32 = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("EqualCalc"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS
}

pub fn set_autostart(enable: bool) -> bool {
    unsafe {
        let mut key = HKEY::default();
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if r != ERROR_SUCCESS {
            return false;
        }
        let ok = if enable {
            let exe = exe_path();
            if exe.is_empty() {
                false
            } else {
                let value = wide(&format!("\"{exe}\""));
                let bytes = core::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
                RegSetValueExW(key, w!("EqualCalc"), None, REG_SZ, Some(bytes)) == ERROR_SUCCESS
            }
        } else {
            let r = RegDeleteValueW(key, w!("EqualCalc"));
            r == ERROR_SUCCESS || r == WIN32_ERROR(2) // ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(key);
        ok
    }
}

/// 运行时绘制 32x32 托盘图标：蓝色渐变圆角方块 + 白色等号。
pub fn create_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    const S: i32 = 32;
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: S,
        biHeight: -S,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: (S * S * 4) as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    unsafe {
        let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(color_bmp.into());
            return None;
        }
        let px = core::slice::from_raw_parts_mut(bits as *mut u8, (S * S * 4) as usize);

        // 判定点是否在圆角矩形内（像素坐标中心）
        let in_round = |x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32| -> bool {
            if x < l || x > r || y < t || y > b {
                return false;
            }
            let cx = if x < l + rad {
                l + rad
            } else if x > r - rad {
                r - rad
            } else {
                x
            };
            let cy = if y < t + rad {
                t + rad
            } else if y > b - rad {
                b - rad
            } else {
                y
            };
            let dx = x - cx;
            let dy = y - cy;
            dx * dx + dy * dy <= rad * rad
        };

        for y in 0..S {
            for x in 0..S {
                let mut badge_cov = 0u32;
                let mut bar_cov = 0u32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let fx = x as f32 + (sx as f32 + 0.5) * 0.25;
                        let fy = y as f32 + (sy as f32 + 0.5) * 0.25;
                        if in_round(fx, fy, 1.5, 1.5, 30.5, 30.5, 7.5) {
                            badge_cov += 1;
                        }
                        let bar1 = in_round(fx, fy, 8.0, 11.0, 24.0, 14.2, 1.6);
                        let bar2 = in_round(fx, fy, 8.0, 17.8, 24.0, 21.0, 1.6);
                        if bar1 || bar2 {
                            bar_cov += 1;
                        }
                    }
                }
                let idx = ((y * S + x) * 4) as usize;
                if badge_cov == 0 {
                    px[idx..idx + 4].copy_from_slice(&[0, 0, 0, 0]);
                    continue;
                }
                let t = y as f32 / (S - 1) as f32;
                let base_r = 59.0 + (29.0 - 59.0) * t;
                let base_g = 130.0 + (78.0 - 130.0) * t;
                let base_b = 246.0 + (216.0 - 246.0) * t;
                let bc = bar_cov as f32 / 16.0;
                let r = (base_r * (1.0 - bc) + 255.0 * bc).round() as u8;
                let g = (base_g * (1.0 - bc) + 255.0 * bc).round() as u8;
                let b = (base_b * (1.0 - bc) + 255.0 * bc).round() as u8;
                let a = ((badge_cov as f32 / 16.0) * 255.0).round() as u8;
                px[idx] = b;
                px[idx + 1] = g;
                px[idx + 2] = r;
                px[idx + 3] = a;
            }
        }
        let _ = GdiFlush();

        let mask = CreateBitmap(S, S, 1, 1, None);
        let ii = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(color_bmp.into());
        if !mask.is_invalid() {
            let _ = DeleteObject(mask.into());
        }
        icon
    }
}

/// 退出时释放图标。
pub fn destroy_icon(icon: windows::Win32::UI::WindowsAndMessaging::HICON) {
    unsafe {
        let _ = DestroyIcon(icon);
    }
}

