//! 系统文件类型图标的界面侧缓存：扩展名 → 已解码的 `gpui::Image`。
//!
//! 图标是从 Shell 拿的 PNG 字节（见 `data::file_icons`），这里负责：
//! 1. 只取一次（第一次用到时才向 Shell 要，之后全走内存）；
//! 2. 失败也缓存成 `None`，避免每帧都去问一遍 Shell。
//!
//! 缓存是全局的，所以 `widgets::type_icon` 这种不持有 RootView 的纯函数也能直接用。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::Image;

use crate::data::file_icons;

type Slot = Option<Arc<Image>>;

static CACHE: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, Slot>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 图标缓存目录（探针文件也放这里）：`%LOCALAPPDATA%\MWDC\shellicons`
fn icon_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("MWDC")
}

/// 界面里的"类型编码"→ 一个有代表性的真实扩展名。
/// 侧栏分类行给的是 doc/xls/ppt 这类编码，直接拿去问 Shell 会拿到老式图标（甚至没有），
/// 这里统一映射到现代扩展名，和资源管理器里看到的一致。
fn normalize(ext: &str) -> String {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "doc" => "docx",
        "xls" => "xlsx",
        "ppt" => "pptx",
        "img" | "image" => "jpg",
        "vid" | "video" => "mp4",
        "aud" | "audio" => "mp3",
        "zip" | "archive" => "zip",
        "dev" | "code" => "cs",
        other => other,
    }
    .to_string()
}

/// 扩展名 → 系统图标（不带点的扩展名，如 "docx"）
pub fn ext_icon(ext: &str) -> Slot {
    let ext = normalize(ext);
    if ext.is_empty() {
        return None;
    }
    if let Some(hit) = cache().lock().ok()?.get(&ext) {
        return hit.clone();
    }
    let image = file_icons::ext_icon_png(&ext, &icon_dir())
        .map(|bytes| Arc::new(Image::from_bytes(gpui::ImageFormat::Png, bytes)));
    if let Ok(mut map) = cache().lock() {
        map.insert(ext, image.clone());
    }
    image
}

/// 文件夹图标（Shell 的黄色文件夹），键名用 `::folder` 占位
pub fn folder_icon() -> Slot {
    const KEY: &str = "::folder";
    if let Some(hit) = cache().lock().ok()?.get(KEY) {
        return hit.clone();
    }
    let image = file_icons::folder_icon_png(&icon_dir())
        .map(|bytes| Arc::new(Image::from_bytes(gpui::ImageFormat::Png, bytes)));
    if let Ok(mut map) = cache().lock() {
        map.insert(KEY.to_string(), image.clone());
    }
    image
}
