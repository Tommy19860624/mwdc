//! 图标：统一用 Windows 自带的 Fluent 图标字体（Segoe Fluent Icons）。
//!
//! 之前界面里用的是 ❏ ⌕ ⇄ ⧉ › 这类几何字符，粗细不一、基线不齐、在两个主题下还会
//! 出现"有的能看见有的发灰"。改成图标字体后：字形由字体提供，粗细一致，跟着字号缩放，
//! 换主题只换颜色。
//!
//! 注意（踩过的坑）：`font_family` 只认单个族名，写 "Segoe Fluent Icons, Segoe MDL2 Assets"
//! 这种逗号列表会导致整串回落到默认字体、全部渲染成方框。这里只写 Fluent，Win11 自带。
//!
//! 用到的码点集中在 `g` 模块里，改图标只改这里；`icon()` 负责字体与对齐，
//! 调用方只写 `icon(g::FOLDER, 16.0, theme.text_2)`。

use gpui::{div, prelude::*, px, IntoElement, Rgba};

/// Fluent 图标字体族名（单一族名，不能写逗号列表）
pub const ICON_FONT: &str = "Segoe Fluent Icons";

/// 图标码点（Segoe Fluent Icons，兼容 Segoe MDL2 Assets 的常用段）
pub mod g {
    // 导航 / 活动栏
    pub const HOME: &str = "\u{E80F}";
    pub const HISTORY: &str = "\u{E81C}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const FOLDER_OPEN: &str = "\u{E838}";
    pub const TAG: &str = "\u{E8EC}";
    pub const CHAT: &str = "\u{E8BD}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const GRID: &str = "\u{E80A}";
    pub const DUPLICATE: &str = "\u{E8C8}";
    pub const DATABASE: &str = "\u{E74C}";
    pub const BOOK: &str = "\u{E82D}";

    // 工具条动作
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const UP: &str = "\u{E74A}";
    pub const SEARCH: &str = "\u{E721}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const SYNC: &str = "\u{E895}";
    pub const ADD: &str = "\u{E710}";
    pub const ADD_FOLDER: &str = "\u{E8F4}";
    pub const REMOVE: &str = "\u{E738}";
    pub const DELETE: &str = "\u{E74D}";
    pub const EDIT: &str = "\u{E70F}";
    pub const COPY: &str = "\u{E8C8}";
    pub const CUT: &str = "\u{E8C6}";
    pub const PASTE: &str = "\u{E77F}";
    pub const OPEN_FILE: &str = "\u{E8E5}";
    pub const SAVE: &str = "\u{E74E}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CLOSE: &str = "\u{E711}";
    pub const MORE: &str = "\u{E712}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const SORT: &str = "\u{E8CB}";
    pub const FILTER: &str = "\u{E71C}";
    pub const VIEW: &str = "\u{E890}";
    pub const LIST: &str = "\u{E8FD}";
    pub const WATERFALL: &str = "\u{E8A9}";
    pub const CALENDAR: &str = "\u{E787}";
    pub const CLOCK: &str = "\u{E823}";
    pub const PIN: &str = "\u{E718}";
    /// 三道横线（GlobalNavButton）：折叠/展开侧栏用
    pub const MENU: &str = "\u{E700}";
    // 自绘标题栏的窗口按钮（Chrome* 是 Win10/11 的细线条版本）
    pub const WIN_MIN: &str = "\u{E921}";
    pub const WIN_MAX: &str = "\u{E922}";
    pub const WIN_RESTORE: &str = "\u{E923}";
    pub const WIN_CLOSE: &str = "\u{E8BB}";
    pub const STAR: &str = "\u{E734}";

    // 设置 / 状态
    pub const THEME: &str = "\u{E790}";
    pub const INFO: &str = "\u{E946}";
    pub const WARN: &str = "\u{E7BA}";
    pub const SHIELD: &str = "\u{E83D}";
    pub const LOCK: &str = "\u{E72E}";
    pub const KEYBOARD: &str = "\u{E765}";
    /// 字号（Font）：设置页「界面字号」用
    pub const FONT: &str = "\u{E8D2}";
    pub const DEVICE: &str = "\u{E7F4}";
    pub const DISK: &str = "\u{EDA2}";
    pub const GLOBE: &str = "\u{E774}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const PRINT: &str = "\u{E749}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const UPLOAD: &str = "\u{E898}";
    pub const LINK: &str = "\u{E71B}";
    pub const PLAY: &str = "\u{E768}";

    // 文件类型
    pub const DOC: &str = "\u{E8A5}";
    pub const PAGE: &str = "\u{E7C3}";
    pub const PHOTO: &str = "\u{EB9F}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const VIDEO: &str = "\u{E714}";
    pub const CODE: &str = "\u{E943}";
}

/// 图标元素：字体走 Fluent，尺寸给方块，居中由 flex 保证（不依赖基线）
pub fn icon(glyph: &'static str, size: f32, color: Rgba) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(size + 2.0))
        .h(px(size + 2.0))
        .font_family(ICON_FONT)
        .text_size(px(size))
        .text_color(color)
        .child(glyph)
}

/// 扩展名 → (图标字形, 主色)。列表、卡片、详情栏共用一套，跨页看起来才一致。
pub fn type_glyph(ext: &str) -> (&'static str, Rgba) {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        "doc" | "docx" | "rtf" | "odt" | "wps" => (g::DOC, gpui::rgb(0x2b579a)),
        "xls" | "xlsx" | "xlsm" | "csv" | "ods" => (g::GRID, gpui::rgb(0x1f7a4d)),
        "ppt" | "pptx" | "pps" | "odp" => (g::PAGE, gpui::rgb(0xc9432b)),
        "pdf" => (g::DOC, gpui::rgb(0xd93a30)),
        "txt" => (g::PAGE, gpui::rgb(0x64748b)),
        // 笔记/markdown 与纯文本分开：正文命中里绝大多数是 md，用源代码色一眼区分
        "md" | "markdown" | "mdx" => (g::CODE, gpui::rgb(0x0f766e)),
        "log" | "ini" | "cfg" | "conf" | "toml" => (g::CODE, gpui::rgb(0x64748b)),
        "xml" | "yaml" | "yml" | "json" => (g::CODE, gpui::rgb(0x0f8a80)),
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "svg" | "ico"
        | "heic" => (g::PHOTO, gpui::rgb(0x1a9e5c)),
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "rmvb" | "webm" | "m4v" => {
            (g::VIDEO, gpui::rgb(0x7d5cf0))
        }
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "wma" | "ogg" => (g::MUSIC, gpui::rgb(0xd98a1f)),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => (g::DATABASE, gpui::rgb(0x9a7b28)),
        "exe" | "msi" | "bat" | "cmd" | "ps1" | "dll" | "sys" => (g::DEVICE, gpui::rgb(0x475569)),
        "rs" | "cs" | "js" | "ts" | "vue" | "py" | "java" | "go" | "c" | "cpp" | "h" | "json"
        | "html" | "css" | "sql" | "sh" => (g::CODE, gpui::rgb(0x0f8a80)),
        "ttf" | "otf" | "woff" | "woff2" => (g::PAGE, gpui::rgb(0xb03a72)),
        "psd" | "ai" | "cdr" | "dwg" | "dxf" => (g::PHOTO, gpui::rgb(0x3b6cf6)),
        _ => (g::PAGE, gpui::rgb(0x64748b)),
    }
}
