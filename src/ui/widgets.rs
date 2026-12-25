//! 复用控件：类型图标、按钮、开关、分段控件、设置行、空状态、键值行。
//!
//! 原前端这些是 Element UI 组件 + FileTypeIcon.vue；GPUI 没有 DOM，
//! 全部改成函数返回 Element，样式参数统一从 Theme 取。
//! 视觉口径（Win11 Fluent）：圆角 4/6/8，描边 1px 且用 line/line_soft，
//! 图标一律走 `icons::icon`（Fluent 图标字体），不再用几何字符拼。

use gpui::{div, prelude::*, px, AnyElement, Element, Hsla, IntoElement, ParentElement, Rgba, SharedString, Styled};
use gpui::{Div, InteractiveElement, Window};

use crate::theme::{font, radius, Theme};

use super::icons;

/// GPUI 的点击链路要有 element_state 才生效，而 element_state 只挂在"有 id 的元素"上：
/// 不带 id 的 div 即使挂了 click 监听也永远不会触发（踩过：详情栏按钮点不动）。
/// 这里给一次性按钮补一个"本帧内自增"的自动 id：
/// 每帧渲染开头调 `reset_click_seq()`，id 在帧内按调用顺序确定，跨帧稳定，也不会撞车。
use std::cell::Cell;

thread_local! {
    static CLICK_SEQ: Cell<u64> = const { Cell::new(0) };
}

pub fn reset_click_seq() {
    CLICK_SEQ.with(|c| c.set(0));
}

/// 帧内唯一 id：每帧开头 `reset_click_seq()`，id 按渲染顺序自增，跨帧稳定不撞车
fn unique_id(prefix: &str) -> gpui::ElementId {
    let n = CLICK_SEQ.with(|c| {
        let v = c.get() + 1;
        c.set(v);
        v
    });
    gpui::ElementId::Name(format!("{prefix}-{n}").into())
}

pub trait DivClickExt: InteractiveElement + Element + Sized {
    fn on_click(
        self,
        listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<Self>
    where
        gpui::Stateful<Self>: gpui::StatefulInteractiveElement,
    {
        let n = CLICK_SEQ.with(|c| {
            let v = c.get() + 1;
            c.set(v);
            v
        });
        let id = gpui::ElementId::Name(format!("click-{n}").into());
        gpui::StatefulInteractiveElement::on_click(self.id(id), listener)
    }
}

impl DivClickExt for Div {}

/// 把颜色按 alpha 稀释，做淡底
pub fn tint(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: alpha,
    }
}

/// 类型图标，取用顺序：
/// 1. **Windows 自己的文件类型图标**（Shell 给的 Word/Excel/PDF/压缩包…，和资源管理器一致）；
/// 2. Shell 没给（没装对应软件、扩展名没有关联，拿回来是张空白纸）→ 用内置品牌色图标；
/// 3. 最后才是"淡底圆角方块 + Fluent 字形"。
/// 卡片、列表、详情栏、侧栏分类行、快速搜索全走这里，所以换一处全局生效。
pub fn type_icon(ext: &str, size: f32) -> AnyElement {
    if let Some(image) = super::shell_icons::ext_icon(ext) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .child(
                gpui::img(image)
                    .w(px(size))
                    .h(px(size))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element();
    }
    if let Some(image) = super::type_tiles::tile_for_ext(ext) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .child(
                gpui::img(image)
                    .w(px(size))
                    .h(px(size))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element();
    }
    let (glyph, color) = icons::type_glyph(ext);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(size))
        .h(px(size))
        .rounded(px((size * 0.26).clamp(3.0, 7.0)))
        .bg(tint(color, 0.13))
        .child(icons::icon(glyph, size * 0.62, color))
        .into_any_element()
}

/// 文件夹：优先用系统文件夹图标，同样有字形兜底
pub fn folder_icon(size: f32) -> AnyElement {
    if let Some(image) = super::shell_icons::folder_icon() {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .child(
                gpui::img(image)
                    .w(px(size))
                    .h(px(size))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element();
    }
    let color = gpui::rgb(0xc78b12);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(size))
        .h(px(size))
        .rounded(px((size * 0.26).clamp(3.0, 7.0)))
        .bg(tint(color, 0.14))
        .child(icons::icon(icons::g::FOLDER, size * 0.62, color))
        .into_any_element()
}

/// 顶栏 / 工具条按钮：纯文字
pub fn tool_button(
    label: impl Into<SharedString>,
    theme: Theme,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    tool_button_inner(None, label, theme, active, true, on_click)
}

/// 同上，但可禁用（扫描进行中、加载中）
pub fn tool_button_enabled(
    label: impl Into<SharedString>,
    theme: Theme,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    tool_button_inner(None, label, theme, active, enabled, on_click)
}

/// 图标 + 文字的按钮（Win11 工具条主要形态）
pub fn tool_button_icon(
    glyph: &'static str,
    label: impl Into<SharedString>,
    theme: Theme,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    tool_button_inner(Some(glyph), label, theme, active, enabled, on_click)
}

fn tool_button_inner(
    glyph: Option<&'static str>,
    label: impl Into<SharedString>,
    theme: Theme,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (bg, fg) = if !enabled {
        (gpui::rgba(0x00000000), theme.text_4)
    } else if active {
        (theme.tint_brand, theme.brand)
    } else {
        (gpui::rgba(0x00000000), theme.text_2)
    };
    let hover_bg = theme.surface_hover;
    let enabled_flag = enabled;
    // 调试用：MWDC_DEBUG_CLICK=1 时打印被点中的按钮标签
    let dbg_label: SharedString = label.into();
    let label_for_dbg = dbg_label.clone();
    let button_id = unique_id("tb");
    let mut el = div()
        .id(button_id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(radius::SM))
        .bg(bg)
        .text_color(fg)
        .text_size(font::tsize(font::SMALL))
        .whitespace_nowrap()
        .when(enabled_flag, |s| s.cursor_pointer())
        .hover(move |s| {
            if enabled_flag && !active {
                s.bg(hover_bg)
            } else {
                s
            }
        });
    if let Some(glyph) = glyph {
        el = el.child(icons::icon(glyph, 14.0, fg));
    }
    el = el.child(dbg_label.clone());
    // 所有按钮统一挂悬浮提示（3.2 追加）：文字按钮提示就是它的标签
    let el = el.tooltip(tip(dbg_label, theme));
    el.on_click(move |ev, window, cx| {
        if std::env::var("MWDC_DEBUG_CLICK").is_ok() {
            eprintln!("[mwdc] button hit: {label_for_dbg}");
        }
        if enabled_flag {
            on_click(ev, window, cx)
        }
    })
}

/// 方形图标按钮（前进/后退/关闭等）
pub fn icon_button(
    glyph: &'static str,
    size: f32,
    theme: Theme,
    enabled: bool,
    tip_text: impl Into<SharedString>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    icon_button_colored(glyph, size, theme, enabled, theme.text_2, tip_text, on_click)
}

/// 同上，可指定正常态颜色（详情栏、弹层里用 text_3 更安静）
pub fn icon_button_colored(
    glyph: &'static str,
    size: f32,
    theme: Theme,
    enabled: bool,
    fg: Rgba,
    tip_text: impl Into<SharedString>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let color = if enabled { fg } else { theme.text_4 };
    let hover_bg = theme.surface_hover;
    let tip_text: SharedString = tip_text.into();
    let el = div()
        .id(unique_id("ib"))
        .flex()
        .items_center()
        .justify_center()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius::SM))
        .when(enabled, |s| s.cursor_pointer())
        .hover(move |s| if enabled { s.bg(hover_bg) } else { s })
        .child(icons::icon(glyph, if size > 28.0 { 16.0 } else { 14.0 }, color));
    let el = el.tooltip(tip(tip_text, theme));
    el.on_click(move |ev, window, cx| {
        if enabled {
            on_click(ev, window, cx)
        }
    })
}

/// 主按钮（蓝底）
pub fn primary_button(
    label: impl Into<SharedString>,
    theme: Theme,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let bg = if enabled { theme.brand } else { theme.surface_4 };
    let fg = if enabled { theme.on_brand } else { theme.text_4 };
    let hover = theme.brand_hover;
    let label: SharedString = label.into();
    let el = div()
        .id(unique_id("pb"))
        .flex()
        .items_center()
        .justify_center()
        .h(px(30.0))
        .px(px(16.0))
        .rounded(px(radius::SM))
        .bg(bg)
        .text_color(fg)
        .text_size(font::tsize(font::SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .when(enabled, |s| s.cursor_pointer())
        .hover(move |s| if enabled { s.bg(hover) } else { s })
        .child(label.clone())
        .tooltip(tip(label, theme));
    el.on_click(move |ev, window, cx| {
        if enabled {
            on_click(ev, window, cx)
        }
    })
}

/// Win11 开关：40×20 胶囊 + 14 滑块，开=品牌色
pub fn switch(
    checked: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let track = if checked { theme.brand } else { theme.surface_4 };
    let knob_x = if checked { 20.0 } else { 0.0 };
    let el = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .w(px(40.0))
        .h(px(20.0))
        .px(px(3.0))
        .rounded(px(10.0))
        .bg(track)
        .cursor_pointer()
        .when(!checked, |s| s.border_1().border_color(theme.line_strong))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .rounded(px(7.0))
                .bg(if checked {
                    gpui::rgb(0xffffff)
                } else {
                    theme.text_3
                })
                .ml(px(knob_x)),
        );
    DivClickExt::on_click(el, on_click)
}

/// 设置行：左侧"标签 + 11px 说明"，右侧控件。设计文档 6.9 的三段式。
pub fn setting_row(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    control: AnyElement,
    theme: Theme,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.0))
        .px(px(14.0))
        .py(px(11.0))
        .border_b_1()
        .border_color(theme.line_soft)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(font::tsize(font::BODY))
                        .text_color(theme.text_1)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .child(desc.into()),
                ),
        )
        .child(control)
}

/// 设置分组卡片：标题 + 一组行
pub fn setting_card(title: impl Into<SharedString>, theme: Theme, rows: Vec<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .rounded(px(radius::LG))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .overflow_hidden()
        .child(
            div()
                .px(px(14.0))
                .py(px(9.0))
                .text_size(font::tsize(font::SMALL))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_3)
                .child(title.into()),
        )
        .children(rows)
}

/// 小胶囊：用于计数、状态
pub fn pill(text: impl Into<SharedString>, bg: Rgba, fg: Rgba) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .h(px(20.0))
        .px(px(7.0))
        .rounded(px(radius::SM))
        .bg(bg)
        .text_color(fg)
        .text_size(font::tsize(font::CAPTION))
        .whitespace_nowrap()
        .child(text.into())
}

/// 分组标题：日期分组、侧栏分组
pub fn group_label(text: impl Into<SharedString>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .h(px(30.0))
        .mt(px(4.0))
        .text_size(font::tsize(font::SMALL))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_3)
        .child(text.into())
}

/// 侧栏分区标题：更小更淡，前面带一条短竖线
pub fn section_label(text: impl Into<SharedString>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .px(px(6.0))
        .child(div().w(px(2.0)).h(px(9.0)).rounded(px(1.0)).bg(theme.line_strong))
        .child(
            div()
                .text_size(font::tsize(font::CAPTION))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_4)
                .child(text.into()),
        )
}

/// 详情栏的键值行：左标签定宽、右值可折行
pub fn kv_row(label: &'static str, value: impl Into<SharedString>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .py(px(5.0))
        .child(
            div()
                .w(px(60.0))
                .flex_shrink_0()
                .text_size(font::tsize(font::SMALL))
                .text_color(theme.text_4)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(font::tsize(font::SMALL))
                .text_color(theme.text_2)
                .child(value.into()),
        )
}

/// 空状态：图标 + 标题 + 说明
pub fn empty_state(
    glyph: &'static str,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    theme: Theme,
) -> Div {
    let hint = hint.unwrap_or_else(|| SharedString::from(""));
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .size_full()
        .py(px(60.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(56.0))
                .h(px(56.0))
                .rounded(px(radius::LG))
                .bg(theme.surface_4)
                .child(icons::icon(glyph, 26.0, theme.text_4)),
        )
        .child(
            div()
                .text_size(font::tsize(font::BODY + 0.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_2)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(font::tsize(font::SMALL))
                .text_color(theme.text_4)
                .child(hint),
        )
}

pub fn divider(theme: Theme) -> impl IntoElement {
    div().h(px(1.0)).w_full().bg(theme.line_soft)
}

/// 内容区竖向滚动条（自绘）。
///
/// gpui 0.3 的 `overflow_y_scroll` 只让容器能滚，不画滚动条，
/// 用户滚一下完全看不出自己在列表的哪个位置（长列表尤其明显）。
/// 这里用 canvas 的 paint 阶段按 `ScrollHandle` 的实时偏移画一根圆角滑块：
/// - 画在 paint 阶段而不是 render 阶段，滚动时不需要重排、重渲染整棵元素树；
/// - 内容不满一屏（max_offset.y == 0）时整根不画；
/// - 滑块最小 32px，命中区域比视觉宽度略宽一点好点。
pub fn v_scrollbar(handle: gpui::ScrollHandle, theme: Theme) -> impl IntoElement {
    mask_quad(move |window| {
        let view = handle.bounds();
        let max = handle.max_offset();
        if max.y <= px(0.5) || view.size.height <= px(0.0) {
            return;
        }
        let content_h = view.size.height + max.y;
        let mut thumb = view.size.height * (view.size.height / content_h);
        if thumb < px(32.0) {
            thumb = px(32.0);
        }
        if thumb > view.size.height {
            thumb = view.size.height;
        }
        // gpui 的 offset 是负值（内容往上推多少），所以位置要取反
        let offset = -handle.offset().y;
        let travel = view.size.height - thumb;
        let top = if max.y > px(0.0) {
            travel * ((offset / max.y).clamp(0.0, 1.0))
        } else {
            px(0.0)
        };
        let w = px(8.0);
        let origin = gpui::point(
            view.origin.x + view.size.width - w - px(3.0),
            view.origin.y + top + px(2.0),
        );
        let size = gpui::size(w, (thumb - px(4.0)).max(px(24.0)));
        window.paint_quad(gpui::quad(
            gpui::Bounds::new(origin, size),
            px(4.0),
            theme.scrollbar,
            px(0.0),
            gpui::transparent_black(),
            gpui::BorderStyle::default(),
        ));
    })
}

/// 只要一段"绘制期回调"、不参与布局的元素：绝对定位铺满父级，鼠标事件穿透。
pub fn mask_quad(
    paint: impl 'static + Fn(&mut Window),
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |_, _, window, _| paint(window),
    )
    .absolute()
    .top_0()
    .left_0()
    .right_0()
    .bottom_0()
}

pub fn spacer() -> AnyElement {
    div().flex_1().into_any_element()
}

/// 把 Hsla/Rgba 统一成背景色
pub fn bg_of(color: Hsla) -> Rgba {
    color.to_rgb()
}

// ---------------------------------------------------------------- 悬停提示
//
// gpui 0.3 的 `Div::tooltip` 只接受 `AnyView`（也就是 Entity<T: Render>），
// 不能像 Tailwind 那样直接给一段 div。所以这里做个极小的 Render 实体专门当气泡：
// 活动栏只有图标、网格卡片图标……都靠它把文字补回来。

pub struct TipLabel {
    pub text: SharedString,
    pub theme: Theme,
}

impl gpui::Render for TipLabel {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        div()
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(radius::SM))
            .bg(self.theme.surface)
            .border_1()
            .border_color(self.theme.line_strong)
            .shadow_sm()
            .text_size(font::tsize(font::CAPTION))
            .text_color(self.theme.text_1)
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

/// 生成 `Div::tooltip` 需要的闭包
pub fn tip(
    text: impl Into<SharedString>,
    theme: Theme,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_window, cx| cx.new(|_| TipLabel { text: text.clone(), theme }).into()
}
