//! 内置文件类型图标（PNG 资源，`assets/types/*.png`）。
//!
//! 为什么还要一套自绘图标：系统里只装 Word / Excel 时，`.pptx` 这类扩展名在 Shell 里
//! 根本没有关联图标，`IShellItemImageFactory` 会返回一张空白纸；`.md`、`.psd`
//! 之类的也可能什么都没有。这里按“类型类别”给一套自带的品牌色方形图标兜底，
//! 保证任何一种类型在列表/卡片/搜索结果里都有可辨认的图标。
//!
//! 取用顺序（见 `widgets::type_icon`）：系统图标（真实、跟资源管理器一致）
//! → 这里的内置图标 → 最后才是 Fluent 字形。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::Image;

static CACHE: OnceLock<Mutex<HashMap<&'static str, Arc<Image>>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<&'static str, Arc<Image>>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bytes(kind: &str) -> Option<&'static [u8]> {
    Some(match kind {
        "doc" => include_bytes!("../../assets/types/doc.png").as_slice(),
        "xls" => include_bytes!("../../assets/types/xls.png").as_slice(),
        "ppt" => include_bytes!("../../assets/types/ppt.png").as_slice(),
        "pdf" => include_bytes!("../../assets/types/pdf.png").as_slice(),
        "txt" => include_bytes!("../../assets/types/txt.png").as_slice(),
        "dev" => include_bytes!("../../assets/types/dev.png").as_slice(),
        "zip" => include_bytes!("../../assets/types/zip.png").as_slice(),
        "img" => include_bytes!("../../assets/types/img.png").as_slice(),
        "vid" => include_bytes!("../../assets/types/vid.png").as_slice(),
        "aud" => include_bytes!("../../assets/types/aud.png").as_slice(),
        "generic" => include_bytes!("../../assets/types/generic.png").as_slice(),
        _ => return None,
    })
}

/// 扩展名 / 界面类型编码 → 内置图标的类别
pub fn kind_for_ext(ext: &str) -> &'static str {
    let e = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        // 界面侧的类别编码，侧栏「文件类型」直接用这些
        "doc" | "xls" | "ppt" | "pdf" | "img" | "vid" | "aud" | "zip" | "dev" | "txt" => {
            match e.as_str() {
                "doc" => "doc",
                "xls" => "xls",
                "ppt" => "ppt",
                "pdf" => "pdf",
                "img" => "img",
                "vid" => "vid",
                "aud" => "aud",
                "zip" => "zip",
                "dev" => "dev",
                _ => "txt",
            }
        }
        "docx" | "rtf" | "odt" | "wps" => "doc",
        "xlsx" | "xlsm" | "csv" | "ods" => "xls",
        "pptx" | "pps" | "ppsx" | "odp" => "ppt",
        "markdown" | "md" | "mdx" | "log" | "ini" | "cfg" | "conf" | "toml" => "txt",
        "xml" | "yaml" | "yml" | "json" | "rs" | "cs" | "js" | "ts" | "vue" | "py" | "java"
        | "go" | "c" | "cpp" | "h" | "html" | "css" | "sql" | "sh" => "dev",
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "svg" | "ico"
        | "heic" | "psd" | "ai" | "cdr" | "dwg" | "dxf" => "img",
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "rmvb" | "webm" | "m4v" => "vid",
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "wma" | "ogg" => "aud",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "archive" => "zip",
        "txt" | "text" | "rtf" => "txt",
        _ => "generic",
    }
}

/// 内置图标（同一类别只解码一次）
pub fn tile_for_ext(ext: &str) -> Option<Arc<Image>> {
    let kind = kind_for_ext(ext);
    if let Some(hit) = cache().lock().ok()?.get(kind) {
        return Some(hit.clone());
    }
    let raw = bytes(kind)?;
    let image = Arc::new(Image::from_bytes(gpui::ImageFormat::Png, raw.to_vec()));
    if let Ok(mut map) = cache().lock() {
        map.insert(kind, image.clone());
    }
    Some(image)
}
