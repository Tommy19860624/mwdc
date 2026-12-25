//! 图片缩略图生成与磁盘缓存。
//!
//! 设计依据：设计文档 12.4 与 6.5。要点：
//! - 缩略图单独缓存到 %LOCALAPPDATA%\MWDC\cache\thumbnails，不写入数据库；
//! - 缓存键由「完整路径 + 文件大小 + 最后修改时间」计算，缓存目录可整体删除后重建；
//! - 长边不超过 400 像素，输出 JPEG，质量 80；
//! - 超过 40MB、解码失败、非图片文件一律直接报错，由前端回退到类型图标；
//! - 视频不自己解帧，走 Windows Shell 的系统缩略图（与资源管理器里看到的封面一致），
//!   系统没生成就回退类型图标，不引入 ffmpeg 之类的外部依赖。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// 超过该大小的图片不生成缩略图，避免解码把内存顶爆
const MAX_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
/// 缩略图长边上限，卡片显示宽度约 200px，取 2 倍留出高分屏余量
const MAX_SIDE: u32 = 400;
/// JPEG 质量
const JPEG_QUALITY: u8 = 80;

fn cache_key(path: &str, size: u64, mtime: u64) -> String {
    let mut hasher = DefaultHasher::new();
    // 路径统一小写，避免同一次扫描里大小写写法不同导致缓存不命中
    path.to_lowercase().hash(&mut hasher);
    size.hash(&mut hasher);
    mtime.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", crate::services::base64_encode(jpeg))
}

/// 取缩略图：命中缓存直接返回，否则解码、缩放、编码并落盘。
pub fn thumbnail_data_url(cache_dir: &Path, path: &str) -> Result<String, String> {
    let file = Path::new(path);
    let meta = std::fs::metadata(file).map_err(|e| format!("读取文件信息失败：{}", e))?;
    if !meta.is_file() {
        return Err("不是文件".to_string());
    }
    if meta.len() > MAX_SOURCE_BYTES {
        return Err("图片超过 40MB，不生成缩略图".to_string());
    }

    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = cache_key(path, meta.len(), mtime);
    let cache_file: PathBuf = cache_dir.join(format!("{}.jpg", key));

    if let Ok(bytes) = std::fs::read(&cache_file) {
        if !bytes.is_empty() {
            return Ok(data_url(&bytes));
        }
    }

    let image = image::open(file).map_err(|e| format!("解码图片失败：{}", e))?;
    let thumb = image.thumbnail(MAX_SIDE, MAX_SIDE);
    let rgb = thumb.to_rgb8();
    let mut buffer: Vec<u8> = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, JPEG_QUALITY);
    encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("编码缩略图失败：{}", e))?;

    // 缓存写失败不影响本次显示，只是下次还要重新生成
    if std::fs::create_dir_all(cache_dir).is_ok() {
        let _ = std::fs::write(&cache_file, &buffer);
    }

    Ok(data_url(&buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn generates_then_hits_cache() {
        let dir = temp_dir("mwdc_thumb_test");
        let src = dir.join("src.png");
        let img = image::RgbImage::from_fn(800, 600, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 120])
        });
        img.save(&src).unwrap();

        let first = thumbnail_data_url(&dir, src.to_str().unwrap()).unwrap();
        assert!(first.starts_with("data:image/jpeg;base64,"));
        let cached = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().map(|x| x == "jpg").unwrap_or(false))
            .count();
        assert_eq!(cached, 1, "缩略图应落盘一份缓存");

        let second = thumbnail_data_url(&dir, src.to_str().unwrap()).unwrap();
        assert_eq!(first, second, "第二次应命中缓存、结果一致");
    }

    #[test]
    fn rejects_missing_file() {
        let dir = temp_dir("mwdc_thumb_missing");
        let result = thumbnail_data_url(&dir, "D:\\definitely-not-here\\none.png");
        assert!(result.is_err());
    }
}

/// 视频缩略图：取 Windows Shell 生成的首帧封面，缩放交给系统（长边 400）。
/// 系统没生成封面（编码不支持、损坏、网络盘不可读）时返回 Err，由前端回退类型图标。
#[cfg(windows)]
pub fn video_thumbnail_data_url(cache_dir: &Path, path: &str) -> Result<String, String> {
    let file = Path::new(path);
    let meta = std::fs::metadata(file).map_err(|e| format!("读取文件信息失败：{}", e))?;
    if !meta.is_file() {
        return Err("不是文件".to_string());
    }
    if meta.len() > MAX_SOURCE_BYTES {
        return Err("视频超过 40MB，不生成缩略图".to_string());
    }

    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 前缀区分图片缓存：同一路径的图片和视频共用目录，键不能撞
    let key = format!("v{}", cache_key(path, meta.len(), mtime));
    let cache_file: PathBuf = cache_dir.join(format!("{}.jpg", key));

    if let Ok(bytes) = std::fs::read(&cache_file) {
        if !bytes.is_empty() {
            return Ok(data_url(&bytes));
        }
    }

    let jpeg = shell_thumbnail_jpeg(path)?;
    if std::fs::create_dir_all(cache_dir).is_ok() {
        let _ = std::fs::write(&cache_file, &jpeg);
    }
    Ok(data_url(&jpeg))
}

#[cfg(not(windows))]
pub fn video_thumbnail_data_url(_cache_dir: &Path, _path: &str) -> Result<String, String> {
    Err("当前平台不支持视频缩略图".to_string())
}

/// 用 IShellItemImageFactory 拿系统缩略图，再转成 JPEG。
#[cfg(windows)]
fn shell_thumbnail_jpeg(path: &str) -> Result<Vec<u8>, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_THUMBNAILONLY,
    };

    unsafe {
        // 命令跑在线程池里，用 MTA；已经初始化成别的模式时继续用现有单元，不报错
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let own_com = hr.is_ok();

        let result = (|| -> Result<Vec<u8>, String> {
            let name = HSTRING::from(path);
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&name, None).map_err(|e| e.message())?;
            let hbmp: HBITMAP = factory
                .GetImage(
                    SIZE {
                        cx: MAX_SIDE as i32,
                        cy: MAX_SIDE as i32,
                    },
                    SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
                )
                .map_err(|e| e.message())?;

            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut _),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return Err("系统缩略图尺寸无效".to_string());
            }

            let (w, h) = (bmp.bmWidth, bmp.bmHeight);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            // 负高度取自上而下的行序，省得自己翻转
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
                return Err("读取缩略图像素失败".to_string());
            }

            // BGRA -> RGB，按 Alpha 合并到白底，避免透明边变黑
            let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
            for px in pixels.chunks_exact(4) {
                let a = px[3] as u32;
                let blend = |c: u8| -> u8 {
                    if a == 0 || a == 255 {
                        if a == 0 {
                            255
                        } else {
                            c
                        }
                    } else {
                        (((c as u32) * a + 255 * (255 - a)) / 255) as u8
                    }
                };
                rgb.push(blend(px[2]));
                rgb.push(blend(px[1]));
                rgb.push(blend(px[0]));
            }

            let mut out: Vec<u8> = Vec::new();
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            encoder
                .encode(
                    &rgb,
                    w as u32,
                    h as u32,
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| format!("编码缩略图失败：{}", e))?;
            Ok(out)
        })();

        if own_com {
            CoUninitialize();
        }
        result
    }
}

/// 视频缩略图探针：设置 MWDC_TEST_VIDEO 指向一个视频文件时才跑，
/// CI 与用户机器上默认跳过，不依赖任何固定路径。
#[cfg(test)]
mod video_probe {
    #[test]
    fn shell_thumbnail_returns_jpeg() {
        let Ok(path) = std::env::var("MWDC_TEST_VIDEO") else {
            return;
        };
        let dir = std::env::temp_dir().join("mwdc_video_thumb_test");
        let url = super::video_thumbnail_data_url(&dir, &path).expect("应能从系统取到视频封面");
        assert!(url.starts_with("data:image/jpeg;base64,"), "输出应为 JPEG data URL");
        assert!(url.len() > 5000, "缩略图太小，疑似空图");
        println!("视频缩略图长度 {} 字节（base64 后）", url.len());
    }
}

