//! Win32 小工具：宽字符串、矩形、点数换算。

use windows::Win32::Foundation::{POINT, RECT};

/// 转为以 NUL 结尾的 UTF-16，用于 Win32 W 系列 API。
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// 把字符串写入定长 UTF-16 缓冲（截断并补 NUL）。
pub fn copy_wide(dst: &mut [u16], s: &str) {
    if dst.is_empty() {
        return;
    }
    let mut n = 0usize;
    for u in s.encode_utf16() {
        if n + 1 >= dst.len() {
            break;
        }
        dst[n] = u;
        n += 1;
    }
    dst[n] = 0;
}

#[inline]
pub fn point_in_rect(pt: POINT, rc: RECT) -> bool {
    pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom
}

