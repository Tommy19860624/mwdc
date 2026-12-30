//! 主题令牌。
//!
//! 原前端用的是 styles/theme.css 里的 CSS 变量（--surface、--text-1、--brand…）。
//! 转向 GPUI 后变量不能再由 CSS 提供，界面代码只认字段名：改配色只改这一个文件。
//!
//! 这一版整体对齐 Windows 11 Fluent 口径（设计文档 3.11 / 3.11.1）：
//! - 浅色：应用壳 #F3F3F3，卡片纯白，描边 rgba(0,0,0,0.06)，强调色 #005FB8；
//! - 暗色：VS Code 风格，编辑区 #1E1E1E，状态栏 #64237B；
//! - 圆角收敛成 4 / 6 / 8 / 10 四档，控件 4、卡片 8，不再满屏 10～14 的大圆角。

use gpui::{rgb, rgba, Rgba};

/// 界面正文字体：Win11 平台默认的雅黑 UI 变体，中英文都不发虚
pub const FONT_FAMILY: &str = "Microsoft YaHei UI";
/// 等宽字体：路径、大小、机器码这类需要对齐的文本
pub const FONT_MONO: &str = "Cascadia Mono";

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// 是否暗色（窗口标题栏、滚动条等系统侧判断用）
    pub dark: bool,

    /// 卡片 / 面板底色
    pub surface: Rgba,
    /// 内容区底色
    pub surface_2: Rgba,
    /// 顶部栏底色
    pub chrome: Rgba,
    pub activity_bar: Rgba,
    pub status_bar: Rgba,
    /// 输入框、路径条、分段控件槽底
    pub surface_4: Rgba,
    /// hover 底色
    pub surface_hover: Rgba,

    pub tint_neutral: Rgba,
    pub tint_brand: Rgba,
    pub tint_ok: Rgba,
    pub tint_warn: Rgba,
    pub tint_danger: Rgba,

    /// 常规描边
    pub line: Rgba,
    /// 更淡的描边（分组分隔、卡片内分隔）
    pub line_soft: Rgba,
    /// 强调描边（分段控件、悬浮菜单边框）
    pub line_strong: Rgba,

    pub text_1: Rgba,
    pub text_2: Rgba,
    pub text_3: Rgba,
    pub text_4: Rgba,

    pub brand: Rgba,
    /// 品牌色按钮悬停
    pub brand_hover: Rgba,
    pub brand_weak: Rgba,
    pub brand_line: Rgba,
    /// 品牌色上的文字
    pub on_brand: Rgba,

    pub ok: Rgba,
    pub warn: Rgba,
    pub warn_text: Rgba,
    pub warn_line: Rgba,
    pub purple: Rgba,
    pub danger: Rgba,

    /// 活动栏进度环：已完成（100%）与未完成两种语义色。
    /// 浅色底上亮绿会发白看不清，所以两套主题各取一档：浅色用深一档的翠绿，
    /// 暗色用高亮荧光绿。
    pub ring_done: Rgba,
    pub ring_todo: Rgba,

    pub scrollbar: Rgba,
    pub mask: Rgba,
}

impl Theme {
    pub fn light() -> Theme {
        Theme {
            dark: false,
            // 浅色全面对齐 Win11：顶部栏和图标栏用 #F3F3F3，
            // 目录面板、内容区与控件使用纯白。
            surface: rgb(0xffffff),
            surface_2: rgb(0xffffff),
            chrome: rgb(0xf3f3f3),
            activity_bar: rgb(0xf3f3f3),
            status_bar: rgb(0xffffff),
            surface_4: rgb(0xffffff),
            surface_hover: rgba(0x0000000a),
            tint_neutral: rgb(0xffffff),
            tint_brand: rgb(0xebf3fc),
            tint_ok: rgb(0xe9f7ee),
            tint_warn: rgb(0xfdf6e3),
            tint_danger: rgb(0xfdecec),
            line: rgba(0x0000000f),
            line_soft: rgba(0x00000008),
            line_strong: rgba(0x00000026),
            // Win11 文本层级：#1B1B1B 主文、#5C5C5C 次文、#8A8A8A 辅助、#A8A8A8 占位
            text_1: rgb(0x1b1b1b),
            text_2: rgb(0x5c5c5c),
            text_3: rgb(0x8a8a8a),
            text_4: rgb(0xa8a8a8),
            // Win11 系统强调色（浅色档）
            brand: rgb(0x005fb8),
            brand_hover: rgb(0x0f6cbd),
            brand_weak: rgb(0xebf3fc),
            brand_line: rgb(0xb7d3ea),
            on_brand: rgb(0xffffff),
            ok: rgb(0x0f7b0f),
            warn: rgb(0x9d5d00),
            warn_text: rgb(0x8a5a00),
            warn_line: rgb(0xf0e6d2),
            purple: rgb(0x6b3fd4),
            danger: rgb(0xc42b1c),
            // 浅色：#0E8A46 翠绿（对白底对比 4.6:1）、#D81E48 玫红，两个环都醒目
            ring_done: rgb(0x0e8a46),
            ring_todo: rgb(0xd81e48),
            scrollbar: rgba(0x0000002e),
            mask: rgba(0x0000004d),
        }
    }

    /// 暗色：参考 VS Code 的深灰编辑区、蓝色强调色和紫色状态栏
    pub fn dark() -> Theme {
        Theme {
            dark: true,
            surface: rgb(0x1e1e1e),
            surface_2: rgb(0x1e1e1e),
            chrome: rgb(0x3c3c3c),
            activity_bar: rgb(0x333333),
            status_bar: rgb(0x64237b),
            surface_4: rgb(0x303031),
            surface_hover: rgb(0x2a2d2e),
            tint_neutral: rgb(0x262626),
            tint_brand: rgb(0x04395e),
            tint_ok: rgb(0x16301f),
            tint_warn: rgb(0x352b12),
            tint_danger: rgb(0x3a1f1c),
            line: rgba(0xffffff14),
            line_soft: rgba(0xffffff0d),
            line_strong: rgba(0xffffff2e),
            text_1: rgb(0xd4d4d4),
            text_2: rgb(0xcccccc),
            text_3: rgb(0xaaaaaa),
            text_4: rgb(0x919191),
            brand: rgb(0x75aaff),
            brand_hover: rgb(0x8cbcff),
            brand_weak: rgb(0x264f78),
            brand_line: rgb(0x2b4c6e),
            on_brand: rgb(0x0b1a26),
            ok: rgb(0x3fb950),
            warn: rgb(0xcca700),
            warn_text: rgb(0xd7ba7d),
            warn_line: rgb(0x4d4200),
            purple: rgb(0xc586c0),
            danger: rgb(0xf14c4c),
            // 暗色：铁灰底上用荧光绿 / 亮玫红，亮度拉满才跳得出来
            ring_done: rgb(0x35e07f),
            ring_todo: rgb(0xff4d6d),
            scrollbar: rgba(0xffffff26),
            mask: rgba(0x00000099),
        }
    }

    pub fn for_dark(dark: bool) -> Theme {
        if dark {
            Theme::dark()
        } else {
            Theme::light()
        }
    }
}

/// 统一圆角（像素）：对齐 Win11 —— 控件 4、卡片 8，避免各处手写数字导致圆角参差
pub mod radius {
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 8.0;
    pub const XL: f32 = 10.0;
}

/// 统一字号阶梯（Win11 正文 14，二次信息 12，说明 11）
///
/// 全局字号缩放：所有界面文字都走 `font::tsize(font::BODY)` 取尺寸，
/// `tsize` 把基础阶梯乘以当前的全局倍率（设置页「界面字号」可调，0.85～1.60）。
/// 倍率放在 AtomicU32 里存 f32 位模式，读写不加锁，改完 `cx.notify()` 全窗即刷新。
pub mod font {
    use std::sync::atomic::{AtomicU32, Ordering};

    pub const CAPTION: f32 = 11.0;
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const TITLE: f32 = 15.5;
    pub const H2: f32 = 19.0;
    pub const H1: f32 = 22.0;

    /// 允许的倍率区间：再小就糊，再大布局会碎
    pub const SCALE_MIN: f32 = 0.85;
    pub const SCALE_MAX: f32 = 1.60;

    /// 1.0f32 的位模式
    const ONE: u32 = 0x3F80_0000;
    static SCALE: AtomicU32 = AtomicU32::new(ONE);

    pub fn set_scale(value: f32) {
        let clamped = if value.is_finite() {
            value.clamp(SCALE_MIN, SCALE_MAX)
        } else {
            1.0
        };
        SCALE.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn scale() -> f32 {
        f32::from_bits(SCALE.load(Ordering::Relaxed))
    }

    /// 基础字号 × 全局倍率，并对齐到 0.5px，避免半像素发虚
    pub fn s(base: f32) -> f32 {
        let v = base * scale();
        (v * 2.0).round() / 2.0
    }

    /// 界面文字的尺寸入口：写 `font::tsize(font::BODY)` 就自动带全局缩放
    pub fn tsize(base: f32) -> gpui::Pixels {
        gpui::px(s(base))
    }
}
