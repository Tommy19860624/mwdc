//! 应用图标：任务栏、窗口左上角、Alt+Tab、托盘统一用 assets/app.ico。
//!
//! 为什么不用 WindowOptions：gpui 0.3 的 `WindowOptions` 没有 icon 字段（只有标题栏配置），
//! 所以窗口的 HICON 只能在窗口建好之后用 Win32 自己塞：
//! 1) 把编译期打进 exe 的 ico 字节按目录拆出来；
//! 2) `CreateIconFromResourceEx` 还原成 HICON（DIB 格式，Vista 之后都认）；
//! 3) `WM_SETICON` 设 ICON_BIG / ICON_SMALL，再用 `SetClassLongPtrW` 补齐类图标，
//!    任务栏和 Alt+Tab 才会跟着变——只设 WM_SETICON 时任务栏有时仍显示默认图标。

use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, ICON_BIG,
    ICON_SMALL, IMAGE_FLAGS, WM_SETICON,
};

/// 编译期嵌入的 ico（多尺寸：16/24/32/48/64/128/256）
pub const APP_ICO: &[u8] = include_bytes!("../../assets/app.ico");

struct RawIcon {
    size: u32,
    offset: usize,
    len: usize,
}

/// 解析 ico 目录表：返回每个尺寸对应的数据块位置
fn entries() -> &'static [RawIcon] {
    static CACHE: OnceLock<Vec<RawIcon>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut out = Vec::new();
        let data = APP_ICO;
        if data.len() < 6 {
            return out;
        }
        let count = u16::from_le_bytes([data[4], data[5]]) as usize;
        for i in 0..count {
            let base = 6 + i * 16;
            if base + 16 > data.len() {
                break;
            }
            // 目录里的宽高是 0 表示 256
            let w = if data[base] == 0 { 256 } else { data[base] as u32 };
            let len = u32::from_le_bytes([
                data[base + 8],
                data[base + 9],
                data[base + 10],
                data[base + 11],
            ]) as usize;
            let offset = u32::from_le_bytes([
                data[base + 12],
                data[base + 13],
                data[base + 14],
                data[base + 15],
            ]) as usize;
            if offset + len <= data.len() {
                out.push(RawIcon {
                    size: w,
                    offset,
                    len,
                });
            }
        }
        out.sort_by_key(|e| e.size);
        out
    })
}

/// 取最接近 target 的一档，做窗口大/小图标
fn make_hicon(target: u32) -> Option<isize> {
    let list = entries();
    if list.is_empty() {
        return None;
    }
    let best = list
        .iter()
        .min_by_key(|e| (e.size as i64 - target as i64).abs())
        .unwrap();
    let bytes = &APP_ICO[best.offset..best.offset + best.len];
    unsafe {
        // windows 0.62：(&[u8], fIcon: bool, dwVer: u32, cx, cy, IMAGE_FLAGS) -> Result<HICON, Error>
        let hicon = CreateIconFromResourceEx(bytes, true, 0x0003_0000, 0, 0, IMAGE_FLAGS(0));
        match hicon {
            Ok(h) if !h.is_invalid() => Some(h.0 as isize),
            _ => None,
        }
    }
}

/// 给窗口装上应用图标。失败只打日志，不影响主流程。
pub fn apply_to_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let big = make_hicon(32);
    let small = make_hicon(16);
    unsafe {
        if let Some(h) = big {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(h)),
            );
            SetClassLongPtrW(hwnd, GCLP_HICON, h);
        }
        if let Some(h) = small {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(h)),
            );
            SetClassLongPtrW(hwnd, GCLP_HICONSM, h);
        }
    }
    eprintln!(
        "[mwdc] 窗口图标已设置 hwnd={hwnd_raw} big={} small={}",
        big.is_some(),
        small.is_some()
    );
}

/// 托盘用的 RGBA 位图：把 logo.png 解成 32×32，交给 tray-icon。
/// 走 image crate 解码（png feature 已在依赖里，缩略图也用它）。
pub fn tray_rgba(size: u32) -> Option<Vec<u8>> {
    const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo.png");
    let img = image::load_from_memory(LOGO_PNG).ok()?.to_rgba8();
    let resized = image::imageops::resize(
        &img,
        size,
        size,
        image::imageops::FilterType::Lanczos3,
    );
    Some(resized.into_raw())
}
