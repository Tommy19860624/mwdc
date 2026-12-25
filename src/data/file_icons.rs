//! 系统文件类型图标：向 Windows Shell 直接要图标（Word / Excel / PPT / PDF / 压缩包 / 文件夹
//! 都是系统里那一套），转成 PNG 字节交给 gpui 画。
//!
//! 为什么不用图标字体硬画：doc/xls/ppt/pdf 这几个靠形状根本分不出来，用户一眼看不明白；
//! 系统图标本身就是用户在日常资源管理器里认的那套，换上就不用解释。
//!
//! 取图标的办法：在缓存目录里放几个空的探针文件（probe.docx / probe.xlsx …），
//! 再对探针对调用 IShellItemImageFactory（`SIIGBF_ICONONLY`），拿到带 Alpha 的位图。
//! 探针必须真实存在，否则 Shell 会拒绝对不存在的路径做绑定。
//! 任何一步失败都返回 None，界面回落到原来的 Fluent 字形，不会白屏。

use std::path::{Path, PathBuf};

/// 取某个扩展名对应的系统图标（PNG 字节）。`ext` 不带点，大小写不敏感。
#[cfg(windows)]
pub fn ext_icon_png(ext: &str, cache_dir: &Path) -> Option<Vec<u8>> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() || ext.len() > 16 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let probe = ensure_probe(cache_dir, &ext)?;
    shell_icon_png(probe.to_string_lossy().as_ref(), 96)
}

/// 文件夹图标：直接对一个真实存在的目录取图标（探针目录就是缓存目录自己）。
#[cfg(windows)]
pub fn folder_icon_png(cache_dir: &Path) -> Option<Vec<u8>> {
    let dir = cache_dir.join("shellicons");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    shell_icon_png(dir.to_string_lossy().as_ref(), 96)
}

#[cfg(not(windows))]
pub fn ext_icon_png(_ext: &str, _cache_dir: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
pub fn folder_icon_png(_cache_dir: &Path) -> Option<Vec<u8>> {
    None
}

/// 探针文件：`<cache>/shellicons/probe.<ext>`，不存在就建一个空文件。
#[cfg(windows)]
fn ensure_probe(cache_dir: &Path, ext: &str) -> Option<PathBuf> {
    let dir = cache_dir.join("shellicons");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("probe.{ext}"));
    if !path.exists() {
        std::fs::write(&path, b"").ok()?;
    }
    Some(path)
}

/// Shell 图标 → RGBA 像素 → PNG。
#[cfg(windows)]
fn shell_icon_png(path: &str, px: i32) -> Option<Vec<u8>> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    };

    unsafe {
        // 界面线程用 STA；如果线程上已经有别的单元模式，就沿用现有的，不强行改
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let own_com = hr.is_ok();

        let result = (|| -> Option<(Vec<u8>, i32, i32)> {
            let name = HSTRING::from(path);
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&name, None).ok()?;
            let hbmp: HBITMAP = factory
                .GetImage(
                    SIZE { cx: px, cy: px },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                )
                .ok()?;

            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut _),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            }
            let (w, h) = (bmp.bmWidth, bmp.bmHeight);

            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            // 负高度 = 自上而下的行序，省掉自己翻转
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB.0;

            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            let hdc = GetDC(None);
            let lines = GetDIBits(
                hdc,
                hbmp,
                0,
                h as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, hdc);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            if lines == 0 {
                return None;
            }

            // BGRA -> RGBA。Shell 给的是预乘 Alpha：除非发现某通道数值大于 Alpha
            // （预乘不可能出现），否则按预乘还原，避免图标边缘发黑发灰。
            let premultiplied = pixels
                .chunks_exact(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
            let mut rgba = Vec::with_capacity(pixels.len());
            for p in pixels.chunks_exact(4) {
                let a = p[3] as u32;
                let un = |c: u8| -> u8 {
                    if premultiplied && a > 0 && a < 255 {
                        (((c as u32) * 255) / a).min(255) as u8
                    } else {
                        c
                    }
                };
                rgba.push(un(p[2]));
                rgba.push(un(p[1]));
                rgba.push(un(p[0]));
                rgba.push(p[3]);
            }

            // “空白纸”判定：没装对应软件 / 扩展名没有关联时，Shell 会返回一张
            // 几乎纯白或纯灰的通用纸图标，画出来就是一个空白方块。
            // 这种不如下沉到内置的品牌色图标，所以这里直接判为不可用。
            // 判据：可见像素里“有明显色相”的占比极低（纸图标只有灰阶 + 极浅阴影）。
            let mut visible = 0usize;
            let mut colorful = 0usize;
            for px4 in rgba.chunks_exact(4) {
                if px4[3] < 48 {
                    continue;
                }
                visible += 1;
                let (r, g, b) = (px4[0] as i32, px4[1] as i32, px4[2] as i32);
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                if max - min >= 34 {
                    colorful += 1;
                }
            }
            if visible == 0 || (colorful * 100) / visible.max(1) < 3 {
                return None;
            }
            Some((rgba, w, h))
        })();

        if own_com {
            CoUninitialize();
        }

        let (rgba, w, h) = result?;
        let mut out: Vec<u8> = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        image::ImageEncoder::write_image(
            encoder,
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
        Some(out)
    }
}
