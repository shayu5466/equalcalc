//! 系统主题与“减少动画”设置读取（只读注册表 / SystemParametersInfo，不写盘）。

use core::ffi::c_void;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

/// 跟随系统应用浅色/深色主题（HKCU\...\Personalize\AppsUseLightTheme）。
pub fn apps_use_light_theme() -> bool {
    // 开发/截图用：EQUALCALC_THEME=light|dark 可临时覆盖主题，仅影响气泡配色
    if let Ok(v) = std::env::var("EQUALCALC_THEME") {
        if v.eq_ignore_ascii_case("light") {
            return true;
        }
        if v.eq_ignore_ascii_case("dark") {
            return false;
        }
    }
    let mut value: u32 = 1;
    let mut size: u32 = core::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    if r == ERROR_SUCCESS {
        value != 0
    } else {
        true
    }
}

/// 系统是否允许动画（关闭“显示动画”/减少动画时为 false）。
pub fn animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    let r = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    r.is_ok() && enabled.as_bool()
}
