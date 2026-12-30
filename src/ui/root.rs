//! 根视图：顶栏 + 活动栏 + 侧栏 + 内容区 + 详情栏。
//!
//! 结构与原 App.vue 一一对应，交互规则照设计文档：单栏导航、内容区三视图共用一份数据、
//! 右侧详情、底部路径条、状态环在活动栏底部。查询条件只在 RootView 存一份，
//! 各面板只接收数据与回调，避免原前端"三套视图各存一份查询条件"的老问题。
//!
//! 这一版补齐了界面交互：重命名/删除确认/新建分类/改快捷键都走真正的对话框，
//! 列表可点表头排序、可按日期区间筛选、快速搜索支持 ↑↓ 与回车、
//! 整理页接入了重复文件与历史版本的真实数据、图片卡片显示缩略图。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, Context, CursorStyle, Div, Entity, FocusHandle,
    Focusable, FontWeight, IntoElement, MouseButton, ObjectFit, ParentElement, SharedString,
    Styled, Window, WindowControlArea,
};

use crate::bus;
use crate::data::db::{DuplicateGroup, SoftwareSourceRow};
use crate::data::models::{
    Category, FileDetail, FileItem, IndexCounts, ScanRoot, ScanStatus,
};
use crate::data::versions::VersionGroup;
use crate::services::{self, CategoryInput, IndexStatus};
use crate::state::AppState;
use crate::theme::{font, radius, Theme};

use super::text_input::{InputSubmitted, TextInput};
use super::icons;
use super::widgets::{self, empty_state, type_icon, DivClickExt};
use super::{human_size, human_time, split_snippet, type_kind, Activity, Entry, ViewMode};

/// 4.0.14：标题栏的「文件搜索 / 全文搜索」小按钮。
/// 激活态用品牌色底，未激活跟搜索框同色（surface_4），保证两个按钮像一组分段控件。
fn search_mode_button(
    theme: Theme,
    glyph: &'static str,
    label: &'static str,
    active: bool,
    tip_text: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (bg, fg, border) = if active {
        (theme.brand_weak, theme.brand, theme.brand_line)
    } else {
        (theme.surface_4, theme.text_3, theme.line)
    };
    let hover_bg = if active { theme.brand_weak } else { theme.surface };
    div()
        .id(SharedString::from(format!("search-mode-{label}")))
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(font::s(28.0)))
        .px(px(9.0))
        .flex_shrink_0()
        .rounded(px(radius::SM))
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .tooltip(widgets::tip(SharedString::from(tip_text), theme))
        .hover(move |s| s.bg(hover_bg).border_color(theme.line_strong))
        .on_click(on_click)
        .child(icons::icon(glyph, 13.0, fg))
        .child(
            div()
                .text_size(font::tsize(font::CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(label),
        )
}

/// 4.0.14：搜索结果页的栏头（图标 + 名称 + 计数胶囊）。激活栏文字用品牌色。
fn search_col_head(
    theme: Theme,
    glyph: &'static str,
    label: &'static str,
    count: usize,
    active: bool,
    tip_text: &'static str,
) -> impl IntoElement {
    let fg = if active { theme.brand } else { theme.text_2 };
    div()
        .id(SharedString::from(format!("search-col-{label}")))
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(font::s(32.0)))
        .px(px(12.0))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.line_soft)
        .tooltip(widgets::tip(SharedString::from(tip_text), theme))
        .child(icons::icon(glyph, 13.0, fg))
        .child(
            div()
                .text_size(font::tsize(font::SMALL))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .child(label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(20.0))
                .h(px(font::s(18.0)))
                .px(px(5.0))
                .rounded(px(radius::SM))
                .bg(if active { theme.brand_weak } else { theme.surface_4 })
                .text_size(font::tsize(font::CAPTION))
                .text_color(if active { theme.brand } else { theme.text_4 })
                .child(format!("{count}")),
        )
}

/// 4.0.14：搜索页两栏各自的滚动条（与主列表同一套跟手滑轨口径）。
/// 主列表用的是 list_scaffold，但那里带一个共享的宽度探针，两栏并排会互相打架，
/// 所以这里只画滚动条，不挂探针。
fn search_list_scrollbar(state: gpui::ListState, theme: Theme) -> impl IntoElement {
    let bar_state = state;
    widgets::mask_quad(move |window| {
        let view = bar_state.viewport_bounds();
        let max = bar_state.max_offset_for_scrollbar();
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
        let offset = -bar_state.scroll_px_offset_for_scrollbar().y;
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

pub struct RootView {
    state: Arc<AppState>,
    theme: Theme,

    activity: Activity,
    side_collapsed: bool,
    entry: Entry,
    history: Vec<Entry>,
    history_at: usize,

    keyword: String,
    keyword_input: Entity<TextInput>,
    /// 顶部搜索框回车确认过的关键词：最近 100 条，最新的在最前（写进 app.json 的 searchHistory）
    search_history: Vec<String>,
    /// 搜索框回车事件的订阅
    keyword_sub: Option<gpui::Subscription>,

    view_mode: ViewMode,
    sort_key: String,
    sort_order: String,
    date_filter: DateFilter,
    /// 内容区顶部那排类型胶囊的当前选择：all 或 doc/xls/ppt/pdf/img/vid/aud/zip/dev/txt/other。
    /// 只过滤当前这一页已加载的条目，不重新查库，所以切起来是瞬时的。
    chip_type: String,

    items: Vec<FileItem>,
    total: i64,
    page: i64,
    page_size: i64,
    loading: bool,

    selected_id: Option<i64>,
    detail: Option<FileDetail>,
    detail_visible: bool,

    config: serde_json::Value,
    categories: Vec<Category>,
    roots: Vec<ScanRoot>,
    sources: Vec<SoftwareSourceRow>,
    counts: IndexCounts,
    scan_state: ScanStatus,
    index_status: Option<IndexStatus>,

    /// 文件类型页里"正在编辑"的受管类型，保存后写回配置
    pending_types: Vec<String>,

    /// 文件类型页里"正在编辑"的受管后缀（英文小写，无点）。
    /// 受管范围现在按后缀粒度勾选：勾上某个后缀就自动带上它所属的类型，
    /// 一个类型里没勾的后缀写进 excludedExts。
    pending_exts: HashSet<String>,

    /// 六个常用目录（桌面/文档/图片/视频/音频/下载）的挂载状态：
    /// (key, 标题, 路径, 路径是否可用, 是否自动解析)
    known: Vec<(String, String, String, bool, bool)>,

    /// 「指定目录」内容区左侧的文件夹树：
    /// 当前树的根（命中的手动范围）、已展开的目录、已读到的子文件夹缓存
    tree_root: Option<String>,
    tree_expanded: HashSet<String>,
    tree_children: HashMap<String, Vec<(String, String)>>,
    /// 上次同步树时的当前目录：只有目录变了才重新展开，否则用户手动收起的节点会被顶回来
    tree_for: Option<String>,

    /// 整理页数据
    dup_groups: Vec<DuplicateGroup>,
    ver_groups: Vec<VersionGroup>,
    organize_loaded: bool,
    expanded: HashSet<String>,
    /// 整理页左栏当前选中的那一组（重复组用 "dup:hash"，版本组用 "ver:key"）：
    /// 选中项在左侧列表里高亮，右侧内容区只呈现这一组的详情
    organize_selected: Option<String>,
    /// 整理页左栏顶部的搜索框：只按文件名过滤组清单，不进全库检索
    organize_input: Entity<TextInput>,
    organize_filter: String,
    /// 整理页的类型过滤：all / word / excel / ppt / pdf / image / text
    organize_type: String,

    /// 设置 → 文件类型页底部「自定义分类」的输入框：手动输入后缀，回车或点添加即写入
    custom_input: Entity<TextInput>,
    custom_sub: Option<gpui::Subscription>,

    /// 添加软件对话框两个输入框的回车订阅（回车 = 点「添加并加入扫描范围」）
    software_subs: Vec<gpui::Subscription>,

    /// 图片缩略图缓存：id → 已解码的 Image
    thumbs: HashMap<i64, Arc<gpui::Image>>,

    /// 软件 logo（编译期内嵌 assets/logo.png，单 exe 不需要外部资源）
    logo: Arc<gpui::Image>,

    /// 监听到文件变化但用户还没刷新（设计文档 8.6：不自动刷列表）
    pending_refresh: Option<String>,
    toast: Option<(String, Instant)>,
    /// 预热分项明细（鼠标停在预热环上时按需拉取，2 秒内复用上次结果）
    warm_detail: Option<services::WarmDetail>,
    warm_detail_at: Option<Instant>,
    /// 鼠标是否停在预热环上：决定要不要画那张分项小框
    warm_hover: bool,
    /// 截图核对用：--warm-hover 启动时置真，真实鼠标位置不再改写 warm_hover
    warm_hover_debug: bool,

    menu: Option<(f32, f32, Vec<(String, MenuAction)>)>,
    dialog: Option<Dialog>,
    /// 标题栏 X 按钮的真实绘制区域（由 on_children_prepainted 每帧回填）。
    /// gpui 0.3 里该子树的小按钮拿不到自己的 hitbox，只能借父级 head 的点击事件按这块区域判定。
    x_button_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// 日期分段控件各段的真实绘制区域，同理需要父级代收点击
    date_seg_bounds: std::rc::Rc<std::cell::Cell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// 视图切换（列表/网格/瀑布流）三段的真实绘制区域
    view_seg_bounds: std::rc::Rc<std::cell::Cell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// 活动栏底部三块（扫描环 / 预热环 / 折叠按钮）的真实绘制区域
    rail_bottom_bounds: std::rc::Rc<std::cell::Cell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// 活动栏顶部六个图标的真实绘制区域：图标自己的 hitbox 会错位（点分类却跳到最近访问），
    /// 所以和视图切换分段一样，改成容器上代收点击、按矩形分发。
    rail_icon_bounds: std::rc::Rc<std::cell::Cell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// 对话框面板的真实绘制区域：遮罩上判断"是否点在面板外"，面板外才关闭
    dialog_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// 右键菜单每一项的真实绘制区域：按矩形反查命中的是哪一项。
    /// 原来按「(y - 顶部)/30」推算，界面字号放大后每项实际高度是 30×倍率，
    /// 推算出的下标会从第 6 项开始整体偏一位——点「复制到…」实际执行的是「重命名」。
    menu_item_bounds: std::rc::Rc<std::cell::Cell<Vec<(usize, gpui::Bounds<gpui::Pixels>)>>>,
    /// 侧栏宽度（拖右边界调整，最小就是出厂宽度 236，最宽 3 倍）
    sidebar_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// 指定目录里那棵目录树的宽度（同样可拖，最小 232、最宽 3 倍）
    tree_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// 拖拽文件时鼠标正悬停的树节点（用于高亮"将要移到这里"）
    drop_hover: Option<String>,
    last_click: Option<(i64, Instant)>,
    focus_handle: FocusHandle,

    /// 三个视图各自的滚动句柄：gpui 0.3 没有内置滚动条，只能自己按句柄画
    scroll_list: gpui::ScrollHandle,
    scroll_grid: gpui::ScrollHandle,
    scroll_waterfall: gpui::ScrollHandle,
    // ------------------------------------------------ 4.0.9 内容区虚拟滚动
    // 以前每个视图都是「把这一页所有文件都建成元素再塞进滚动容器」：一页 200 条还好，
    // 点几次「加载更多」攒到上千条，滚轮每动一下就要重建上千行（每行五六个 div + 图标 +
    // tooltip），再叠加布局，就表现为"滚一下顿一下"。现在只渲染视口内那十几行。
    /// 类型筛选后真正要显示的 items 下标（避免每帧整份 clone）
    shown_ids: Vec<usize>,
    /// 上面这份下标是按哪个类型筛的、按哪一版 items 算的
    shown_chip: String,
    shown_ver: u64,
    /// items 每变一次就 +1（reload / 加载更多 / 排序重查）
    items_ver: u64,
    /// 内容区虚拟列表：行数随视图变化，只渲染可见行
    list_state: gpui::ListState,
    /// 当前视图共有多少"行"（列表=每文件一行；网格/瀑布流=每屏一行）
    rows: usize,
    /// 算 rows 时用的列数与视图，列数变了（窗口拉宽 / 字号变了）就得重排
    rows_cols: usize,
    rows_date_group: bool,
    /// 瀑布流的平面化计划（分组标题行 + 卡片行 + 加载更多行）
    wf_rows: Vec<WfRow>,
    /// 侧栏清单的滚动手柄：整理页几百组时右侧要出现滚动条
    scroll_sidebar: gpui::ScrollHandle,
    /// 内容区（滚动态容器）的实际宽度，由 canvas prepaint 每帧回填：
    /// 卡片要按它算列数把右侧铺满，否则窗口一宽右侧就空出一大块
    content_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// 状态环数据节流刷新用
    status_at: Instant,
    /// 启动动画：启动瞬间起算，前 ~1.7 秒在整窗上盖一层品牌页（「文档管理就是效率」），
    /// None 表示已经结束、不再参与渲染
    splash_start: Option<Instant>,

    /// 搜索结果页（4.0.14）：原来 Ctrl+F1 浮层里的两套结果搬到内容区两栏。
    /// 顶部搜索框回车、或标题栏「文件搜索 / 全文搜索」两个按钮进入本页。
    quick_keyword: String,
    quick_results: Vec<FileItem>,
    quick_hits: Vec<(FileItem, String)>,
    quick_selected: usize,
    /// 当前激活栏：0 = 文件（名称命中），1 = 全文（正文命中）
    quick_tab: usize,
    /// 两栏各自的虚拟列表（结果上限可到 500，必须虚拟化，否则滚动掉帧）
    search_files_state: gpui::ListState,
    search_hits_state: gpui::ListState,
    /// 调试用：启动后直接进搜索结果页（MWDC_QUICK=关键词）
    pending_quick: Option<String>,
    /// 调试用：启动后把主搜索框填好（MWDC_KEYWORD=关键词），用于核对主搜索过滤链路
    pending_keyword: Option<String>,
    /// 调试用：MWDC_SEARCH=关键词 走一次与回车完全相同的提交（写历史 + 跳结果页）
    pending_search: Option<String>,

    /// 图标图例页（MWDC_ICON_TEST=1 时打开），用于核对图标字体的码点
    icon_test: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MenuAction {
    Open,
    Reveal,
    Detail,
    CopyPath,
    /// 弹出系统文件夹选择器，把文件移动 / 复制到选中目录
    MoveTo,
    CopyTo,
    AddToCategory,
    /// 打开「从分类中移除」选择框：只解除归属关系，不碰磁盘文件。
    /// 不按分类逐条铺进右键菜单——分类可能有上万个，菜单不能跟着分类数线性膨胀。
    RemoveFromCategories,
    Rename,
    Delete,
    RefreshFile,
    RenameCategory(String),
    DeleteCategory(String),
    /// 移除某个扫描范围（指定目录里右键）
    RemoveRoot(String),
}

/// 日期区间筛选：直接落到查询的 from/to 上（设计文档 4.7）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DateFilter {
    All,
    Today,
    Week,
    Month,
}

impl DateFilter {
    fn all() -> [DateFilter; 4] {
        [
            DateFilter::All,
            DateFilter::Today,
            DateFilter::Week,
            DateFilter::Month,
        ]
    }

    fn label(self) -> &'static str {
        match self {
            DateFilter::All => "全部时间",
            DateFilter::Today => "今天",
            DateFilter::Week => "近 7 天",
            DateFilter::Month => "近 30 天",
        }
    }

    /// (from, to)，都是 yyyy-MM-dd
    fn range(self) -> (Option<String>, Option<String>) {
        if self == DateFilter::All {
            return (None, None);
        }
        let today = chrono::Local::now().date_naive();
        let start = match self {
            DateFilter::Today => today,
            DateFilter::Week => today - chrono::Duration::days(6),
            DateFilter::Month => today - chrono::Duration::days(29),
            DateFilter::All => today,
        };
        (
            Some(start.format("%Y-%m-%d").to_string()),
            Some(today.format("%Y-%m-%d").to_string()),
        )
    }
}

/// 需要文本输入的对话框种类（打开时再决定标题与初始值）
#[derive(Clone)]
enum DialogKind {
    Rename(i64),
    NewCategory,
    RenameCategory(String),
    Hotkey,
}

/// 对话框：重命名、删除确认、新建分类、改快捷键、加入分类
enum Dialog {
    Rename {
        id: i64,
        input: Entity<TextInput>,
        error: Option<String>,
    },
    DeleteFile {
        id: i64,
        name: String,
    },
    DeleteCategory {
        id: String,
        name: String,    },
    NewCategory {
        input: Entity<TextInput>,
        error: Option<String>,
    },
    /// 移除扫描范围（不删除磁盘上的文件，只清索引并停用该范围）
    DeleteRoot {
        path: String,
        name: String,
    },
    RenameCategory {
        id: String,
        input: Entity<TextInput>,
        error: Option<String>,
    },
    Hotkey {
        input: Entity<TextInput>,
        error: Option<String>,
    },
    AddToCategory {
        id: i64,
        name: String,
    },
    /// 从分类中移除：列表按该文件"当前实际归属"生成，与分类总数无关。
    /// owned 是打开对话框那一刻的快照，每移除一项就重新取一次。
    RemoveFromCategory {
        id: i64,
        name: String,
        owned: Vec<(String, String)>,
    },
    /// 手动添加一条软件来源：软件名称 + 文件存储目录（设计文档 9.6）
    AddSoftware {
        name_input: Entity<TextInput>,
        path_input: Entity<TextInput>,
        error: Option<String>,
    },
    /// 正文命中的上下文：命中段前后各 3 段（4.0.5）
    Context {
        file: FileItem,
        keyword: String,
        ctx: crate::data::db::FulltextContext,
    },
}

impl Dialog {
    fn title(&self) -> &'static str {
        match self {
            Dialog::Rename { .. } => "重命名",
            Dialog::DeleteFile { .. } => "删除文件",
            Dialog::DeleteCategory { .. } => "删除分类",
            Dialog::DeleteRoot { .. } => "移除扫描范围",
            Dialog::NewCategory { .. } => "新建分类",
            Dialog::RenameCategory { .. } => "重命名分类",
            Dialog::Hotkey { .. } => "修改快速搜索快捷键",
            Dialog::AddToCategory { .. } => "加入分类",
            Dialog::RemoveFromCategory { .. } => "从分类中移除",
            Dialog::AddSoftware { .. } => "添加软件来源",
            Dialog::Context { .. } => "命中上下文",
        }
    }

    fn input(&self) -> Option<&Entity<TextInput>> {
        match self {
            Dialog::Rename { input, .. }
            | Dialog::NewCategory { input, .. }
            | Dialog::RenameCategory { input, .. }
            | Dialog::Hotkey { input, .. } => Some(input),
            _ => None,
        }
    }

    fn is_danger(&self) -> bool {
        matches!(
            self,
            Dialog::DeleteFile { .. } | Dialog::DeleteCategory { .. } | Dialog::DeleteRoot { .. }
        )
    }
}

impl RootView {
    pub fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keyword_input = cx.new(|cx| TextInput::new("搜索文件名或内容，回车搜索…", cx));
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        // 点 × 只隐藏到托盘，进程继续在后台索引
        crate::shell::install_close_hook(window);

        let config = services::get_config(&state);
        let categories = services::db_categories(&state).unwrap_or_default();
        // 「指定目录」只列用户手动选的范围：
        // 1) 软件来源自动挂载的（auto）不进列表；2) 桌面/文档/图片/视频/音频/下载这六个常用目录
        //    已经在「最近访问 → 常用目录」里独立管理，也不再重复出现在指定目录
        let known_paths: Vec<String> = services::known::current(&state)
            .into_iter()
            .map(|(_, _, path, _, _)| path.trim_end_matches('\\').to_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        let roots: Vec<crate::models::ScanRoot> = services::db_roots(&state)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| {
                r.origin != "auto"
                    && !known_paths.contains(&r.path.trim_end_matches('\\').to_lowercase())
            })
            .collect();
        let sources = services::get_software_sources(&state).unwrap_or_default();
        let counts = services::get_index_counts(&state).unwrap_or(IndexCounts {
            files: 0,
            folders: 0,
            size: 0,
        });
        let scan_state = services::get_scan_status(&state);
        let index_status = services::get_index_status(None, &state).ok();
        let pending_types = crate::data::config::managed_types(&state.paths);
        // 受管后缀 = 受管类型下的后缀 − 被单独关掉的后缀
        let pending_exts = {
            let catalog = crate::data::config::file_types(&state.paths);
            let excluded: HashSet<String> = crate::data::config::excluded_exts(&state.paths)
                .into_iter()
                .collect();
            let mut set: HashSet<String> = HashSet::new();
            if let Some(list) = catalog.get("types").and_then(|t| t.as_array()) {
                for item in list {
                    let code = item.get("code").and_then(|v| v.as_str()).unwrap_or("");
                    if !pending_types.iter().any(|m| m == code) {
                        continue;
                    }
                    if let Some(exts) = item.get("extensions").and_then(|v| v.as_array()) {
                        for ext in exts.iter().filter_map(|v| v.as_str()) {
                            let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                            if !ext.is_empty() && !excluded.contains(&ext) {
                                set.insert(ext);
                            }
                        }
                    }
                }
            }
            set
        };
        let known = services::known::current(&state);

        let view_mode = match config
            .get("defaultView")
            .and_then(|v| v.as_str())
            .unwrap_or("waterfall")
        {
            "list" => ViewMode::List,
            "grid" => ViewMode::Grid,
            _ => ViewMode::Waterfall,
        };

        let mut view = RootView {
            state,
            theme: Theme::light(),
            activity: Activity::Recent,
            side_collapsed: false,
            entry: Entry::Home,
            history: vec![Entry::Home],
            history_at: 0,
            keyword: String::new(),
            keyword_input,
            search_history: config
                .get("searchHistory")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| s.to_string())
                        .take(100)
                        .collect()
                })
                .unwrap_or_default(),
            keyword_sub: None,
            view_mode,
            sort_key: "time".into(),
            sort_order: "desc".into(),
            date_filter: DateFilter::All,
            chip_type: "all".into(),
            items: Vec::new(),
            total: 0,
            page: 1,
            page_size: 200,
            loading: false,
            selected_id: None,
            detail: None,
            detail_visible: true,
            config,
            categories,
            roots,
            sources,
            counts,
            scan_state,
            index_status,
            pending_types,
            pending_exts,
            known,
            tree_root: None,
            tree_expanded: HashSet::new(),
            tree_children: HashMap::new(),
            tree_for: None,
            dup_groups: Vec::new(),
            ver_groups: Vec::new(),
            organize_loaded: false,
            expanded: HashSet::new(),
            organize_selected: None,
            organize_input: cx.new(|cx| TextInput::new("按文件名搜索…", cx)),
            organize_filter: String::new(),
            organize_type: "all".to_string(),
            custom_input: cx.new(|cx| TextInput::new("输入后缀，如 sqlite、heic（逗号分隔可一次加多个）", cx)),
            custom_sub: None,
            software_subs: Vec::new(),
            thumbs: HashMap::new(),
            // 编译期把 logo 打进 exe（不依赖运行时资源文件）
            logo: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../assets/logo.png").to_vec(),
            )),
            pending_refresh: None,
            toast: None,
            warm_detail: None,
            warm_detail_at: None,
            warm_hover: false,
            warm_hover_debug: false,
            menu: None,
            dialog: None,
            x_button_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            date_seg_bounds: std::rc::Rc::new(std::cell::Cell::new(Vec::new())),
            view_seg_bounds: std::rc::Rc::new(std::cell::Cell::new(Vec::new())),
            rail_bottom_bounds: std::rc::Rc::new(std::cell::Cell::new(Vec::new())),
            rail_icon_bounds: std::rc::Rc::new(std::cell::Cell::new(Vec::new())),
            dialog_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            menu_item_bounds: std::rc::Rc::new(std::cell::Cell::new(Vec::new())),
            sidebar_w: std::rc::Rc::new(std::cell::Cell::new(SIDEBAR_W)),
            tree_w: std::rc::Rc::new(std::cell::Cell::new(TREE_W)),
            drop_hover: None,
            last_click: None,
            scroll_list: gpui::ScrollHandle::new(),
            scroll_grid: gpui::ScrollHandle::new(),
            scroll_waterfall: gpui::ScrollHandle::new(),
            scroll_sidebar: gpui::ScrollHandle::new(),
            shown_ids: Vec::new(),
            shown_chip: String::new(),
            shown_ver: u64::MAX,
            items_ver: 0,
            list_state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.0)),
            rows: 0,
            rows_cols: 0,
            rows_date_group: true,
            wf_rows: Vec::new(),
            content_w: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            status_at: Instant::now(),
            splash_start: Some(Instant::now()),
            focus_handle,
            quick_keyword: String::new(),
            quick_results: Vec::new(),
            quick_hits: Vec::new(),
            quick_selected: 0,
        quick_tab: 0,
        search_files_state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.0)),
        search_hits_state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.0)),
        pending_quick: std::env::var("MWDC_QUICK").ok().filter(|v| !v.trim().is_empty()),
        pending_keyword: std::env::var("MWDC_KEYWORD").ok().filter(|v| !v.trim().is_empty()),
        pending_search: std::env::var("MWDC_SEARCH").ok().filter(|v| !v.trim().is_empty()),
            icon_test: std::env::var("MWDC_ICON_TEST").is_ok(),
        };

        // 配置里主题键历史上写过 theme / themeMode 两种，读的时候两个都认，写的时候统一写 theme
        let theme_pref = view
            .config
            .get("theme")
            .or_else(|| view.config.get("themeMode"))
            .and_then(|v| v.as_str())
            .unwrap_or("light")
            .to_string();
        view.theme = Theme::for_dark(match theme_pref.as_str() {
            "dark" => true,
            "system" => matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            ),
            _ => false,
        });

        view.reload(cx);
        // 顶部搜索框回车：不论当前停在哪个界面，都回到「最近访问」式的列表并显示搜索结果
        let input = view.keyword_input.clone();
        view.keyword_sub = Some(cx.subscribe(
            &input,
            |this, _input, _event: &InputSubmitted, cx| this.submit_search(cx),
        ));
        // 类型页的自定义后缀输入框：回车等同点「添加」
        let input = view.custom_input.clone();
        view.custom_sub = Some(cx.subscribe(
            &input,
            |this, _input, _event: &InputSubmitted, cx| this.add_custom_exts(cx),
        ));
        view.start_ticker(window, cx);
        // 调试/截图用：MWDC_WARM_HOVER=1 或命令行 --warm-hover 强制显示预热分项小框
        // （本机 shell 无法注入真实 hover 事件）
        if std::env::var("MWDC_WARM_HOVER").is_ok() || std::env::args().any(|a| a == "--warm-hover") {
            view.warm_hover_debug = true;
            view.warm_hover = true;
            view.warm_detail = services::warm_detail(&view.state, view.scope_path().as_deref()).ok();
            view.warm_detail_at = Some(Instant::now());
        }
        view.start_splash(window, cx);
        view.apply_start_overrides(cx);
        view
    }

    /// 拉预热分项明细（鼠标停在预热环上时调用）。
    /// 里面是三次 COUNT，不能每帧查：2 秒内的结果直接复用。
    fn ensure_warm_detail(&mut self, cx: &mut Context<Self>) {
        let fresh = self
            .warm_detail_at
            .map(|t| t.elapsed() < Duration::from_secs(2))
            .unwrap_or(false);
        if fresh && self.warm_detail.is_some() {
            return;
        }
        self.warm_detail = services::warm_detail(&self.state, self.scope_path().as_deref()).ok();
        self.warm_detail_at = Some(Instant::now());
        cx.notify();
    }

    /// 预热环左侧那张分项小框：文本文档 / PDF / 图片 OCR 各自的进度，加快度与剩余时间
    fn render_warm_popover(&self) -> Option<AnyElement> {
        if !self.warm_hover {
            return None;
        }
        let d = self.warm_detail.as_ref()?;
        let theme = self.theme;
        let mut rows: Vec<AnyElement> = Vec::new();
        for part in &d.parts {
            let accent = ring_color(part.percent as f32, theme);
            let (right, bar_pct) = if !part.enabled {
                ("已关闭".to_string(), 0.0)
            } else if part.total == 0 {
                ("无待办".to_string(), 100.0)
            } else {
                (
                    format!("{} / {} · {}%", part.done, part.total, part.percent),
                    part.percent as f32,
                )
            };
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .text_size(font::tsize(font::SMALL))
                                    .text_color(if part.enabled { theme.text_1 } else { theme.text_3 })
                                    .child(part.label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(font::tsize(font::SMALL - 0.5))
                                    .text_color(if !part.enabled { theme.text_3 } else { accent })
                                    .child(right),
                            ),
                    )
                    .child(
                        div()
                            .h(px(3.0))
                            .w_full()
                            .rounded(px(2.0))
                            .bg(theme.surface_4)
                            .child(
                                div()
                                    .h(px(3.0))
                                    .w(gpui::relative((bar_pct / 100.0).clamp(0.0, 1.0)))
                                    .rounded(px(2.0))
                                    .bg(if part.enabled { accent } else { theme.surface_4 }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let footer = if d.paused {
            "全文检索已关闭，预热队列暂停".to_string()
        } else if d.total == 0 {
            "没有需要预热的文件".to_string()
        } else if d.done >= d.total {
            format!("全部完成 · 共 {} 个文件", d.total)
        } else if let Some(left) = d.eta_secs {
            format!(
                "已完成 {} / {} · 约 {} 个/分 · 还需 {}",
                d.done,
                d.total,
                d.rate_per_min,
                fmt_left(left)
            )
        } else {
            format!("已完成 {} / {} · 后台这几分钟没有推进", d.done, d.total)
        };
        Some(
            div()
                // 小框贴在活动栏右侧、预热环同一高度
                .absolute()
                .left(px(54.0))
                .bottom(px(96.0))
                .w(px(font::s(268.0)))
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(9.0))
                .rounded(px(radius::MD))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line_strong)
                .shadow_lg()
                .child(
                    div()
                        .text_size(font::tsize(font::SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_1)
                        .child(format!("索引预热 · {}%", d.percent)),
                )
                .children(rows)
                .child(
                    div()
                        .text_size(font::tsize(font::SMALL - 0.5))
                        .text_color(theme.text_3)
                        .child(footer),
                )
                .into_any_element(),
        )
    }

    /// 启动动画：整窗盖一层品牌页，播完自动收起（see `render_splash`）。
    /// 60fps 只在这 1.7 秒内跑，之后彻底退出循环，不占常驻开销。
    fn start_splash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var("MWDC_NO_SPLASH").is_ok() {
            self.splash_start = None;
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let total = splash_total();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let finished = this
                    .update_in(cx, |this, _window, cx| {
                        let done = this
                            .splash_start
                            .map(|t| t.elapsed() >= total)
                            .unwrap_or(true);
                        if done {
                            this.splash_start = None;
                        }
                        cx.notify();
                        done
                    })
                    .unwrap_or(true);
                if finished {
                    return;
                }
            }
        })
        .detach();
    }

    /// 调试/演示用：MWDC_START=recent|dirs|software|category|organize|settings，
    /// MWDC_VIEW=list|grid|waterfall。截图核对各页面渲染时免去点按。
    fn apply_start_overrides(&mut self, cx: &mut Context<Self>) {
        if let Ok(view_mode) = std::env::var("MWDC_VIEW") {
            self.view_mode = match view_mode.as_str() {
                "list" => ViewMode::List,
                "grid" => ViewMode::Grid,
                _ => ViewMode::Waterfall,
            };
        }
        // 调试用：MWDC_OPEN_DIR=绝对路径 时直接落到该目录，方便核对某一摊文件的图标/状态
        // 放在 MWDC_START 之前：只给 OPEN_DIR 时也要生效
        if let Ok(dir) = std::env::var("MWDC_OPEN_DIR") {
            let dir = dir.trim().to_string();
            if !dir.is_empty() {
                self.navigate(Entry::Folder(dir), cx);
                return;
            }
        }
        let Ok(start) = std::env::var("MWDC_START") else {
            return;
        };
        let activity = match start.as_str() {
            "dirs" => Activity::Roots,
            "software" => Activity::Software,
            "category" => Activity::Categories,
            "organize" => Activity::Organize,
            "versions" => Activity::Organize,
            "settings" => Activity::Settings,
            _ => Activity::Recent,
        };
        self.activity = activity;
        self.on_activity(activity, cx);
        // 调试用：MWDC_START=versions 直接进"历史版本"页
        if start == "versions" {
            self.entry = Entry::OrganizeVersions;
            cx.notify();
        }
        // 调试用：MWDC_START=settings 时可直接定位到某个设置子页（views/types/sources/scan/system/about/hotkeys）
        if let Ok(page) = std::env::var("MWDC_SET_PAGE") {
            if page.is_empty() {
                cx.notify();
                return;
            }
            let entry = match page.as_str() {
                "hotkeys" => Entry::Hotkeys,
                other => Entry::Settings(match other {
                    "font" => "font",
                    "types" => "types",
                    "folders" => "folders",
                    "sources" => "sources",
                    "scan" => "scan",
                    "system" => "system",
                    "about" => "about",
                    _ => "views",
                }),
            };
            self.navigate(entry, cx);
        }
        cx.notify();
    }

    fn start_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            // 4.0.9：偶尔一次 update_in 失败（窗口恰好不可更新）不能把整个心跳打死——
            // 以前是直接 return，心跳一停，左下角提示就永远挂在那儿不消失。
            let mut fails = 0u32;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                if this
                    .update_in(cx, |this, window, cx| this.on_tick(window, cx))
                    .is_err()
                {
                    fails += 1;
                    if fails > 50 {
                        return;
                    }
                } else {
                    fails = 0;
                }
            }
        })
        .detach();
    }

    // ------------------------------------------------------------ 数据加载

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.thumbs.clear();
        // 树形结构跟着当前目录走：只保留落在当前范围里的分支并自动展开到当前层
        self.sync_tree();
        let (items, total) = self.query(1);
        self.items = items;
        self.items_ver = self.items_ver.wrapping_add(1);
        self.total = total;
        self.page = 1;
        self.loading = false;
        self.load_thumbs();
        self.load_organize();
        // 换了目录就得按新目录重算"内容索引预热"百分比（下环），否则一直显示上一个目录的
        self.index_status = services::get_index_status(self.scope_path(), &self.state).ok();
        self.status_at = Instant::now();
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.items.len() as i64 >= self.total {
            return;
        }
        let next = self.page + 1;
        let (items, total) = self.query(next);
        self.items.extend(items);
        self.items_ver = self.items_ver.wrapping_add(1);
        self.total = total;
        self.page = next;
        cx.notify();
    }

    fn query(&self, page: i64) -> (Vec<FileItem>, i64) {
        let size = self.page_size;
        let (from, to) = self.date_filter.range();
        let sort = Some(self.sort_key.clone());
        let order = Some(self.sort_order.clone());
        let keyword = self.keyword.clone();

        let result = match &self.entry {
            Entry::Home | Entry::Recent => {
                // 首页/最近访问也要能搜：有关键字时改走全库列表查询（同样带日期过滤与排序），
                // 没有关键字才是“最近创建与修改”。此前这里无条件走 get_recent_files，
                // 导致在首页输入关键字后列表一点反应都没有（“搜索不能用了”）。
                if keyword.trim().is_empty() {
                    services::get_recent_files(page, size, from, to, sort, order, &self.state)
                } else {
                    services::list_files(
                        keyword.clone(),
                        "name".into(),
                        "".into(),
                        page,
                        size,
                        None,
                        from,
                        to,
                        sort,
                        order,
                        // 首页只列文件：搜索结果同样不含目录，和“最近创建与修改的文件”保持一致
                        Some(false),
                        &self.state,
                    )
                }
            }
            Entry::All => services::list_files(
                keyword,
                "name".into(),
                "".into(),
                page,
                size,
                None,
                from,
                to,
                sort,
                order,
                None,
                &self.state,
            ),
            Entry::Type(t) => services::list_files(
                keyword,
                "name".into(),
                type_kind(t),
                page,
                size,
                None,
                from,
                to,
                sort,
                order,
                None,
                &self.state,
            ),
            Entry::Folder(p) | Entry::Drive(p) => services::get_folder_children(
                p.clone(),
                keyword,
                page,
                size,
                from,
                to,
                sort,
                order,
                Some(true),
                &self.state,
            ),
            Entry::Software(code) => services::get_source_files(
                code.clone(),
                Some(page),
                Some(size),
                from,
                to,
                sort,
                order,
                keyword.clone(),
                &self.state,
            ),
            Entry::Category(id) => services::get_category_files(
                id.clone(),
                keyword,
                page,
                size,
                from,
                to,
                sort,
                order,
                &self.state,
            ),
            _ => Ok(crate::data::models::Page {
                items: Vec::new(),
                total: 0,
                page,
                size,
            }),
        };

        match result {
            Ok(page_data) => (page_data.items, page_data.total),
            Err(e) => {
                eprintln!("[mwdc] 查询失败：{e}");
                (Vec::new(), 0)
            }
        }
    }

    /// 缩略图：只给当前页的图片做，最多 24 张，命中缓存时几乎无开销
    fn load_thumbs(&mut self) {
        let targets: Vec<(i64, String)> = self
            .items
            .iter()
            .filter(|i| !i.is_directory && is_image_ext(&i.extension))
            .take(24)
            .map(|i| (i.id, i.current_path.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }
        let paths: Vec<String> = targets.iter().map(|(_, p)| p.clone()).collect();
        for row in services::get_thumbnails(paths, &self.state) {
            let Some(url) = row.data else { continue };
            let Some(b64) = url.strip_prefix("data:image/jpeg;base64,") else {
                continue;
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                continue;
            };
            let Some((id, _)) = targets.iter().find(|(_, p)| p == &row.path) else {
                continue;
            };
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, bytes);
            self.thumbs.insert(*id, Arc::new(image));
        }
    }

    /// 整理页：重复文件 / 历史版本，进页面时才查，避免拖慢首页
    fn load_organize(&mut self) {
        if !matches!(
            self.entry,
            Entry::OrganizeDuplicates | Entry::OrganizeVersions
        ) {
            return;
        }
        if !self.organize_loaded {
            self.organize_loaded = true;
            self.dup_groups = services::get_duplicate_groups(Some(120), &self.state).unwrap_or_default();
            self.ver_groups = services::get_version_groups(Some(120), &self.state).unwrap_or_default();
        }
    }

    /// 当前配置下"实际生效"的后缀集合：受管类型下的后缀 − 被单独关掉的后缀。
    /// 页面上的勾选状态就从这里来，取消勾选失败时也用它回滚。
    fn configured_exts(&self) -> HashSet<String> {
        let pending_types = crate::data::config::managed_types(&self.state.paths);
        let catalog = crate::data::config::file_types(&self.state.paths);
        let excluded: HashSet<String> = crate::data::config::excluded_exts(&self.state.paths)
            .into_iter()
            .collect();
        let mut set: HashSet<String> = HashSet::new();
        if let Some(list) = catalog.get("types").and_then(|t| t.as_array()) {
            for item in list {
                let code = item.get("code").and_then(|v| v.as_str()).unwrap_or("");
                if !pending_types.iter().any(|m| m == code) {
                    continue;
                }
                if let Some(exts) = item.get("extensions").and_then(|e| e.as_array()) {
                    for ext in exts.iter().filter_map(|v| v.as_str()) {
                        let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                        if !ext.is_empty() && !excluded.contains(&ext) {
                            set.insert(ext);
                        }
                    }
                }
            }
        }
        set
    }

    /// 类型后缀勾选立即落盘：勾掉 .log 就写完 managedTypes 与 excludedExts、
    /// 刷新显示层过滤并重查一次列表，不需要再点任何保存按钮。
    /// （这一页原来要单独点「保存受管类型」，和设置页"改动即时生效"的说法打架，
    ///  用户勾掉后缀直接去首页看，就会看到文件还在。）
    fn apply_managed_now(&mut self, cx: &mut Context<Self>) {
        let catalog = services::get_file_type_catalog(&self.state);
        let (types, excluded) = crate::data::config::derive_managed(&catalog, &self.pending_exts);
        if types.is_empty() {
            self.pending_exts = self.configured_exts();
            self.toast = Some(("至少要保留一个后缀".into(), Instant::now()));
            cx.notify();
            return;
        }
        match services::save_managed_types(types, &self.state) {
            Ok(saved) => {
                let patch = serde_json::json!({
                    "excludedExts": serde_json::Value::Object(excluded)
                });
                let _ = services::patch_config(patch, &self.state);
                self.pending_types = saved;
                self.refresh_meta(cx);
                // 过滤条件变了：列表按新规则重查，回到首页就看不到被关掉的后缀
                self.reload(cx);
                self.toast = Some(("类型过滤已更新".into(), Instant::now()));
            }
            Err(e) => {
                self.pending_exts = self.configured_exts();
                self.toast = Some((e, Instant::now()));
            }
        }
        cx.notify();
    }

    /// 设置 → 文件类型页底部的「自定义分类」：手动登记后缀、逐个勾选或删除。
    fn render_custom_group_card(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let exts = self.custom_group_exts();
        let mut chips: Vec<gpui::AnyElement> = Vec::new();
        for ext in exts.iter() {
            let checked = self.pending_exts.contains(ext);
            let ext_toggle = ext.clone();
            let ext_remove = ext.clone();
            let t = theme;
            chips.push(
                div()
                    .id(SharedString::from(format!("custom-ext-{}", ext)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .h(px(font::s(26.0)))
                    .pl(px(9.0))
                    .pr(px(4.0))
                    .rounded(px(radius::SM))
                    .bg(if checked { t.tint_brand } else { t.surface_4 })
                    .text_size(font::tsize(font::SMALL))
                    .text_color(if checked { t.brand } else { t.text_3 })
                    .cursor_pointer()
                    .hover(move |s| if checked { s } else { s.bg(t.surface_hover) })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if !this.pending_exts.remove(&ext_toggle) {
                                this.pending_exts.insert(ext_toggle.clone());
                            }
                            this.apply_managed_now(cx);
                        }),
                    )
                    .child(icons::icon(
                        if checked {
                            icons::g::CHECK
                        } else {
                            icons::g::ADD
                        },
                        10.0,
                        if checked { t.brand } else { t.text_4 },
                    ))
                    .child(ext.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("custom-ext-del-{}", ext)))
                            .flex()
                            .items_center()
                            .justify_center()
                            // 命中区给足：这类 18px 的小叉最容易点空
                            .w(px(font::s(22.0)))
                            .h(px(font::s(24.0)))
                            .rounded(px(radius::SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_4))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    // 删掉这个后缀，别让外层再当一次勾选/取消处理
                                    cx.stop_propagation();
                                    this.remove_custom_ext(ext_remove.clone(), cx);
                                }),
                            )
                            .child(icons::icon(icons::g::CLOSE, 10.0, t.text_4)),
                    )
                    .into_any_element(),
            );
        }

        let list_block: gpui::AnyElement = if chips.is_empty() {
            div()
                .px(px(14.0))
                .py(px(10.0))
                .text_size(font::tsize(font::SMALL))
                .text_color(theme.text_4)
                .child("还没有手动添加的后缀。下面输入一个后缀（例如 sqlite），回车即加入「自定义分类」。")
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .px(px(14.0))
                .py(px(10.0))
                .children(chips)
                .into_any_element()
        };

        let input = self.custom_input.clone();
        let t = theme;
        let add_row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(t.line_soft)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(340.0))
                    .h(px(font::s(30.0)))
                    .px(px(10.0))
                    .rounded(px(radius::SM))
                    .bg(t.surface_4)
                    .border_1()
                    .border_color(t.line_strong)
                    .text_size(font::tsize(font::SMALL))
                    .text_color(t.text_1)
                    .child(input),
            )
            .child(
                div()
                    .id("custom-ext-add")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(font::s(30.0)))
                    .px(px(16.0))
                    .rounded(px(radius::SM))
                    .bg(t.brand)
                    .text_color(t.on_brand)
                    .text_size(font::tsize(font::SMALL))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.brand_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.add_custom_exts(cx)),
                    )
                    .child("添加"),
            )
            .child(
                div()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(t.text_4)
                    .child("逗号或空格一次加多个；勾上的才在系统里显示，取消勾选就不显示"),
            );

        widgets::setting_card(
            "添加自定义类型",
            theme,
            vec![
                div()
                    .px(px(14.0))
                    .py(px(8.0))
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child("内置分类里没有的类型，把后缀加到「自定义分类」：加完默认勾上，扫描后这类文件就会出现在首页、指定目录、软件与自定义分类各页；点后缀上的 × 可以删掉它。已经属于内置分类的后缀不会被重复收进来")
                    .into_any_element(),
                list_block,
                add_row.into_any_element(),
            ],
        )
        .into_any_element()
    }

    /// 「自定义分类」这一组当前登记的后缀（catalog 里 code = custom 的那一项）
    fn custom_group_exts(&self) -> Vec<String> {
        let catalog = crate::data::config::file_types(&self.state.paths);
        let mut out: Vec<String> = Vec::new();
        if let Some(list) = catalog.get("types").and_then(|t| t.as_array()) {
            for item in list {
                if item.get("code").and_then(|c| c.as_str())
                    != Some(crate::data::config::CUSTOM_GROUP_CODE)
                {
                    continue;
                }
                if let Some(exts) = item.get("extensions").and_then(|e| e.as_array()) {
                    for ext in exts.iter().filter_map(|v| v.as_str()) {
                        let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                        if !ext.is_empty() && !out.contains(&ext) {
                            out.push(ext);
                        }
                    }
                }
            }
        }
        out
    }

    /// 手动添加后缀：并入「自定义分类」这一组，默认勾上并立即生效。
    fn add_custom_exts(&mut self, cx: &mut Context<Self>) {
        let raw = self.custom_input.read(cx).value();
        let mut want: Vec<String> = Vec::new();
        for part in raw.split(|c: char| {
            c == ',' || c == '，' || c == ';' || c == '；' || c == ' ' || c == '、' || c == '\t'
        }) {
            let ext = part.trim().trim_start_matches('.').to_ascii_lowercase();
            if ext.is_empty() || ext.len() > 16 {
                continue;
            }
            if !want.contains(&ext) {
                want.push(ext);
            }
        }
        if want.is_empty() {
            self.toast = Some(("先输入要添加的后缀名，例如 sqlite".into(), Instant::now()));
            cx.notify();
            return;
        }
        // 已经属于别的分组的后缀不重复归到自定义分类，同一个后缀只留一个归属
        let catalog = crate::data::config::file_types(&self.state.paths);
        let mut taken: HashSet<String> = HashSet::new();
        if let Some(list) = catalog.get("types").and_then(|t| t.as_array()) {
            for item in list {
                if item.get("code").and_then(|c| c.as_str())
                    == Some(crate::data::config::CUSTOM_GROUP_CODE)
                {
                    continue;
                }
                if let Some(exts) = item.get("extensions").and_then(|e| e.as_array()) {
                    for ext in exts.iter().filter_map(|v| v.as_str()) {
                        taken.insert(ext.trim().trim_start_matches('.').to_ascii_lowercase());
                    }
                }
            }
        }
        let mut added: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        let mut all = self.custom_group_exts();
        for ext in want {
            if taken.contains(&ext) {
                skipped.push(ext);
                continue;
            }
            if !all.contains(&ext) {
                all.push(ext.clone());
            }
            added.push(ext);
        }
        if added.is_empty() {
            self.toast = Some((
                format!("{} 已经在其它分类里了", skipped.join("、")),
                Instant::now(),
            ));
            cx.notify();
            return;
        }
        match crate::data::config::upsert_custom_group(&self.state.paths, &all) {
            Ok(_) => {
                for ext in &added {
                    self.pending_exts.insert(ext.clone());
                }
                self.custom_input.update(cx, |input, cx| {
                    input.set_text_quiet("");
                    cx.notify();
                });
                // 写完 catalog 再走一次即时生效：更新受管清单、排除项与当前列表
                self.apply_managed_now(cx);
                let mut msg = format!("已把 {} 个后缀加入自定义分类", added.len());
                if !skipped.is_empty() {
                    msg.push_str(&format!("；{} 已属其它分类，已跳过", skipped.join("、")));
                }
                self.toast = Some((msg, Instant::now()));
            }
            Err(e) => self.toast = Some((e, Instant::now())),
        }
        cx.notify();
    }

    /// 从「自定义分类」里摘掉一个后缀：配置同步、显示立即停止收录该类型
    fn remove_custom_ext(&mut self, ext: String, cx: &mut Context<Self>) {
        let mut rest = self.custom_group_exts();
        rest.retain(|e| e != &ext);
        match crate::data::config::upsert_custom_group(&self.state.paths, &rest) {
            Ok(_) => {
                self.pending_exts.remove(&ext);
                self.apply_managed_now(cx);
                self.toast = Some((format!("已删除后缀 .{}", ext), Instant::now()));
            }
            Err(e) => self.toast = Some((e, Instant::now())),
        }
        cx.notify();
    }

    fn refresh_meta(&mut self, cx: &mut Context<Self>) {        self.categories = services::db_categories(&self.state).unwrap_or_default();        // 同启动时一致：「指定目录」只保留手动添加、且不是六个常用目录的范围
        let known_paths: Vec<String> = services::known::current(&self.state)
            .into_iter()
            .map(|(_, _, path, _, _)| path.trim_end_matches('\\').to_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        self.roots = services::db_roots(&self.state)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| {
                r.origin != "auto"
                    && !known_paths.contains(&r.path.trim_end_matches('\\').to_lowercase())
            })
            .collect();
        self.sources = services::get_software_sources(&self.state).unwrap_or_default();
        self.counts = services::get_index_counts(&self.state).unwrap_or(IndexCounts {
            files: 0,
            folders: 0,
            size: 0,
        });
        self.scan_state = services::get_scan_status(&self.state);
        // 状态环的"目录预热"要看当前目录，所以把 scope 一起传下去
        self.index_status =
            services::get_index_status(self.scope_path(), &self.state).ok();
        self.status_at = Instant::now();
        self.known = services::known::current(&self.state);
        cx.notify();
    }

    fn navigate(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.entry == entry {
            return;
        }
        // 前进后退栈：与浏览器语义一致，新导航截断后面的历史
        self.history.truncate(self.history_at + 1);
        self.history.push(entry.clone());
        self.history_at = self.history.len() - 1;
        self.entry = entry.clone();
        // 换页面就把类型胶囊收回「全部」，否则上一个目录的筛选会带到新页面
        self.chip_type = "all".into();
        self.activity = match &entry {
            // 在"指定目录"里点进文件夹时，活动栏保持在指定目录，不要跳回最近访问
            Entry::Folder(_) | Entry::Drive(_)
                if matches!(self.activity, Activity::Roots) =>
            {
                Activity::Roots
            }
            Entry::Home | Entry::Recent | Entry::All | Entry::Type(_) | Entry::Folder(_)
            | Entry::Drive(_) | Entry::Search => Activity::Recent,
            Entry::Software(_) => Activity::Software,
            Entry::Category(_) => Activity::Categories,
            Entry::OrganizeDuplicates | Entry::OrganizeVersions => Activity::Organize,
            Entry::Settings(_) | Entry::Hotkeys => Activity::Settings,
        };
        if let Entry::Folder(p) | Entry::Drive(p) = &entry {
            let _ = services::set_current_dir(p.clone(), &self.state);
        }
        self.selected_id = None;
        self.detail = None;
        self.keyword.clear();
        self.menu = None;
        if let Entry::OrganizeDuplicates | Entry::OrganizeVersions = entry {
            self.organize_loaded = false;
        }
        self.reload(cx);
    }

    /// 顶部搜索框回车：记账（最近 100 条）→ 进搜索结果页，两栏同时出结果
    /// （左栏按文件名、右栏按正文）。激活哪一栏沿用上次的模式。
    fn submit_search(&mut self, cx: &mut Context<Self>) {
        let kw = self.keyword_input.read(cx).value().trim().to_string();
        if kw.is_empty() {
            return;
        }
        let mode = self.quick_tab;
        self.open_search(kw, mode, cx);
    }

    /// 点搜索历史里的某一条：把词填回搜索框，再走一次与回车完全相同的提交
    fn apply_search_history(&mut self, keyword: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.keyword_input.clone();
        input.update(cx, |input, cx| input.set_value(keyword, window, cx));
        self.submit_search(cx);
    }

    /// 删掉历史里的某一条（历史条目 hover 时行尾出现的 × 触发）
    fn remove_search_history(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.search_history.len() {
            return;
        }
        self.search_history.remove(index);
        let patch = serde_json::json!({ "searchHistory": self.search_history });
        if services::patch_config(patch, &self.state).is_ok() {
            self.config = services::get_config(&self.state);
        }
        cx.notify();
    }

    fn clear_search_history(&mut self, cx: &mut Context<Self>) {
        self.search_history.clear();
        let patch = serde_json::json!({ "searchHistory": Vec::<String>::new() });
        if services::patch_config(patch, &self.state).is_ok() {
            self.config = services::get_config(&self.state);
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.history_at == 0 {
            return;
        }
        self.history_at -= 1;
        let entry = self.history[self.history_at].clone();
        self.entry = entry;
        self.reload(cx);
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.history_at + 1 >= self.history.len() {
            return;
        }
        self.history_at += 1;
        let entry = self.history[self.history_at].clone();
        self.entry = entry;
        self.reload(cx);
    }

    fn on_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut dirty = false;

        // 左下角提示 5 秒后自动收起（"已删除""已刷新"这类），与下面那段（旧代码留下的 3 秒）统一成 5 秒
        if let Some((_, at)) = &self.toast {
            if at.elapsed() >= Duration::from_secs(5) {
                self.toast = None;
                dirty = true;
            }
        }

        // 鼠标停在预热环上时，每 2 秒刷新一次分项（文本文档 / PDF / 图片 OCR）
        if self.warm_hover {
            let stale = self
                .warm_detail_at
                .map(|t| t.elapsed() >= Duration::from_secs(2))
                .unwrap_or(true);
            if stale {
                self.warm_detail = services::warm_detail(&self.state, self.scope_path().as_deref()).ok();
                self.warm_detail_at = Some(Instant::now());
                dirty = true;
            }
        }

        // MWDC_QUICK=关键词：启动首帧直接进搜索结果页并填好词（仅用于截图核对）
        if let Some(keyword) = self.pending_quick.take() {
            let input = self.keyword_input.clone();
            input.update(cx, |input, cx| input.set_value(keyword.clone(), window, cx));
            self.open_search(keyword, 0, cx);
            dirty = true;
        }

        // MWDC_KEYWORD=关键词：启动首帧只在搜索框里放好词、不提交（模拟"打了字还没回车"），
        // 用来核对 4.0.15 之后输入不会再把当前页顶成搜索结果页
        if let Some(keyword) = self.pending_keyword.take() {
            let input = self.keyword_input.clone();
            input.update(cx, |input, cx| input.set_value(keyword.clone(), window, cx));
            dirty = true;
        }

        // MWDC_SEARCH=关键词：走一次与回车完全相同的提交（写历史 + 跳结果页），仅用于截图核对
        if let Some(keyword) = self.pending_search.take() {
            let input = self.keyword_input.clone();
            input.update(cx, |input, cx| input.set_value(keyword, window, cx));
            self.submit_search(cx);
            dirty = true;
        }

        for event in bus::drain() {
            match event {
                bus::Event::ScanStatus(_) => {
                    self.scan_state = services::get_scan_status(&self.state);
                    dirty = true;
                }
                bus::Event::FsChange { count, .. } => {
                    self.pending_refresh = Some(format!("{count} 个文件有变化"));
                    dirty = true;
                }
                bus::Event::RootScanDone { .. } => {
                    self.pending_refresh = Some("扫描完成".into());
                    dirty = true;
                }
                bus::Event::OpenQuickSearch => {
                    // 4.0.14：Ctrl+F1 不再弹浮层，改为唤出整窗 + 聚焦顶部搜索框
                    self.focus_search(window, cx);
                    dirty = true;
                }
                bus::Event::ShowMainWindow => {
                    // 托盘菜单“打开主界面”：把原生窗口恢复并置前。
                    // 托盘左键在 shell 侧已经直接调过一次，这里补上菜单项的路径。
                    crate::shell::show_main_window();
                    let _ = window;
                }
                bus::Event::Quit => {
                    // 托盘菜单“退出 MWDC”。
                    // 这里必须显式结束事件循环：main 返回后进程退出，托盘线程随之结束。
                    // （此前 Quit 落进了 `_ => {}`，点了退出没有任何反应。）
                    cx.quit();
                    return;
                }
                _ => {}
            }
        }

        // 主搜索框：4.0.15 起不再"输入即改页面"。
        // 老做法是打一个字就把当前页（比如「图片」分类）重载成一张"搜索结果"列表页，
        // 回车后再跳到双栏搜索页——同一个动作换两次页，看着像两个不同的搜索结果页。
        // 现在输入只留在输入框里，回车或点「文件搜索 / 全文搜索」才进搜索结果页；
        // 已经在搜索结果页上时，改词就地重算左右两栏（300ms 轮询天然带节流）。
        let typed = self.keyword_input.read(cx).value();
        if self.entry == Entry::Search && typed != self.keyword {
            self.keyword = typed.clone();
            self.quick_keyword = typed;
            self.run_quick_query();
            dirty = true;
        }

        // 整理页左栏搜索框：只过滤组清单的名称，输入即生效（同样借 300ms 轮询节流）
        if matches!(self.activity, Activity::Organize) {
            let typed = self.organize_input.read(cx).value();
            if typed != self.organize_filter {
                self.organize_filter = typed;
                dirty = true;
            }
            // MWDC_ORGANIZE_PICK=ver：加载完成后自动选中第一个版本组（仅用于截图核对）
            if self.organize_selected.is_none()
                && std::env::var("MWDC_ORGANIZE_PICK").map(|v| v == "ver") == Ok(true)
            {
                if let Some(group) = self.ver_groups.first() {
                    self.organize_selected = Some(group.key.clone());
                    dirty = true;
                }
            }
            // MWDC_ORGANIZE_FILTER=关键词：首帧把侧栏搜索框填好（仅用于截图核对）
            if self.organize_filter.is_empty() {
                if let Ok(kw) = std::env::var("MWDC_ORGANIZE_FILTER") {
                    if !kw.trim().is_empty() {
                        self.organize_filter = kw.clone();
                        let input = self.organize_input.clone();
                        input.update(cx, |input, cx| input.set_value(kw, window, cx));
                        dirty = true;
                    }
                }
            }
        }

        if let Some((_, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
                dirty = true;
            }
        }

        // 状态环数据：不管有没有脏标记，每 1.5s 都重查一次。
        // 以前只在 dirty 时查，扫描刚结束那一下若正好落在节流窗口里，
        // 环就会一直停在旧值（表现为“扫完了还是 0% 红”）。
        if self.status_at.elapsed() > Duration::from_millis(1500) {
            self.scan_state = services::get_scan_status(&self.state);
            let next_status = services::get_index_status(self.scope_path(), &self.state).ok();
            let next_ring = next_status.as_ref().map(|s| {
                (
                    s.scan_percent,
                    s.scanning,
                    s.warm_percent,
                    s.scope_percent,
                    s.scope_scanning,
                )
            });
            let old_ring = self.index_status.as_ref().map(|s| {
                (
                    s.scan_percent,
                    s.scanning,
                    s.warm_percent,
                    s.scope_percent,
                    s.scope_scanning,
                )
            });
            if next_ring != old_ring {
                dirty = true;
            }
            self.index_status = next_status;
            self.status_at = Instant::now();
        }

        if dirty {
            cx.notify();
        }
    }

    /// 搜索结果页的两栏查询：左栏按文件名、右栏按正文（全文索引）。
    /// 两栏共用一个上限配置 quickLimit（默认 30，5~500 可调）。
    fn run_quick_query(&mut self) {
        let keyword = self.quick_keyword.trim().to_string();
        if keyword.is_empty() {
            self.quick_results.clear();
            self.quick_hits.clear();
            self.quick_selected = 0;
            self.search_files_state.reset(0);
            self.search_hits_state.reset(0);
            return;
        }
        let limit = self.cfg_i64("quickLimit", 30).clamp(5, 500);
        let (from, to) = (None, None);
        let (items, _) = match services::search_files(
            keyword.clone(),
            1,
            limit,
            from,
            to,
            Some("time".into()),
            Some("desc".into()),
            &self.state,
        ) {
            Ok(page) => (page.items, page.total),
            Err(_) => (Vec::new(), 0),
        };
        self.quick_results = items;
        self.quick_hits = services::search_fulltext_files(keyword.clone(), Some(limit), &self.state)
            .unwrap_or_default()
            .into_iter()
            .map(|hit| (hit.file, hit.snippet))
            .collect();
        self.quick_selected = 0;
        self.search_files_state.reset(self.quick_results.len());
        self.search_hits_state.reset(self.quick_hits.len());
    }

    /// 进入搜索结果页：带关键词与期望的激活栏（0 文件 / 1 全文）。
    /// 两栏都会查，激活栏只决定"哪一栏是当前栏"（回车打开谁、哪栏高亮）。
    fn open_search(&mut self, keyword: String, mode: usize, cx: &mut Context<Self>) {
        let kw = keyword.trim().to_string();
        if kw.is_empty() {
            return;
        }
        // 历史：去重后插到最前，只留 100 条
        self.search_history.retain(|k| k != &kw);
        self.search_history.insert(0, kw.clone());
        self.search_history.truncate(100);
        let patch = serde_json::json!({ "searchHistory": self.search_history });
        if services::patch_config(patch, &self.state).is_ok() {
            self.config = services::get_config(&self.state);
        }
        // 前进后退栈记一笔，回退能回到原来那个界面
        if self.entry != Entry::Search {
            self.history.truncate(self.history_at + 1);
            self.history.push(self.entry.clone());
            self.history_at = self.history.len() - 1;
        }
        self.entry = Entry::Search;
        self.activity = Activity::Recent;
        self.quick_keyword = kw.clone();
        self.keyword = kw;
        self.quick_tab = mode.min(1);
        self.selected_id = None;
        self.detail = None;
        self.detail_visible = false;
        self.menu = None;
        self.run_quick_query();
        // 期望的那一栏没有结果、另一栏有，就自动落到有结果的那栏
        if self.quick_tab == 0 && self.quick_results.is_empty() && !self.quick_hits.is_empty() {
            self.quick_tab = 1;
        } else if self.quick_tab == 1 && self.quick_hits.is_empty() && !self.quick_results.is_empty()
        {
            self.quick_tab = 0;
        }
        self.reload(cx);
    }

    // ------------------------------------------------------------ 交互

    /// Ctrl+F1 / 标题栏搜索按钮：把整窗唤出并把焦点放进顶部搜索框（不再弹浮层）。
    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 全局热键触发时窗口可能在托盘、最小化或在别的程序后面，先恢复并置前
        crate::shell::show_main_window();
        let input = self.keyword_input.clone();
        // 保留上次输入：再次唤醒不是"重开一次空搜索"
        if self.entry == Entry::Search && !self.quick_keyword.trim().is_empty() {
            if input.read(cx).value() != self.quick_keyword {
                let kept = self.quick_keyword.clone();
                input.update(cx, |input, cx| input.set_value(kept, window, cx));
            }
        }
        self.focus_entity(&input, window, cx);
        cx.notify();
    }

    /// 标题栏两个搜索按钮：取搜索框里的词，进搜索结果页并激活对应一栏。
    fn search_from_box(&mut self, mode: usize, window: &mut Window, cx: &mut Context<Self>) {
        let kw = self.keyword_input.read(cx).value().trim().to_string();
        if !kw.is_empty() {
            self.open_search(kw, mode, cx);
        }
        // 焦点留在搜索框：点完按钮还能接着改词
        let input = self.keyword_input.clone();
        self.focus_entity(&input, window, cx);
    }

    fn focus_entity(
        &self,
        entity: &Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = entity.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn on_activity(&mut self, activity: Activity, cx: &mut Context<Self>) {
        self.activity = activity;
        let entry = match activity {
            Activity::Recent => Entry::Home,
            Activity::Roots => self
                .roots
                .iter()
                // 已移除（停用）的范围不再当作入口，否则点进去还停在刚删掉的目录上
                .find(|r| r.enabled)
                .map(|r| Entry::Folder(r.path.clone()))
                .unwrap_or(Entry::Settings("roots")),
            Activity::Software => self
                .sources
                .first()
                .map(|s| Entry::Software(s.code.clone()))
                .unwrap_or(Entry::Settings("sources")),
            Activity::Categories => self
                .categories
                .first()
                .map(|c| Entry::Category(c.id.clone()))
                // 一个分类都没有时不再退回首页：那样点了图标画面几乎没变化，
                // 看起来像"要点两次才进得去"。这里进一个空分类页，内容区给「新建分类」空态。
                .unwrap_or_else(|| Entry::Category(String::new())),
            Activity::Organize => Entry::OrganizeDuplicates,
            Activity::Settings => Entry::Settings("views"),
        };
        let same = self.entry == entry;
        self.navigate(entry, cx);
        // 目标是同一个 entry 时 navigate 会早退（不 notify），但活动栏切过去了，
        // 界面也得跟着重画，否则点分类图标看起来像没反应。
        if same {
            cx.notify();
        }
    }

    fn open_item(&mut self, item: &FileItem, cx: &mut Context<Self>) {
        if item.is_directory {
            self.navigate(Entry::Folder(item.current_path.clone()), cx);
        } else {
            let _ = services::open_file(item.current_path.clone());
        }
    }

    fn select_card(&mut self, item: &FileItem, window: &mut Window, cx: &mut Context<Self>) {
        // 双击判定：同一张卡片 400ms 内第二次点击视为双击
        let now = Instant::now();
        let double = self
            .last_click
            .map(|(id, at)| id == item.id && now.duration_since(at).as_millis() < 400)
            .unwrap_or(false);
        self.last_click = Some((item.id, now));

        self.menu = None;
        // 选中是单击的恒定动作，不提供开关
        self.selected_id = Some(item.id);

        // 单击只做一件事，且要先看总开关：
        //   未启用 → 只选中，不打开也不弹详情；
        //   启用 + open   → 打开文件/进入目录，详情抽屉一律收起（不响应）；
        //   启用 + detail → 只弹详情抽屉。
        let enabled = self.cfg_bool("singleClickEnabled", true);
        let action = self.cfg_str("singleClickAction", "detail");
        let single_open = enabled && action == "open";
        let single_detail = enabled && !single_open;
        let double_open = self.cfg_bool("doubleClickOpen", true);

        if single_open {
            self.open_item(item, cx);
        }
        if single_detail {
            // 详情取不到就别弹空抽屉：抽屉只在真的有内容时打开
            self.detail = services::get_file_detail(item.id, &self.state).ok().flatten();
            self.detail_visible = self.detail.is_some();
        } else {
            // 单击不做"详情"时抽屉不响应，避免上一个文件的详情还挂在那儿
            self.detail_visible = false;
            self.detail = None;
        }
        cx.notify();

        if double && double_open && !single_open {
            self.open_item(item, cx);
        }
        let _ = window;
    }

    fn open_menu(&mut self, item: &FileItem, x: f32, y: f32, cx: &mut Context<Self>) {
        self.selected_id = Some(item.id);
        let mut items: Vec<(String, MenuAction)> = vec![
            ("打开".into(), MenuAction::Open),
            ("打开所在位置".into(), MenuAction::Reveal),
            ("查看详情".into(), MenuAction::Detail),
            ("复制文件路径".into(), MenuAction::CopyPath),
            ("移动到…".into(), MenuAction::MoveTo),
            ("复制到…".into(), MenuAction::CopyTo),
        ];
        if !self.categories.is_empty() {
            items.push(("加入到分类…".into(), MenuAction::AddToCategory));
        }
        // 「加入分类」必须有对称的出口，否则分类只进不出，只能靠删分类解套。
        // 这里只放一条入口、把选择交给对话框：分类数量没有上限，菜单项不能随分类数增长
        // （曾经按归属逐条枚举"从「X」中移除"，分类一多菜单就撑爆）。
        if !services::categories_of_file(item.id, &self.state).is_empty() {
            items.push(("从分类中移除…".into(), MenuAction::RemoveFromCategories));
        }
        items.push(("重命名".into(), MenuAction::Rename));
        items.push(("刷新此文件信息".into(), MenuAction::RefreshFile));
        items.push(("删除到回收站".into(), MenuAction::Delete));
        self.menu = Some((x, y, items));
        cx.notify();
    }

    fn open_category_menu(&mut self, id: String, name: String, x: f32, y: f32, cx: &mut Context<Self>) {
        self.menu = Some((
            x,
            y,
            vec![
                ("重命名分类".into(), MenuAction::RenameCategory(id.clone())),
                ("删除分类".into(), MenuAction::DeleteCategory(id)),
            ],
        ));
        let _ = name;
        cx.notify();
    }

    /// 指定目录里右键某个扫描范围：只提供"移除该扫描范围"
    fn open_root_menu(&mut self, path: String, name: String, x: f32, y: f32, cx: &mut Context<Self>) {
        let _ = name;
        self.menu = Some((
            x,
            y,
            vec![("移除该扫描范围".into(), MenuAction::RemoveRoot(path))],
        ));
        cx.notify();
    }

    fn run_menu_action(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        cx.notify();

        match action {
            MenuAction::RenameCategory(id) => {
                let name = self
                    .categories
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.open_text_dialog(DialogKind::RenameCategory(id), name, window, cx);
                return;
            }
            MenuAction::DeleteCategory(id) => {
                let name = self
                    .categories
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.dialog = Some(Dialog::DeleteCategory { id, name });
                cx.notify();
                return;
            }
            MenuAction::RemoveRoot(path) => {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                self.dialog = Some(Dialog::DeleteRoot { path, name });
                cx.notify();
                return;
            }
            _ => {}
        }

        let Some(id) = self.selected_id else { return };
        let Some(item) = self.items.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        match action {
            MenuAction::Open => self.open_item(&item, cx),
            MenuAction::Reveal => {
                let _ = services::open_folder(item.current_path.clone());
            }
            MenuAction::Detail => {
                // 取不到详情就别把抽屉拉开：以前无条件 detail_visible = true，
                // 详情查询失败时会弹一个空抽屉，看着像界面坏了
                match services::get_file_detail(id, &self.state).ok().flatten() {
                    Some(info) => {
                        self.detail = Some(info);
                        self.detail_visible = true;
                    }
                    None => {
                        self.detail = None;
                        self.detail_visible = false;
                        self.toast = Some(("没取到该文件的详情".into(), Instant::now()));
                    }
                }
            }
            MenuAction::CopyPath => {
                let text = services::copy_file_path(item.current_path.clone());
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.toast = Some(("路径已复制".into(), Instant::now()));
            }
            MenuAction::AddToCategory => {
                self.dialog = Some(Dialog::AddToCategory {
                    id,
                    name: item.file_name.clone(),
                });
            }
            MenuAction::RemoveFromCategories => {
                let owned = services::categories_of_file(id, &self.state);
                if owned.is_empty() {
                    self.toast = Some(("该文件不在任何分类里".into(), Instant::now()));
                } else {
                    self.dialog = Some(Dialog::RemoveFromCategory {
                        id,
                        name: item.file_name.clone(),
                        owned,
                    });
                }
                cx.notify();
                return;
            }
            MenuAction::MoveTo | MenuAction::CopyTo => {
                let moving = matches!(action, MenuAction::MoveTo);
                self.transfer_to_picked_dir(vec![id], moving, cx);
                return;
            }
            MenuAction::Rename => {
                self.open_text_dialog(DialogKind::Rename(id), item.file_name.clone(), window, cx);
                return;
            }
            MenuAction::Delete => {
                self.dialog = Some(Dialog::DeleteFile {
                    id,
                    name: item.file_name.clone(),
                });
            }
            MenuAction::RefreshFile => {
                if let Some(parent) = std::path::Path::new(&item.current_path).parent() {
                    let _ = services::refresh_folder(
                        parent.to_string_lossy().to_string(),
                        &self.state,
                    );
                    self.reload(cx);
                    self.toast = Some(("已刷新该文件信息".into(), Instant::now()));
                }
            }
            MenuAction::RenameCategory(_) | MenuAction::DeleteCategory(_) | MenuAction::RemoveRoot(_) => {}
        }
        cx.notify();
    }

    /// 移动到 / 复制到：弹出的就是 Windows 自己的文件夹选择框（选完点“确定”即执行），
    /// 做完刷新当前所在目录，用的就是 MWDC 现在这一套刷新链路。
    fn transfer_to_picked_dir(&mut self, ids: Vec<i64>, moving: bool, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let title = if moving {
            "选择要移动到的文件夹"
        } else {
            "选择要复制到的文件夹"
        };
        let picked = rfd::FileDialog::new().set_title(title).pick_folder();
        let Some(dir) = picked else {
            self.toast = Some(("已取消".into(), Instant::now()));
            cx.notify();
            return;
        };
        let target = dir.to_string_lossy().to_string();
        let result = if moving {
            services::move_items(ids.clone(), target.clone(), &self.state)
        } else {
            services::copy_items(ids.clone(), target.clone(), &self.state)
        };
        match result {
            Ok(n) => {
                let verb = if moving { "移动" } else { "复制" };
                self.toast = Some((
                    format!("已{verb} {n} 项到 {}", short_dir(&target)),
                    Instant::now(),
                ));
                // 目录变了：树缓存和分类计数都可能过期，重新取一遍再刷当前列表
                self.refresh_meta(cx);
                self.reload(cx);
            }
            Err(e) => {
                self.toast = Some((format!("操作失败：{e}"), Instant::now()));
                cx.notify();
            }
        }
    }

    /// 把内容区拖过来的文件移动到左侧树上的目标目录（拖到节点上松手时触发），
    /// 完成后刷新当前所在目录，行为与右键「移动到…」一致。
    fn move_drag_into(&mut self, ids: Vec<i64>, target: String, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.drop_hover = None;
        match services::move_items(ids, target.clone(), &self.state) {
            Ok(n) => {
                self.toast = Some((
                    format!("已移动 {n} 项到 {}", short_dir(&target)),
                    Instant::now(),
                ));
                self.selected_id = None;
                self.detail = None;
                self.refresh_meta(cx);
                self.reload(cx);
            }
            Err(e) => {
                self.toast = Some((format!("移动失败：{e}"), Instant::now()));
                cx.notify();
            }
        }
    }

    fn open_text_dialog(
        &mut self,
        kind: DialogKind,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = match kind {
            DialogKind::Rename(_) => "新的文件名（含扩展名）",
            DialogKind::NewCategory => "分类名称，例如：项目资料",
            DialogKind::RenameCategory(_) => "分类名称",
            DialogKind::Hotkey => "例如 Ctrl+F1 / Ctrl+Shift+Space",
        };
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        input.update(cx, |input, cx| input.set_value(value, window, cx));

        self.dialog = Some(match kind {
            DialogKind::Rename(id) => Dialog::Rename {
                id,
                input: input.clone(),
                error: None,
            },
            DialogKind::NewCategory => Dialog::NewCategory {
                input: input.clone(),
                error: None,
            },
            DialogKind::RenameCategory(id) => Dialog::RenameCategory {
                id,
                input: input.clone(),
                error: None,
            },
            DialogKind::Hotkey => Dialog::Hotkey {
                input: input.clone(),
                error: None,
            },
        });
        self.focus_entity(&input, window, cx);
        cx.notify();
    }

    /// 添加软件来源：只问两件事——软件叫什么、它的文件存在哪个磁盘目录。
    /// 软件安装在哪不问（装在哪不影响能不能看到文件），后端也不存安装路径。
    fn open_add_software_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input = cx.new(|cx| TextInput::new("软件名称，例如：钉钉", cx));
        let path_input = cx.new(|cx| TextInput::new("文件存储目录，例如 D:\\DingTalk", cx));
        // 两个输入框里回车都等于点「添加并加入扫描范围」：鼠标点按钮在 gpui 0.3 的
        // 遮罩层下容易丢命中，键盘这条路要保证通
        self.software_subs.clear();
        for entity in [&name_input, &path_input] {
            let sub = cx.subscribe(entity, |this, _input, _event: &InputSubmitted, cx| {
                this.submit_add_software(cx)
            });
            self.software_subs.push(sub);
        }
        self.dialog = Some(Dialog::AddSoftware {
            name_input: name_input.clone(),
            path_input,
            error: None,
        });
        self.focus_entity(&name_input, window, cx);
        cx.notify();
    }

    /// 提交「添加软件来源」：成功关框、失败留在框里显示原因。不依赖 Window，
    /// 因为按钮点击（有 window）和输入框回车（没有 window）两条路都走这里。
    fn submit_add_software(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::AddSoftware {
            name_input,
            path_input,
            ..
        }) = &self.dialog
        else {
            return;
        };
        let name = name_input.read(cx).value().trim().to_string();
        let path = path_input.read(cx).value().trim().to_string();
        let (name_input, path_input) = (name_input.clone(), path_input.clone());
        match services::add_software_source(name.clone(), path, &self.state) {
            Ok(list) => {
                self.sources = list.clone();
                self.dialog = None;
                // 加进去了但条数是 0 的时候，用户会以为"添加失败"，这里直接把原因说出来
                let mut note = String::new();
                if let Some(row) = list.iter().find(|r| r.name == name) {
                    match services::get_source_files(
                        row.code.clone(),
                        Some(1),
                        Some(1),
                        None,
                        None,
                        None,
                        None,
                        String::new(),
                        &self.state,
                    ) {
                        Ok(page) if page.total > 0 => {
                            note = format!("，已索引 {} 个文件", page.total)
                        }
                        Ok(_) => {
                            note = "，但这个目录下暂时没有受管类型的文件（可到「设置 → 文件类型」放宽勾选）"
                                .to_string()
                        }
                        Err(_) => {}
                    }
                }
                self.toast = Some((
                    format!("已添加软件来源「{name}」{note}"),
                    Instant::now(),
                ));
                self.refresh_meta(cx);
            }
            Err(e) => {
                self.dialog = Some(Dialog::AddSoftware {
                    name_input,
                    path_input,
                    error: Some(e),
                });
                cx.notify();
            }
        }
    }

    /// 添加软件对话框里点「选择文件夹…」：走系统原生目录选择框，选完写回路径输入框。
    fn pick_software_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match services::pick_directory() {
            Ok(Some(path)) => {
                if let Some(Dialog::AddSoftware { path_input, .. }) = &self.dialog {
                    let input = path_input.clone();
                    input.update(cx, |input, cx| input.set_value(path, window, cx));
                }
                cx.notify();
            }
            Ok(None) => {}
            Err(e) => {
                self.toast = Some((format!("选择目录失败：{e}"), Instant::now()));
                cx.notify();
            }
        }
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 「添加软件来源」必须先于 take 处理：submit_add_software 要从 self.dialog 读两个输入框，
        // 一旦先 take 掉，它拿不到输入框就直接 return——表现就是点按钮后框关了、什么也没加。
        if matches!(self.dialog, Some(Dialog::AddSoftware { .. })) {
            self.submit_add_software(cx);
            return;
        }
        let Some(dialog) = self.dialog.take() else { return };
        match dialog {
            Dialog::Rename { id, input, .. } => {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    self.dialog = Some(Dialog::Rename {
                        id,
                        input,
                        error: Some("文件名不能为空".into()),
                    });
                } else {
                    match services::rename_item(id, name, &self.state) {
                        Ok(_) => {
                            self.toast = Some(("已重命名".into(), Instant::now()));
                            self.detail = services::get_file_detail(id, &self.state).ok().flatten();
                            self.reload(cx);
                        }
                        Err(e) => {
                            self.toast = Some((format!("重命名失败：{e}"), Instant::now()));
                        }
                    }
                }
            }
            Dialog::DeleteFile { id, name } => match services::delete_items(vec![id], &self.state) {
                Ok(n) => {
                    self.toast = Some((format!("已删除 {n} 项到回收站：{name}"), Instant::now()));
                    self.selected_id = None;
                    self.detail = None;
                    self.reload(cx);
                }
                Err(e) => self.toast = Some((format!("删除失败：{e}"), Instant::now())),
            },
            Dialog::DeleteCategory { id, name } => {
                match services::delete_category(id.clone(), &self.state) {
                    Ok(_) => {
                        self.toast = Some((format!("已删除分类：{name}"), Instant::now()));
                        self.refresh_meta(cx);
                        if matches!(&self.entry, Entry::Category(c) if *c == id) {
                            self.navigate(Entry::Home, cx);
                        }
                    }
                    Err(e) => self.toast = Some((format!("删除分类失败：{e}"), Instant::now())),
                }
            }
            Dialog::DeleteRoot { path, name } => {
                match services::remove_scan_root(path.clone(), &self.state) {
                    Ok(_) => {
                        self.toast = Some((
                            format!("已移除扫描范围：{name}（磁盘文件未删除）"),
                            Instant::now(),
                        ));
                        // 当前正好停在这个范围里，就退回首页
                        let inside = matches!(&self.entry, Entry::Folder(p) | Entry::Drive(p)
                            if p.to_lowercase().starts_with(&path.to_lowercase()));
                        // 左侧文件夹树如果还挂在这个范围上，一并清掉，避免树指向已移除目录
                        let tree_inside = self
                            .tree_root
                            .as_deref()
                            .map(|t| t.to_lowercase().starts_with(&path.to_lowercase()))
                            .unwrap_or(false);
                        if tree_inside {
                            self.tree_root = None;
                            self.tree_for = None;
                            self.tree_expanded.clear();
                            self.tree_children.clear();
                        }
                        self.refresh_meta(cx);
                        if inside {
                            self.navigate(Entry::Home, cx);
                        } else {
                            self.reload(cx);
                        }
                    }
                    Err(e) => self.toast = Some((format!("移除失败：{e}"), Instant::now())),
                }
            }
            Dialog::NewCategory { input, .. } => {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    self.dialog = Some(Dialog::NewCategory {
                        input,
                        error: Some("分类名称不能为空".into()),
                    });
                } else {
                    let result = services::create_category(
                        CategoryInput {
                            id: None,
                            name: name.clone(),
                            icon: None,
                            description: None,
                            color: None,
                            sort_order: None,
                            move_files: Some(false),
                            target_path: None,
                        },
                        &self.state,
                    );
                    match result {
                        Ok(category) => {
                            self.toast = Some((format!("已新建分类：{name}"), Instant::now()));
                            self.refresh_meta(cx);
                            self.navigate(Entry::Category(category.id), cx);
                        }
                        Err(e) => self.toast = Some((format!("新建分类失败：{e}"), Instant::now())),
                    }
                }
            }
            Dialog::RenameCategory { id, input, .. } => {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    self.dialog = Some(Dialog::RenameCategory {
                        id,
                        input,
                        error: Some("分类名称不能为空".into()),
                    });
                } else {
                    let existing = self.categories.iter().find(|c| c.id == id).cloned();
                    let result = existing.map(|c| {
                        services::update_category(
                            CategoryInput {
                                id: Some(c.id.clone()),
                                name: name.clone(),
                                icon: Some(c.icon.clone()),
                                description: Some(c.description.clone()),
                                color: Some(c.color.clone()),
                                sort_order: Some(c.sort_order),
                                move_files: Some(c.move_files),
                                target_path: c.target_path.clone(),
                            },
                            &self.state,
                        )
                    });
                    match result {
                        Some(Ok(_)) => {
                            self.toast = Some(("分类已改名".into(), Instant::now()));
                            self.refresh_meta(cx);
                        }
                        Some(Err(e)) => {
                            self.toast = Some((format!("改名失败：{e}"), Instant::now()))
                        }
                        None => {}
                    }
                }
            }
            Dialog::Hotkey { input, .. } => {
                let value = input.read(cx).value().trim().to_string();
                match services::set_quick_hotkey(value.clone(), &self.state) {
                    Ok(_) => {
                        self.config = services::get_config(&self.state);
                        self.toast = Some((format!("快捷键已改为 {value}"), Instant::now()));
                    }
                    Err(e) => {
                        self.dialog = Some(Dialog::Hotkey {
                            input,
                            error: Some(e),
                        });
                    }
                }
            }
            Dialog::AddToCategory { id, .. } => {
                // 这里只在选择具体分类后才会进到 confirm，实际选择走 pick_category
                let _ = id;
            }
            Dialog::RemoveFromCategory { .. } => {
                // 同上：实际动作发生在点某一行（或"全部移出"）时
            }
            Dialog::AddSoftware { .. } => {
                // 不会走到这里：函数开头已经对 AddSoftware 提前处理（见上方注释）
            }
            Dialog::Context { .. } => {
                // 上下文弹框没有"确定"，Enter 等同于关闭
                self.dialog = None;
            }
        }
        let _ = window;
        cx.notify();
    }

    fn pick_category(&mut self, file_id: i64, category: String, cx: &mut Context<Self>) {
        match services::add_files_to_category(vec![file_id], category, &self.state) {
            Ok(n) => self.toast = Some((format!("已加入分类（{n} 项）"), Instant::now())),
            Err(e) => self.toast = Some((format!("加入分类失败：{e}"), Instant::now())),
        }
        self.dialog = None;
        self.after_category_change(cx);
    }

    /// 把一个文件从指定分类里移除：只解除归属（File_Category_Relation 一行），
    /// 索引记录与磁盘文件都不动，所以不需要二次确认，直接做 + 提示即可。
    fn remove_from_category(
        &mut self,
        file_id: i64,
        category: String,
        category_name: String,
        cx: &mut Context<Self>,
    ) {
        match services::remove_files_from_category(vec![file_id], category, &self.state) {
            Ok(n) if n > 0 => self.toast = Some((
                format!("已从「{category_name}」移除，文件本身没动"),
                Instant::now(),
            )),
            Ok(_) => self.toast = Some((
                format!("这份文件本来就不在「{category_name}」里"),
                Instant::now(),
            )),
            Err(e) => {
                self.toast = Some((format!("移除失败：{e}"), Instant::now()));
                cx.notify();
                return;
            }
        }
        self.after_category_change(cx);
    }

    /// 对话框里的"移出某一个分类"：不关对话框，移除后按最新归属重生成列表，
    /// 移空了才关。这样一次能连着清掉好几个分类，不用反复右键。
    fn remove_in_category_dialog(
        &mut self,
        file_id: i64,
        category: String,
        category_name: String,
        file_name: String,
        cx: &mut Context<Self>,
    ) {
        match services::remove_files_from_category(vec![file_id], category, &self.state) {
            Ok(n) if n > 0 => self.toast = Some((
                format!("已从「{category_name}」移除，文件本身没动"),
                Instant::now(),
            )),
            Ok(_) => self.toast = Some((
                format!("这份文件本来就不在「{category_name}」里"),
                Instant::now(),
            )),
            Err(e) => {
                self.toast = Some((format!("移除失败：{e}"), Instant::now()));
                cx.notify();
                return;
            }
        }
        let owned = services::categories_of_file(file_id, &self.state);
        if owned.is_empty() {
            self.dialog = None;
        } else {
            self.dialog = Some(Dialog::RemoveFromCategory {
                id: file_id,
                name: file_name,
                owned,
            });
        }
        // 这里不走 after_category_change：它会把 selected_id 清掉，
        // 而对话框在多次移除之间要保持同一个 file_id。
        self.refresh_meta(cx);
        self.reload(cx);
        if self.detail.as_ref().map(|d| d.id) == Some(file_id) {
            match services::get_file_detail(file_id, &self.state).ok().flatten() {
                Some(info) => self.detail = Some(info),
                None => {
                    self.detail = None;
                    self.detail_visible = false;
                }
            }
        }
        cx.notify();
    }

    /// 一次性把该文件从它所属的全部分类里移出（对话框里的"全部移出"）。
    fn clear_categories_of_file(&mut self, file_id: i64, file_name: String, cx: &mut Context<Self>) {
        let all = services::categories_of_file(file_id, &self.state);
        if all.is_empty() {
            self.dialog = None;
            self.toast = Some(("该文件不在任何分类里".into(), Instant::now()));
            cx.notify();
            return;
        }
        let mut done = 0usize;
        let mut failed: Option<String> = None;
        for (cid, _) in &all {
            match services::remove_files_from_category(vec![file_id], cid.clone(), &self.state) {
                Ok(n) => done += n,
                Err(e) => failed = Some(e),
            }
        }
        self.dialog = None;
        match failed {
            None => {
                self.toast = Some((
                    format!("把「{file_name}」从 {done} 个分类里移出了，文件本身没动"),
                    Instant::now(),
                ))
            }
            Some(e) => self.toast = Some((format!("部分移除失败：{e}"), Instant::now())),
        }
        self.after_category_change(cx);
    }

    /// 分类归属变了之后：分类计数、当前列表（可能就在这个分类页里）、详情抽屉都要跟上。
    /// 抽屉里显示的文件如果已经不在当前分类，留着就是个自相矛盾的面板，直接收起。
    fn after_category_change(&mut self, cx: &mut Context<Self>) {
        self.refresh_meta(cx);
        self.reload(cx);
        self.detail = None;
        self.detail_visible = false;
        self.selected_id = None;
        cx.notify();
    }

    fn refresh_current(&mut self, cx: &mut Context<Self>) {
        match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => {
                let _ = services::refresh_folder(p.clone(), &self.state);
            }
            Entry::Software(code) => {
                let _ = services::scan_software_source(code.clone(), &self.state);
            }
            _ => {}
        }
        self.organize_loaded = false;
        self.reload(cx);
        self.toast = Some(("已刷新".into(), Instant::now()));
        cx.notify();
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        match services::start_scan(&self.state) {
            Ok(_) => {
                self.scan_state = services::get_scan_status(&self.state);
                self.toast = Some(("已开始扫描".into(), Instant::now()));
            }
            Err(e) => self.toast = Some((format!("扫描失败：{e}"), Instant::now())),
        }
        cx.notify();
    }

    fn set_theme(&mut self, mode: &str, cx: &mut Context<Self>) {
        // 主题键统一写 theme（老的 themeMode 只在读取时兜底，避免两份值打架）
        let patch = serde_json::json!({ "theme": mode });
        let _ = services::patch_config(patch, &self.state);
        self.config = services::get_config(&self.state);
        self.theme = match mode {
            "dark" => Theme::dark(),
            "system" => Theme::for_dark(matches!(
                cx.window_appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            )),
            _ => Theme::light(),
        };
        if let Some((_, at)) = &self.toast {
            let _ = at;
        }
        self.toast = Some((format!("主题：{}", match mode {
            "dark" => "暗色",
            "system" => "跟随系统",
            _ => "浅色",
        }), Instant::now()));
        cx.notify();
    }

    fn set_date_filter(&mut self, filter: DateFilter, cx: &mut Context<Self>) {
        if self.date_filter == filter {
            return;
        }
        self.date_filter = filter;
        // 时间范围变了，这一页里出现的类型也跟着变，胶囊回到「全部」
        self.chip_type = "all".into();
        self.reload(cx);
    }

    fn toggle_sort(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.sort_key == key {
            self.sort_order = if self.sort_order == "asc" { "desc".into() } else { "asc".into() };
        } else {
            self.sort_key = key.to_string();
            self.sort_order = if key == "name" { "asc".into() } else { "desc".into() };
        }
        self.reload(cx);
    }

    fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        if let Err(error) = services::patch_config(
            serde_json::json!({ "defaultView": mode.key() }),
            &self.state,
        ) {
            self.toast = Some((format!("保存失败：{error}"), Instant::now()));
        } else {
            self.config = services::get_config(&self.state);
            self.view_mode = mode;
            self.rows_cols = 0;
            self.list_state.reset(0);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ 顶部标题

    fn page_title(&self) -> String {
        match &self.entry {
            Entry::Home => "首页".into(),
            Entry::Recent => "最近访问".into(),
            Entry::All => "全部文件".into(),
            Entry::Search => "搜索结果".into(),
            Entry::Type(t) => format!("类型：{}", type_label(t)),
            Entry::Folder(p) | Entry::Drive(p) => std::path::Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.clone()),
            Entry::Software(code) => self
                .sources
                .iter()
                .find(|s| &s.code == code)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| code.clone()),
            Entry::Category(id) => self
                .categories
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "自定义分类".into()),
            Entry::OrganizeDuplicates => "重复关联文件".into(),
            Entry::OrganizeVersions => "版本迭代".into(),
            Entry::Settings(_) => "设置".into(),
            Entry::Hotkeys => "快捷键".into(),
        }
    }

    /// 当前所在目录归属哪个手动扫描范围，返回 (根路径, 根目录名)。
    /// 标题栏用它显示"扫描范围根目录"，并在后面挂一个移除按钮。
    /// 嵌套范围时取最长匹配，避免落到外层目录。
    fn current_root(&self) -> Option<(String, String)> {
        let path = match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => p.clone(),
            _ => return None,
        };
        let lowered = path.to_lowercase();
        let mut best: Option<&crate::models::ScanRoot> = None;
        for root in &self.roots {
            if root.path.is_empty() || !lowered.starts_with(&root.path.to_lowercase()) {
                continue;
            }
            if best
                .map(|b| root.path.len() > b.path.len())
                .unwrap_or(true)
            {
                best = Some(root);
            }
        }
        best.map(|root| {
            let name = std::path::Path::new(&root.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| root.path.clone());
            (root.path.clone(), name)
        })
    }

    fn page_desc(&self) -> String {
        // 有搜索词时，标题直接写明“这是搜索结果”，避免看起来像列表没反应
        let kw = self.keyword.trim();
        if !kw.is_empty() && !matches!(self.entry, Entry::Settings(_) | Entry::Hotkeys) {
            return format!("搜索“{kw}”");
        }
        match &self.entry {
            Entry::Home => "最近创建与修改的文件，按日期分组".into(),
            Entry::Recent => "你最近打开过的文件".into(),
            Entry::All => "索引内全部文件".into(),
            Entry::Search => "左栏文件名命中，右栏正文命中".into(),
            Entry::Type(_) => "按文件类型筛选".into(),
            Entry::Folder(p) | Entry::Drive(p) => p.clone(),
            Entry::Software(_) => "该软件的文件存储目录".into(),
            Entry::Category(_) => "右键某个文件可选「从本分类中移除」，只解除归类，不动磁盘文件".into(),
            Entry::OrganizeDuplicates => "内容一致或版本迭代的文件组".into(),
            Entry::OrganizeVersions => "同名不同版本的文件".into(),
            Entry::Settings(_) => "每项配置各自独立成页".into(),
            Entry::Hotkeys => "全局快速搜索的组合键".into(),
        }
    }

    // ------------------------------------------------------------ 渲染：顶栏

    /// 自绘标题栏（VS Code 口径）：系统标题栏已隐藏，这一行就是窗口最顶部。
    /// 左：logo + 软件名 → 前进/后退/上一级 → 搜索框；中间空白整条可拖动（双击最大化）；
    /// 右：最小化/最大化(还原)/关闭（交给系统按 window_control_area 命中处理，不自己实现）。
    /// 原来的"N 项 / 视图切换 / 刷新 / 扫描"已下沉到内容区 head 行，避免多出一条工具条。
    fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let search_bg = if theme.dark { gpui::rgb(0x464646) } else { theme.surface };
        let can_back = self.history_at > 0;
        let can_forward = self.history_at + 1 < self.history.len();
        // 能不能"上一级"：只有进到具体目录/分类/软件里才有意义
        let can_up = matches!(
            &self.entry,
            Entry::Folder(p) | Entry::Drive(p) if std::path::Path::new(p).parent().is_some()
        );
        let maximized = window.is_maximized();

        // 注意：gap / margin / 父容器 padding 都会变成"没有归属元素"的空白，
        // 系统 NCHITTEST 只认 window_control_area 覆盖到的区域，那些空白就拖不动窗体。
        // 所以这条标题栏一律 gap 0，间距改由「拖动区自己的 padding」或 6px 拖动占位块提供，
        // 让整条顶栏除了输入框和按钮，其余像素都落在某个 Drag 区里。
        div()
            .flex()
            .items_center()
            .gap(px(0.0))
            .h(px(font::s(44.0)))
            .flex_shrink(0.0)
            .bg(theme.chrome)
            // 左：logo + 软件名（这一小块也当拖动区，按住 logo 也能拖窗）
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h_full()
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .flex_shrink_0()
                    .id("titlebar-brand")
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        gpui::img(self.logo.clone())
                            .w(px(20.0))
                            .h(px(font::s(20.0)))
                            .rounded(px(5.0)),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_3)
                            .whitespace_nowrap()
                            .child("MWDC"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(widgets::icon_button(
                        icons::g::BACK,
                        28.0,
                        theme,
                        can_back,
                        "后退",
                        cx.listener(|this, _, _, cx| this.go_back(cx)),
                    ))
                    .child(widgets::icon_button(
                        icons::g::FORWARD,
                        28.0,
                        theme,
                        can_forward,
                        "前进",
                        cx.listener(|this, _, _, cx| this.go_forward(cx)),
                    ))
                    .child(widgets::icon_button(
                        icons::g::UP,
                        28.0,
                        theme,
                        can_up,
                        "上一级",
                        cx.listener(|this, _, _, cx| this.go_up(cx)),
                    )),
            )
            // 中：搜索框与 Ctrl+F1 作为一组水平居中，两侧留白仍可拖动窗口
            .child(
                div()
                    .id("titlebar-drag-left")
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    // 左侧 6px 与导航按钮组的间距；右侧 238px 是让搜索组落在内容区中线的余白
                    // —— 两者都做成 padding（区域归本元素），这样 244px 空白也能拖窗
                    .pl(px(6.0))
                    .pr(px(244.0))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                // 搜索框：标题栏这一条里水平居中（不靠左，也不下沉到内容区）
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(font::s(32.0)))
                    .px(px(9.0))
                    .w(px(font::s(520.0)))
                    .min_w(px(140.0))
                    .rounded(px(radius::SM))
                    .bg(search_bg)
                    .border_1()
                    .border_color(if theme.dark { theme.line_strong } else { theme.line })
                    .hover(move |s| s.bg(search_bg).border_color(theme.line_strong))
                    .child(icons::icon(icons::g::SEARCH, 15.0, theme.text_2))
                    .child(div().flex_1().min_w(px(0.0)).child(self.keyword_input.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child("回车搜索"),
                    )
                    .child(if self.keyword.is_empty() {
                        div().into_any_element()
                    } else {
                        widgets::icon_button(
                            icons::g::CLOSE,
                            18.0,
                            theme,
                            true,
                            "清空搜索",
                            cx.listener(|this, _, window, cx| {
                                let input = this.keyword_input.clone();
                                input.update(cx, |input, cx| input.clear(window, cx));
                                this.keyword.clear();
                                // 在搜索结果页上清空 = 把两栏清空；在别的页上清空只清框，不动页面
                                if this.entry == Entry::Search {
                                    this.quick_keyword.clear();
                                    this.run_quick_query();
                                }
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                    }),
            )
            // 搜索框与 Ctrl+F1 之间 6px：本身是空白，交给一个透明拖动块，别留成拖不动的缝
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                // 4.0.14：搜索框后面两个按钮「文件搜索 / 全文搜索」，
                // 点哪一栏就进搜索结果页并激活那一栏（取代原来的 Ctrl+F1 浮层按钮）
                div()
                    .id("titlebar-search-modes")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child({
                        let on_search_page = self.entry == Entry::Search;
                        let active = on_search_page && self.quick_tab == 0;
                        search_mode_button(theme, icons::g::PAGE, "文件搜索", active, "按文件名搜索（Ctrl+F1 唤出并聚焦搜索框）", cx.listener(|this, _, window, cx| {
                            this.search_from_box(0, window, cx);
                        }))
                    })
                    .child({
                        let on_search_page = self.entry == Entry::Search;
                        let active = on_search_page && self.quick_tab == 1;
                        search_mode_button(theme, icons::g::SEARCH, "全文搜索", active, "按文件正文搜索（需先建立全文索引）", cx.listener(|this, _, window, cx| {
                            this.search_from_box(1, window, cx);
                        }))
                    }),
            )
            .child(
                div()
                    .id("titlebar-drag-right")
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    // 两侧各 6px 间距，用 padding 顶替 gap，空白也能拖窗
                    .pl(px(6.0))
                    .pr(px(6.0))
                    .window_control_area(WindowControlArea::Drag),
            )
            // 中：空白拖动区 + 双击最大化
            .child(self.window_button(
                WindowControlArea::Min,
                icons::g::WIN_MIN,
                false,
                theme,
            ))
            .child(self.window_button(
                WindowControlArea::Max,
                if maximized {
                    icons::g::WIN_RESTORE
                } else {
                    icons::g::WIN_MAX
                },
                false,
                theme,
            ))
            .child(self.window_button(
                WindowControlArea::Close,
                icons::g::WIN_CLOSE,
                true,
                theme,
            ))
    }

    /// 标题栏右侧的窗口按钮：按下/最小化/最大化/关闭全部交给系统（HTMINBUTTON 等），
    /// 这里只负责画命中区域和 hover 配色（关闭按钮 hover 变红是 Win11 的口径）。
    fn window_button(
        &self,
        area: WindowControlArea,
        glyph: &'static str,
        danger: bool,
        theme: Theme,
    ) -> impl IntoElement {
        let tip_text = match area {
            WindowControlArea::Min => "最小化",
            WindowControlArea::Max => "最大化 / 还原",
            WindowControlArea::Close => "关闭",
            _ => "",
        };
        div()
            .id(SharedString::from(format!("winbtn-{glyph}")))
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.0))
            .h(px(font::s(38.0)))
            .flex_shrink_0()
            .font_family(icons::ICON_FONT)
            .text_size(px(10.0))
            .text_color(theme.text_3)
            .cursor_pointer()
            .tooltip(widgets::tip(SharedString::from(tip_text), theme))
            .hover(move |s| {
                if danger {
                    s.bg(theme.danger).text_color(theme.on_brand)
                } else {
                    s.bg(theme.surface_hover).text_color(theme.text_1)
                }
            })
            .window_control_area(area)
            .child(glyph)
    }

    /// 内容区 head 右侧的动作组：视图切换 / 刷新 / 扫描（从原顶栏下沉过来）
    fn render_view_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let busy = self.scan_state.status == "running";
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0()
            .when(self.view_mode != ViewMode::Waterfall, |bar| {
                bar.child(
                    // 视图切换：图标分段，选中段白底 + 描边
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .p(px(2.0))
                        .rounded(px(radius::MD))
                        .bg(theme.surface_4)
                        .children(ViewMode::explorer_views().into_iter().map(|mode| {
                            let active = self.view_mode == mode;
                            let theme = self.theme;
                            div()
                                .id(SharedString::from(format!("view-seg-{}", mode.label())))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(28.0))
                                .h(px(font::s(24.0)))
                                .rounded(px(radius::SM))
                                .bg(if active { theme.surface } else { theme.surface_4 })
                                .when(active, |s| s.border_1().border_color(theme.line))
                                .cursor_pointer()
                                .tooltip(widgets::tip(
                                    SharedString::from(format!("{}视图", mode.label())),
                                    theme,
                                ))
                                .hover(move |s| {
                                    if active {
                                        s
                                    } else {
                                        s.bg(theme.surface_hover)
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_view_mode(mode, cx);
                                }))
                                .child(icons::icon(
                                    mode.glyph(),
                                    14.0,
                                    if active { theme.brand } else { theme.text_3 },
                                ))
                        }))
                        // 段本身拿不到 hitbox：在容器上代收点击，按各段矩形分发
                        .on_children_prepainted({
                            let slot = self.view_seg_bounds.clone();
                            move |bounds, _, _| slot.set(bounds.to_vec())
                        })
                        .on_mouse_down(MouseButton::Left, {
                            let slot = self.view_seg_bounds.clone();
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                let rects = slot.take();
                                let hit = rects.iter().position(|b| b.contains(&ev.position));
                                slot.set(rects);
                                if let Some(index) = hit {
                                    if let Some(mode) = ViewMode::explorer_views().get(index).copied() {
                                        if this.view_mode != mode {
                                            this.set_view_mode(mode, cx);
                                        }
                                    }
                                }
                            })
                        }),
                )
            })
            .child(widgets::icon_button(
                icons::g::REFRESH,
                28.0,
                theme,
                true,
                "刷新列表",
                cx.listener(|this, _, _, cx| this.refresh_current(cx)),
            ))
            .child(widgets::tool_button_icon(
                icons::g::SYNC,
                if busy {
                    format!("{}%", self.scan_state.progress)
                } else {
                    "扫描".to_string()
                },
                theme,
                busy,
                !busy,
                cx.listener(|this, _, _, cx| this.start_scan(cx)),
            ))
    }

    /// 上一级：从当前目录回到它的父目录（到根就停在根）
    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Entry::Folder(p) | Entry::Drive(p) = &self.entry {
            if let Some(parent) = std::path::Path::new(p).parent() {
                let parent = parent.to_string_lossy().to_string();
                if !parent.is_empty() && parent != *p {
                    self.navigate(Entry::Folder(parent), cx);
                }
            }
        }
    }

    // ------------------------------------------------------------ 渲染：活动栏

    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        // 两个环各取一份数据：全局扫描、当前目录的内容索引预热
        let (scan_percent, scan_running) = match &self.index_status {
            Some(s) => (s.scan_percent.clamp(0, 100) as f32, s.scanning),
            None => (0.0, false),
        };
        let in_scope = self
            .index_status
            .as_ref()
            .map(|s| s.scope_in_scope)
            .unwrap_or(false);
        let (warm_percent, warm_running) = match &self.index_status {
            Some(s) => (
                s.scope_percent.clamp(0, 100) as f32,
                s.scope_scanning || s.scope_percent < 100,
            ),
            None => (0.0, false),
        };
        // 进度环只在能对上「一个目录范围」的上下文里显示：
        // 指定目录 / 软件来源 / 自定义分类 一直显示；
        // 最近访问下只有选中了具体栏目（桌面、文档、图片、视频、音频、下载、某个扫描范围目录）才显示，
        // 停在首页、「全部文件」、按类型筛选时都不显示。
        let rings_visible = match self.activity {
            Activity::Roots | Activity::Software | Activity::Categories => true,
            Activity::Recent => matches!(self.entry, Entry::Folder(_)),
            _ => false,
        };
        // 环上悬停要看剩余时间：预热用分项明细里的 ETA，扫描用「已用时长 / 已完成比例」估。
        let warm_eta = self
            .warm_detail
            .as_ref()
            .and_then(|d| d.eta_secs)
            .map(fmt_left);
        let warm_tip = format!(
            "当前目录索引预热 {:.0}%{}{} · 点击重建索引",
            warm_percent,
            if in_scope { "" } else { "（不在扫描范围）" },
            match &warm_eta {
                Some(left) if warm_running => format!(" · 约剩 {left}"),
                _ => String::new(),
            }
        );
        let scan_tip = format!(
            "扫描 {:.0}%{}{} · 点击开始扫描",
            scan_percent,
            if scan_running { "（进行中）" } else { "" },
            scan_eta_text(&self.scan_state)
        );
        // 设计文档 3.13：56px 只留图标，文字改成悬停提示，标签不再挤成两排
        div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(RAIL_W))
            .h_full()
            .flex_shrink_0()
            .py(px(8.0))
            .gap(px(4.0))
            .bg(theme.activity_bar)
            .children(Activity::all().into_iter().map(|activity| {
                let active = self.activity == activity;
                let theme = self.theme;
                div()
                    .relative()
                    .id(("activity", activity.index()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(40.0))
                    .h(px(font::s(40.0)))
                    .rounded(px(radius::MD))
                    .bg(if active { theme.tint_brand } else { theme.activity_bar })
                    .cursor_pointer()
                    .hover(move |s| {
                        if active {
                            s
                        } else {
                            s.bg(theme.surface_hover)
                        }
                    })
                    .tooltip(widgets::tip(
                        SharedString::from(activity.label()),
                        theme,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| this.on_activity(activity, cx)))
                    // 选中态：左侧 3px 短条（贴在图标左内侧，Win11 活动栏的做法）
                    .when(active, |s| {
                        s.child(
                            div()
                                .absolute()
                                .left(px(1.0))
                                .top(px(11.0))
                                .w(px(3.0))
                                .h(px(font::s(18.0)))
                                .rounded(px(1.5))
                                .bg(theme.brand),
                        )
                    })
                    .child(icons::icon(
                        activity.glyph(),
                        18.0,
                        if active { theme.brand } else { theme.text_3 },
                    ))
            }))
            // 图标自身 hitbox 不稳（点第 N 个可能落回第一个），在容器上按矩形代收一次点击
            .on_children_prepainted({
                let slot = self.rail_icon_bounds.clone();
                move |bounds, _, _| slot.set(bounds.to_vec())
            })
            .on_mouse_down(MouseButton::Left, {
                let slot = self.rail_icon_bounds.clone();
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let rects = slot.take();
                    let hit = rects.iter().position(|b| b.contains(&ev.position));
                    slot.set(rects);
                    if let Some(index) = hit {
                        if let Some(activity) = Activity::all().get(index).copied() {
                            this.on_activity(activity, cx);
                        }
                    }
                })
            })
            .child(div().flex_1())
            // 底部三块：扫描环、预热环、折叠按钮，等间距（gap 14）竖排；
            // 每个环下面带一个 9px 的文字标签，环与自己的标签之间 4px。
            // 只在「最近访问（且选中具体栏目）/指定目录/软件来源/自定义分类」下出现。
            .when(rings_visible, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(14.0))
                        .child(ring_item(
                            "ring-scan",
                            scan_percent,
                            "扫描",
                            theme,
                            scan_tip.clone(),
                            cx.listener(|this, _, _, cx| this.start_scan(cx)),
                        ))
                        .child(warm_ring_item(
                            "ring-warm",
                            warm_percent,
                            "预热",
                            theme,
                            warm_tip.clone(),
                            cx.listener(|this, hovered: &bool, _window, cx| {
                                // 调试模式（--warm-hover）下不让真实鼠标位置覆盖，便于截图
                                if this.warm_hover_debug {
                                    return;
                                }
                                if this.warm_hover != *hovered {
                                    this.warm_hover = *hovered;
                                    // 移进来先拉一次明细，别等 ticker 那 300ms
                                    if *hovered {
                                        this.ensure_warm_detail(cx);
                                    }
                                    cx.notify();
                                }
                            }),
                            cx.listener(|this, _, _, cx| this.refresh_current(cx)),
                        ))
                        .child({
                            let collapsed = self.side_collapsed;
                            let tip = if collapsed { "展开侧栏" } else { "折叠侧栏" };
                            div()
                                .id("rail-collapse")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(30.0))
                                .h(px(font::s(26.0)))
                                .rounded(px(radius::SM))
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .tooltip(widgets::tip(SharedString::from(tip), theme))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.side_collapsed = !this.side_collapsed;
                                    cx.notify();
                                }))
                                .child(icons::icon(icons::g::MENU, 16.0, theme.text_2))
                        }),
                )
            })
            // 环隐藏时，折叠按钮单独留在最底部
            .when(!rings_visible, |el| {
                let collapsed = self.side_collapsed;
                let tip = if collapsed { "展开侧栏" } else { "折叠侧栏" };
                el.child(
                    div()
                        .id("rail-collapse")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(30.0))
                        .h(px(font::s(26.0)))
                        .rounded(px(radius::SM))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .tooltip(widgets::tip(SharedString::from(tip), theme))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.side_collapsed = !this.side_collapsed;
                            cx.notify();
                        }))
                        .child(icons::icon(icons::g::MENU, 16.0, theme.text_2)),
                )
            })
    }

    // ------------------------------------------------------------ 渲染：侧栏

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        // 钉在标题栏下面、不参与清单滚动的内容（整理页的类型胶囊）
        let mut pinned: Option<AnyElement> = None;
        let mut body = div()
            .id("sidebar-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_sidebar)
            .px(px(8.0))
            .py(px(8.0));

        match self.activity {
            Activity::Recent => {
                body = body
                    .child(nav_row(
                        icons::g::HISTORY,
                        "最近访问",
                        None,
                        self.entry == Entry::Home,
                        theme,
                        cx,
                        |this, cx| this.navigate(Entry::Home, cx),
                    ))
                    .child(nav_row(
                        icons::g::LIST,
                        "全部文件",
                        Some(self.counts.files),
                        self.entry == Entry::All,
                        theme,
                        cx,
                        |this, cx| this.navigate(Entry::All, cx),
                    ))
                    .child(widgets::section_label("常用目录", theme));
                // 六个常用目录：桌面 / 文档 / 图片 / 视频 / 音频 / 下载。
                // 每项独立挂载，路径来自各自配置；没挂上的显示为灰色并直接跳到「设置 → 常用目录」手动选。
                for (key, label, path, ok, _auto) in &self.known {
                    let key = key.clone();
                    let label = label.clone();
                    let path = path.clone();
                    let mounted = *ok;
                    let active = matches!(&self.entry, Entry::Folder(p) if p == &path) && mounted;
                    body = body.child(known_row(
                        &key,
                        &label,
                        &path,
                        mounted,
                        active,
                        theme,
                        cx,
                    ));
                }
                body = body.child(widgets::section_label("文件类型", theme));
                for t in [
                    "doc", "xls", "ppt", "pdf", "img", "vid", "aud", "zip", "dev",
                ] {
                    let active = self.entry == Entry::Type(t.to_string());
                    body = body.child(nav_row_type(
                        t,
                        type_label(t),
                        None,
                        active,
                        theme,
                        cx,
                        move |this, cx| this.navigate(Entry::Type(t.to_string()), cx),
                    ));
                }
            }
            Activity::Roots => {
                // 「指定目录」只列还在使用的范围：移除（Enabled=0）后立刻消失，
                // 停用的旧范围不会继续挂在列表里（那是设置页「扫描范围」的活）
                let mut visible = 0usize;
                for root in self.roots.iter().filter(|r| r.enabled) {
                    visible += 1;
                    let path = root.path.clone();
                    let name = std::path::Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.clone());
                    let active = matches!(&self.entry, Entry::Folder(p) if p == &path);
                    body = body.child(root_row(name, path, root.enabled, active, theme, cx));
                }
                if visible == 0 {
                    body = body.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(font::tsize(font::SMALL))
                            .text_color(theme.text_4)
                            .child("还没有扫描范围，点标题后面的 + 添加一个文件夹"),
                    );
                }
            }
            Activity::Software => {
                body = body.child(widgets::section_label("软件来源", theme));
                for source in &self.sources {
                    let code = source.code.clone();
                    let active = matches!(&self.entry, Entry::Software(c) if c == &code);
                    let label = source.name.clone();
                    let count = source.file_count;
                    body = body.child(nav_row(
                        icons::g::DEVICE,
                        label,
                        Some(count),
                        active,
                        theme,
                        cx,
                        move |this, cx| this.navigate(Entry::Software(code.clone()), cx),
                    ));
                }
            }
            Activity::Categories => {
                for category in &self.categories {
                    let id = category.id.clone();
                    let name = category.name.clone();
                    let active = matches!(&self.entry, Entry::Category(c) if c == &id);
                    let label = category.name.clone();
                    let count = category.file_count;
                    let id_for_click = id.clone();
                    let id_for_menu = id.clone();
                    let name_for_menu = name.clone();
                    body = body.child(
                        div()
                            .id(SharedString::from(format!("cat-{id}")))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(font::s(32.0)))
                            .px(px(8.0))
                            .rounded(px(radius::SM))
                            .bg(if active { theme.tint_brand } else { theme.surface_2 })
                            .cursor_pointer()
                            .hover(move |s| {
                                if active {
                                    s
                                } else {
                                    s.bg(theme.surface_hover)
                                }
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Entry::Category(id_for_click.clone()), cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    let x: f32 = ev.position.x.into();
                                    let y: f32 = ev.position.y.into();
                                    this.open_category_menu(
                                        id_for_menu.clone(),
                                        name_for_menu.clone(),
                                        x,
                                        y,
                                        cx,
                                    );
                                }),
                            )
                            .child(icons::icon(
                                icons::g::TAG,
                                15.0,
                                if active { theme.brand } else { theme.text_3 },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(font::tsize(font::BODY))
                                    .text_color(if active { theme.brand } else { theme.text_2 })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(font::tsize(font::CAPTION))
                                    .text_color(theme.text_4)
                                    .child(fmt_count(count)),
                            ),
                    );
                }
                if self.categories.is_empty() {
                    body = body.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(font::tsize(font::SMALL))
                            .text_color(theme.text_4)
                            .child("还没有分类；点标题后面的 + 新建，再把文件归类进来"),
                    );
                }
            }
            Activity::Organize => {
                // 搜索框已经放到标题「整理」后面，这里直接接清单

                // 类型胶囊：重复/版本清单里图片、md 这类也混着，先按文件类型收窄到想看的那几类。
                // 这一排钉在「整理」标题下面，不进滚动区——下面组清单滚动时它保持不动。
                let mut chips = div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(6.0))
                    .bg(theme.surface_2);
                for (key, label) in organize_type_options() {
                    let active = self.organize_type == key;
                    let pick = key.to_string();
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("org-type-{key}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(font::s(21.0)))
                            .px(px(7.0))
                            .rounded(px(10.5))
                            .bg(if active { theme.tint_brand } else { theme.surface_2 })
                            .border_1()
                            .border_color(if active { theme.brand_line } else { theme.line })
                            .text_size(font::tsize(font::SMALL))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { theme.brand } else { theme.text_3 })
                            .cursor_pointer()
                            .hover(move |s| {
                                if active {
                                    s
                                } else {
                                    s.bg(theme.surface_hover).text_color(theme.text_1)
                                }
                            })
                            // 用按下事件直接切换：胶囊钉在标题下面后走 click 合成链路不稳，
                            // 按下即生效与真实鼠标手感一致，也不会漏掉快速点
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev: &gpui::MouseDownEvent, _, cx| {
                                    if this.organize_type != pick {
                                        this.organize_type = pick.clone();
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(label),
                    );
                }
                pinned = Some(chips.into_any_element());

                // 一份清单：同基名的文件（含所有副本与所有版本）只占一行，右侧只显示份数。
                let groups = self.organize_groups();
                let filter = self.organize_filter.trim().to_lowercase();
                let type_filter = self.organize_type.clone();
                let mut rows: Vec<AnyElement> = Vec::new();
                let mut first = self.organize_selected.is_none();
                for (index, group) in groups.iter().enumerate() {
                    if type_filter != "all" && organize_type_key(group.ext.as_str()) != type_filter {
                        continue;
                    }
                    if !filter.is_empty()
                        && !group.label.to_lowercase().contains(&filter)
                        && !group
                            .items
                            .iter()
                            .any(|i| i.name.to_lowercase().contains(&filter))
                    {
                        continue;
                    }
                    let active = if first {
                        first = false;
                        true
                    } else {
                        self.organize_selected.as_deref() == Some(group.key.as_str())
                    };
                    let key = group.key.clone();
                    rows.push(
                        organize_group_row(
                            index,
                            &group.ext,
                            SharedString::from(group.label.clone()),
                            format!("{} 份", group.total),
                            active,
                            theme,
                            cx,
                            move |this, cx| {
                                this.organize_selected = Some(key.clone());
                                cx.notify();
                            },
                        )
                        .into_any_element(),
                    );
                }
                body = body.child(widgets::section_label(
                    if filter.is_empty() {
                        "重复关联文件"
                    } else {
                        "搜索结果"
                    },
                    theme,
                ));
                if rows.is_empty() {
                    body = body.child(div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_4)
                        .child(if groups.is_empty() {
                            "还没有算出重复与版本；哈希扫完这里会列出每一组".to_string()
                        } else if type_filter != "all" && filter.is_empty() {
                            "这个类型下没有重复或版本，点「全部」看所有类型".to_string()
                        } else {
                            "没有匹配的文件，换个关键词或类型试试".to_string()
                        }));
                } else {
                    body = body.children(rows);
                }
            }
            Activity::Settings => {
                body = body.child(widgets::section_label("配置", theme));
                for (key, title, glyph) in super::SETTINGS_PAGES {
                    let active = matches!(&self.entry, Entry::Settings(s) if *s == key);
                    body = body.child(nav_row(
                        glyph,
                        title,
                        None,
                        active,
                        theme,
                        cx,
                        move |this, cx| this.navigate(Entry::Settings(key), cx),
                    ));
                }
                body = body.child(nav_row(
                    icons::g::KEYBOARD,
                    "快捷键",
                    None,
                    self.entry == Entry::Hotkeys,
                    theme,
                    cx,
                    |this, cx| this.navigate(Entry::Hotkeys, cx),
                ));
            }
        }

        let mut shell = div()
            .flex()
            .flex_col()
            .relative()
            .w(px(self.sidebar_w.get()))
            .h_full()
            .flex_shrink_0()
            .bg(theme.surface_2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(font::s(40.0)))
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(theme.line)
                    .child(
                        // 标题 + 就地「+」：指定目录里加扫描范围、自定义分类里新建分类，
                        // 不再在列表底部放「添加扫描范围 / 新建分类」那行，也不再放小标题
                        div()
                            .flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(font::tsize(font::BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_1)
                                    .child(self.activity.label()),
                            )
                            .when(self.activity == Activity::Roots, |el| {
                                el.child(add_icon_button(
                                    "add-root",
                                    "添加扫描范围",
                                    theme,
                                    cx.listener(|this, _, _, cx| this.add_root(cx)),
                                ))
                            })
                            .when(self.activity == Activity::Categories, |el| {
                                el.child(add_icon_button(
                                    "add-category",
                                    "新建分类",
                                    theme,
                                    cx.listener(|this, _, window, cx| {
                                        this.open_text_dialog(
                                            DialogKind::NewCategory,
                                            String::new(),
                                            window,
                                            cx,
                                        )
                                    }),
                                ))
                            })
                            .when(self.activity == Activity::Software, |el| {
                                el.child(add_icon_button(
                                    "add-software-source",
                                    "添加软件来源",
                                    theme,
                                    cx.listener(|this, _, window, cx| {
                                        this.open_add_software_dialog(window, cx)
                                    }),
                                ))
                            })
                            .when(self.activity == Activity::Organize, |el| {
                                // 搜索框跟着标题走：只按文件名过滤下面的组清单
                                el.child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(font::s(24.0)))
                                        .px(px(6.0))
                                        .rounded(px(radius::SM))
                                        .bg(theme.surface_4)
                                        .border_1()
                                        .border_color(theme.line)
                                        .hover(move |s| {
                                            s.bg(theme.surface).border_color(theme.line_strong)
                                        })
                                        .child(icons::icon(icons::g::SEARCH, 11.0, theme.text_4))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(self.organize_input.clone()),
                                        )
                                        .child(if self.organize_filter.is_empty() {
                                            div().into_any_element()
                                        } else {
                                            widgets::icon_button(
                                                icons::g::CLOSE,
                                                14.0,
                                                theme,
                                                true,
                                                "清空搜索",
                                                cx.listener(|this, _, window, cx| {
                                                    let input = this.organize_input.clone();
                                                    input.update(cx, |input, cx| {
                                                        input.clear(window, cx)
                                                    });
                                                    this.organize_filter.clear();
                                                    cx.notify();
                                                }),
                                            )
                                            .into_any_element()
                                        }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(if self.scan_state.status == "running" {
                                format!("{}%", self.scan_state.progress)
                            } else {
                                match self.activity {
                                    Activity::Recent => {
                                        format!("{} 个文件", fmt_count(self.counts.files))
                                    }
                                    Activity::Roots => {
                                        let n = self.roots.iter().filter(|r| r.enabled).count();
                                        format!("{n} 个范围")
                                    }
                                    Activity::Software => format!("{} 个来源", self.sources.len()),
                                    Activity::Categories => {
                                        format!("{} 个分类", self.categories.len())
                                    }
                                    // 整理页标题后面已经是搜索框，右侧不再重复标类型
                                    Activity::Organize => String::new(),
                                    Activity::Settings => "偏好与索引".to_string(),
                                }
                            }),
                    ),
            );
        if let Some(pinned) = pinned {
            shell = shell.child(pinned);
        }
        shell
            .child(
                // 清单可滚动：内容超出侧栏高度时右侧出现滚动条（跟内容区同一套样式）
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(body)
                    .child(widgets::v_scrollbar(self.scroll_sidebar.clone(), theme)),
            )
            // 拖拽条放在最后一个子元素：gpui 按绘制顺序叠，放前面会被清单盖住
            .child(panel_resize_handle(
                "sidebar-resize",
                SidebarResize,
                cx.listener(|this, ev: &gpui::DragMoveEvent<SidebarResize>, _window, cx| {
                    let x: f32 = ev.event.position.x.into();
                    let w = (x - RAIL_W).clamp(SIDEBAR_W, SIDEBAR_W_MAX);
                    if (this.sidebar_w.get() - w).abs() > 0.5 {
                        this.sidebar_w.set(w);
                        cx.notify();
                    }
                }),
                theme,
            ))
    }

    // ------------------------------------------------------------ 渲染：内容区

    /// 当前内容区里各类文件的数量：只列出现过的类型，顺序按 chip_type_options 固定
    fn chip_counts(&self) -> Vec<(&'static str, &'static str, usize)> {
        let mut buckets: Vec<(&'static str, usize)> = Vec::new();
        let mut files = 0usize;
        for item in self.items.iter().filter(|i| !i.is_directory) {
            files += 1;
            let key = chip_type_key(&item.extension);
            match buckets.iter_mut().find(|(k, _)| *k == key) {
                Some((_, n)) => *n += 1,
                None => buckets.push((key, 1)),
            }
        }
        let mut out: Vec<(&'static str, &'static str, usize)> = Vec::new();
        for (key, label) in chip_type_options() {
            if key == "all" {
                if files > 0 {
                    out.push(("all", label, files));
                }
                continue;
            }
            if let Some((_, n)) = buckets.iter().find(|(k, _)| *k == key) {
                out.push((key, label, *n));
            }
        }
        out
    }

    /// 应用类型胶囊之后的条目：选「全部」照旧，选某一类只留这类文件
    /// （文件夹没有类型，只在「全部」里出现）
    /// 当前页要显示的文件：不筛类型时**直接借用** items，不再每帧整份 clone。
    /// 4.0.9 之前这里每次调用都把 200～几千条记录（每条五六个 String）复制一遍，
    /// 而渲染、分组、计数每帧都会调它，滚动时就是几百上千次分配——滚轮一顿一顿的主因之一。
    fn shown_items(&self) -> std::borrow::Cow<'_, [FileItem]> {
        if self.chip_type == "all" {
            return std::borrow::Cow::Borrowed(&self.items[..]);
        }
        std::borrow::Cow::Owned(
            self.items
                .iter()
                .filter(|i| !i.is_directory && chip_type_key(&i.extension) == self.chip_type)
                .cloned()
                .collect(),
        )
    }

    // ------------------------------------------------ 4.0.9 虚拟滚动的"排行"逻辑
    //
    // 三个视图都改成"按行虚拟化"：先把要显示的东西拍平成行，再交给 gpui 的 ListState，
    // 只渲染视口内十几行。以前是每帧把整页（甚至几千条）全部建成元素，滚轮一动就重建一遍。

    /// 图标模式的列数与格子宽度：两者必须一起算，分开算会一边多一列一边少一列
    fn icon_layout(&self) -> (usize, f32) {
        let sc = font::scale();
        let avail = self.content_w.get() - 2.0 * 18.0 - 26.0;
        let gap = 20.0 * sc;
        let min_w = ICON_CELL_W * sc;
        if avail <= min_w {
            return (1, min_w);
        }
        let mut cols = ((avail + gap) / (min_w + gap)).floor().max(1.0);
        let mut width = (avail - gap * (cols - 1.0)) / cols;
        while width > min_w * 1.3 && cols < 40.0 {
            cols += 1.0;
            width = (avail - gap * (cols - 1.0)) / cols;
        }
        (cols as usize, width.clamp(min_w, min_w * 1.3))
    }

    fn grid_cols(&self) -> usize {
        self.icon_layout().0.max(1)
    }

    /// 图标格子固定高度：图标盒 + 上下内距 + 一行文件名。
    /// 虚拟滚动要求行高可预测，所以这里把高度显式钉死，和渲染时的样式保持一致。
    fn icon_cell_height(&self, width: f32) -> f32 {
        let icon_box = (width * 0.56).clamp(72.0, 88.0);
        icon_box + 14.0 + 10.0 + font::s(font::SMALL) * 1.45 + 10.0
    }

    /// 瀑布流一屏能放几张卡
    fn waterfall_cols(&self) -> usize {
        let sc = font::scale();
        let avail = self.content_w.get() - 2.0 * 18.0 - 26.0;
        let gap = 12.0 * sc;
        let card_w = CARD_W_WATERFALL * sc;
        if avail <= card_w {
            return 1;
        }
        (((avail + gap) / (card_w + gap)).floor() as usize).max(1)
    }

    /// 该文件落在哪个日期分组（今天 / 昨天 / 本周内 / 本月内 / 更早 / 时间未知）
    fn date_label(&self, today: chrono::NaiveDate, item: &FileItem) -> &'static str {
        item.update_time
            .as_deref()
            .or(item.create_time.as_deref())
            .and_then(|raw| chrono::NaiveDate::parse_from_str(raw.split(' ').next()?, "%Y-%m-%d").ok())
            .map(|date| {
                let days = (today - date).num_days();
                if days <= 0 {
                    "今天"
                } else if days == 1 {
                    "昨天"
                } else if days < 7 {
                    "本周内"
                } else if days < 30 {
                    "本月内"
                } else {
                    "更早"
                }
            })
            .unwrap_or("时间未知")
    }

    /// 把当前要显示的文件拍平成"行"：列表一行一个文件，网格/瀑布流一行若干张。
    /// 只在数据 / 类型筛选 / 列数真的变了的时候重算，滚动与 hover 都不触发。
    fn ensure_rows(&mut self) {
        // 1) 类型筛选后的下标（items 变了或胶囊换了才重算）
        if self.shown_ver != self.items_ver || self.shown_chip != self.chip_type {
            self.shown_ids.clear();
            if self.chip_type == "all" {
                self.shown_ids.extend(0..self.items.len());
            } else {
                for (i, it) in self.items.iter().enumerate() {
                    if !it.is_directory && chip_type_key(&it.extension) == self.chip_type {
                        self.shown_ids.push(i);
                    }
                }
            }
            self.shown_ver = self.items_ver;
            self.shown_chip = self.chip_type.clone();
            self.rows_cols = 0; // 强制下面的行数重算
        }

        let n = self.shown_ids.len();
        let rows = match self.view_mode {
            ViewMode::List => n,
            ViewMode::Grid => {
                let cols = self.grid_cols();
                if n == 0 {
                    0
                } else {
                    (n + cols - 1) / cols
                }
            }
            ViewMode::Waterfall => {
                let cols = self.waterfall_cols();
                let date_group = self.cfg_bool("dateGroup", true);
                if cols != self.rows_cols
                    || self.wf_rows.is_empty()
                    || date_group != self.rows_date_group
                {
                    self.rows_date_group = date_group;
                    self.rebuild_wf_rows(cols);
                }
                self.wf_rows.len()
            }
        };

        if rows != self.rows || self.list_state.item_count() != rows {
            self.rows = rows;
            self.list_state.reset(rows);
        }
        if self.view_mode != ViewMode::Waterfall {
            self.rows_cols = self.grid_cols();
        } else {
            self.rows_cols = self.waterfall_cols();
        }
    }

    /// 瀑布流拍平：分组标题一行 + 组内每 cols 张卡一行 + 末尾「加载更多」一行
    fn rebuild_wf_rows(&mut self, cols: usize) {
        self.wf_rows.clear();
        let cols = cols.max(1);
        let today = chrono::Local::now().date_naive();
        let mut groups: Vec<(&'static str, Vec<usize>)> = Vec::new();
        let mut last: Option<&'static str> = None;
        for &ix in &self.shown_ids {
            let item = &self.items[ix];
            let label = if self.rows_date_group {
                self.date_label(today, item)
            } else {
                ""
            };
            if last != Some(label) {
                groups.push((label, Vec::new()));
                last = Some(label);
            }
            if let Some(g) = groups.last_mut() {
                g.1.push(ix);
            }
        }
        for (label, ids) in groups {
            let count = ids.len();
            if self.rows_date_group {
                self.wf_rows.push(WfRow::Head(label, count));
            }
            for chunk in ids.chunks(cols) {
                self.wf_rows.push(WfRow::Cards(chunk.to_vec()));
            }
        }
        if self.chip_type == "all" && (self.items.len() as i64) < self.total {
            self.wf_rows.push(WfRow::More);
        }
    }

    /// 内容区标题下面那一排类型胶囊：这一页里出现过的文件类型，点一下只看这一类。
    /// 字号比正文小一档、胶囊高 20，横排能放下十几个，用来快速收窄而不是换页面。
    fn render_type_chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let counts = self.chip_counts();
        let mut bar = div()
            .flex()
            .flex_wrap()
            // 胶囊块与快速功能同列右对齐：它紧贴在时间分段 / 视图工具那一行的下面
            .justify_end()
            .items_center()
            .gap(px(4.0))
            .pt(px(4.0))
            .pb(px(0.0))
            .flex_shrink_0();
        for (key, label, count) in counts {
            let active = self.chip_type == key;
            let key_owned = key.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("chip-type-{key}")))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(font::s(18.0)))
                    .px(px(7.0))
                    .rounded(px(font::s(9.0)))
                    .bg(if active { theme.brand } else { theme.surface_4 })
                    .text_color(if active { theme.on_brand } else { theme.text_3 })
                    .text_size(font::tsize(font::CAPTION))
                    .cursor_pointer()
                    .tooltip(widgets::tip(
                        SharedString::from(format!("只看{label}（{count} 项）")),
                        theme,
                    ))
                    .hover(move |s| {
                        if active {
                            s
                        } else {
                            s.bg(theme.surface_hover).text_color(theme.text_1)
                        }
                    })
                    // 按下即生效：这类小胶囊在部分合成点击下拿不到 click
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.chip_type != key_owned {
                                this.chip_type = key_owned.clone();
                                cx.notify();
                            }
                        }),
                    )
                    .child(label)
                    .child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .opacity(0.7)
                            .child(count.to_string()),
                    ),
            );
        }
        bar.into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.icon_test {
            return self.render_icon_test(cx).into_any_element();
        }
        if let Entry::Settings(section) = self.entry {
            return self.render_settings(section, cx).into_any_element();
        }
        if self.entry == Entry::Hotkeys {
            return self.render_hotkeys(cx).into_any_element();
        }
        if self.entry == Entry::Search {
            return self.render_search_page(cx).into_any_element();
        }
        self.content_body(cx).into_any_element()
    }

    /// 4.0.14 搜索结果页：左栏「文件（名称命中）」+ 右栏「全文（正文命中）」。
    /// 两栏同时展示、各自独立滚动；激活栏决定回车打开谁，栏头有计数与点选切换。
    fn render_search_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let kw = self.quick_keyword.trim().to_string();

        // 顶部工具条：标题 + 两个激活栏切换 + 结果上限说明
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(18.0))
            .py(px(8.0))
            .flex_shrink_0()
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icons::icon(icons::g::SEARCH, 15.0, theme.text_3))
                    .child(
                        div()
                            .text_size(font::tsize(font::H2))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_1)
                            .child(format!("搜索“{kw}”")),
                    ),
            )
            .child(
                div()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child(format!(
                        "文件 {} · 全文 {}（每栏上限 {}）",
                        self.quick_results.len(),
                        self.quick_hits.len(),
                        self.cfg_i64("quickLimit", 30).clamp(5, 500)
                    )),
            );

        let mut cols = div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .gap(px(1.0));
        // 两栏之间一条竖分隔线（用背景色差一像素，不用 border 免得两栏宽度不同）
        cols = cols
            .child(self.render_search_col_files(cx))
            .child(div().w(px(1.0)).flex_shrink_0().bg(theme.line))
            .child(self.render_search_col_hits(cx));

        if kw.is_empty() {
            head = head.child(
                div()
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child("在顶部搜索框输入关键词后回车"),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .bg(if self.view_mode == ViewMode::Waterfall {
                theme.surface_2
            } else {
                theme.surface
            })
            .child(head)
            .child(self.render_history_strip(cx))
            .child(cols)
    }

    /// 4.0.15：搜索结果页顶部的搜索历史条（横向胶囊，最近 12 条 + 清空）。
    /// 原来那一条 150 宽的纵向历史栏挂在旧"搜索结果"列表页左侧；输入不再自动跳页之后，
    /// 这个入口搬到搜索页顶部，保持"点一条就能换着搜"的能力，也不占两栏的宽度。
    fn render_history_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.search_history.is_empty() {
            return div().into_any_element();
        }
        let theme = self.theme;
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(18.0))
            .py(px(6.0))
            .flex_shrink_0()
            .bg(theme.surface_2)
            .border_b_1()
            .border_color(theme.line_soft)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child("搜索历史"),
            );

        for (index, keyword) in self.search_history.iter().take(12).enumerate() {
            let text = keyword.clone();
            let active = keyword.as_str() == self.quick_keyword.trim();
            let group = SharedString::from(format!("hist-strip-{index}"));
            row = row.child(
                div()
                    .id(SharedString::from(format!("hist-chip-{index}")))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(font::s(22.0)))
                    .pl(px(7.0))
                    .pr(px(4.0))
                    .flex_shrink_0()
                    .max_w(px(font::s(220.0)))
                    .rounded(px(radius::SM))
                    .bg(if active { theme.brand_weak } else { theme.surface })
                    .border_1()
                    .border_color(if active { theme.brand_line } else { theme.line })
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        div()
                            .id(SharedString::from(format!("hist-chip-label-{index}")))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .min_w(px(0.0))
                            .cursor_pointer()
                            .text_size(font::tsize(font::SMALL))
                            .text_color(if active { theme.brand } else { theme.text_2 })
                            .tooltip(widgets::tip(SharedString::from(text.clone()), theme))
                            .hover(move |s| s.text_color(theme.text_1))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_search_history(text.clone(), window, cx)
                            }))
                            .child(icons::icon(
                                icons::g::HISTORY,
                                10.0,
                                if active { theme.brand } else { theme.text_4 },
                            ))
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(keyword.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .opacity(0.25)
                            .group_hover(group, |s| s.opacity(1.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("hist-chip-del-{index}")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(font::s(14.0)))
                                    .h(px(font::s(14.0)))
                                    .rounded(px(radius::SM))
                                    .cursor_pointer()
                                    .tooltip(widgets::tip(SharedString::from("删除这条记录"), theme))
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_search_history(index, cx)
                                    }))
                                    .child(icons::icon(icons::g::CLOSE, 9.0, theme.text_4)),
                            ),
                    ),
            );
        }

        row = row.child(
            div()
                .id("hist-strip-clear")
                .flex_shrink_0()
                .h(px(font::s(22.0)))
                .px(px(6.0))
                .flex()
                .items_center()
                .rounded(px(radius::SM))
                .text_size(font::tsize(font::CAPTION))
                .text_color(theme.text_4)
                .cursor_pointer()
                .tooltip(widgets::tip(SharedString::from("清空搜索历史"), theme))
                .hover(move |s| s.bg(theme.surface_hover).text_color(theme.text_1))
                .on_click(cx.listener(|this, _, _, cx| this.clear_search_history(cx)))
                .child("清空"),
        );

        row.into_any_element()
    }

    /// 搜索页左栏：文件（按文件名命中）
    fn render_search_col_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = self.quick_tab == 0;
        let total = self.quick_results.len();
        let state = self.search_files_state.clone();
        let list = gpui::list(
            state,
            cx.processor(move |this, ix: usize, window, cx| {
                let Some(item) = this.quick_results.get(ix) else {
                    return div().into_any_element();
                };
                let item = item.clone();
                let selected = this.selected_id == Some(item.id);
                let row_item = item.clone();
                div()
                    .id(SharedString::from(format!("sr-file-{ix}")))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .h(px(font::s(40.0)))
                    .w_full()
                    .px(px(14.0))
                    .flex_shrink_0()
                    .when(selected, |s| s.bg(this.theme.tint_brand))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .cursor_pointer()
                    .child(if item.is_directory {
                        widgets::folder_icon(18.0).into_any_element()
                    } else {
                        type_icon(&item.extension, 18.0).into_any_element()
                    })
                    .child(
                        div()
                            .flex_shrink_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(font::tsize(font::BODY))
                            .text_color(theme.text_1)
                            .child(item.file_name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(220.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(item.parent_path.clone()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.quick_tab = 0;
                        this.open_search_item(&row_item, window, cx);
                    }))
                    .into_any_element()
            }),
        )
        .flex_1()
        .min_h(px(0.0))
        .py(px(6.0));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.surface)
            .when(active, |s| s.border_t_2().border_color(theme.brand))
            .child(search_col_head(
                theme,
                icons::g::PAGE,
                "文件",
                total,
                active,
                "按文件名命中的文件，点一行打开",
            ))
            .child(if total == 0 {
                div()
                    .px(px(14.0))
                    .py(px(14.0))
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child("没有文件名命中的条目")
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(list.into_any_element())
                    .child(search_list_scrollbar(self.search_files_state.clone(), theme))
                    .into_any_element()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.quick_tab != 0 {
                    this.quick_tab = 0;
                    cx.notify();
                }
            }))
    }

    /// 搜索页右栏：全文（按正文命中，带命中片段）
    fn render_search_col_hits(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = self.quick_tab == 1;
        let total = self.quick_hits.len();
        let state = self.search_hits_state.clone();
        let keyword = self.quick_keyword.trim().to_string();
        // 命中关键字高亮：浅色底淡紫、暗色底提亮
        let hl_bg = if theme.dark {
            gpui::rgba(0x8b5cf64d)
        } else {
            gpui::rgba(0x7c3aed26)
        };
        let hl_text = theme.purple;
        let list = gpui::list(
            state,
            cx.processor(move |this, ix: usize, window, cx| {
                let Some((file, snippet)) = this.quick_hits.get(ix).cloned() else {
                    return div().into_any_element();
                };
                let row_item = file.clone();
                let selected = this.selected_id == Some(file.id);
                let (before, hit, after) = split_snippet(&snippet, &keyword);
                div()
                    .id(SharedString::from(format!("sr-hit-{ix}")))
                    .flex()
                    .items_start()
                    .gap(px(9.0))
                    .w_full()
                    .py(px(8.0))
                    .px(px(14.0))
                    .flex_shrink_0()
                    .when(selected, |s| s.bg(theme.tint_brand))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_shrink_0()
                            .pt(px(1.0))
                            .child(type_icon(&file.extension, 18.0).into_any_element()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(3.0))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(font::tsize(font::BODY))
                                    .text_color(theme.text_1)
                                    .child(file.file_name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .gap(px(0.0))
                                    .text_size(font::tsize(font::SMALL))
                                    .text_color(theme.text_3)
                                    .child(
                                        div()
                                            .flex_shrink_1()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(before),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(2.0))
                                            .rounded(px(radius::SM))
                                            .bg(hl_bg)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(hl_text)
                                            .child(hit),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_1()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(after),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .max_w(px(150.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .pt(px(1.0))
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(file.parent_path.clone()),
                    )
                    // 「看上下文」：命中段前后各 3 段（原浮层里的入口，搬到搜索页右栏行尾）
                    .child({
                        let ctx_file = file.clone();
                        let ctx_kw = keyword.clone();
                        div()
                            .id(SharedString::from(format!("sr-ctx-{ix}")))
                            .flex_shrink_0()
                            .w(px(font::s(22.0)))
                            .h(px(font::s(22.0)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(radius::SM))
                            .cursor_pointer()
                            .tooltip(widgets::tip(
                                SharedString::from("看命中上下文：命中段前后各 3 段"),
                                theme,
                            ))
                            .hover(move |s| s.bg(theme.surface_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.quick_tab = 1;
                                this.open_hit_context(&ctx_file, &ctx_kw, cx);
                            }))
                            .child(icons::icon(icons::g::INFO, 12.0, theme.text_4))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.quick_tab = 1;
                        this.open_search_item(&row_item, window, cx);
                    }))
                    .into_any_element()
            }),
        )
        .flex_1()
        .min_h(px(0.0))
        .py(px(6.0));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.surface)
            .when(active, |s| s.border_t_2().border_color(theme.brand))
            .child(search_col_head(
                theme,
                icons::g::SEARCH,
                "全文",
                total,
                active,
                "按正文命中的条目，点一行打开",
            ))
            .child(if total == 0 {
                div()
                    .px(px(14.0))
                    .py(px(14.0))
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child(
                        "没有正文命中的条目（word / excel / ppt / pdf / md / txt / log 需先预热正文索引）",
                    )
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(list.into_any_element())
                    .child(search_list_scrollbar(self.search_hits_state.clone(), theme))
                    .into_any_element()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.quick_tab != 1 {
                    this.quick_tab = 1;
                    cx.notify();
                }
            }))
    }

    /// 搜索结果里点一行 / 回车：目录则跳进去，文件则交给系统打开并选中
    fn open_search_item(&mut self, item: &FileItem, window: &mut Window, cx: &mut Context<Self>) {
        if item.is_directory {
            // 从搜索结果点进目录：把搜索词一起清掉，进的应该是这个目录的全部内容，
            // 否则会带着关键词进去又显示"没有匹配的文件"。
            let input = self.keyword_input.clone();
            input.update(cx, |input, cx| input.clear(window, cx));
            self.keyword.clear();
            self.navigate(Entry::Folder(item.current_path.clone()), cx);
            return;
        }
        let _ = services::open_file(item.current_path.clone());
        self.selected_id = Some(item.id);
        // 查不到详情就保持抽屉收起，避免空详情
        self.detail = services::get_file_detail(item.id, &self.state)
            .ok()
            .flatten();
        self.detail_visible = self.detail.is_some();
        cx.notify();
    }

    /// 图标图例：把用到的码点连同字形、名称一起铺出来，肉眼核对有没有方框
    fn render_icon_test(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let list: Vec<(&str, &str)> = vec![
            ("HOME", icons::g::HOME),
            ("HISTORY", icons::g::HISTORY),
            ("FOLDER", icons::g::FOLDER),
            ("FOLDER_OPEN", icons::g::FOLDER_OPEN),
            ("TAG", icons::g::TAG),
            ("CHAT", icons::g::CHAT),
            ("ADD_FOLDER", icons::g::ADD_FOLDER),
            ("COPY", icons::g::COPY),
            ("SETTINGS", icons::g::SETTINGS),
            ("SEARCH", icons::g::SEARCH),
            ("REFRESH", icons::g::REFRESH),
            ("SYNC", icons::g::SYNC),
            ("BACK", icons::g::BACK),
            ("FORWARD", icons::g::FORWARD),
            ("UP", icons::g::UP),
            ("DELETE", icons::g::DELETE),
            ("EDIT", icons::g::EDIT),
            ("OPEN_FILE", icons::g::OPEN_FILE),
            ("CHEVRON_RIGHT", icons::g::CHEVRON_RIGHT),
            ("CHEVRON_DOWN", icons::g::CHEVRON_DOWN),
            ("VIEW", icons::g::VIEW),
            ("FILTER", icons::g::FILTER),
            ("INFO", icons::g::INFO),
            ("KEYBOARD", icons::g::KEYBOARD),
            ("DEVICE", icons::g::DEVICE),
            ("DISK", icons::g::DISK),
            ("LOCK", icons::g::LOCK),
            ("SAVE", icons::g::SAVE),
            ("CHECK", icons::g::CHECK),
            ("CLOSE", icons::g::CLOSE),
            ("MORE", icons::g::MORE),
            ("THEME", icons::g::THEME),
            ("LIST", icons::g::LIST),
            ("GRID", icons::g::GRID),
            ("WATERFALL", icons::g::WATERFALL),
            ("CALENDAR", icons::g::CALENDAR),
            ("DUPLICATE", icons::g::DUPLICATE),
            ("VERSION", icons::g::PAGE),
            ("DATABASE", icons::g::DATABASE),
            ("LINK", icons::g::LINK),
            ("PLAY", icons::g::PLAY),
            ("SORT", icons::g::SORT),
        ];
        let mut grid = div().flex().flex_wrap().gap(px(10.0)).p(px(18.0));
        for (name, glyph) in list {
            let code: String = glyph
                .chars()
                .map(|c| format!("{:04X}", c as u32))
                .collect::<Vec<_>>()
                .join(" ");
            grid = grid.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .w(px(118.0))
                    .py(px(10.0))
                    .rounded(px(radius::LG))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .child(icons::icon(glyph, 24.0, theme.text_1))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.text_3)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.text_4)
                            .child(code),
                    ),
            );
        }
        div()
            .id("icon-test")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .bg(theme.surface_2)
            .child(grid)
    }

    fn content_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let is_organize = matches!(
            self.entry,
            Entry::OrganizeDuplicates | Entry::OrganizeVersions
        );

        // 类型胶囊条：首页 / 指定目录 / 软件注册 / 自定义分类 四个模块先上，
        // 整理页有自己的类型胶囊、搜索结果有自己的左栏，都不重复给。
        let chips_visible = !is_organize
            && self.keyword.trim().is_empty()
            && !self.items.is_empty()
            && matches!(
                self.activity,
                Activity::Recent | Activity::Roots | Activity::Software | Activity::Categories
            );

        // 标题：在扫描范围内时显示"扫描范围根目录名"，后面挂一个 X 移除该范围；
        // 有关键词时整页就是"搜索结果"，标题跟着换成关键词
        let active_root = self.current_root();
        let head_title = if !self.keyword.trim().is_empty() && active_root.is_none() && !is_organize {
            format!("搜索结果 · {}", self.keyword.trim())
        } else {
            active_root
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| self.page_title())
        };
        // 供 head 的点击判定使用（拷贝一份，避免和 title_block 抢所有权）
        let root_for_hit = active_root
            .as_ref()
            .map(|(path, name)| (path.clone(), name.clone()));
        let title_block = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                // 注意：这里不要给文本挂 listener —— gpui 0.3 里文本的布局盒会比字形宽出
                // 十几像素，挂了点击会把旁边 X 按钮一起吞掉。
                div()
                    .text_size(font::tsize(font::H2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_1)
                    .max_w(px(420.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(head_title),
            )
            .child(if active_root.is_some() {
                div()
                    .w(px(24.0))
                    .h(px(font::s(24.0)))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::SM))
                    .bg(theme.surface_2)
                    .cursor_pointer()
                    .child(icons::icon(icons::g::CLOSE, 11.0, theme.text_4))
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            // 这一行里的小按钮拿不到 hitbox，改由 head 的点击事件按这块区域判定：
            // 每帧把 X 按钮的真实绘制矩形（第 2 个子元素）记下来。
            .on_children_prepainted({
                let slot = self.x_button_bounds.clone();
                move |bounds, _, _| {
                    slot.set(bounds.get(1).copied());
                }
            });

        // 头部块：第一行是标题与快速功能（时间分段 + 视图工具），第二行是类型胶囊。
        // 整块是内容区顶部的"工具条":白底 + 底部分隔线，与下面的滚动列表在颜色上分开。
        let mut head = div()
            .flex()
            .flex_col()
            .px(px(18.0))
            .pt(px(6.0))
            .pb(px(6.0))
            .flex_shrink_0()
            .bg(theme.surface)
            // 白色工具条与下面灰色内容区之间用一条稍深的线收边，边界看得清
            .border_b_1()
            .border_color(theme.line_strong)
            // X 按钮热区判定：点中的位置落在上一帧记下的 X 矩形里就弹确认框
            .on_mouse_down(MouseButton::Left, {
                let slot = self.x_button_bounds.clone();
                let segs = self.date_seg_bounds.clone();
                let hit = cx.entity().downgrade();
                move |ev: &gpui::MouseDownEvent, _, cx: &mut gpui::App| {
                    // 日期分段：落在哪一段就切哪一段
                    let seg_rects = segs.take();
                    let seg_hit = seg_rects.iter().position(|b| b.contains(&ev.position));
                    segs.set(seg_rects);
                    if let Some(index) = seg_hit {
                        if let Some(filter) = DateFilter::all().get(index).copied() {
                            let _ = hit.update(cx, move |this, cx| {
                                if this.date_filter != filter {
                                    this.set_date_filter(filter, cx);
                                }
                            });
                        }
                        return;
                    }
                    let Some(root) = root_for_hit.clone() else {
                        return;
                    };
                    let inside = slot
                        .get()
                        .map(|b| b.contains(&ev.position))
                        .unwrap_or(false);
                    if !inside {
                        return;
                    }
                    let (path, name) = root;
                    let _ = hit.update(cx, move |this, cx| {
                        this.dialog = Some(Dialog::DeleteRoot { path, name });
                        cx.notify();
                    });
                }
            })
            ;
        // 第一行：左侧标题块，右侧快速功能（时间分段 + 刷新 + 扫描 + 视图切换）
        let mut head_row = div().flex().items_center().justify_between().gap(px(16.0));
        head_row = head_row
            .child(
                // 标题与条目统计并成一行：原来上下两行要占掉近 40 像素，
                // 这里标题在左、说明紧跟其右，靠基线对齐，只用一行的高度。
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(title_block)
                    .child({
                        // 页面说明：并到标题右侧后宽度有限。
                        // 目录页的说明原本就是整条路径，和底部面包屑重复，这里只留计数；
                        // 其它页保留一句说明，超过 40 个字截断加省略号，免得把右边工具挤到贴脸。
                        let path_entry = matches!(self.entry, Entry::Folder(_) | Entry::Drive(_))
                            && !is_organize;
                        let mut base = if path_entry {
                            String::new()
                        } else {
                            self.page_desc()
                        };
                        if base.chars().count() > 40 {
                            base = base.chars().take(40).collect::<String>() + "…";
                        }
                        let count_text = if is_organize {
                            // 整理页按"组"计数，total 是文件数，不能用
                            format!("共 {} 组", self.organize_groups().len())
                        } else {
                            format!("共 {} 项", fmt_count(self.total))
                        };
                        let desc = if base.is_empty() {
                            count_text
                        } else {
                            format!("{base} · {count_text}")
                        };
                        div()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .text_size(font::tsize(font::SMALL))
                            .text_color(theme.text_4)
                            .whitespace_nowrap()
                            .child(desc)
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    // 日期区间：分段控件，选中段白底描边
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(radius::MD))
                            .bg(theme.surface_4)
                            .children(DateFilter::all().into_iter().map(|filter| {
                                let active = self.date_filter == filter;
                                let theme = self.theme;
                                div()
                                    .id(SharedString::from(format!(
                                        "date-seg-{}",
                                        filter.label()
                                    )))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(font::s(26.0)))
                                    .px(px(10.0))
                                    .rounded(px(radius::SM))
                                    .text_size(font::tsize(font::SMALL))
                                    .bg(if active { theme.surface } else { theme.surface_4 })
                                    .when(active, |s| s.border_1().border_color(theme.line))
                                    .text_color(if active { theme.text_1 } else { theme.text_3 })
                                    .cursor_pointer()
                                    .tooltip(widgets::tip(
                                        SharedString::from(format!(
                                            "只看{}的文件",
                                            filter.label()
                                        )),
                                        theme,
                                    ))
                                    .hover(move |s| {
                                        if active {
                                            s
                                        } else {
                                            s.bg(theme.surface_hover)
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_date_filter(filter, cx)
                                    }))
                                    .child(filter.label())
                            }))
                            // 分段按钮同样拿不到 hitbox，把各段矩形交给 head 代收点击
                            .on_children_prepainted({
                                let slot = self.date_seg_bounds.clone();
                                move |bounds, _, _| slot.set(bounds.to_vec())
                            }),
                    )
                    .child(if let Some(text) = &self.pending_refresh {
                        let label = format!("{text}，点此刷新");
                        let theme = self.theme;
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(font::s(26.0)))
                            .px(px(9.0))
                            .rounded(px(radius::SM))
                            .bg(theme.tint_warn)
                            .border_1()
                            .border_color(theme.warn_line)
                            .text_size(font::tsize(font::SMALL))
                            .text_color(theme.warn_text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_current(cx)))
                            .child(icons::icon(icons::g::WARN, 12.0, theme.warn_text))
                            .child(label.clone())
                            .id("pending-refresh")
                            .tooltip(widgets::tip(label.clone(), theme))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    // 软件注册页：就地一个「添加软件」，对应侧栏标题后面的「+」
                    .when(self.activity == Activity::Software, |el| {
                        el.child(widgets::tool_button_icon(
                            icons::g::ADD,
                            "添加软件",
                            theme,
                            false,
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.open_add_software_dialog(window, cx)
                            }),
                        ))
                    })
                    // 视图切换 / 刷新 / 扫描：从原顶栏下沉到这里（顶栏留给导航+搜索+窗口按钮）
                    .child(self.render_view_tools(cx)),
            );

        head = head.child(head_row);
        // 第二行：类型胶囊，紧贴快速功能下面、右对齐
        if chips_visible {
            head = head.child(
                div()
                    .flex()
                    .justify_end()
                    .w_full()
                    .child(self.render_type_chips(cx)),
            );
        }

        let body: AnyElement = if is_organize {
            self.render_organize(cx).into_any_element()
        } else if self.activity == Activity::Categories && self.categories.is_empty() {
            // 自定义分类一个都没建时，内容区给一张能直接动手的空态卡，
            // 而不是落到首页（用户点分类图标是想进分类页）。
            empty_state(
                icons::g::TAG,
                SharedString::from("还没有自定义分类"),
                Some(SharedString::from(
                    "分类是把不同目录里的文件按用途归到一起，比如「项目资料」「合同」",
                )),
                theme,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(font::s(28.0)))
                    .mt(px(6.0))
                    .px(px(14.0))
                    .rounded(px(radius::SM))
                    .bg(theme.brand)
                    .text_color(theme.on_brand)
                    .text_size(font::tsize(font::SMALL))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.brand_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_text_dialog(
                            DialogKind::NewCategory,
                            String::new(),
                            window,
                            cx,
                        )
                    }))
                    .child("新建分类"),
            )
            .into_any_element()
        } else if self.items.is_empty() {
            let searching = !self.keyword.trim().is_empty();
            let mut empty = if searching {
                empty_state(
                    icons::g::SEARCH,
                    SharedString::from(format!("没有匹配“{}”的文件", self.keyword.trim())),
                    Some(SharedString::from(
                        "换个关键字试试，或点搜索框右侧的 × 清空后回到列表",
                    )),
                    theme,
                )
            } else {
                empty_state(
                    if self.loading {
                        icons::g::SYNC
                    } else {
                        icons::g::FOLDER_OPEN
                    },
                    if self.loading {
                        "正在加载…"
                    } else {
                        "这里还没有文件"
                    },
                    Some(SharedString::from(
                        "先在「指定目录」里添加扫描范围并扫描，索引建立后这里就有内容",
                    )),
                    theme,
                )
            };
            if !self.loading && !searching && self.roots.is_empty() {
                empty = empty.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(font::s(28.0)))
                        .mt(px(6.0))
                        .px(px(14.0))
                        .rounded(px(radius::SM))
                        .bg(theme.brand)
                        .text_color(theme.on_brand)
                        .text_size(font::tsize(font::SMALL))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.brand_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.add_root(cx)))
                        .child("添加扫描范围"),
                );
            }
            empty.into_any_element()
        } else if self.shown_items().is_empty() {
            // 类型胶囊把这一页筛空了：给一句能直接回去的话，而不是"这里还没有文件"
            empty_state(
                icons::g::SEARCH,
                SharedString::from("这一页没有该类型的文件"),
                Some(SharedString::from(
                    "点上方胶囊里的「全部」回到完整列表，或换个类型看看",
                )),
                theme,
            )
            .into_any_element()
        } else {
            match self.view_mode {
                ViewMode::Waterfall => self.render_waterfall(cx).into_any_element(),
                ViewMode::Grid => self.render_grid(cx).into_any_element(),
                ViewMode::List => self.render_list(cx).into_any_element(),
            }
        };

        // 底部路径条：面包屑（每段可点回上级），右侧状态。设计文档 3.14
        let (status_label, status_text, status_hint) = if theme.dark {
            let white = gpui::rgb(0xffffff);
            (white, white, white)
        } else {
            (theme.text_2, theme.text_3, theme.text_4)
        };
        let mut crumbs = div().flex().items_center().gap(px(2.0)).overflow_hidden();
        let raw = self.entry_path();
        if !raw.is_empty() && raw.contains('\\') {
            let parts: Vec<&str> = raw.split('\\').filter(|s| !s.is_empty()).collect();
            let mut acc = String::new();
            for (index, part) in parts.iter().enumerate() {
                acc.push_str(part);
                let target = format!("{acc}\\");
                acc.push('\\');
                let active = index + 1 == parts.len();
                crumbs = crumbs.child(
                    div()
                        .id(SharedString::from(format!("crumb-{target}")))
                        .px(px(5.0))
                        .h(px(font::s(20.0)))
                        .flex()
                        .items_center()
                        .rounded(px(radius::SM))
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(if active { status_label } else { status_text })
                        .cursor_pointer()
                        .tooltip(widgets::tip(
                            SharedString::from(format!("跳到 {part}")),
                            theme,
                        ))
                        .hover(move |s| s.bg(theme.surface_4).text_color(theme.text_1))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Entry::Folder(target.clone()), cx)
                        }))
                        .child((*part).to_string()),
                );
                if !active {
                    crumbs = crumbs.child(icons::icon(
                        icons::g::CHEVRON_RIGHT,
                        9.0,
                        status_hint,
                    ));
                }
            }
        } else {
            crumbs = crumbs.child(
                div()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(status_text)
                    .child(raw),
            );
        }

        let path_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .h(px(font::s(26.0)))
            .px(px(12.0))
            .flex_shrink_0()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.line)
            .child(crumbs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(status_hint)
                    .child(icons::icon(icons::g::INFO, 11.0, status_hint))
                    .child(if is_organize {
                        // 整理页没有分页，底部说明按"组"计数
                        format!(
                            "共 {} 组",
                            self.organize_groups().len()
                        )
                    } else {
                        format!("已显示 {} / {}", self.shown_items().len(), self.total)
                    }),
            );

        // 在「指定目录」里点进某个范围时，内容区左侧再挂一棵文件夹树（只有文件夹）
        let show_tree = matches!(self.activity, Activity::Roots) && self.tree_root.is_some();
        let middle: AnyElement = if show_tree {
            div()
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(self.render_tree(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(body),
                )
                .into_any_element()
        } else if !self.keyword.trim().is_empty() && !is_organize {
            // 搜索结果页：左侧一条窄的历史栏，右侧是结果列表
            div()
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(self.render_search_history(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(body),
                )
                .into_any_element()
        } else {
            body
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(theme.surface_2)
            .child(head)
            .child(middle)
            .child(path_bar)
    }

    /// 搜索结果页左侧的窄历史栏：最近 100 次回车确认的关键词，点一条就换着搜
    fn render_search_history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let mut col = div()
            .id("search-history-scroll")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .w(px(font::s(150.0)))
            .h_full()
            .flex_shrink_0()
            .py(px(8.0))
            .px(px(6.0))
            .bg(theme.surface_2)
            .border_r_1()
            .border_color(theme.line)
            .overflow_y_scroll();

        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(font::s(22.0)))
                .px(px(4.0))
                .mb(px(2.0))
                .flex_shrink_0()
                .child(
                    div()
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .child("搜索历史"),
                )
                .child(if self.search_history.is_empty() {
                    div().into_any_element()
                } else {
                    div()
                        .id("search-history-clear")
                        .px(px(4.0))
                        .rounded(px(radius::SM))
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .cursor_pointer()
                        .tooltip(widgets::tip(SharedString::from("清空搜索历史"), theme))
                        .hover(move |s| s.bg(theme.surface_hover).text_color(theme.text_1))
                        .on_click(cx.listener(|this, _, _, cx| this.clear_search_history(cx)))
                        .child("清空")
                        .into_any_element()
                }),
        );

        if self.search_history.is_empty() {
            col = col.child(
                div()
                    .px(px(4.0))
                    .py(px(6.0))
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child("搜过的词会留在这里"),
            );
        }

        for (index, keyword) in self.search_history.iter().enumerate() {
            let active = keyword.as_str() == self.keyword.trim();
            let text = keyword.clone();
            // 分组名：整行 hover 时行尾那颗删除小叉才亮起来
            let group = SharedString::from(format!("search-history-group-{index}"));
            col = col.child(
                div()
                    .id(SharedString::from(format!("search-history-{index}")))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .h(px(font::s(24.0)))
                    .pl(px(6.0))
                    .pr(px(3.0))
                    .flex_shrink_0()
                    .rounded(px(radius::SM))
                    .when(active, |s| s.bg(theme.surface))
                    .hover(move |s| s.bg(theme.surface_hover))
                    // 点词条主体才触发搜索；删除按钮单独在右侧，不在这棵子树里，
                    // 免得点 × 时连带把词又搜一遍
                    .child(
                        div()
                            .id(SharedString::from(format!("search-history-label-{index}")))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .cursor_pointer()
                            .text_size(font::tsize(font::SMALL))
                            .text_color(if active { theme.text_1 } else { theme.text_2 })
                            .tooltip(widgets::tip(SharedString::from(text.clone()), theme))
                            .hover(move |s| s.text_color(theme.text_1))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_search_history(text.clone(), window, cx)
                            }))
                            .child(icons::icon(
                                icons::g::HISTORY,
                                11.0,
                                if active { theme.text_2 } else { theme.text_4 },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(keyword.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .opacity(0.28)
                            .group_hover(group, |s| s.opacity(1.0))
                            .child(widgets::icon_button(
                                icons::g::CLOSE,
                                14.0,
                                theme,
                                true,
                                "删除这条记录",
                                cx.listener(move |this, _, _, cx| {
                                    this.remove_search_history(index, cx)
                                }),
                            )),
                    ),
            );
        }

        col
    }

    fn entry_path(&self) -> String {
        match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => p.clone(),
            Entry::Software(_) | Entry::Category(_) => self.page_desc(),
            _ => String::new(),
        }
    }

    /// 当前目录（状态环的"目录预热"按它算）；首页 / 软件 / 分类这些没有具体目录
    fn scope_path(&self) -> Option<String> {
        match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => Some(p.clone()),
            _ => None,
        }
    }

    /// 卡片宽度：按内容区实际宽度均分列数，最后一行铺满到右边框。
    /// Win11 资源管理器的做法是格子等宽、除不尽的空间留在最右；但这里格子数少、
    /// 窗口一宽最右就可能空出接近一整张卡片的宽度，很难看，所以改成"均分铺满"：
    /// 先按最小宽 150 求列数，再把剩余空间均摊进每张卡片（上限约 1.35 倍）。
    fn card_width(&self) -> f32 {
        // 卡片最小宽度与列间距跟着界面字号一起缩放：字大了格子也要大，
        // 否则文件名两行放不下会被裁掉（1.20/1.35 档位尤其明显）
        let sc = font::scale();
        let avail = self.content_w.get()
            - 2.0 * 18.0   // 内容区左右内边距 px(18)
            - 26.0;        // 右侧滚动条占位 + 一帧宽度误差的余量（不足会顶出右边框）
        if avail <= CARD_W_GRID * sc {
            return CARD_W_GRID * sc;
        }
        let gap = 12.0 * sc;
        let min_w = CARD_W_GRID * sc;
        let mut cols = ((avail + gap) / (min_w + gap)).floor().max(1.0);
        let mut width = (avail - gap * (cols - 1.0)) / cols;
        // 剩余空间太大（卡片被拉得比最小值宽 35% 以上）就再加一列，卡片不至于被拉胖
        while width > min_w * 1.35 && cols < 40.0 {
            cols += 1.0;
            width = (avail - gap * (cols - 1.0)) / cols;
        }
        width.clamp(min_w, min_w * 1.30)
    }

    /// 内容区滚动容器外面那层：负责回填宽度 + 画滚动条。
    /// 宽度是在 canvas 的 prepaint 里拿到的（此时布局已算完），
    /// 和渲染卡片用的值差一帧，所以宽度一变就 defer 一次重绘，把卡片重新排一遍。
    fn scroll_scaffold<T: IntoElement>(
        &self,
        body: T,
        handle: gpui::ScrollHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let slot = self.content_w.clone();
        let entity = cx.entity();
        let probe = gpui::canvas(
            move |bounds, window, cx| {
                let w = bounds.size.width.as_f32();
                if (slot.get() - w).abs() > 1.0 {
                    slot.set(w);
                    let entity = entity.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(body)
            .child(widgets::v_scrollbar(handle, theme))
            .child(probe)
    }

    /// 4.0.9：虚拟列表骨架 = 列表本身 + 自绘滚动条 + 宽度探针。
    /// 宽度探针必须留着：网格列数、瀑布流列数、卡片宽度全靠它回填 content_w。
    fn list_scaffold<T: IntoElement>(
        &self,
        body: T,
        state: &gpui::ListState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let slot = self.content_w.clone();
        let entity = cx.entity();
        let probe = gpui::canvas(
            move |bounds, window, cx| {
                let w = bounds.size.width.as_f32();
                if (slot.get() - w).abs() > 1.0 {
                    slot.set(w);
                    let entity = entity.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0();
        // 自绘滚动条：ListState 给得出视口高度、最大偏移与当前偏移，画一条跟手的滑轨
        let bar_state = state.clone();
        let bar = widgets::mask_quad(move |window| {
            let view = bar_state.viewport_bounds();
            let max = bar_state.max_offset_for_scrollbar();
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
            let offset = -bar_state.scroll_px_offset_for_scrollbar().y;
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
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(body)
            .child(bar)
            .child(probe)
    }

    fn render_waterfall(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.list_state.clone();
        let card_w = self.card_width();
        // 4.0.9：只渲染视口内的行。分组标题一行、组内卡片按列数一行，末尾「加载更多」一行，
        // 行数由 ensure_rows 预先拍平，滚动时不再每帧重建整页元素。
        let body = gpui::list(
            state.clone(),
            cx.processor(move |this, ix: usize, _window, cx| {
                let Some(row) = this.wf_rows.get(ix) else {
                    return div().into_any_element();
                };
                match row {
                    WfRow::Head(label, count) => this.render_wf_head(label, *count),
                    WfRow::More => this.render_wf_more(cx),
                    WfRow::Cards(ids) => {
                        let mut line = div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .content_start()
                            .w_full()
                            .gap(px(font::s(12.0)))
                            .pb(px(18.0));
                        for &i in ids {
                            if let Some(item) = this.items.get(i) {
                                line = line.child(this.render_card_inner(item, card_w, cx));
                            }
                        }
                        line.into_any_element()
                    }
                }
            }),
        )
        .flex_1()
        .min_h(px(0.0))
        .px(px(18.0))
        .pb(px(12.0));
        self.list_scaffold(body, &state, cx)
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.list_state.clone();
        let (_, cell_w) = self.icon_layout();
        let row_h = self.icon_cell_height(cell_w) + font::s(20.0);
        // 4.0.9：按"行"虚拟化——每行放 cols 个格子，只渲染视口内那几行
        let body = gpui::list(
            state.clone(),
            cx.processor(move |this, ix: usize, _window, cx| {
                let (cols, cell_w) = this.icon_layout();
                let mut line = div()
                    .flex()
                    .items_start()
                    .w_full()
                    .gap(px(font::s(20.0)))
                    .h(px(row_h))
                    .flex_shrink_0();
                for c in 0..cols {
                    let Some(&i) = this.shown_ids.get(ix * cols + c) else {
                        break;
                    };
                    let Some(item) = this.items.get(i) else {
                        continue;
                    };
                    line = line.child(this.render_icon_cell(item, cell_w, cx));
                }
                line.into_any_element()
            }),
        )
        .flex_1()
        .min_h(px(0.0))
        .px(px(18.0))
        .pt(px(8.0))
        .pb(px(16.0));
        self.list_scaffold(body, &state, cx)
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let state = self.list_state.clone();

        // 表头可点击排序：点同一列切升降序；排序箭头用 Fluent 的上下箭头图标。
        // 4.0.9 起表头放在滚动区外面钉住，往下翻十几屏也还能点排序。
        // 4.0.10 修错位：表头原来只留 10px 内距，而列表正文在滚动列表上另加了 14px 左右内距，
        // 于是表头整体比行内容左偏 14px、右端也差 14px。表头内距改成 14 + 10 = 24，
        // 与「正文 14 + 行 10」同宽，四列才对得上。
        let sort_key = self.sort_key.clone();
        let sort_order = self.sort_order.clone();
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .h(px(font::s(32.0)))
            .flex_shrink_0()
            .px(px(24.0))
            .border_b_1()
            .border_color(theme.line)
            .text_size(font::tsize(font::SMALL))
            .text_color(theme.text_2)
            .child(div().w(px(20.0)));
        for (label, key, width, align_right) in [
            ("名称", "name", 0.0f32, false),
            ("类型", "", 64.0, false),
            ("大小", "size", 80.0, true),
            ("修改时间", "time", 108.0, true),
        ] {
            let active = !key.is_empty() && sort_key == key;
            let key_string = key.to_string();
            let cell = div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .text_color(if active { theme.brand } else { theme.text_2 });
            let cell = if width > 0.0 {
                if align_right {
                    cell.w(px(width)).justify_end()
                } else {
                    cell.w(px(width))
                }
            } else {
                cell.flex_1()
            };
            let mut cell = cell
                .id(SharedString::from(format!("th-{label}")))
                .cursor_pointer()
                .tooltip(widgets::tip(
                    SharedString::from(if key.is_empty() {
                        label.to_string()
                    } else {
                        format!("按{label}排序")
                    }),
                    theme,
                ))
                .hover(move |s| s.text_color(theme.text_2))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !key_string.is_empty() {
                        this.toggle_sort(&key_string, cx);
                    }
                }))
                .child(label);
            if active {
                cell = cell.child(icons::icon(icons::g::SORT, 11.0, theme.brand));
            }
            header = header.child(cell);
        }

        // 4.0.9：正文按行虚拟化，一页 200 条还是两千条，渲染成本只跟视口高度有关
        let body = gpui::list(
            state.clone(),
            cx.processor(|this, ix: usize, _window, cx| {
                let Some(&i) = this.shown_ids.get(ix) else {
                    return div().into_any_element();
                };
                let Some(item) = this.items.get(i) else {
                    return div().into_any_element();
                };
                this.render_list_row(item, cx).into_any_element()
            }),
        )
        .flex_1()
        .min_h(px(0.0))
        .px(px(14.0))
        .pb(px(12.0));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(header)
            .child(self.list_scaffold(body, &state, cx))
    }

    /// 列表视图的一行（4.0.9 从 render_list 的循环体里抽出来，供虚拟列表按需调用）
    fn render_list_row(&self, item: &FileItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let selected = self.selected_id == Some(item.id);
        let row_id = item.id;
        let is_directory = item.is_directory;
        let extension = item.extension.clone();
        let file_name = item.file_name.clone();
        let type_text = if is_directory {
            "文件夹".to_string()
        } else {
            extension.to_uppercase()
        };
        let size_text = if is_directory {
            "—".to_string()
        } else {
            human_size(item.file_size)
        };
        let time_text = human_time(item.update_time.as_deref());
        let item = item.clone();
        div()
            .id(("row", row_id as usize))
            .flex()
            .items_center()
            .gap(px(12.0))
            // 行宽必须自己撑满：虚拟列表给每个 item 的宽度是按内容来的，
            // 不写 w_full 时整行会缩成"图标 + 文件名"的自然宽度，
            // 后面三列跟着往左跑，和表头完全对不上。
            .w_full()
            // 行高 38 + 上下 0 内距：比之前的 32 舒展，一屏仍能看 13 行
            .h(px(font::s(32.0)))
            .flex_shrink_0()
            .px(px(10.0))
            .rounded(px(radius::SM))
            .when(selected, |s| {
                s.bg(theme.tint_brand).border_1().border_color(theme.brand_line)
            })
            .cursor_pointer()
            .hover(move |s| {
                if selected {
                    s
                } else {
                    s.bg(theme.surface_hover)
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_card(&item, window, cx)
            }))
            // 列表行也能拖到左侧目录树上直接移动
            .on_drag(
                FileDrag {
                    ids: vec![row_id],
                    label: file_name.clone(),
                },
                move |drag: &FileDrag, _offset, _window, cx| {
                    cx.new(|_| DragGhost {
                        label: drag.label.clone(),
                        theme,
                    })
                },
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    let snapshot = this.items.iter().find(|i| i.id == row_id).cloned();
                    if let Some(found) = snapshot {
                        this.open_menu(&found, x, y, cx);
                    }
                }),
            )
            .child(if is_directory {
                widgets::folder_icon(20.0).into_any_element()
            } else {
                type_icon(&extension, 20.0).into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(font::tsize(font::BODY))
                    .text_color(theme.text_1)
                    .child(file_name),
            )
            .child(
                div()
                    .w(px(64.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_3)
                    .child(type_text),
            )
            .child(
                div()
                    .w(px(80.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_3)
                    .child(size_text),
            )
            .child(
                div()
                    .w(px(108.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child(time_text),
            )
            .into_any_element()
    }

    /// 瀑布流分组标题（今天 / 昨天 / 本周内 / 本月内 / 更早）
    fn render_wf_head(&self, label: &'static str, count: usize) -> AnyElement {
        let theme = self.theme;
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(font::s(44.0)))
            .mb(px(14.0))
            .child(
                div()
                    .text_size(font::tsize(font::SMALL * 1.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_2)
                    .child(label),
            )
            .child(widgets::pill(
                count.to_string(),
                theme.surface_4,
                theme.text_4,
            ))
            .into_any_element()
    }

    /// 瀑布流末尾的「加载更多」
    fn render_wf_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let label = format!("加载更多（已显示 {} / {}）", self.items.len(), self.total);
        div()
            .flex()
            .justify_center()
            .w_full()
            .py(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(font::s(28.0)))
                    .px(px(16.0))
                    .rounded(px(14.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_2)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(theme.line_strong))
                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                    .child(label),
            )
            .into_any_element()
    }

    fn render_card(&self, item: &FileItem, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_card_inner(item, CARD_W_WATERFALL * font::scale(), cx)
    }

    /// 卡片：**媒体区 : 信息区 = 2 : 1**，固定不变。
    /// 媒体区高度 = 卡片宽 × 2/3，信息区固定 56，宽高比与内容多少、有无缩略图都无关，
    /// 这样瀑布和网格里所有卡片的白色信息条高度一致，扫视时不会参差。
    fn render_card_inner(
        &self,
        item: &FileItem,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.selected_id == Some(item.id);
        let item = item.clone();
        let is_directory = item.is_directory;
        let file_name = item.file_name.clone();
        let extension = item.extension.clone();
        let update_time = item.update_time.clone();
        let card_id = item.id;
        let size_text = if is_directory {
            "文件夹".to_string()
        } else {
            human_size(item.file_size)
        };
        let thumb = self.thumbs.get(&card_id).cloned();
        let media_height = (width * 2.0 / 3.0).round();
        // 信息区：只放"文件名 + 大小/日期"两行；高度跟着字号一起缩放，
        // 否则放大档位下文件名会被卡片底边裁掉半行
        let info_height = font::s(50.0);
        let pad_x = font::s(9.0);

        let media: AnyElement = match thumb {
            Some(image) => gpui::img(image)
                .object_fit(ObjectFit::Cover)
                .w_full()
                .h_full()
                .into_any_element(),
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .h_full()
                .child(if is_directory {
                    widgets::folder_icon(media_height * 0.42).into_any_element()
                } else {
                    type_icon(&extension, media_height * 0.42).into_any_element()
                })
                .into_any_element(),
        };

        div()
            .id(("card", card_id as usize))
            .flex()
            .flex_col()
            .w(px(width))
            .rounded(px(radius::LG))
            .bg(theme.surface)
            .border_1()
            .border_color(if selected { theme.brand } else { theme.line })
            .cursor_pointer()
            .overflow_hidden()
            .shadow_sm()
            .hover(move |s| {
                if selected {
                    s
                } else {
                    s.border_color(theme.line_strong)
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_card(&item, window, cx)
            }))
            // 可以按住卡片拖到左侧目录树上直接移动（拖影是一个小标签）
            .on_drag(
                FileDrag {
                    ids: vec![card_id],
                    label: file_name.clone(),
                },
                move |drag: &FileDrag, _offset, _window, cx| {
                    cx.new(|_| DragGhost {
                        label: drag.label.clone(),
                        theme,
                    })
                },
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    let snapshot = this.items.iter().find(|i| i.id == card_id).cloned();
                    if let Some(found) = snapshot {
                        this.open_menu(&found, x, y, cx);
                    }
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(media_height))
                    .w_full()
                    .overflow_hidden()
                    .bg(if selected { theme.tint_brand } else { theme.surface_4 })
                    .child(media),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_start()
                    .gap(px(font::s(3.0)))
                    .h(px(info_height))
                    .px(px(pad_x))
                    .pt(px(font::s(8.0)))
                    .pb(px(font::s(5.0)))
                    .child(
                        div()
                            .text_size(font::tsize(font::SMALL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_1)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(file_name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(size_text)
                            .child(human_time(update_time.as_deref())),
                    ),
            )
    }

    /// 图标模式的格子宽度：网格不再画卡片框，格子可以比卡片窄（648 → 118 起），
    /// 算法照旧——按内容区宽度求列数、把余量均摊进每格，保持"最右不留一条大空白"。
    fn icon_cell_width(&self) -> f32 {
        // 列数与宽度必须同源，统一由 icon_layout 算，避免一处多一列一处少一列
        self.icon_layout().1
    }

    /// 图标模式（3.2）：内容区不再给每个文件套一层框，直接"图标 + 文件名"。
    /// 参照 arke / Win11 大图标：格子底色透明，只有 hover 与选中才出现圆角淡底；
    /// 大小、类型、修改时间收进 tooltip（详情栏本来就有），格子只留可辨认的图标与名字。
    fn render_icon_cell(
        &self,
        item: &FileItem,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.selected_id == Some(item.id);
        let item = item.clone();
        let is_directory = item.is_directory;
        let file_name = item.file_name.clone();
        let extension = item.extension.clone();
        let cell_id = item.id;
        let thumb = self.thumbs.get(&cell_id).cloned();
        // 图标随格子宽度走：格子窄时 72，铺得宽时最多到 88，避免大格子里飘着一个小图标
        let icon_box = (width * 0.56).clamp(72.0, 88.0);
        // tooltip 里补回被格子省掉的信息，扫视用图标、确认用悬浮
        let tip_text = format!(
            "{}\n{} · {}\n{}",
            item.file_name,
            if is_directory {
                "文件夹".to_string()
            } else {
                extension.to_uppercase()
            },
            if is_directory {
                "—".to_string()
            } else {
                human_size(item.file_size)
            },
            human_time(item.update_time.as_deref())
        );

        let media: AnyElement = match thumb {
            Some(image) => div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(icon_box))
                .h(px(icon_box))
                .rounded(px(6.0))
                .overflow_hidden()
                .child(
                    gpui::img(image)
                        .object_fit(ObjectFit::Cover)
                        .w_full()
                        .h_full(),
                )
                .into_any_element(),
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(icon_box))
                .h(px(icon_box))
                .child(if is_directory {
                    widgets::folder_icon(icon_box * 0.9).into_any_element()
                } else {
                    type_icon(&extension, icon_box * 0.86).into_any_element()
                })
                .into_any_element(),
        };

        div()
            .id(("icon", cell_id as usize))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .w(px(width))
            .min_w(px(width))
            .max_w(px(width))
            // 4.0.9：高度钉死，虚拟列表才知道一行占多高（否则每帧都要重新测量所有格子）
            .h(px(self.icon_cell_height(width)))
            // 长文件名不能把格子撑宽：裁掉溢出，名字只在自己格子里省略
            .overflow_hidden()
            .pt(px(14.0))
            .pb(px(10.0))
            .px(px(6.0))
            .rounded(px(8.0))
            // 没有框：常态透明，靠 hover / 选中底色表达状态
            .when(selected, |s| s.bg(theme.tint_brand))
            .cursor_pointer()
            .hover(move |s| if selected { s } else { s.bg(theme.surface_hover) })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_card(&item, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    let snapshot = this.items.iter().find(|i| i.id == cell_id).cloned();
                    if let Some(found) = snapshot {
                        this.open_menu(&found, x, y, cx);
                    }
                }),
            )
            .child(media)
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(font::tsize(font::SMALL))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if selected { theme.brand } else { theme.text_1 })
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(file_name),
            )
            .tooltip(widgets::tip(tip_text, theme))
    }

    // ------------------------------------------------------------ 渲染：整理页

    /// 整理页的一块成员：全名、完整路径、大小、时间，外加标签（保留 / #n / v1）与内容判定。
    /// 整理页的统一分组：重复组与版本组并成一份清单，同基名的文件合并成一行。
    fn organize_groups(&self) -> Vec<OrganizeGroup> {
        use std::collections::HashMap;
        let mut map: HashMap<String, OrganizeGroup> = HashMap::new();
        let mut order: Vec<String> = Vec::new();

        // 1) 内容重复的组：哈希相同，全部标“内容一致”
        for group in self.dup_groups.iter() {
            let keep = group
                .items
                .iter()
                .find(|i| i.id == group.keep_id)
                .or_else(|| group.items.first());
            let Some(keep) = keep else { continue };
            let ext = keep.extension.clone();
            let (stem, _) = crate::data::versions::split_version(&keep.file_name);
            let stem = tidy_stem(&stem);
            let key = format!("{}|{}", stem.to_lowercase(), ext.to_lowercase());
            let label = format!("{}.{}", stem, ext);
            if !map.contains_key(&key) {
                order.push(key.clone());
                map.insert(
                    key.clone(),
                    OrganizeGroup {
                        key: key.clone(),
                        label,
                        ext: ext.clone(),
                        ..Default::default()
                    },
                );
            }
            if let Some(entry) = map.get_mut(&key) {
                for item in group.items.iter() {
                    entry.add(OrganizeItem {
                        name: item.file_name.clone(),
                        path: item.current_path.clone(),
                        dir: item.parent_path.clone(),
                        size: item.file_size,
                        time: item.update_time.clone(),
                        same: true,
                        keep: item.id == keep.id,
                        version: None,
                        hash: group.hash.clone(),
                    });
                }
            }
        }

        // 2) 同名不同版本的组：按版本标记拆开，内容一致的仍标“内容一致”
        for group in self.ver_groups.iter() {
            let ext = group.ext.clone();
            let stem = tidy_stem(&group.stem);
            let key = format!("{}|{}", stem.to_lowercase(), ext.to_lowercase());
            let label = format!("{}.{}", stem, ext);
            if !map.contains_key(&key) {
                order.push(key.clone());
                map.insert(
                    key.clone(),
                    OrganizeGroup {
                        key: key.clone(),
                        label,
                        ext: ext.clone(),
                        ..Default::default()
                    },
                );
            }
            if let Some(entry) = map.get_mut(&key) {
                for e in group.items.iter() {
                    let version = if e.version.trim().is_empty() || e.version == "-" {
                        None
                    } else {
                        Some(e.version.clone())
                    };
                    entry.add(OrganizeItem {
                        name: e.item.file_name.clone(),
                        path: e.item.current_path.clone(),
                        dir: e.item.parent_path.clone(),
                        size: e.item.file_size,
                        time: e.item.update_time.clone(),
                        same: e.same_content,
                        keep: false,
                        version,
                        hash: e.hash.clone(),
                    });
                }
            }
        }

        let mut out: Vec<OrganizeGroup> = order
            .into_iter()
            .filter_map(|k| map.remove(&k))
            .filter(|g| g.total > 1)
            .collect();
        for group in out.iter_mut() {
            group.finalize();
        }
        out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        out
    }

    fn organize_member_row(
        &self,
        index: usize,
        tag: String,
        tag_bg: gpui::Rgba,
        tag_fg: gpui::Rgba,
        name: String,
        path: String,
        size: i64,
        time: Option<String>,
        note: Option<String>,
        theme: Theme,
    ) -> AnyElement {
        div()
            .id(("org-member", index))
            .flex()
            .items_start()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(9.0))
            .when(index > 0, |s| s.border_t_1().border_color(theme.line_soft))
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(1.0))
                    .child(widgets::pill(tag, tag_bg, tag_fg)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(font::tsize(font::BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_1)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(path),
                    )
                    .children(note.map(|text| {
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_3)
                            .child(text)
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(84.0))
                    .text_right()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_3)
                    .child(human_size(size)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(72.0))
                    .text_right()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child(human_time(time.as_deref())),
            )
            .into_any_element()
    }

    /// 整理页：左侧一份清单（同基名文件合并成一行），右侧呈现选中那一组的全部成员。
    /// 成员按“内容一致 / 版本”标注，一个文件的副本与各版本在一屏里全看到。
    fn render_organize(&self, cx: &mut Context<Self>) -> AnyElement {
        let _ = cx;
        let theme = self.theme;
        let groups = self.organize_groups();
        let filter = self.organize_filter.trim().to_lowercase();
        let visible: Vec<&OrganizeGroup> = groups
            .iter()
            .filter(|g| {
                filter.is_empty()
                    || g.label.to_lowercase().contains(&filter)
                    || g.items
                        .iter()
                        .any(|i| i.name.to_lowercase().contains(&filter))
            })
            .collect();

        if visible.is_empty() {
            let desc = if groups.is_empty() {
                "先让索引在后台算完文件哈希（进度可在活动栏底部看到）"
            } else {
                "换个关键词，或清空侧栏的搜索框"
            };
            return empty_state(
                icons::g::DUPLICATE,
                if groups.is_empty() {
                    "还没有发现重复与版本"
                } else {
                    "没有匹配的文件组"
                },
                Some(SharedString::from(desc)),
                theme,
            )
            .into_any_element();
        }

        let group: &OrganizeGroup = self
            .organize_selected
            .as_deref()
            .and_then(|key| visible.iter().find(|g| g.key == key).copied())
            .unwrap_or(visible[0]);

        let relation = if group.versions == 0 {
            "内容一致"
        } else if group.same == 0 {
            "版本迭代"
        } else {
            "内容一致 + 版本"
        };
        let relation_desc = if group.versions == 0 {
            format!(
                "同一份内容的 {} 个副本，哈希完全一致，散在 {} 个位置；改一份不会带动其他份。",
                group.total,
                group.dirs.len()
            )
        } else if group.same == 0 {
            format!(
                "{} 个内容互不相同的版本，共 {} 份，散在 {} 个位置。",
                group.total,
                group.total,
                group.dirs.len()
            )
        } else {
            format!(
                "共 {} 份：{} 份内容完全一致，{} 个内容不同的版本，散在 {} 个位置。",
                group.total,
                group.same,
                group.versions,
                group.dirs.len()
            )
        };

        let mut members: Vec<AnyElement> = Vec::new();
        for (index, item) in group.items.iter().enumerate() {
            let (tag, tag_bg, tag_fg) = if item.same {
                ("内容一致".to_string(), theme.tint_ok, theme.ok)
            } else {
                let text = match &item.version {
                    Some(v) => format!("版本 {}", v),
                    None => "版本".to_string(),
                };
                (text, theme.tint_brand, theme.brand)
            };
            let note = if item.same {
                if item.keep {
                    "内容与同组其他份完全相同（哈希一致），建议保留这一份".to_string()
                } else {
                    "内容与同组其他份完全相同（哈希一致）".to_string()
                }
            } else {
                match &item.version {
                    Some(v) => format!("内容与同组其他份不同，是独立版本（版本标记 {}）", v),
                    None => "内容与同组其他份不同，是独立版本".to_string(),
                }
            };
            members.push(self.organize_member_row(
                index,
                tag,
                tag_bg,
                tag_fg,
                item.name.clone(),
                item.path.clone(),
                item.size,
                item.time.clone(),
                Some(note),
                theme,
            ));
        }

        div()
            .id("organize-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(18.0))
            .pt(px(4.0))
            .pb(px(16.0))
            // 组头：图标 · 代表名（可换行）· 关系胶囊 · 份数 · 大小 · 位置数
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .py(px(10.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .pt(px(2.0))
                            .child(widgets::type_icon(&group.ext, 30.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(font::tsize(font::TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_1)
                                    .child(group.label.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .child(widgets::pill(
                                        relation,
                                        if group.versions == 0 {
                                            theme.tint_warn
                                        } else {
                                            theme.tint_brand
                                        },
                                        if group.versions == 0 {
                                            theme.warn_text
                                        } else {
                                            theme.brand
                                        },
                                    ))
                                    .child(widgets::pill(
                                        format!("{} 份", group.total),
                                        theme.surface_4,
                                        theme.text_3,
                                    ))
                                    .child(widgets::pill(
                                        format!("内容一致 {}", group.same),
                                        theme.tint_ok,
                                        theme.ok,
                                    ))
                                    .when(group.versions > 0, |s| {
                                        s.child(widgets::pill(
                                            format!("版本 {}", group.versions),
                                            theme.surface_4,
                                            theme.text_3,
                                        ))
                                    })
                                    .child(widgets::pill(
                                        format!("合计 {}", human_size(group.total_size)),
                                        theme.surface_4,
                                        theme.text_3,
                                    ))
                                    .child(widgets::pill(
                                        format!("{} 个位置", group.dirs.len()),
                                        theme.surface_4,
                                        theme.text_3,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(font::tsize(font::SMALL))
                                    .text_color(theme.text_3)
                                    .child(relation_desc),
                            ),
                    ),
            )
            // 成员清单：内容一致 / 版本标记 + 全名 + 完整路径 + 大小 + 时间
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(radius::LG))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .overflow_hidden()
                    .children(members),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ 渲染：详情栏

    fn render_detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let Some(id) = self.selected_id else {
            return div();
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(304.0))
            .h_full()
            .flex_shrink_0()
            .bg(theme.surface)
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(font::s(44.0)))
                    .px(px(12.0))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.line)
                    .child(icons::icon(icons::g::INFO, 15.0, theme.text_3))
                    .child(
                        div()
                            .text_size(font::tsize(font::BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_1)
                            .child("详情"),
                    )
                    .child(div().flex_1())
                    .child(widgets::icon_button(
                        icons::g::CLOSE,
                        24.0,
                        theme,
                        true,
                        "关闭详情",
                        cx.listener(|this, _, _, cx| {
                            this.detail_visible = false;
                            this.selected_id = None;
                            cx.notify();
                        }),
                    )),
            );

        let Some(detail) = &self.detail else {
            return panel.child(
                div()
                    .p(px(16.0))
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child("正在读取…"),
            );
        };

        let path = detail.current_path.clone();
        let name = detail.file_name.clone();
        let thumb = self.thumbs.get(&id).cloned();
        let is_dir = detail.is_directory;

        // 预览区固定 4:3（w 276 → h 207），有无缩略图都不塌陷，列表切换时不跳动
        let preview: AnyElement = match (thumb, is_dir) {
            (Some(image), false) => gpui::img(image)
                .object_fit(ObjectFit::Cover)
                .w_full()
                .h_full()
                .into_any_element(),
            _ => div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .child(if is_dir {
                    widgets::folder_icon(56.0).into_any_element()
                } else {
                    type_icon(&detail.extension, 56.0).into_any_element()
                })
                .into_any_element(),
        };

        let mut scroll = div()
            .id("detail-scroll")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(14.0))
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .h(px(font::s(207.0)))
                    .rounded(px(radius::MD))
                    .overflow_hidden()
                    .bg(theme.surface_4)
                    .border_1()
                    .border_color(theme.line_soft)
                    .child(preview),
            )
            .child(
                div()
                    .pt(px(10.0))
                    .text_size(font::tsize(font::BODY + 1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_1)
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child(icons::icon(
                        if is_dir {
                            icons::g::FOLDER
                        } else {
                            icons::type_glyph(&detail.extension).0
                        },
                        11.0,
                        theme.text_4,
                    ))
                    .child(if is_dir {
                        "文件夹".to_string()
                    } else {
                        format!(
                            "{} · {}",
                            detail.extension.to_uppercase(),
                            human_size(detail.file_size)
                        )
                    }),
            )
            .child(div().h(px(8.0)))
            .child(widgets::divider(theme))
            .child(widgets::section_label("位置", theme))
            .child(widgets::kv_row("所在目录", detail.parent_path.clone(), theme))
            .child(widgets::kv_row("完整路径", detail.current_path.clone(), theme))
            .child(widgets::section_label("时间", theme))
            .child(widgets::kv_row(
                "创建",
                human_time(detail.create_time.as_deref()),
                theme,
            ))
            .child(widgets::kv_row(
                "修改",
                human_time(detail.update_time.as_deref()),
                theme,
            ))
            .child(widgets::kv_row(
                "访问",
                human_time(detail.access_time.as_deref()),
                theme,
            ))
            .child(widgets::section_label("其他", theme))
            .child(widgets::kv_row(
                "来源",
                if detail.source_type.is_empty() {
                    "—".to_string()
                } else {
                    detail.source_type.clone()
                },
                theme,
            ))
            .child(widgets::section_label("分类", theme));

        // 分类归属：一个分类一枚 chip，右侧 × 直接解除归属（只删关系行，不动索引与磁盘文件）。
        // 「加入分类」的入口在右键菜单，这里给出对称的出口，不必再摸到右键去。
        let mut cat_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .pb(px(2.0));
        if detail.categories.is_empty() {
            cat_row = cat_row.child(
                div()
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_4)
                    .child("未归入任何分类 · 右键文件可「加入到分类…」"),
            );
        } else {
            let file_id = detail.id;
            for cat in detail.categories.clone() {
                let cid = cat.id.clone();
                let cname = cat.name.clone();
                let tip = format!("点一下从「{cname}」中移除（只解除归类，不删文件）");
                let hover_bg = theme.surface_hover;
                // 整枚 chip 就是按钮：18px 的 × 单点太小，命中区做成整块更像 Win11 的 tag。
                cat_row = cat_row.child(
                    div()
                        .id(SharedString::from(format!("detail-cat-{cid}")))
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .h(px(font::s(22.0)))
                        .pl(px(8.0))
                        .pr(px(5.0))
                        .rounded(px(radius::SM))
                        .bg(theme.surface_2)
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_2)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(widgets::tip(tip.clone(), theme))
                        .child(cname.clone())
                        .child(icons::icon(icons::g::CLOSE, 11.0, theme.text_3))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_from_category(file_id, cid.clone(), cname.clone(), cx)
                        })),
                );
            }
        }
        scroll = scroll.child(cat_row);

        scroll = scroll.child(div().h(px(6.0)));

        panel = panel.child(scroll);

        // 详情栏底部：动作全部收成一排图标（打开 / 复制路径 / 打开路径 / 所在位置 / 重命名 / 删除）
        // 只放图标，文字靠悬浮提示，304 像素宽的抽屉里正好排满一行。
        let parent = detail.parent_path.clone();
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(2.0))
                .h(px(font::s(40.0)))
                .px(px(6.0))
                .pb(px(4.0))
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.line)
                .child(widgets::icon_button(
                    icons::g::OPEN_FILE,
                    30.0,
                    theme,
                    true,
                    "打开",
                    cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| {
                            if detail_is_dir(&this.detail) {
                                this.navigate(Entry::Folder(path.clone()), cx);
                            } else {
                                let _ = services::open_file(path.clone());
                            }
                        }
                    }),
                ))
                .child(widgets::icon_button(
                    icons::g::COPY,
                    30.0,
                    theme,
                    true,
                    "复制路径",
                    cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| {
                            let _ =
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                            this.toast = Some(("路径已复制".into(), Instant::now()));
                            cx.notify();
                        }
                    }),
                ))
                .child(widgets::icon_button(
                    icons::g::FOLDER_OPEN,
                    30.0,
                    theme,
                    true,
                    "打开路径",
                    cx.listener({
                        let path = path.clone();
                        move |_this, _, _, _cx| {
                            let _ = services::open_folder(path.clone());
                        }
                    }),
                ))
                .child(widgets::icon_button(
                    icons::g::FOLDER,
                    30.0,
                    theme,
                    true,
                    "所在位置",
                    cx.listener({
                        let parent = parent.clone();
                        move |this, _, _, cx| {
                            this.navigate(Entry::Folder(parent.clone()), cx);
                        }
                    }),
                ))
                .child(widgets::icon_button(
                    icons::g::EDIT,
                    30.0,
                    theme,
                    true,
                    "重命名",
                    cx.listener(move |this, _, window, cx| {
                        if let Some(id) = this.selected_id {
                            let name = this
                                .detail
                                .as_ref()
                                .map(|d| d.file_name.clone())
                                .unwrap_or_default();
                            this.open_text_dialog(DialogKind::Rename(id), name, window, cx);
                        }
                    }),
                ))
                .child(widgets::icon_button(
                    icons::g::DELETE,
                    30.0,
                    theme,
                    true,
                    "删除",
                    cx.listener({
                        let name = name.clone();
                        move |this, _, _, cx| {
                            if let Some(id) = this.selected_id {
                                this.dialog = Some(Dialog::DeleteFile {
                                    id,
                                    name: name.clone(),
                                });
                                cx.notify();
                            }
                        }
                    }),
                )),
        );
        panel
    }

    // ------------------------------------------------------------ 渲染：设置

    fn cfg_bool(&self, key: &str, fallback: bool) -> bool {
        self.config
            .get(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(fallback)
    }

    fn cfg_str(&self, key: &str, fallback: &str) -> String {
        self.config
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(fallback)
            .to_string()
    }

    fn cfg_i64(&self, key: &str, fallback: i64) -> i64 {
        self.config
            .get(key)
            .and_then(|v| v.as_i64())
            .unwrap_or(fallback)
    }

    /// 改单个配置项：写盘 → 回读 → 重绘。设置页所有开关/分段都走这里，保证"改完立即生效"。
    fn set_cfg(&mut self, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let patch = serde_json::json!({ key: value });
        if let Err(e) = services::patch_config(patch, &self.state) {
            self.toast = Some((format!("保存失败:{e}"), Instant::now()));
        } else {
            self.config = services::get_config(&self.state);
            self.toast = Some(("配置已保存".into(), Instant::now()));
        }
        cx.notify();
    }

    /// 设置页统一外壳：48px 页头（返回 + 标题 + 图标）+ 可滚动正文
    fn settings_shell(
        &self,
        section: &'static str,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(theme.surface_2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(font::s(48.0)))
                    .px(px(16.0))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.line)
                    .child(widgets::icon_button(
                        icons::g::BACK,
                        28.0,
                        theme,
                        true,
                        "返回首页",
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Entry::Home, cx);
                        }),
                    ))
                    .child(icons::icon(
                        super::settings_glyph(section),
                        17.0,
                        theme.text_2,
                    ))
                    .child(
                        div()
                            .text_size(font::tsize(font::TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_1)
                            .child(super::settings_title(section)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child("改动即时生效并自动保存"),
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .p(px(18.0))
                    .max_w(px(1200.0))
                    .child(body),
            )
            .into_any_element()
    }

    fn render_settings(&self, section: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let mode = self.cfg_str("theme", &self.cfg_str("themeMode", "light"));

        let body: AnyElement = if section == "guide" {
            // 使用说明：一页读完全部用法，按"上手 → 找文件 → 处理 → 整理 → 设置"排
            self.render_guide_body(cx)
        } else if section == "font" {
            // 界面字号：全局倍率，改一档整个界面按比例缩放（正文 13px × 0.90～1.35）
            let cur = self
                .config
                .get("fontScale")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32;
            let cur_key: &'static str = if cur < 0.95 {
                "0.90"
            } else if cur < 1.05 {
                "1.00"
            } else if cur < 1.15 {
                "1.10"
            } else if cur < 1.28 {
                "1.20"
            } else {
                "1.35"
            };
            let scale_seg = segmented(
                vec![
                    ("0.90", "小"),
                    ("1.00", "标准"),
                    ("1.10", "大"),
                    ("1.20", "更大"),
                    ("1.35", "特大"),
                ],
                cur_key,
                theme,
                cx,
                |this, key, cx| {
                    let value: f32 = key.parse().unwrap_or(1.0);
                    font::set_scale(value);
                    this.set_cfg("fontScale", serde_json::json!(value), cx);
                    cx.notify();
                },
            );
            let percent = format!("{}%", (cur * 100.0).round() as i32);
            let preview = div()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .px(px(14.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(theme.line_soft)
                .child(
                    div()
                        .text_size(font::tsize(font::H2))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_1)
                        .child("标题字号预览"),
                )
                .child(
                    div()
                        .text_size(font::tsize(font::BODY))
                        .text_color(theme.text_1)
                        .child("正文：年度经营分析报告 · 2026 上半年"),
                )
                .child(
                    div()
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_2)
                        .child("次要信息：12 月 24 日修改 · 1.4 MB"),
                )
                .child(
                    div()
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .child("说明文字：改完立即生效，全窗口一起按比例缩放"),
                );
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(widgets::setting_card(
                    "界面字号",
                    theme,
                    vec![
                        widgets::setting_row(
                            "全局倍率",
                            "所有界面文字按这个倍率缩放，适合不同视力与高分屏",
                            scale_seg,
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "当前倍率",
                            "标准 100% 是设计基准，放大后卡片、列表与行高一起变化",
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.brand)
                                .child(percent)
                                .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                .child(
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
                                .py(px(10.0))
                                .text_size(font::tsize(font::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child("预览"),
                        )
                        .child(preview),
                )
                .into_any_element()
        } else if section == "views" {
            let cards = self.view_mode == ViewMode::Waterfall;
            let page_size = self.cfg_i64("pageSize", 120);
            let click_enabled = self.cfg_bool("singleClickEnabled", true);
            let click_action = self.cfg_str("singleClickAction", "detail");
            let double_open = self.cfg_bool("doubleClickOpen", true);
            let date_group = self.cfg_bool("dateGroup", true);
            // 4.0.11：Ctrl+F1 全局搜索的结果上限，可调（默认 30，范围 5~500，档位见下）
            let quick_limit = self.cfg_i64("quickLimit", 30).clamp(5, 500);

            let view_seg = segmented(
                vec![("cards", "卡片模式"), ("explorer", "资源管理器模式")],
                if cards { "cards" } else { "explorer" },
                theme,
                cx,
                |this, key, cx| {
                    let mode = if key == "cards" {
                        ViewMode::Waterfall
                    } else {
                        ViewMode::List
                    };
                    this.set_view_mode(mode, cx);
                },
            );
            let size_seg = segmented(
                vec![("60", "60 条"), ("120", "120 条"), ("200", "200 条")],
                &page_size.to_string(),
                theme,
                cx,
                |this, key, cx| {
                    let size: i64 = key.parse().unwrap_or(120);
                    this.page_size = size;
                    this.set_cfg("pageSize", serde_json::json!(size), cx);
                    this.reload(cx);
                },
            );
            let limit_seg = segmented(
                vec![
                    ("10", "10 条"),
                    ("20", "20 条"),
                    ("30", "30 条"),
                    ("50", "50 条"),
                    ("100", "100 条"),
                ],
                &quick_limit.to_string(),
                theme,
                cx,
                |this, key, cx| {
                    let n: i64 = key.parse().unwrap_or(30);
                    this.set_cfg("quickLimit", serde_json::json!(n), cx);
                    this.toast = Some((format!("全局搜索上限已改为 {n} 条"), Instant::now()));
                    cx.notify();
                },
            );
            let click_seg = segmented(
                vec![("open", "打开"), ("detail", "详情")],
                &click_action,
                theme,
                cx,
                |this, key, cx| {
                    this.set_cfg("singleClickAction", serde_json::json!(key), cx);
                    // 互斥：单击已经是“打开”，双击打开必须关掉，否则一次操作打开两次
                    if key == "open" {
                        this.set_cfg("doubleClickOpen", serde_json::json!(false), cx);
                    }
                },
            );
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(widgets::setting_card(
                    "视图",
                    theme,
                    vec![
                        widgets::setting_row(
                            "文件浏览模式",
                            "卡片显示预览和文件信息，资源管理器支持详细列表和图标",
                            view_seg,
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "每页数量",
                            "一次查询加载多少条，越大越占内存",
                            size_seg,
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "搜索结果上限",
                            "顶部搜索（回车 / 文件搜索 / 全文搜索）左右两栏各最多列多少条",
                            limit_seg,
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "按日期分组",
                            "卡片模式按今天 / 昨天 / 本周分组显示",
                            widgets::switch(date_group, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("dateGroup", true);
                                this.set_cfg("dateGroup", serde_json::json!(!now), cx);
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                .child(widgets::setting_card(
                    "交互",
                    theme,
                    vec![
                        widgets::setting_row(
                            "启用单击动作",
                            "关掉后单击只选中，不打开文件、也不弹右侧详情",
                            widgets::switch(click_enabled, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("singleClickEnabled", true);
                                this.set_cfg(
                                    "singleClickEnabled",
                                    serde_json::json!(!now),
                                    cx,
                                );
                                if now {
                                    // 关掉时顺手收起详情抽屉，别留一扇"没人管"的窗
                                    this.detail_visible = false;
                                    this.detail = None;
                                    cx.notify();
                                }
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "单击动作",
                            "启用后单击只做这一件事：打开，或弹右侧详情（二选一）",
                            click_seg,
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "双击打开",
                            "与单击“打开”互斥：打开它会把单击动作切回“详情”",
                            widgets::switch(double_open, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("doubleClickOpen", true);
                                this.set_cfg("doubleClickOpen", serde_json::json!(!now), cx);
                                // 互斥：开启双击打开时，单击动作回落为“详情”
                                if !now {
                                    this.set_cfg(
                                        "singleClickAction",
                                        serde_json::json!("detail"),
                                        cx,
                                    );
                                }
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                .into_any_element()
        } else if section == "folders" {
            // 六个常用目录各自独立配置：自动挂载成功就直接可用，失败时在这里手动选目录
            let known = services::known::current(&self.state);
            let mut rows = div().flex().flex_col();
            for (idx, (key, label, path, ok, auto)) in known.into_iter().enumerate() {
                let glyph = match key.as_str() {
                    "desktop" => icons::g::HOME,
                    "documents" => icons::g::DOC,
                    "pictures" => icons::g::PHOTO,
                    "videos" => icons::g::VIDEO,
                    "music" => icons::g::MUSIC,
                    _ => icons::g::DOWNLOAD,
                };
                let key_pick = key.clone();
                let key_remount = key.clone();
                let picker_tip = format!("手动选择{}目录", label);
                let status = widgets::pill(
                    if ok { "已挂载" } else { "未挂载" },
                    if ok { theme.tint_ok } else { theme.tint_warn },
                    if ok { theme.ok } else { theme.warn_text },
                );
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(theme.line_soft)
                        .child(icons::icon(
                            glyph,
                            16.0,
                            if ok { theme.text_3 } else { theme.text_4 },
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(font::tsize(font::BODY))
                                                .text_color(theme.text_1)
                                                .child(label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(font::tsize(font::CAPTION))
                                                .text_color(theme.text_4)
                                                .child(if auto {
                                                    "自动"
                                                } else {
                                                    "手动"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(if ok {
                                            theme.text_4
                                        } else {
                                            theme.warn_text
                                        })
                                        .child(if path.is_empty() {
                                            SharedString::from("路径为空，请手动选择目录")
                                        } else {
                                            SharedString::from(path.clone())
                                        }),
                                ),
                        )
                        .child(status)
                        .child(widgets::primary_button(
                            "更改目录",
                            theme,
                            true,
                            cx.listener(move |this, _, _, cx| {
                                this.pick_known_dir(key_pick.clone(), cx)
                            }),
                        ))
                        .child(widgets::icon_button(
                            icons::g::REFRESH,
                            26.0,
                            theme,
                            true,
                            "重新挂载（按系统注册表再解析一次）",
                            cx.listener(move |this, _, _, cx| {
                                this.remount_known(key_remount.clone(), cx)
                            }),
                        )),
                );
                let _ = idx;
                let _ = picker_tip;
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .child("启动时会自动挂载这六个目录，并把它们加入扫描范围。自动解析出来的不对（比如桌面被 OneDrive 挪走、下载目录指向了别的盘、或者压根没解析到），点行尾「更改目录」自己选一个，选中立即生效、立即建索引，下次启动也不会被自动值覆盖。"),
                )
                .child(widgets::setting_card("常用目录", theme, vec![rows.into_any_element()]))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(widgets::primary_button(
                            "全部重新检测",
                            theme,
                            true,
                            cx.listener(|this, _, _, cx| this.remount_all_known(cx)),
                        )),
                )
                .into_any_element()
        } else if section == "types" {
            // 受管文件类型按“分组名：后缀后缀…”呈现，勾选粒度到单个后缀。
            // 勾上某组里任意一个后缀，这个类型就自动进受管清单，组内没勾的写进 excludedExts。
            let catalog = services::get_file_type_catalog(&self.state);
            let types = catalog
                .get("types")
                .and_then(|t| t.as_array())
                .cloned()
                .unwrap_or_default();
            let mut rows = div().flex().flex_col();
            for item in types {
                let Some(code) = item.get("code").and_then(|c| c.as_str()).map(String::from) else {
                    continue;
                };
                if code == "folder" {
                    continue;
                }
                let exts: Vec<String> = item
                    .get("extensions")
                    .and_then(|v| v.as_array())
                    .map(|list| {
                        list.iter()
                            .filter_map(|v| v.as_str())
                            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if exts.is_empty() {
                    continue;
                }
                let raw_name = item
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(&code)
                    .to_string();
                let label = type_group_label(&code, &raw_name);
                let total = exts.len();
                let picked = exts
                    .iter()
                    .filter(|e| self.pending_exts.contains(*e))
                    .count();

                let mut chip_els: Vec<gpui::AnyElement> = Vec::new();
                for ext in &exts {
                    let checked = self.pending_exts.contains(ext);
                    let ext_key = ext.clone();
                    let theme_chip = self.theme;
                    chip_els.push(
                        div()
                            .id(SharedString::from(format!(
                                "type-ext-{}-{}",
                                ext_key, ext
                            )))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .h(px(font::s(26.0)))
                            .px(px(9.0))
                            .rounded(px(radius::SM))
                            .bg(if checked {
                                theme_chip.tint_brand
                            } else {
                                theme_chip.surface_4
                            })
                            .text_size(font::tsize(font::SMALL))
                            .text_color(if checked {
                                theme_chip.brand
                            } else {
                                theme_chip.text_3
                            })
                            .cursor_pointer()
                            .hover(move |s| {
                                if checked {
                                    s
                                } else {
                                    s.bg(theme_chip.surface_hover)
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this: &mut Self, _, _, cx| {
                                    if !this.pending_exts.remove(&ext_key) {
                                        this.pending_exts.insert(ext_key.clone());
                                    }
                                    // 勾/取消一个后缀就地生效，不留"待保存"状态
                                    this.apply_managed_now(cx);
                                }),
                            )
                            .child(icons::icon(
                                if checked {
                                    icons::g::CHECK
                                } else {
                                    icons::g::ADD
                                },
                                10.0,
                                if checked {
                                    theme_chip.brand
                                } else {
                                    theme_chip.text_4
                                },
                            ))
                            .child(ext.clone())
                            .into_any_element(),
                    );
                }

                let theme_row = self.theme;
                let group_exts = exts.clone();
                let all_on = picked == total;
                rows = rows.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .border_b_1()
                        .border_color(theme_row.line_soft)
                        .child(
                            // 组名：点一下整组勾上 / 整组取消
                            div()
                                .id(SharedString::from(format!("type-group-{}", code)))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .w(px(96.0))
                                .flex_shrink_0()
                                .pt(px(4.0))
                                .mr(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.opacity(0.8))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if all_on {
                                            for ext in &group_exts {
                                                this.pending_exts.remove(ext);
                                            }
                                        } else {
                                            for ext in &group_exts {
                                                this.pending_exts.insert(ext.clone());
                                            }
                                        }
                                        // 整组勾选 / 取消同样立刻落盘
                                        this.apply_managed_now(cx);
                                    }),
                                )
                                .child(icons::icon(
                                    if picked == 0 {
                                        icons::g::ADD
                                    } else if all_on {
                                        icons::g::CHECK
                                    } else {
                                        icons::g::REMOVE
                                    },
                                    11.0,
                                    if picked == 0 {
                                        theme_row.text_4
                                    } else {
                                        theme_row.brand
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(font::tsize(font::BODY))
                                        .text_color(if picked == 0 {
                                            theme_row.text_3
                                        } else {
                                            theme_row.text_1
                                        })
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .children(chip_els),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(widgets::setting_card("受管文件类型", theme, vec![
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.text_4)
                        .child("按分组勾到单个后缀；默认已勾 Office（doc/docx/xls/xlsx/ppt/pptx）、txt 与 pdf。勾选状态改动即时生效并自动保存：取消某个后缀，首页与各列表立刻不再出现它（索引条目保留，只是不显示）；点组名可整组勾选或整组取消，整组取消会清掉该类型在索引里的条目，重新勾上需要再扫一次")
                        .into_any_element(),
                    rows.into_any_element(),
                ]))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(icons::icon(icons::g::CHECK, 12.0, theme.ok))
                                .child(
                                    div()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_3)
                                        .child("每次勾选都会立即写入配置，无需再点保存"),
                                ),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child(format!("已选 {} 个后缀", self.pending_exts.len())),
                        ),
                )
                .child(self.render_custom_group_card(theme, cx))
                .into_any_element()
        } else if section == "sources" {
            let mut rows: Vec<AnyElement> = Vec::new();
            // 手动添加：只要软件名称 + 存放文件的磁盘目录（装在哪不问）。
            // 原来后端有 add_software_source，界面却没有入口，等于只能看不能加。
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(icons::icon(icons::g::ADD, 15.0, theme.text_3))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_size(font::tsize(font::BODY))
                                    .text_color(theme.text_1)
                                    .child("手动添加软件来源"),
                            )
                            .child(
                                div()
                                    .text_size(font::tsize(font::CAPTION))
                                    .text_color(theme.text_4)
                                    .child("填软件名称与它存放文件的磁盘目录；保存后该目录加入扫描范围并立即建索引，磁盘上的文件不会被改动"),
                            ),
                    )
                    .child(widgets::tool_button_icon(
                        icons::g::ADD,
                        "添加软件",
                        theme,
                        false,
                        true,
                        cx.listener(|this, _, window, cx| {
                            this.open_add_software_dialog(window, cx)
                        }),
                    ))
                    .into_any_element(),
            );
            if self.sources.is_empty() {
                rows.push(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_4)
                        .child("还没有登记软件来源")
                        .into_any_element(),
                );
            }
            for source in &self.sources {
                let code = source.code.clone();
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(theme.line_soft)
                        .child(icons::icon(icons::g::DEVICE, 16.0, theme.text_3))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(font::tsize(font::BODY))
                                                .text_color(theme.text_1)
                                                .child(source.name.clone()),
                                        )
                                        .child(widgets::pill(
                                            format!("{} 个文件", fmt_count(source.file_count)),
                                            theme.surface_4,
                                            theme.text_4,
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_4)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(if source.data_path.is_empty() {
                                            "未配置数据目录".to_string()
                                        } else {
                                            source.data_path.clone()
                                        }),
                                ),
                        )
                        .child(widgets::tool_button_icon(
                            icons::g::SYNC,
                            "扫描",
                            theme,
                            false,
                            true,
                            cx.listener({
                                let code = code.clone();
                                move |this, _, _, cx| {
                                    match services::scan_software_source(code.clone(), &this.state) {
                                        Ok(_) => {
                                            this.toast =
                                                Some(("已开始扫描该来源".into(), Instant::now()));
                                            this.refresh_meta(cx);
                                        }
                                        Err(e) => {
                                            this.toast = Some((e, Instant::now()));
                                            cx.notify();
                                        }
                                    }
                                }
                            }),
                        ))
                        // 移除：只删这条来源配置与它自动挂的扫描范围，磁盘文件不动
                        .child(widgets::tool_button_icon(
                            icons::g::REMOVE,
                            "移除",
                            theme,
                            false,
                            true,
                            cx.listener({
                                let code = code.clone();
                                move |this, _, _, cx| {
                                    match services::remove_software_source(code.clone(), &this.state)
                                    {
                                        Ok(list) => {
                                            this.sources = list;
                                            this.toast = Some((
                                                "已移除该软件来源（只删配置与扫描范围，磁盘文件未动）"
                                                    .into(),
                                                Instant::now(),
                                            ));
                                            this.refresh_meta(cx);
                                        }
                                        Err(e) => {
                                            this.toast =
                                                Some((format!("移除失败：{e}"), Instant::now()));
                                            cx.notify();
                                        }
                                    }
                                }
                            }),
                        ))
                        .into_any_element(),
                );
            }
            widgets::setting_card("已登记的软件", theme, rows).into_any_element()
        } else if section == "scan" {
            let mut rows: Vec<AnyElement> = Vec::new();
            for root in &self.roots {
                let path = root.path.clone();
                let enabled = root.enabled;
                let path_rm = path.clone();
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(theme.line_soft)
                        .child(icons::icon(icons::g::FOLDER, 16.0, theme.text_3))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .text_size(font::tsize(font::BODY))
                                        .text_color(if enabled { theme.text_1 } else { theme.text_4 })
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(root.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_4)
                                        // 移除 = 停用 + 清索引，行还留着方便重新启用，所以标出来
                                        .child(if enabled {
                                            format!(
                                                "上次扫描 {}",
                                                root.last_scan_time
                                                    .clone()
                                                    .unwrap_or_else(|| "—".into())
                                            )
                                        } else {
                                            "已移除（打开开关可重新启用）".to_string()
                                        }),
                                ),
                        )
                        .child(widgets::switch(enabled, theme, cx.listener(move |this, _, _, cx| {
                            match services::set_root_enabled(
                                path.clone(),
                                !enabled,
                                &this.state,
                            ) {
                                Ok(_) => this.refresh_meta(cx),
                                Err(e) => {
                                    this.toast = Some((e, Instant::now()));
                                    cx.notify();
                                }
                            }
                        })))
                        .child(widgets::icon_button(
                            icons::g::REMOVE,
                            28.0,
                            theme,
                            true,
                            "移除这个扫描范围",
                            cx.listener(move |this, _, _, cx| {
                                match services::remove_scan_root(path_rm.clone(), &this.state) {
                                    Ok(_) => {
                                        this.toast =
                                            Some(("已移除扫描范围".into(), Instant::now()));
                                        this.refresh_meta(cx);
                                    }
                                    Err(e) => {
                                        this.toast = Some((e, Instant::now()));
                                        cx.notify();
                                    }
                                }
                            }),
                        ))
                        .into_any_element(),
                );
            }
            if self.roots.is_empty() {
                rows.push(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_4)
                        .child("还没有扫描范围，添加一个文件夹后就能建立索引")
                        .into_any_element(),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(widgets::setting_card("扫描范围", theme, rows))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(widgets::tool_button_icon(
                            icons::g::ADD_FOLDER,
                            "添加文件夹",
                            theme,
                            false,
                            true,
                            cx.listener(|this, _, _, cx| this.add_root(cx)),
                        ))
                        .child(widgets::primary_button(
                            if self.scan_state.status == "running" {
                                format!("扫描中 {}%", self.scan_state.progress)
                            } else {
                                "立即扫描".to_string()
                            },
                            theme,
                            self.scan_state.status != "running",
                            cx.listener(|this, _, _, cx| this.start_scan(cx)),
                        ))
                        .child(div().flex_1())
                        .child(widgets::pill(
                            format!("文件 {}", fmt_count(self.counts.files)),
                            theme.tint_brand,
                            theme.brand,
                        ))
                        .child(widgets::pill(
                            format!("文件夹 {}", fmt_count(self.counts.folders)),
                            theme.surface_4,
                            theme.text_2,
                        ))
                        .child(widgets::pill(
                            format!("占用 {}", human_size(self.counts.size)),
                            theme.surface_4,
                            theme.text_2,
                        )),
                )
                .into_any_element()
        } else if section == "system" {
            let minimize = self.cfg_bool("minimizeToTray", true);
            let fulltext = self.cfg_bool("fulltextEnabled", true);
            let fulltext_pdf = self.cfg_bool("fulltextPdf", true);
            let ocr_images = self.cfg_bool("ocrImages", false);
            let theme_seg = segmented(
                vec![("light", "浅色"), ("dark", "暗色"), ("system", "跟随系统")],
                &mode,
                theme,
                cx,
                |this, key, cx| this.set_theme(key, cx),
            );
            let data_dir = self.state.paths.root.to_string_lossy().to_string();
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(widgets::setting_card(
                    "外观",
                    theme,
                    vec![widgets::setting_row(
                        "主题",
                        "浅色 / 暗色 / 跟随系统，切换后立即生效",
                        theme_seg,
                        theme,
                    )
                    .into_any_element()],
                ))
                .child(widgets::setting_card(
                    "行为",
                    theme,
                    vec![
                        widgets::setting_row(
                            "关闭时最小化到托盘",
                            "点 × 只隐藏窗口，后台继续扫描与索引",
                            widgets::switch(minimize, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("minimizeToTray", true);
                                this.set_cfg("minimizeToTray", serde_json::json!(!now), cx);
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "全文检索",
                            "对文本类文件建正文索引，快速搜索里可搜内容",
                            widgets::switch(fulltext, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("fulltextEnabled", true);
                                this.set_cfg("fulltextEnabled", serde_json::json!(!now), cx);
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "PDF 正文索引",
                            "用 Windows 自带 PDF 渲染 + OCR 认字，电子版和扫描版都能搜；全程本地离线，不联网、不上传；比较吃 CPU 和内存，不吃就关掉",
                            widgets::switch(fulltext_pdf, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("fulltextPdf", true);
                                this.set_cfg("fulltextPdf", serde_json::json!(!now), cx);
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "图片文字识别（OCR）",
                            "识别截图、扫描件里的文字并建索引；用 Windows 自带 OCR，全程本地离线，不联网、不上传；比较吃 CPU，默认关闭",
                            widgets::switch(ocr_images, theme, cx.listener(|this, _, _, cx| {
                                let now = this.cfg_bool("ocrImages", false);
                                this.set_cfg("ocrImages", serde_json::json!(!now), cx);
                            }))
                            .into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                .child(widgets::setting_card(
                    "数据",
                    theme,
                    vec![widgets::setting_row(
                        "数据目录",
                        data_dir.clone(),
                        widgets::tool_button_icon(
                            icons::g::FOLDER_OPEN,
                            "打开",
                            theme,
                            false,
                            true,
                            cx.listener(|this, _, _, _cx| {
                                let _ = services::open_folder(
                                    this.state.paths.root.to_string_lossy().to_string(),
                                );
                            }),
                        )
                        .into_any_element(),
                        theme,
                    )
                    .into_any_element()],
                ))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                // 顶部：软件标识。logo + 名称 + 一句定位 + 去使用说明的入口
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(16.0))
                        .p(px(16.0))
                        .rounded(px(radius::LG))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.line)
                        .child(
                            gpui::img(self.logo.clone())
                                .w(px(font::s(56.0)))
                                .h(px(font::s(56.0)))
                                .rounded(px(radius::MD)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .text_size(font::tsize(font::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_1)
                                        .child("MWDC"),
                                )
                                .child(
                                    div()
                                        .text_size(font::tsize(font::SMALL))
                                        .text_color(theme.text_3)
                                        .child("My Work Disk Control · 本地文件索引与快速查找"),
                                )
                                .child(
                                    div()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_4)
                                        .child("版本 4.0 · Rust + GPUI 自绘"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .gap(px(6.0))
                                .h(px(font::s(28.0)))
                                .px(px(13.0))
                                .rounded(px(radius::SM))
                                .bg(theme.brand)
                                .text_color(theme.on_brand)
                                .text_size(font::tsize(font::SMALL))
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.brand_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigate(Entry::Settings("guide"), cx)
                                }))
                                .child(icons::icon(icons::g::CHAT, 13.0, theme.on_brand))
                                .child("使用说明"),
                        ),
                )
                .child(widgets::setting_card(
                    "版本",
                    theme,
                    vec![
                        widgets::setting_row(
                            "MWDC 4.0",
                            "Rust + GPUI 直绘的桌面应用，不依赖 WebView 运行时",
                            widgets::pill("已启用", theme.tint_ok, theme.ok).into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "索引规模",
                            format!(
                                "文件 {} 项 · 文件夹 {} 个 · 占用 {}",
                                fmt_count(self.counts.files),
                                fmt_count(self.counts.folders),
                                human_size(self.counts.size)
                            ),
                            div().into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                // 作者与贡献者：放最后一张卡片，不打断版本与索引规模两块
                .child(widgets::setting_card(
                    "作者与贡献",
                    theme,
                    vec![
                        widgets::setting_row(
                            "作者",
                            "ym_aspnet@outlook.com",
                            div().into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                        widgets::setting_row(
                            "贡献",
                            "朝花夕拾、活着",
                            div().into_any_element(),
                            theme,
                        )
                        .into_any_element(),
                    ],
                ))
                .into_any_element()
        };

        self.settings_shell(section, body, cx)
    }

    fn render_hotkeys(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let current = self.hotkey();
        let body: AnyElement = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(widgets::setting_card(
                "快速搜索",
                theme,
                vec![
                    widgets::setting_row(
                        "唤出组合键",
                        "全局生效：在任何程序里按一下，MWDC 跳到最前并把光标放进顶部搜索框",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(12.0))
                                    .h(px(font::s(28.0)))
                                    .flex()
                                    .items_center()
                                    .rounded(px(radius::SM))
                                    .bg(theme.surface_4)
                                    .border_1()
                                    .border_color(theme.line_strong)
                                    .font_family(crate::theme::FONT_MONO)
                                    .text_size(font::tsize(font::SMALL))
                                    .text_color(theme.text_1)
                                    .child(current.clone()),
                            )
                            .child(widgets::tool_button_icon(
                                icons::g::EDIT,
                                "修改",
                                theme,
                                false,
                                true,
                                cx.listener(|this, _, window, cx| {
                                    let value = this.hotkey();
                                    this.open_text_dialog(DialogKind::Hotkey, value, window, cx);
                                }),
                            ))
                            .child(widgets::tool_button_icon(
                                icons::g::PLAY,
                                "试一下",
                                theme,
                                false,
                                true,
                                cx.listener(|this, _, _, cx| {
                                    match services::test_quick_hotkey(this.hotkey()) {
                                        Ok(_) => {
                                            this.toast = Some(("该组合键可用".into(), Instant::now()))
                                        }
                                        Err(e) => this.toast = Some((e, Instant::now())),
                                    }
                                }),
                            ))
                            .child(widgets::tool_button_icon(
                                icons::g::REFRESH,
                                "恢复默认",
                                theme,
                                false,
                                true,
                                cx.listener(|this, _, _, cx| {
                                    match services::set_quick_hotkey("Ctrl+F1".into(), &this.state) {
                                        Ok(_) => {
                                            this.config = services::get_config(&this.state);
                                            this.toast =
                                                Some(("已恢复 Ctrl+F1".into(), Instant::now()));
                                        }
                                        Err(e) => this.toast = Some((e, Instant::now())),
                                    }
                                    cx.notify();
                                }),
                            ))
                            .into_any_element(),
                        theme,
                    )
                    .into_any_element(),
                    widgets::setting_row(
                        "写法",
                        "Ctrl / Alt / Shift / Win + 字母、数字或 F1~F12，修改后立即生效",
                        div().into_any_element(),
                        theme,
                    )
                    .into_any_element(),
                ],
            ))
            .child(widgets::setting_card(
                "窗口内快捷键",
                theme,
                [
                    ("F2", "重命名选中的文件"),
                    ("Delete", "删除到回收站"),
                    ("Enter", "打开选中项"),
                    ("F5", "刷新当前目录"),
                    ("Ctrl + C", "复制当前文件路径"),
                    ("Ctrl + F", "聚焦搜索框"),
                ]
                .into_iter()
                .map(|(key, desc)| {
                    widgets::setting_row(
                        desc,
                        "",
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(font::s(24.0)))
                            .px(px(8.0))
                            .rounded(px(radius::SM))
                            .bg(theme.surface_4)
                            .border_1()
                            .border_color(theme.line)
                            .font_family(crate::theme::FONT_MONO)
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_2)
                            .child(key)
                            .into_any_element(),
                        theme,
                    )
                    .into_any_element()
                })
                .collect::<Vec<_>>(),
            ))
            .into_any_element();
        self.settings_shell("hotkeys", body, cx)
    }

    /// 图文使用说明：每一步都配一张软件里的真实截图，文字尽量短、用日常说法，
    /// 不熟悉电脑的人也能照着点。截图在编译期打进 exe，不依赖外部资源文件。
    fn render_guide_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;

        // 每条：编号（None 表示没有编号的正文）+ 短标题 + 一句人话
        type Row = (Option<&'static str>, &'static str, &'static str);
        // 配图：图名（对应 help_image）、显示宽、显示高、图注
        type Shot = (&'static str, f32, f32, &'static str);
        struct Chapter {
            no: &'static str,
            title: &'static str,
            lead: &'static str,
            rows: Vec<Row>,
            shots: Vec<Shot>,
        }

        let chapters: Vec<Chapter> = vec![
            Chapter {
                no: "一",
                title: "三分钟上手",
                lead: "第一次用只做这三件事，做完就能找文件了。",
                rows: vec![
                    (
                        Some("1"),
                        "先加一个要管的文件夹",
                        "点最左边竖排图标里的「指定目录」，再点标题右边的 + ，选一个文件夹（比如 D 盘的资料盘）。MWDC 只在这个文件夹里建目录，不会改动里面的任何东西。",
                    ),
                    (
                        Some("2"),
                        "让它扫一遍",
                        "点内容区右上角的「扫描」。左下角那个圆圈就是进度：红色表示还在跑，绿色表示跑完了。第一次文件多，要等几分钟。",
                    ),
                    (
                        Some("3"),
                        "开始找",
                        "点最上面的「最近访问」看全部文件。桌面、文档、下载、图片、视频、音频这六个地方已经自动挂好了，点一下就进去。",
                    ),
                ],
                shots: vec![(
                    "overview",
                    820.0,
                    413.0,
                    "装好之后大概就是这个样子：文件按日期分组，卡片上是图标、名字、大小和日期（图里是演示用的示例文件）。",
                )],
            },
            Chapter {
                no: "二",
                title: "界面上每一块是什么",
                lead: "从左到右、从上到下认一遍，以后就不会迷路。",
                rows: vec![
                    (
                        None,
                        "最左边一竖排图标",
                        "最近访问、指定目录、软件、自定义分类、整理、设置。点哪个，右边就换成哪个；最下面三道横线可以把侧栏收起来，只留图标。",
                    ),
                    (
                        None,
                        "侧栏",
                        "这里放的是当前这一块里有什么。大标题后面的 + 就是在原地新增，不用去别的地方找入口。",
                    ),
                    (
                        None,
                        "页头第一行",
                        "左边是标题和「共多少项」，右边是时间分段、视图切换、刷新、扫描。",
                    ),
                    (
                        None,
                        "页头第二行",
                        "按这一页实际出现的类型列出小胶囊，点一颗就只看这一类，再点「全部」恢复。",
                    ),
                    (
                        None,
                        "内容区",
                        "文件按今天、昨天、本周内、本月内、更早分组；卡片上是图标、文件名、大小和日期。",
                    ),
                    (
                        None,
                        "最底下一行",
                        "左边是当前在哪一层（每一段都能点回上一级），右边是「已显示多少 / 一共多少」。",
                    ),
                ],
                shots: vec![(
                    "paths",
                    880.0,
                    252.0,
                    "左边是「指定目录」，中间是文件夹树，右边是内容区；最底下一行会告诉你现在在哪一层。",
                )],
            },
            Chapter {
                no: "三",
                title: "想找某个文件",
                lead: "先缩小范围，再打几个字，比一层层翻文件夹快得多。",
                rows: vec![
                    (
                        None,
                        "按时间缩小",
                        "页头右边的全部时间 / 今天 / 近 7 天 / 近 30 天，点一下就立刻生效。",
                    ),
                    (
                        None,
                        "只看某一类",
                        "页头第二行的小胶囊，比如「文档」「图片」，点一下只剩这一类。",
                    ),
                    (
                        None,
                        "按名字搜",
                        "顶部中间的搜索框打几个字回车：左边一栏列文件名命中的，右边一栏列正文命中的。",
                    ),
                    (
                        None,
                        "在别的软件里也能搜",
                        "任何地方按 Ctrl+F1，MWDC 窗口会自己跳到最前面，光标已经在搜索框里，直接打词就行。",
                    ),
                    (
                        None,
                        "只看文件名 / 只看正文",
                        "搜索框右边两个按钮：「文件搜索」只看文件名、「全文搜索」只看正文；点哪个就先看哪一栏。",
                    ),
                    (
                        None,
                        "按内容搜",
                        "设置 → 系统与性能里把「全文检索」「PDF 正文索引」「图片文字识别」打开，之后能按文件里写了什么来搜，不只是文件名。",
                    ),
                    (
                        None,
                        "换一种看法",
                        "在设置的视图页选择卡片模式或资源管理器模式。资源管理器模式下可在右上角切换列表和图标。",
                    ),
                ],
                shots: vec![],
            },
            Chapter {
                no: "四",
                title: "文件能做的操作",
                lead: "选中一个文件，能做的事都在这里。",
                rows: vec![
                    (
                        None,
                        "打开",
                        "双击卡片，或者选中后按回车。",
                    ),
                    (
                        None,
                        "单击做什么",
                        "可以设成「只选中」，也可以设成「打开」或「看详情」，在设置 → 视图与交互里选。",
                    ),
                    (
                        None,
                        "右键菜单",
                        "打开、打开所在文件夹、查看详情、复制路径、复制到…、移动到…、加入分类、重命名、刷新、删除到回收站。",
                    ),
                    (
                        None,
                        "看详情",
                        "右侧抽屉里有缩略图、完整路径、大小、创建与修改时间。",
                    ),
                    (
                        None,
                        "快捷键",
                        "F2 改名、Delete 删除、Enter 打开、F5 刷新、Ctrl+C 复制路径，完整一张表在设置 → 快捷键。",
                    ),
                ],
                shots: vec![(
                    "menu",
                    356.0,
                    556.0,
                    "在文件上点右键，能做的事都在这儿（打开、打开所在位置、查看详情、复制路径、移动到、复制到、加入分类、重命名、刷新、删除到回收站）。",
                )],
            },
            Chapter {
                no: "五",
                title: "重复文件和旧版本",
                lead: "同一个文件存了好几份、或者改了好几版，这一页帮你找出来。",
                rows: vec![
                    (
                        None,
                        "两个入口是一份清单",
                        "「重复文件」和「历史版本」按文件名合成一份，侧栏写的是每一组有几份。",
                    ),
                    (
                        None,
                        "内容一样，还是版本不同",
                        "完全一样的标「内容一致」，不一样的标「版本」。",
                    ),
                    (
                        None,
                        "点一组看位置",
                        "右边列出这一组里每个文件在哪、多大、什么时候，看清楚哪个是要留的、哪个是散落出来的副本。",
                    ),
                    (
                        None,
                        "这里是空的",
                        "说明哈希还没算完，等扫描跑完再进来。",
                    ),
                ],
                shots: vec![],
            },
            Chapter {
                no: "六",
                title: "设置和后台",
                lead: "所有开关都在设置里，改完就生效，没有「确定」按钮。",
                rows: vec![
                    (
                        None,
                        "最常改的三项",
                        "视图与交互（默认视图、单击做什么、全局搜索最多出几条）、界面字号（整个界面放大缩小）、文件类型（只看哪些后缀）。",
                    ),
                    (
                        None,
                        "点 × 不是退出",
                        "只是收进托盘，后台继续扫描建索引。真要退出，右键任务栏右下角的 MWDC 图标，选退出。",
                    ),
                    (
                        None,
                        "数据放在哪",
                        "设置 → 系统与性能 最下面的「数据目录」，点「打开」就能看到索引库、配置和日志。",
                    ),
                    (
                        None,
                        "全程不联网",
                        "PDF 正文索引和图片文字识别都用 Windows 自带的能力在本机算，不联网、不上传。",
                    ),
                ],
                shots: vec![
                    (
                        "settings",
                        890.0,
                        444.0,
                        "视图与交互这一页：多数人只需要在这里改默认视图和单击动作，右边还能调全局搜索最多出几条。",
                    ),
                    (
                        "perf",
                        890.0,
                        340.0,
                        "系统与性能：全文检索、PDF 正文、图片文字识别三个开关，开着能搜到文件里的字，但会吃 CPU 和内存；用不到就关掉。PDF 和 OCR 都在本机跑，不联网。",
                    ),
                ],
            },
            Chapter {
                no: "七",
                title: "碰到问题时",
                lead: "先看这几条，八成的疑问都在这里。",
                rows: vec![
                    (
                        None,
                        "列表是空的",
                        "先看左下角扫描圈是不是红的（还没跑完）；也可能还没加成文件夹。",
                    ),
                    (
                        None,
                        "扫描很慢",
                        "第一次要把每个目录都读一遍，文件多就要几分钟；以后开机只补新增和改过的，很快。",
                    ),
                    (
                        None,
                        "重复文件是空的",
                        "哈希还没算完，等一会儿再进这一页。",
                    ),
                    (
                        None,
                        "想从头来一遍",
                        "到数据目录里删掉 database 文件夹，再重新扫描；磁盘上的原始文件不受影响。",
                    ),
                    (
                        None,
                        "字太大或太小",
                        "设置 → 界面字号，整个界面按比例缩放，不用去改 Windows 的缩放。",
                    ),
                ],
                shots: vec![],
            },
        ];

        let mut col = div().flex().flex_col().gap(px(14.0));

        // 顶部一句定性：先让人放心（它不动文件），再给一个直达入口
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(11.0))
                .rounded(px(radius::LG))
                .bg(theme.tint_brand)
                .child(icons::icon(icons::g::CHAT, 16.0, theme.brand))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(theme.text_1)
                                .child(
                                    "先记住一句：MWDC 只是给文件建了一份「目录」，它不改名、不搬走、不删掉你磁盘上的任何文件。",
                                ),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_3)
                                .child(
                                    "下面每一步都配了截图，照着点就行。截图里是演示用的示例文件，不是你电脑里的文件。",
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .h(px(font::s(28.0)))
                        .px(px(12.0))
                        .rounded(px(radius::SM))
                        .bg(theme.brand)
                        .text_color(theme.on_brand)
                        .text_size(font::tsize(font::CAPTION))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.brand_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_activity(Activity::Roots, cx)
                        }))
                        .child("去指定目录"),
                ),
        );

        for ch in chapters {
            let mut items: Vec<AnyElement> = Vec::new();
            items.push(
                div()
                    .px(px(14.0))
                    .pb(px(4.0))
                    .text_size(font::tsize(font::SMALL))
                    .text_color(theme.text_3)
                    .child(ch.lead)
                    .into_any_element(),
            );
            for (no, name, desc) in &ch.rows {
                items.push(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .child(match no {
                            Some(n) => div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .w(px(font::s(21.0)))
                                .h(px(font::s(21.0)))
                                .rounded(px(99.0))
                                .bg(theme.tint_brand)
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.brand)
                                .child(*n)
                                .into_any_element(),
                            None => div()
                                .flex_shrink_0()
                                .w(px(font::s(21.0)))
                                .into_any_element(),
                        })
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
                                        .child(*name),
                                )
                                .child(
                                    div()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_4)
                                        .child(*desc),
                                ),
                        )
                        .into_any_element(),
                );
            }
            for (key, w, h, cap) in &ch.shots {
                items.push(self.help_figure(*key, *w, *h, *cap, theme));
            }
            col = col.child(widgets::setting_card(
                format!("{}、{}", ch.no, ch.title),
                theme,
                items,
            ));
        }

        col.into_any_element()
    }

    /// 一张截图 + 一句图注：浅底框内居中，宽高按界面字号等比缩放。
    fn help_figure(
        &self,
        key: &'static str,
        w: f32,
        h: f32,
        caption: &'static str,
        theme: crate::theme::Theme,
    ) -> AnyElement {
        let inner: AnyElement = match self.help_image(key) {
            Some(img) => div()
                .flex()
                .flex_shrink_0()
                .justify_center()
                .w(px(font::s(w)))
                .h(px(font::s(h)))
                .overflow_hidden()
                .child(
                    gpui::img(img)
                        .object_fit(ObjectFit::Contain)
                        .w_full()
                        .h_full(),
                )
                .into_any_element(),
            None => div().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .gap(px(7.0))
            .px(px(14.0))
            .pt(px(6.0))
            .pb(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .p(px(8.0))
                    .rounded(px(radius::MD))
                    .bg(theme.surface_2)
                    .border_1()
                    .border_color(theme.line)
                    .child(inner),
            )
            .child(
                div()
                    .w_full()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.text_4)
                    .child(caption),
            )
            .into_any_element()
    }

    /// 说明页里的截图：编译期内嵌，第一次用到时解码，之后复用（不拖慢启动）。
    fn help_image(&self, key: &'static str) -> Option<Arc<gpui::Image>> {
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<std::collections::HashMap<&'static str, Arc<gpui::Image>>>> =
            OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
        let mut guard = match cache.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if let Some(img) = guard.get(key) {
            return Some(img.clone());
        }
        let bytes: &'static [u8] = match key {
            "overview" => &include_bytes!("../../assets/help/help-overview.png")[..],
            "paths" => &include_bytes!("../../assets/help/help-paths.png")[..],
            "quick" => &include_bytes!("../../assets/help/help-quick.png")[..],
            "menu" => &include_bytes!("../../assets/help/help-menu.png")[..],
            "settings" => &include_bytes!("../../assets/help/help-settings.png")[..],
            "perf" => &include_bytes!("../../assets/help/help-perf.png")[..],
            _ => return None,
        };
        let img = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            bytes.to_vec(),
        ));
        guard.insert(key, img.clone());
        Some(img)
    }

    // ------------------------------------------------------------ 渲染：浮层

    fn render_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (x, y, items) = self.menu.clone()?;
        let theme = self.theme;
        // 每项高 30（随界面字号缩放），外加上下各 5 的内边距
        let item_h = font::s(30.0);
        let menu_h = item_h * items.len() as f32 + 10.0;
        // 菜单会顶到窗口底部之外（下面的「复制到…」「重命名」点不到），
        // 所以超出时整体上翻，顶端至少留 4px。
        let win_h: f32 = window.viewport_size().height.into();
        let top = if y + menu_h > win_h - 4.0 {
            (y - menu_h).max(4.0)
        } else {
            y
        };
        let mut menu = div()
            .absolute()
            .left(px(x))
            .top(px(top))
            .w(px(186.0))
            .py(px(5.0))
            .px(px(5.0))
            .rounded(px(radius::MD))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line_strong)
            .shadow_lg();
        for (idx, (label, action)) in items.iter().enumerate() {
            let danger = matches!(
                action,
                MenuAction::Delete | MenuAction::DeleteCategory(_) | MenuAction::RemoveRoot(_)
            );
            let color = if danger { theme.danger } else { theme.text_1 };
            // 右键菜单每项配一个 Fluent 图标，扫一眼就知道是打开、还是删除
            let glyph = match action {
                MenuAction::Open => icons::g::OPEN_FILE,
                MenuAction::Reveal => icons::g::FOLDER_OPEN,
                MenuAction::Detail => icons::g::INFO,
                MenuAction::CopyPath | MenuAction::CopyTo => icons::g::COPY,
                MenuAction::MoveTo => icons::g::FOLDER,
                MenuAction::AddToCategory => icons::g::TAG,
                MenuAction::RemoveFromCategories => icons::g::REMOVE,
                MenuAction::Rename | MenuAction::RenameCategory(_) => icons::g::EDIT,
                MenuAction::RefreshFile => icons::g::REFRESH,
                MenuAction::Delete | MenuAction::DeleteCategory(_) | MenuAction::RemoveRoot(_) => {
                    icons::g::DELETE
                }
            };
            // 注意：菜单项不要挂 `.id()`。gpui 0.3 里这类 .id() 元素在 occlude 遮罩层上
            // 拿不到命中框，点击会穿透到遮罩（只把菜单关掉、动作不执行），
            // 表现就是"右键菜单点了没反应"。纯 div + on_click 才能正常命中。
            let item = div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .h(px(font::s(30.0)))
                .px(px(9.0))
                .rounded(px(radius::SM))
                .text_size(font::tsize(font::SMALL))
                .text_color(color)
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(icons::icon(glyph, 14.0, color))
                .child(label.clone())
                // 菜单项自己接按下事件，直接执行自己的动作。这样不依赖遮罩层按坐标反查，
                // 界面字号调到 1.2 倍后也不会出现「点复制到却执行重命名」这类错位。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let act = action.clone();
                        move |this, _ev: &gpui::MouseDownEvent, window, cx| {
                            this.menu = None;
                            this.menu_item_bounds.set(Vec::new());
                            this.run_menu_action(act.clone(), window, cx);
                            cx.notify();
                        }
                    }),
                );
            // 每项外面再包一层，单独记录「这一项自己的矩形 + 序号」。
            // 直接在菜单容器上收 children bounds 会混进别的子节点，导致序号整体错位，
            // 表现就是点了「复制到…」却执行了别的项（如重命名 / 刷新）。
            menu = menu.child(
                div()
                    .on_children_prepainted({
                        let slot = self.menu_item_bounds.clone();
                        move |bounds, _, _| {
                            let Some(b) = bounds.first().copied() else {
                                return;
                            };
                            let mut v = slot.take();
                            v.retain(|(k, _)| *k != idx);
                            v.push((idx, b));
                            slot.set(v);
                        }
                    })
                    .child(item),
            );
        }
        // 菜单项自己拿不到命中框（gpui 0.3 在这个 occlude 遮罩层下不派发子元素 click），
        // 所以统一在遮罩层上按坐标判定命中了哪一项，再执行动作。
        let actions: Vec<MenuAction> = items.iter().map(|(_, a)| a.clone()).collect();
        let count = actions.len();
        // 清掉上一次的项矩形，避免残留项命中
        self.menu_item_bounds.set(Vec::new());
        Some(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                // 右键菜单打开时也不让滚轮带滚后面的列表
                .occlude()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    let pos = match ev {
                        gpui::ClickEvent::Mouse(m) => m.down.position,
                        gpui::ClickEvent::Touch(t) => t.position,
                        gpui::ClickEvent::Keyboard(_) => {
                            this.menu = None;
                            cx.notify();
                            return;
                        }
                    };
                    let cx_pos: f32 = pos.x.into();
                    let cy_pos: f32 = pos.y.into();
                    // 先按每项的真实绘制矩形反查（不受界面字号倍率影响）
                    let rects = this.menu_item_bounds.take();
                    let by_rect = rects
                        .iter()
                        .find(|(i, b)| b.contains(&pos) && *i < count)
                        .map(|(i, _)| *i);
                    this.menu_item_bounds.set(rects);
                    // 兜底：拿不到绘制区域时按「顶部内边距 5 + 每项高 30×字号倍率」推算
                    let step = font::s(30.0).max(1.0);
                    let idx = ((cy_pos - (top + 5.0)) / step).floor();
                    let by_math = (cx_pos >= x + 5.0
                        && cx_pos <= x + 186.0 - 5.0
                        && cy_pos >= top + 5.0
                        && cy_pos <= top + 5.0 + step * count as f32
                        && idx >= 0.0
                        && (idx as usize) < count)
                        .then_some(idx as usize);
                    if let Some(i) = by_rect.or(by_math) {
                        let action = actions[i].clone();
                        this.run_menu_action(action, window, cx);
                        return;
                    }
                    this.menu = None;
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }

    fn render_toast(&self) -> Option<AnyElement> {
        let (text, at) = self.toast.clone()?;
        // 渲染侧兜底：即便心跳因为某些原因没跑到，超过 5 秒也不画。
        // 之前只靠心跳清状态，一旦心跳卡住，这条提示就会一直挂在左下角。
        if at.elapsed() >= Duration::from_secs(5) {
            return None;
        }
        let theme = self.theme;
        Some(
            div()
                .absolute()
                .bottom(px(42.0))
                .left(px(300.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(radius::MD))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line_strong)
                .shadow_lg()
                .text_size(font::tsize(font::SMALL))
                .text_color(theme.text_1)
                .child(icons::icon(icons::g::CHECK, 13.0, theme.ok))
                .child(text)
                .into_any_element(),
        )
    }

    /// 对话框：遮罩 + 居中面板；Esc 关闭、回车确认
    fn render_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let theme = self.theme;
        let title = dialog.title().to_string();
        let danger = dialog.is_danger();
        let accent = if danger { theme.danger } else { theme.brand };
        // 上下文弹框要摆整段正文，比其它确认框宽一档
        let panel_w = if matches!(dialog, Dialog::Context { .. }) {
            px(font::s(680.0))
        } else {
            px(420.0)
        };

        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .w(panel_w)
            .p(px(18.0))
            .rounded(px(radius::XL))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line_strong)
            .shadow_xl()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_dialog(cx),
                    "enter" => this.confirm_dialog(window, cx),
                    // 添加软件对话框有两个输入框：TextInput 不转发 Tab，这里手工在两个框之间换焦点，
                    // 否则用户填完名称后点第二个框拿不到焦点（输入会继续落回名称框）
                    "tab" => {
                        let mut target = None;
                        if let Some(Dialog::AddSoftware {
                            name_input,
                            path_input,
                            ..
                        }) = &this.dialog
                        {
                            let to_path = name_input.read(cx).focus_handle(cx).is_focused(window);
                            target = Some(if to_path {
                                path_input.clone()
                            } else {
                                name_input.clone()
                            });
                        }
                        if let Some(entity) = target {
                            this.focus_entity(&entity, window, cx);
                        }
                    }
                    _ => {}
                }
            }))
            // 面板吃掉 mouse_down 的冒泡：遮罩靠这个判断"点在面板里"，不再自己算坐标
            // （旧写法拿 prepaint 的 panel bounds 和点击位置比，坐标系不一致，结果面板里
            // 每一次按下都被当成点在外面、先把对话框关掉了，看起来就是"按钮点了没反应"）
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            ;

        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(3.0)).h(px(font::s(14.0))).rounded(px(2.0)).bg(accent))
                        .child(
                            div()
                                .text_size(font::tsize(font::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child(title),
                        ),
                )
                .child(widgets::icon_button(
                    icons::g::CLOSE,
                    22.0,
                    theme,
                    true,
                    "关闭",
                    cx.listener(|this, _, _, cx| this.close_dialog(cx)),
                )),
        );

        match dialog {
            Dialog::DeleteFile { name, .. } => {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::BODY))
                                .text_color(theme.text_1)
                                .child(format!("确定要把「{name}」删除到回收站吗？")),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(theme.text_4)
                                .child("删除后仍可从回收站还原，但索引会在下次扫描时更新"),
                        ),
                );
            }
            Dialog::DeleteCategory { name, .. } => {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::BODY))
                                .text_color(theme.text_1)
                                .child(format!("确定要删除分类「{name}」吗？")),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(theme.text_4)
                                .child("只删除分类本身，分类里的文件不会被删除或移动"),
                        ),
                );
            }
            Dialog::DeleteRoot { name, path } => {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::BODY))
                                .text_color(theme.text_1)
                                .child(format!("确定要移除扫描范围「{name}」吗？")),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(theme.text_4)
                                .child(path.clone()),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(theme.text_4)
                                .child("只从索引里移除并停止监控，磁盘上的文件不会被删除"),
                        ),
                );
            }
            Dialog::AddToCategory { name, id } => {
                panel = panel.child(
                    div()
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_3)
                        .child(format!("把「{name}」加入哪个分类？")),
                );
                // 每行都直接挂到面板上（不套 flex 容器）：遮罩层下只有面板直属的可交互
                // 元素能稳定拿到命中框，套一层容器后点击会落到遮罩上（点了没反应）。
                let total = self.categories.len();
                let shown = total.min(10);
                for category in self.categories.iter().take(shown) {
                    let category_id = category.id.clone();
                    let file_id = *id;
                    let label = category.name.clone();
                    let count = category.file_count;
                    let cid_for_click = category_id.clone();
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(font::s(32.0)))
                            .px(px(10.0))
                            .rounded(px(radius::SM))
                            .bg(theme.surface_2)
                            .text_size(font::tsize(font::BODY))
                            .text_color(theme.text_1)
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick_category(file_id, cid_for_click.clone(), cx)
                            }))
                            .child(icons::icon(icons::g::TAG, 13.0, theme.text_3))
                            .child(div().flex_1().child(label))
                            .child(
                                div()
                                    .text_size(font::tsize(font::CAPTION))
                                    .text_color(theme.text_4)
                                    .child(fmt_count(count)),
                            ),
                    );
                }
                if total > shown {
                    panel = panel.child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(format!("还有 {} 个分类未列出", total - shown)),
                    );
                }
            }
            Dialog::RemoveFromCategory { id, name, owned } => {
                let owned_list = owned.clone();
                let file_id = *id;
                let file_name = name.clone();
                panel = panel.child(
                    div()
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_3)
                        .child(format!(
                            "「{name}」当前在 {} 个分类里，点哪一行就从哪个分类移出。只解除归属，文件本身不动。",
                            owned_list.len()
                        )),
                );
                // 只列"这个文件真正在的分类"，与分类总数无关：一万个分类也只列它自己那几条。
                // 每行都作为面板的直接子元素（不套中间容器）：遮罩层下只有面板直属的
                // 可交互元素能稳定拿到命中框，套一层 flex 容器后点击会落到遮罩上。
                let shown = owned_list.len().min(10);
                for (category_id, category_name) in owned_list.iter().take(shown) {
                    let cid = category_id.clone();
                    let cname = category_name.clone();
                    let fname = file_name.clone();
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(font::s(32.0)))
                            .px(px(10.0))
                            .rounded(px(radius::SM))
                            .bg(theme.surface_2)
                            .text_size(font::tsize(font::BODY))
                            .text_color(theme.text_1)
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_in_category_dialog(
                                    file_id,
                                    cid.clone(),
                                    cname.clone(),
                                    fname.clone(),
                                    cx,
                                )
                            }))
                            .child(icons::icon(icons::g::TAG, 13.0, theme.text_3))
                            .child(div().flex_1().child(category_name.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(font::tsize(font::CAPTION))
                                    .text_color(theme.text_4)
                                    .child(icons::icon(icons::g::REMOVE, 12.0, theme.text_4))
                                    .child("移出"),
                            ),
                    );
                }
                if owned_list.len() > shown {
                    panel = panel.child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.text_4)
                            .child(format!(
                                "还有 {} 个分类没列出，可到下方面板或用「移出全部」处理",
                                owned_list.len() - shown
                            )),
                    );
                }
                if owned_list.len() > 1 {
                    let total = owned_list.len();
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(font::s(28.0)))
                                    .px(px(16.0))
                                    .rounded(px(radius::SM))
                                    .bg(theme.surface_4)
                                    .text_size(font::tsize(font::SMALL))
                                    .text_color(theme.text_2)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.clear_categories_of_file(file_id, file_name.clone(), cx)
                                    }))
                                    .child(format!("移出全部 {total} 个分类")),
                            ),
                    );
                }
            }
            Dialog::AddSoftware {
                name_input,
                path_input,
                error,
            } => {
                // 只问两件事：软件叫什么、文件存在哪个目录。安装位置不问（设计文档 9.6）
                panel = panel.child(
                    div()
                        .text_size(font::tsize(font::SMALL))
                        .text_color(theme.text_3)
                        .child("填软件名称和它存放文件的目录。保存后这个目录会加入扫描范围并立即建索引；磁盘上的文件不会被改动，也不会被移动或改名。"),
                );
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child("软件名称"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(font::s(32.0)))
                                .px(px(10.0))
                                .rounded(px(radius::SM))
                                .bg(theme.surface_4)
                                .border_1()
                                .border_color(theme.line)
                                .child(div().flex_1().child(name_input.clone())),
                        ),
                );
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child("文件存储目录"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(font::s(32.0)))
                                .px(px(10.0))
                                .rounded(px(radius::SM))
                                .bg(theme.surface_4)
                                .border_1()
                                .border_color(theme.line)
                                .child(div().flex_1().child(path_input.clone())),
                        ),
                );
                // 「选择文件夹…」：调系统原生目录选择框，选完回填上面的路径框
                panel = panel.child(
                    div().flex().items_center().justify_end().child(widgets::tool_button(
                        "选择文件夹…",
                        theme,
                        false,
                        cx.listener(|this, _, window, cx| this.pick_software_dir(window, cx)),
                    )),
                );
                if let Some(error) = error {
                    panel = panel.child(
                        div()
                            .text_size(font::tsize(font::CAPTION))
                            .text_color(theme.danger)
                            .child(error.clone()),
                    );
                }
                // 底部两个按钮直接挂面板、自身撑满整行：套容器或只占文字宽时，
                // 鼠标点到按钮旁的容器空白就落不到监听上，整行更稳、也符合 Win11 对话框
                panel = panel.child(
                    div()
                        .id("software-add-ok")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(px(font::s(34.0)))
                        .rounded(px(radius::SM))
                        .bg(theme.brand)
                        .text_color(theme.on_brand)
                        .text_size(font::tsize(font::BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.opacity(0.9))
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx)))
                        .child("添加并加入扫描范围"),
                );
                panel = panel.child(
                    div()
                        .id("software-add-cancel")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(px(font::s(32.0)))
                        .rounded(px(radius::SM))
                        .bg(theme.surface_4)
                        .border_1()
                        .border_color(theme.line)
                        .text_color(theme.text_2)
                        .text_size(font::tsize(font::SMALL))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                        .child("取消"),
                );
            }
            Dialog::Context { file, keyword, ctx } => {
                // 顶部：哪个文件、命中第几段
                let seg_info = match ctx.hit_index {
                    Some(i) => format!("命中第 {} 段 / 共 {} 段", i + 1, ctx.total),
                    None => format!("共 {} 段（这段正文里没找到词本身，显示开头）", ctx.total),
                };
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(type_icon(&file.extension, 16.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(font::tsize(font::BODY))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_1)
                                        .child(file.file_name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(font::tsize(font::CAPTION))
                                        .text_color(theme.text_4)
                                        .child(seg_info),
                                ),
                        )
                        .child(
                            div()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child(format!(
                                    "关键字「{}」 · 显示命中段前后各 3 段",
                                    keyword
                                )),
                        ),
                );
                // 段落列表：命中段高亮 + 左侧品牌色竖条，其余为普通正文
                let mut body = div()
                    .id("context-body")
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .max_h(px(font::s(392.0)))
                    .overflow_y_scroll();
                for para in &ctx.paras {
                    let hit = para.hit;
                    body = body.child(
                        div()
                            .flex()
                            .p(px(9.0))
                            .rounded(px(radius::SM))
                            .border_l_2()
                            .border_color(if hit { theme.brand } else { theme.line })
                            .bg(if hit { theme.tint_brand } else { theme.surface_2 })
                            .text_size(font::tsize(font::SMALL))
                            .line_height(px(font::s(19.0)))
                            .text_color(if hit { theme.text_1 } else { theme.text_2 })
                            .child(para.text.clone()),
                    );
                }
                panel = panel.child(body);
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child(if ctx.truncated_start || ctx.truncated_end {
                                    "只读预览：命中段前后各 3 段，完整内容请打开文件"
                                } else {
                                    "只读预览：这份文件的正文全部在这里了"
                                }),
                        )
                        .child(widgets::tool_button(
                            "打开所在位置",
                            theme,
                            false,
                            {
                                let p = file.current_path.clone();
                                cx.listener(move |_, _, _, cx| {
                                    crate::ui::reveal_path(&p);
                                    cx.stop_propagation();
                                })
                            },
                        ))
                        .child(widgets::tool_button("关闭", theme, false, cx.listener(
                            |this, _, _, cx| this.close_dialog(cx),
                        )))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .h(px(font::s(28.0)))
                                .px(px(16.0))
                                .rounded(px(radius::SM))
                                .bg(accent)
                                .text_color(theme.on_brand)
                                .text_size(font::tsize(font::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.opacity(0.9))
                                .on_click({
                                    let p = file.current_path.clone();
                                    cx.listener(move |this, _, _, cx| {
                                        let _ = services::open_file(p.clone());
                                        this.close_dialog(cx);
                                    })
                                })
                                .child("打开文件"),
                        ),
                );
            }
            _ => {}
        }

        if let Some(input) = dialog.input() {
            let error = match dialog {
                Dialog::Rename { error, .. }
                | Dialog::NewCategory { error, .. }
                | Dialog::RenameCategory { error, .. }
                | Dialog::Hotkey { error, .. } => error.clone(),
                _ => None,
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(font::s(32.0)))
                    .px(px(10.0))
                    .rounded(px(radius::SM))
                    .bg(theme.surface_4)
                    .border_1()
                    .border_color(if error.is_some() { theme.danger } else { theme.line })
                    .child(div().flex_1().child(input.clone())),
            );
            if let Some(error) = error {
                panel = panel.child(
                    div()
                        .text_size(font::tsize(font::CAPTION))
                        .text_color(theme.danger)
                        .child(error),
                );
            }
        }

        // 按钮区（添加软件对话框自带两个直挂按钮，不在这里再画一遍）
        if !matches!(
            dialog,
            Dialog::AddToCategory { .. }
                | Dialog::RemoveFromCategory { .. }
                | Dialog::AddSoftware { .. }
                | Dialog::Context { .. }
        ) {
            let confirm_label = if danger {
                "删除"
            } else if matches!(dialog, Dialog::AddSoftware { .. }) {
                "添加"
            } else {
                "确定"
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(widgets::tool_button("取消", theme, false, cx.listener(
                        |this, _, _, cx| this.close_dialog(cx),
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(font::s(28.0)))
                            .px(px(16.0))
                            .rounded(px(radius::SM))
                            .bg(accent)
                            .text_color(if danger { gpui::rgb(0xffffff) } else { theme.on_brand })
                            .text_size(font::tsize(font::SMALL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_dialog(window, cx)
                            }))
                            .child(confirm_label),
                    ),
            );
        }

        Some(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.mask)
                // 同上：遮罩要 occlude，否则滚轮会同时带滚后面的列表
                .occlude()
                // 故意不在遮罩上挂"点一下关掉对话框"：
                // gpui 0.3 里遮罩的 on_mouse_down 会先于面板内容拿到事件，
                // 结果就是点「添加并加入扫描范围」这类按钮时框先被关掉、提交根本没发生。
                // 关闭一律走：取消按钮 / 标题右侧 × / Esc。
                .child(panel)
                .into_any_element(),
        )
    }

    fn hotkey(&self) -> String {
        self.config
            .get("quickSearchHotkey")
            .and_then(|v| v.as_str())
            .unwrap_or("Ctrl+F1")
            .to_string()
    }

    fn add_root(&mut self, cx: &mut Context<Self>) {
        match services::pick_directory() {
            Ok(Some(path)) => match services::add_scan_root(path, &self.state) {
                Ok(_) => {
                    self.toast = Some(("已添加扫描范围".into(), Instant::now()));
                    self.refresh_meta(cx);
                }
                Err(e) => {
                    self.toast = Some((format!("添加失败：{e}"), Instant::now()));
                    cx.notify();
                }
            },
            Ok(None) => {}
            Err(e) => {
                self.toast = Some((format!("选择目录失败：{e}"), Instant::now()));
                cx.notify();
            }
        }
    }

    // ------------------------------------------------------------ 常用目录

    /// 让左侧树对齐当前目录：只有「指定目录」里点进某个手动范围时才出树，
    /// 并且自动把根到当前目录这条链展开（其余分支保留用户自己的展开状态）。
    fn sync_tree(&mut self) {
        let path = match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => p.clone(),
            _ => {
                self.tree_root = None;
                self.tree_expanded.clear();
                self.tree_children.clear();
                self.tree_for = None;
                return;
            }
        };
        if !matches!(self.activity, Activity::Roots) {
            self.tree_root = None;
            self.tree_expanded.clear();
            self.tree_children.clear();
            self.tree_for = None;
            return;
        }
        // 取"最贴近"的手动范围：路径前缀匹配里最长的那一个
        let root = self
            .roots
            .iter()
            .map(|r| r.path.trim_end_matches('\\').to_string())
            .filter(|r| {
                let rl = r.to_lowercase();
                let pl = path.to_lowercase();
                pl == rl || pl.starts_with(&format!("{rl}\\"))
            })
            .max_by_key(|r| r.len());
        let Some(root) = root else {
            self.tree_root = None;
            return;
        };
        if self.tree_root.as_deref() != Some(root.as_str()) {
            self.tree_expanded.clear();
            self.tree_children.clear();
            self.tree_root = Some(root.clone());
            self.tree_for = None;
        }
        // 只有"当前目录变了"才强制展开链路；同一目录下的手动收起/展开要保留
        let path_key = path.trim_end_matches('\\').to_lowercase();
        if self.tree_for.as_deref() == Some(path_key.as_str()) {
            return;
        }
        self.tree_for = Some(path_key);
        // 根与中间层都要展开并读好子目录，否则看不到当前所在层
        self.expand_chain(&root, &path);
        // 当前目录本身也展开一层，方便直接往下点
        if !self.tree_expanded.contains(&path.to_lowercase()) {
            self.expand_chain(&path, &path);
        }
    }

    /// 从 from 一路展开到 to（含），逐层把子目录读进缓存
    fn expand_chain(&mut self, from: &str, to: &str) {
        let from_l = from.trim_end_matches('\\').to_lowercase();
        let to_l = to.trim_end_matches('\\').to_lowercase();
        self.ensure_tree_children(from);
        self.tree_expanded.insert(from_l.clone());
        if to_l == from_l || !to_l.starts_with(&format!("{from_l}\\")) {
            return;
        }
        // 逐段下钻：A\B\C 依次展开 A、A\B、A\B\C
        let mut acc = from.trim_end_matches('\\').to_string();
        let rest = &to.trim_end_matches('\\')[acc.len()..];
        for seg in rest.split('\\').filter(|s| !s.is_empty()) {
            acc.push('\\');
            acc.push_str(seg);
            self.ensure_tree_children(&acc);
            self.tree_expanded.insert(acc.to_lowercase());
        }
    }

    /// 读某个目录下的子文件夹（只保留文件夹，按名称排序），读不到就记成空列表
    fn ensure_tree_children(&mut self, dir: &str) {
        let key = dir.trim_end_matches('\\').to_lowercase();
        if self.tree_children.contains_key(&key) {
            return;
        }
        let mut children: Vec<(String, String)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if !is_dir {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                // 跳过系统隐藏目录，避免树里全是 $RECYCLE.BIN、.svn 之类
                if name.starts_with('$')
                    || name.starts_with('.')
                    || name == "System Volume Information"
                {
                    continue;
                }
                let child = entry.path().to_string_lossy().to_string();
                children.push((name, child));
            }
        }
        children.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        self.tree_children.insert(key, children);
    }

    /// 点树的箭头：展开/收起某个节点
    fn toggle_tree(&mut self, path: String, cx: &mut Context<Self>) {
        let key = path.trim_end_matches('\\').to_lowercase();
        if self.tree_expanded.contains(&key) {
            self.tree_expanded.remove(&key);
        } else {
            self.ensure_tree_children(&path);
            self.tree_expanded.insert(key);
        }
        cx.notify();
    }

    /// 「指定目录」内容区左侧的文件夹树（只有文件夹，没有文件）
    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let root = self.tree_root.clone().unwrap_or_default();
        let root_key = root.trim_end_matches('\\').to_lowercase();
        let current = match &self.entry {
            Entry::Folder(p) | Entry::Drive(p) => p.trim_end_matches('\\').to_lowercase(),
            _ => String::new(),
        };
        let label_of = |p: &str| -> String {
            std::path::Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string())
        };

        let root_label = label_of(&root);
        let root_active = current == root_key;
        let root_open = self.tree_expanded.contains(&root_key);
        let root_path = root.clone();

        let mut rows = div().flex().flex_col().gap(px(1.0));

        // 树根：就是用户点进来的那个手动范围
        // 注意：外层行不绑点击，箭头与名称各绑各的，否则 14px 的箭头点不准也会被行吞掉
        rows = rows.child(
            div()
                .id(SharedString::from(format!("tree-root-{root_key}")))
                .flex()
                .items_center()
                .gap(px(4.0))
                .h(px(font::s(26.0)))
                .pl(px(2.0))
                .pr(px(6.0))
                .rounded(px(radius::SM))
                .bg(if root_active { theme.tint_brand } else { theme.surface_2 })
                .hover(move |s| {
                    if root_active {
                        s
                    } else {
                        s.bg(theme.surface_hover)
                    }
                })
                // 文件拖到这里松手 = 移动到该目录
                .on_drop::<FileDrag>({
                    let weak = cx.weak_entity();
                    let target = root_path.clone();
                    move |drag: &FileDrag, _window, cx| {
                        let ids = drag.ids.clone();
                        let target = target.clone();
                        let _ = weak.update(cx, |this, cx| this.move_drag_into(ids, target, cx));
                    }
                })
                .child(
                    div()
                        .id(SharedString::from(format!("tree-twist-{root_key}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(18.0))
                        .h(px(font::s(22.0)))
                        .rounded(px(radius::SM))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_4))
                        .child(icons::icon(
                            if root_open {
                                icons::g::CHEVRON_DOWN
                            } else {
                                icons::g::CHEVRON_RIGHT
                            },
                            9.0,
                            theme.text_4,
                        ))
                        .on_click(cx.listener({
                            let p = root_path.clone();
                            move |this, _, _, cx| {
                                this.toggle_tree(p.clone(), cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("tree-open-{root_key}")))
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(4.0))
                        .min_w(px(0.0))
                        .h(px(font::s(24.0)))
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let p = root_path.clone();
                            move |this, _, _, cx| this.navigate(Entry::Folder(p.clone()), cx)
                        }))
                        .child(icons::icon(
                            if root_open {
                                icons::g::FOLDER_OPEN
                            } else {
                                icons::g::FOLDER
                            },
                            14.0,
                            if root_active { theme.brand } else { theme.text_3 },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(font::tsize(font::SMALL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if root_active { theme.brand } else { theme.text_1 })
                                .child(root_label),
                        ),
                ),
        );

        // 子层：按展开状态递归铺（最多 8 层，防极深目录把树拉爆）
        if root_open {
            rows = rows.children(self.tree_rows(&root, 1, &current, 8, cx));
        }

        // 外层只负责定宽 + 承托右边界拖拽条（外层不滚动，条就不会跟着内容上下跑）
        div()
            .relative()
            .flex()
            .flex_col()
            .w(px(self.tree_w.get()))
            .flex_shrink_0()
            .h_full()
            .bg(theme.surface_2)
            .border_r_1()
            .border_color(theme.line)
            // 右边界同样可拖：最小 232（出厂宽度），最宽 3 倍
            .child({
                let left = RAIL_W + self.sidebar_w.get();
                panel_resize_handle(
                    "tree-resize",
                    TreeResize,
                    cx.listener(move |this, ev: &gpui::DragMoveEvent<TreeResize>, _window, cx| {
                        let x: f32 = ev.event.position.x.into();
                        let w = (x - left).clamp(TREE_W, TREE_W_MAX);
                        if (this.tree_w.get() - w).abs() > 0.5 {
                            this.tree_w.set(w);
                            cx.notify();
                        }
                    }),
                    theme,
                )
            })
            .child(
                div()
                    .id("root-tree-scroll")
                    .flex()
                    .flex_col()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(font::s(32.0)))
                            .px(px(10.0))
                            .flex_shrink_0()
                            .child(icons::icon(icons::g::FOLDER_OPEN, 12.0, theme.text_4))
                            .child(
                                div()
                                    .text_size(font::tsize(font::CAPTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_4)
                                    .child("目录结构"),
                            ),
                    )
                    .child(div().flex().flex_col().px(px(6.0)).pb(px(8.0)).child(rows)),
            )
    }

    /// 递归铺出一层子文件夹（只铺已展开的分支）
    fn tree_rows(
        &self,
        parent: &str,
        depth: usize,
        current: &str,
        max_depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = self.theme;
        let key = parent.trim_end_matches('\\').to_lowercase();
        let children = match self.tree_children.get(&key) {
            Some(list) => list.clone(),
            None => return Vec::new(),
        };
        let mut out: Vec<AnyElement> = Vec::new();
        for (name, path) in children {
            let child_key = path.trim_end_matches('\\').to_lowercase();
            let open = self.tree_expanded.contains(&child_key);
            let active = current == child_key;
            let dropping = self
                .drop_hover
                .as_deref()
                .map(|p| p.trim_end_matches('\\').eq_ignore_ascii_case(&child_key))
                .unwrap_or(false);
            let indent = 4.0 + depth as f32 * 12.0;
            let row_id = SharedString::from(format!("tree-row-{child_key}"));
            let twist_id = SharedString::from(format!("tree-tw-{child_key}"));
            let caret = if open {
                icons::g::CHEVRON_DOWN
            } else {
                icons::g::CHEVRON_RIGHT
            };
            // 外层只管排布与底色，箭头 / 名称各自绑点击，避免点箭头被行点击吞掉
            let row = div()
                .id(row_id)
                .flex()
                .items_center()
                .gap(px(2.0))
                .h(px(font::s(24.0)))
                .pl(px(indent))
                .pr(px(6.0))
                .rounded(px(radius::SM))
                // 正在把文件拖到这个节点上时，整行亮成品牌淡底 + 描边，明确"松手就移到这里"
                .bg(if dropping {
                    theme.tint_brand
                } else if active {
                    theme.tint_brand
                } else {
                    theme.surface_2
                })
                .when(dropping, |s| s.border_1().border_color(theme.brand))
                .hover(move |s| {
                    if active || dropping {
                        s
                    } else {
                        s.bg(theme.surface_hover)
                    }
                })
                // 拖到本行上方时记下高亮目标（capture 阶段所有元素都收事件，所以要自己判断是否落在本行内）
                .on_drag_move::<FileDrag>({
                    let weak = cx.weak_entity();
                    let target = path.clone();
                    move |ev: &gpui::DragMoveEvent<FileDrag>, _, cx| {
                        let inside = ev.bounds.contains(&ev.event.position);
                        let _ = weak.update(cx, |this, cx| {
                            let same = this.drop_hover.as_deref() == Some(target.as_str());
                            if inside && !same {
                                this.drop_hover = Some(target.clone());
                                cx.notify();
                            } else if !inside && same {
                                this.drop_hover = None;
                                cx.notify();
                            }
                        });
                    }
                })
                // 文件拖到这个文件夹节点上松手 = 移动到它里面
                .on_drop::<FileDrag>({
                    let weak = cx.weak_entity();
                    let target = path.clone();
                    move |drag: &FileDrag, _window, cx| {
                        let ids = drag.ids.clone();
                        let target = target.clone();
                        let _ = weak.update(cx, |this, cx| this.move_drag_into(ids, target, cx));
                    }
                })
                .child(
                    div()
                        .id(twist_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(18.0))
                        .h(px(font::s(20.0)))
                        .rounded(px(radius::SM))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_4))
                        .child(icons::icon(caret, 8.0, theme.text_4))
                        .on_click(cx.listener({
                            let p = path.clone();
                            move |this, _, _, cx| this.toggle_tree(p.clone(), cx)
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("tree-go-{child_key}")))
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(4.0))
                        .min_w(px(0.0))
                        .h(px(font::s(22.0)))
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let p = path.clone();
                            move |this, _, _, cx| this.navigate(Entry::Folder(p.clone()), cx)
                        }))
                        .child(icons::icon(
                            if open {
                                icons::g::FOLDER_OPEN
                            } else {
                                icons::g::FOLDER
                            },
                            13.0,
                            if active { theme.brand } else { theme.text_3 },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(font::tsize(font::SMALL))
                                .text_color(if active { theme.brand } else { theme.text_2 })
                                .child(name),
                        ),
                );
            out.push(row.into_any_element());
            if open && depth < max_depth {
                out.extend(self.tree_rows(&path, depth + 1, current, max_depth, cx));
            }
        }
        out
    }

    /// 手动给某一个常用目录指定路径（系统原生选目录框）
    fn pick_known_dir(&mut self, key: String, cx: &mut Context<Self>) {
        let label = services::known::label_of(&key).to_string();
        match services::pick_directory() {
            Ok(Some(path)) => match services::known::set_path(&self.state, &key, &path, false) {
                Ok(_) => {
                    self.known = services::known::current(&self.state);
                    self.toast = Some((
                        format!("{label}已指向该目录，并加入扫描范围（已按当前文件类型建索引）"),
                        Instant::now(),
                    ));
                    // 指定完就是用户想看这个目录里的文件：刷一次列表，别让他手动刷新
                    self.reload(cx);
                }
                Err(e) => self.toast = Some((format!("{label}挂载失败：{e}"), Instant::now())),
            },
            Ok(None) => {}
            Err(e) => self.toast = Some((format!("选择目录失败：{e}"), Instant::now())),
        }
        cx.notify();
    }

    /// 重新按注册表解析某一个目录（用户在资源管理器里把桌面改到别的盘之后可用）
    fn remount_known(&mut self, key: String, cx: &mut Context<Self>) {
        let label = services::known::label_of(&key).to_string();
        match services::known::remount_one(&self.state, &key) {
            Ok(_) => {
                self.known = services::known::current(&self.state);
                self.toast = Some((format!("{label}已重新挂载"), Instant::now()));
            }
            Err(e) => self.toast = Some((e, Instant::now())),
        }
        cx.notify();
    }

    /// 六个目录一起重新检测：只补空的和失效的，手动配好的有效路径不动
    fn remount_all_known(&mut self, cx: &mut Context<Self>) {
        let cfg = services::known::mount(&self.state);
        let mounted = cfg
            .get("knownFolders")
            .and_then(|v| v.as_object())
            .map(|obj| {
                obj.values()
                    .filter(|v| v.get("path").and_then(|p| p.as_str()).map(|s| !s.is_empty()).unwrap_or(false))
                    .count()
            })
            .unwrap_or(0);
        self.known = services::known::current(&self.state);
        self.toast = Some((format!("已重新检测，{mounted}/6 个目录可用"), Instant::now()));
        cx.notify();
    }

    /// 启动动画：品牌页 + 标语「文档管理就是效率」+ 细进度条。
    /// 前 SPLASH_HOLD 完整显示，之后 SPLASH_TOTAL 内淡出；不会截任何鼠标事件到后台
    /// （occlude 只挡"穿到下层"，播完即整块移除）。
    fn render_splash(&self) -> Option<AnyElement> {
        let start = self.splash_start?;
        let elapsed = start.elapsed();
        let total = splash_total();
        let hold = splash_hold(total);
        if elapsed >= total {
            return None;
        }
        let theme = self.theme;
        let ratio = (elapsed.as_secs_f32() / total.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        let fade = if elapsed <= hold {
            1.0
        } else {
            let span = (total - hold).as_secs_f32().max(0.001);
            (1.0 - (elapsed - hold).as_secs_f32() / span).clamp(0.0, 1.0)
        };
        let bar_w = 248.0 * ratio;
        Some(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.surface_2)
                .opacity(fade)
                .occlude()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(84.0))
                                .h(px(84.0))
                                .rounded(px(radius::LG))
                                .bg(theme.brand)
                                .child(icons::icon(icons::g::DOC, 42.0, theme.on_brand)),
                        )
                        .child(
                            div()
                                .mt(px(18.0))
                                .text_size(px(30.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child("MWDC"),
                        )
                        .child(
                            div()
                                .mt(px(4.0))
                                .text_size(font::tsize(font::CAPTION))
                                .text_color(theme.text_4)
                                .child("My Work Disk Control"),
                        )
                        .child(
                            div()
                                .mt(px(14.0))
                                .text_size(font::tsize(font::BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_2)
                                .child(SPLASH_SLOGAN),
                        )
                        .child(
                            div()
                                .mt(px(16.0))
                                .w(px(248.0))
                                .h(px(3.0))
                                .rounded(px(2.0))
                                .bg(theme.line_soft)
                                .child(
                                    div()
                                        .h(px(3.0))
                                        .w(px(bar_w))
                                        .rounded(px(2.0))
                                        .bg(theme.brand),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// 正文命中 → 打开"命中上下文"弹框：命中段前后各 3 段。
    /// 段落来自库里的正文（按段落落库），不重新读盘，所以是即时的。
    fn open_hit_context(&mut self, file: &FileItem, keyword: &str, cx: &mut Context<Self>) {
        let keyword = keyword.trim().to_string();
        match services::fulltext_context(file.id, keyword.clone(), Some(3), &self.state) {
            Ok(ctx) => {
                if ctx.paras.is_empty() {
                    self.toast = Some((
                        "这份文件还没有抽到正文，预热队列跑完后再看".into(),
                        Instant::now(),
                    ));
                    cx.notify();
                    return;
                }
                self.dialog = Some(Dialog::Context {
                    file: file.clone(),
                    keyword,
                    ctx,
                });
                cx.notify();
            }
            Err(e) => {
                self.toast = Some((format!("取上下文失败：{e}"), Instant::now()));
                cx.notify();
            }
        }
    }

}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 自动点击 id 按帧内顺序编号，必须每帧归零，否则 id 会随帧漂移、点击态丢失
        widgets::reset_click_seq();
        // 4.0.9：进渲染前把"要显示哪些行"算好（只在数据/筛选/列数变化时真算），
        // 后面三个视图都交给虚拟列表按需渲染可见行
        self.ensure_rows();
        let theme = self.theme;
        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.surface_2)
            .font_family("Microsoft YaHei UI")
            .text_color(theme.text_1)
            .child(self.render_title_bar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(self.render_activity_bar(cx))
                    .child(if self.side_collapsed {
                        div().into_any_element()
                    } else {
                        self.render_sidebar(cx).into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .mr(px(8.0))
                            .mb(px(8.0))
                            .rounded(px(radius::LG))
                            .border_1()
                            .border_color(theme.line)
                            .overflow_hidden()
                            .bg(theme.surface)
                            .child(self.render_content(cx)),
                    )
                    .child(if self.detail_visible
                        && self.selected_id.is_some()
                        && self.detail.is_some()
                    {
                        self.render_detail(cx).into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            );

        if let Some(dialog) = self.render_dialog(cx) {
            root = root.child(dialog);
        }
        if let Some(menu) = self.render_menu(window, cx) {
            root = root.child(menu);
        }
        if let Some(toast) = self.render_toast() {
            root = root.child(toast);
        }
        // 预热环的悬浮分项小框（文本文档 / PDF / 图片 OCR），压在 toast 之上、启动页之下
        if let Some(pop) = self.render_warm_popover() {
            root = root.child(pop);
        }
        // 启动动画盖在最上层：品牌页 + 标语，播完自动消失
        if let Some(splash) = self.render_splash() {
            root = root.child(splash);
        }
        // 键盘快捷键（F2 重命名 / Delete 删除 / Enter 打开 / F5 刷新 / Ctrl+C 复制路径）
        // 只有根视图自己持有焦点时才接管，避免在搜索框、对话框输入框里误触发
        root = root
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_root_key_down));
        if std::env::var("MWDC_DEBUG_CLICK").is_ok() {
            root = root.on_mouse_down(
                gpui::MouseButton::Left,
                |event: &gpui::MouseDownEvent, _window, _cx| {
                    eprintln!("[mwdc] click at {:?}", event.position);
                },
            );
        }
        root
    }
}

impl RootView {
    fn on_root_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 有对话框时，键盘交给对话框（Esc 关闭 / Enter 确认）自己处理
        if self.dialog.is_some() || self.menu.is_some() {
            // 面板自己不是可聚焦元素，它上面的 on_key_down 收不到按键，
            // 所以确认类对话框的 Esc / Enter 在这里补齐（带输入框的对话框不接管，避免和输入框抢 Enter）
            if matches!(
                self.dialog,
                Some(Dialog::DeleteFile { .. })
                    | Some(Dialog::DeleteRoot { .. })
                    | Some(Dialog::DeleteCategory { .. })
            ) {
                match event.keystroke.key.as_str() {
                    "escape" => self.close_dialog(cx),
                    "enter" => self.confirm_dialog(window, cx),
                    _ => {}
                }
            }
            return;
        }
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let ctrl = keystroke.modifiers.control;
        match (ctrl, keystroke.key.as_str()) {
            (false, "f2") => {
                if let Some(id) = self.selected_id {
                    let name = self
                        .detail
                        .as_ref()
                        .map(|d| d.file_name.clone())
                        .unwrap_or_default();
                    self.open_text_dialog(DialogKind::Rename(id), name, window, cx);
                }
            }
            (false, "delete") => {
                if let Some(id) = self.selected_id {
                    let name = self
                        .detail
                        .as_ref()
                        .map(|d| d.file_name.clone())
                        .unwrap_or_default();
                    self.dialog = Some(Dialog::DeleteFile { id, name });
                    cx.notify();
                }
            }
            (false, "enter") => {
                if self.selected_id.is_some() {
                    if let Some(detail) = &self.detail {
                        let path = detail.current_path.clone();
                        if detail.is_directory {
                            self.navigate(Entry::Folder(path), cx);
                        } else {
                            let _ = services::open_file(path);
                        }
                    }
                }
            }
            (false, "f5") => self.refresh_current(cx),
            (true, "c") => {
                if let Some(detail) = &self.detail {
                    let path = detail.current_path.clone();
                    let _ = cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                    self.toast = Some(("路径已复制".into(), Instant::now()));
                    cx.notify();
                }
            }
            (true, "f") => {
                let handle = self.keyword_input.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            _ => {}
        }
    }
}

impl Focusable for RootView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

// ---------------------------------------------------------------- 小构件

fn detail_is_dir(detail: &Option<FileDetail>) -> bool {
    detail.as_ref().map(|d| d.is_directory).unwrap_or(false)
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext.trim_start_matches('.').to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic"
    )
}

/// 千分位计数：2862 → 2,862
fn fmt_count(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// 侧栏普通行：左图标右计数
fn nav_row(
    glyph: &'static str,
    label: impl Into<SharedString>,
    count: Option<i64>,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_click: impl Fn(&mut RootView, &mut Context<RootView>) + 'static,
) -> impl IntoElement {
    nav_row_inner(None, glyph, label, count, active, theme, cx, on_click)
}

/// 文件类型行：用类型图标（形状 + 色相区分），不再是纯色圆点
fn nav_row_type(
    ext: &'static str,
    label: impl Into<SharedString>,
    count: Option<i64>,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_click: impl Fn(&mut RootView, &mut Context<RootView>) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let id = SharedString::from(format!("nav-t-{ext}-{label}"));
    let hover_bg = theme.surface_hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(font::s(34.0)))
        // 文件类型是「最近访问」下的子项：内容整体右缩进 21px（原 30px 减 30%）
        .pl(px(29.0))
        .pr(px(8.0))
        .rounded(px(radius::SM))
        .bg(if active { theme.tint_brand } else { theme.surface_2 })
        .cursor_pointer()
        .hover(move |s| if active { s } else { s.bg(hover_bg) })
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(widgets::type_icon(ext, 20.0))
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(14.0))
                .text_color(if active { theme.brand } else { theme.text_2 })
                .child(label),
        )
        .children(count.map(|c| {
            div()
                .text_size(px(12.0))
                .text_color(theme.text_4)
                .child(fmt_count(c))
        }))
}

fn nav_row_inner(
    _dot: Option<gpui::Rgba>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    count: Option<i64>,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_click: impl Fn(&mut RootView, &mut Context<RootView>) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let id = SharedString::from(format!("nav-{glyph}-{label}"));
    let hover_bg = theme.surface_hover;
    let tip_text = SharedString::from(format!("打开「{}」", label));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(font::s(32.0)))
        .px(px(8.0))
        .rounded(px(radius::SM))
        .bg(if active { theme.tint_brand } else { theme.surface_2 })
        .cursor_pointer()
        .tooltip(widgets::tip(tip_text, theme))
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(hover_bg)
            }
        })
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(icons::icon(
            glyph,
            15.0,
            if active { theme.brand } else { theme.text_3 },
        ))
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(font::tsize(font::BODY))
                .text_color(if active { theme.brand } else { theme.text_2 })
                .child(label),
        )
        .children(count.map(|c| {
            div()
                .text_size(font::tsize(font::CAPTION))
                .text_color(theme.text_4)
                .child(fmt_count(c))
        }))
}

/// 整理页左栏的一组：文件类型图标 · 名称 · 个数（靠右）。
/// 选中靠底色加品牌色文字，和一级入口的 nav_row 保持同一套口径。
/// 整理页的代表名：在版本解析之外再剥一层“同一份文件的不同叫法”，
/// 让“xxx-2023 / xxx-2024 / xxx(1) / xxx 副本 / xxx 终版”归到同一个名称下，
/// 列表里一份文件只出现一行，名称也回到最原始的那个。剥空了就退回原值。
/// 拖拽载荷：从内容区把文件拖到左侧目录树时带的那一包东西
#[derive(Clone)]
pub struct FileDrag {
    pub ids: Vec<i64>,
    pub label: String,
}

/// 拖拽文件时跟着鼠标走的那一小块标签（gpui 的拖影视图）
struct DragGhost {
    label: String,
    theme: Theme,
}

impl gpui::Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(radius::MD))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.brand)
            .shadow_lg()
            .opacity(0.96)
            .text_size(font::tsize(font::CAPTION))
            .text_color(theme.text_1)
            .child(icons::icon(icons::g::FOLDER, 13.0, theme.brand))
            .child(
                div()
                    .max_w(px(240.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.label.clone()),
            )
    }
}

/// 拖侧栏右边界调整宽度用的载荷类型（目录树各用一个独立类型，互不干扰）
#[derive(Clone)]
struct SidebarResize;
#[derive(Clone)]
struct TreeResize;

/// 调整面板宽度时的拖影视图：1×1 透明，只借 on_drag/on_drag_move 做 resize
struct ResizeGhost;
impl gpui::Render for ResizeGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(1.0)).h(px(1.0))
    }
}

/// toast 里显示的长路径：只留最后两段，避免一长串盖住提示
fn short_dir(path: &str) -> String {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    match parts.len() {
        0 => path.to_string(),
        1 => parts[0].to_string(),
        n => format!("{}\\{}", parts[n - 2], parts[n - 1]),
    }
}

/// 整理页的类型胶囊：把扩展名归成用户真正关心的几类（Word / Excel / PPT / PDF / 图片 / 其它）
fn organize_type_key(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "doc" | "docx" | "docm" | "dot" | "dotx" | "wps" | "rtf" | "odt" => "word",
        "xls" | "xlsx" | "xlsm" | "csv" | "et" | "ods" => "excel",
        "ppt" | "pptx" | "pptm" | "dps" | "odp" => "ppt",
        "pdf" => "pdf",
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "svg" => "image",
        "md" | "txt" | "log" | "json" | "xml" | "ini" | "yml" | "yaml" => "text",
        _ => "other",
    }
}

/// 整理页那一排类型胶囊的候选（key, 标签）：只留最常用的几类，正好在 236 宽的侧栏里排成一行
fn organize_type_options() -> [(&'static str, &'static str); 6] {
    [
        ("all", "全部"),
        ("word", "Word"),
        ("excel", "Excel"),
        ("ppt", "PPT"),
        ("pdf", "PDF"),
        ("image", "图片"),
    ]
}

/// 内容区顶部那一排类型胶囊的归类键：比侧栏多了「文本 / 其它」，
/// 让列表里出现的每个文件都有着落，不会出现"点了某类还剩一堆没人要"的情况。
fn chip_type_key(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "doc" | "docx" | "docm" | "dot" | "dotx" | "wps" | "rtf" | "odt" => "doc",
        "xls" | "xlsx" | "xlsm" | "xlsb" | "csv" | "et" | "ods" => "xls",
        "ppt" | "pptx" | "pptm" | "dps" | "odp" => "ppt",
        "pdf" => "pdf",
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "svg"
        | "psd" | "raw" | "heic" => "img",
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg"
        | "rmvb" | "ts" | "3gp" => "vid",
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "wma" | "ape" | "amr" => "aud",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" => "zip",
        "rs" | "cs" | "js" | "jsx" | "tsx" | "vue" | "java" | "py" | "go" | "c" | "h"
        | "cpp" | "hpp" | "cc" | "sql" | "sh" | "ps1" | "bat" | "lua" | "php" | "rb"
        | "kt" | "swift" | "csproj" | "sln" | "toml" | "gradle" => "dev",
        "txt" | "md" | "log" | "json" | "xml" | "ini" | "yml" | "yaml" | "conf" | "cfg"
        | "properties" => "txt",
        "" => "other",
        _ => "other",
    }
}

/// 胶囊的固定顺序与标签：短到两个三个字，一屏横排放得下十几个
fn chip_type_options() -> [(&'static str, &'static str); 12] {
    [
        ("all", "全部"),
        ("doc", "文档"),
        ("xls", "表格"),
        ("ppt", "演示"),
        ("pdf", "PDF"),
        ("img", "图片"),
        ("vid", "视频"),
        ("aud", "音频"),
        ("zip", "压缩包"),
        ("dev", "代码"),
        ("txt", "文本"),
        ("other", "其它"),
    ]
}

fn tidy_stem(stem: &str) -> String {
    let mut s = stem.trim().to_string();
    'outer: loop {
        let before = s.clone();
        // 尾部括号：xxx(1)、(2023)、（副本）、[2]
        if let Some(idx) = s.rfind(['(', '（', '[', '【']) {
            let tail = &s[idx..];
            if tail.ends_with(')') || tail.ends_with('）') || tail.ends_with(']') || tail.ends_with('】') {
                let inner = tail
                    .trim_start_matches(['(', '（', '[', '【'])
                    .trim_end_matches([')', '）', ']', '】'])
                    .trim();
                if !inner.is_empty() && inner.chars().count() <= 12 {
                    s = s[..idx].trim_end().to_string();
                }
            }
        }
        // 尾部 4 位年份：xxx-2023 / xxx_2023 / xxx 2023 / xxx.2023
        let chars: Vec<char> = s.chars().collect();
        let mut i = chars.len();
        while i > 0 && chars[i - 1].is_ascii_digit() {
            i -= 1;
        }
        if i < chars.len() && chars.len() - i == 4 && i > 0 {
            let sep = chars[i - 1];
            if sep == '-' || sep == '_' || sep == ' ' || sep == '.' {
                s = chars[..i - 1].iter().collect::<String>().trim_end().to_string();
            }
        }
        // 尾部中文标记词
        for suffix in [
            "副本", "最终版", "终版", "定稿", "修订版", "备份", "最新版", "完整版",
        ] {
            if s.ends_with(suffix) && s.chars().count() > suffix.chars().count() {
                s = s[..s.len() - suffix.len()].trim_end().to_string();
            }
        }
        if s == before {
            break 'outer;
        }
        if s.trim().is_empty() {
            return stem.trim().to_string();
        }
    }
    let out = s.trim().to_string();
    if out.is_empty() {
        stem.trim().to_string()
    } else {
        out
    }
}

/// 整理页的统一分组：把“内容重复”和“同名不同版本”两套数据并成一份清单。
/// 键 = 基名（去掉版本标记）+ 扩展名，同一份文件的所有副本与所有版本只出现一行，
/// 组名用基名，天然去重，也比“xxx-v1.3.docx”更有代表性。
#[derive(Default, Clone)]
struct OrganizeGroup {
    key: String,
    label: String,
    ext: String,
    total: usize,
    same: usize,
    versions: usize,
    total_size: i64,
    dirs: Vec<String>,
    items: Vec<OrganizeItem>,
    /// 组内出现最多的内容哈希：判“内容一致”的基准
    main_hash: String,
}

#[derive(Default, Clone)]
struct OrganizeItem {
    name: String,
    path: String,
    dir: String,
    size: i64,
    time: Option<String>,
    /// 与组内其他份内容完全相同（哈希一致）
    same: bool,
    /// 重复组里被选中保留的那一份
    keep: bool,
    /// 版本标记（v1.2 / 20221130 / -）
    version: Option<String>,
    /// 内容哈希（空串表示没算过）
    hash: String,
}

impl OrganizeGroup {
    fn add(&mut self, item: OrganizeItem) {
        // 同一路径只收一次：一个文件可能既在重复组又在版本组
        if self
            .items
            .iter()
            .any(|i| i.path.eq_ignore_ascii_case(&item.path))
        {
            return;
        }
        if item.same {
            self.same += 1;
        } else {
            self.versions += 1;
        }
        self.total_size += item.size;
        if !self
            .dirs
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&item.dir))
        {
            self.dirs.push(item.dir.clone());
        }
        self.items.push(item);
        self.total = self.items.len();
        // 内容一致的排前面，其次按名字
        self.items.sort_by(|a, b| {
            b.same
                .cmp(&a.same)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }

    /// 合并完再判一次“内容一致”：以组内出现最多的哈希为基准，
    /// 所以“同名但内容不同”的年份版、改版会被标成版本，而不是跟着原来的重复组一起标一致。
    fn finalize(&mut self) {
        use std::collections::HashMap;
        let mut freq: HashMap<String, usize> = HashMap::new();
        for item in self.items.iter() {
            if !item.hash.is_empty() {
                *freq.entry(item.hash.clone()).or_insert(0) += 1;
            }
        }
        self.main_hash = freq
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
            .map(|(h, _)| h.clone())
            .unwrap_or_default();
        let main = self.main_hash.clone();
        let mut same = 0usize;
        let mut versions = 0usize;
        for item in self.items.iter_mut() {
            if !item.hash.is_empty() {
                item.same = !main.is_empty() && item.hash == main;
            }
            if item.same {
                same += 1;
            } else {
                versions += 1;
            }
        }
        self.same = same;
        self.versions = versions;
    }
}

fn organize_group_row(
    index: usize,
    ext: &str,
    label: SharedString,
    count: String,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_click: impl Fn(&mut RootView, &mut Context<RootView>) + 'static,
) -> impl IntoElement {
    let hover_bg = theme.surface_hover;
    let id = SharedString::from(format!("org-{index}-{label}"));
    let tip_text = label.to_string();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(font::s(30.0)))
        .flex_shrink_0()
        .pl(px(10.0))
        .pr(px(6.0))
        .rounded(px(radius::SM))
        .bg(if active { theme.tint_brand } else { theme.surface_2 })
        .cursor_pointer()
        .hover(move |s| if active { s } else { s.bg(hover_bg) })
        .tooltip(widgets::tip(tip_text, theme))
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(widgets::type_icon(ext, 16.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(font::tsize(font::SMALL))
                .text_color(if active { theme.brand } else { theme.text_2 })
                .child(label),
        )
        // 跟在名称后面的扩展名：同基名不同格式（同名 .pdf 与 .docx）靠它区分
        .child(
            div()
                .flex_shrink_0()
                .text_size(font::tsize(font::CAPTION))
                .text_color(theme.text_4)
                .child(ext.trim_start_matches('.').to_ascii_uppercase()),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(font::tsize(font::CAPTION))
                .text_color(theme.text_4)
                .child(count),
        )
}

/// 常用目录行：桌面 / 文档 / 图片 / 视频 / 音频 / 下载。
/// 已挂载时点进去就是那个目录；没挂载时这一行变灰，点一下直接跳到「设置 → 常用目录」去手动选。
fn known_row(
    key: &str,
    label: &str,
    path: &str,
    mounted: bool,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let glyph = match key {
        "desktop" => icons::g::HOME,
        "documents" => icons::g::DOC,
        "pictures" => icons::g::PHOTO,
        "videos" => icons::g::VIDEO,
        "music" => icons::g::MUSIC,
        _ => icons::g::DOWNLOAD,
    };
    let id = SharedString::from(format!("known-{key}"));
    let hover_bg = theme.surface_hover;
    let path = path.to_string();
    let tip = if mounted {
        path.clone()
    } else {
        "还没有挂上这个目录，点击去设置里手动选".to_string()
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(font::s(34.0)))
        // 常用目录是「最近访问」下的子项：内容整体右缩进 21px（原 30px 减 30%）
        .pl(px(29.0))
        .pr(px(8.0))
        .rounded(px(radius::SM))
        .bg(if active { theme.tint_brand } else { theme.surface_2 })
        .cursor_pointer()
        .hover(move |s| if active { s } else { s.bg(hover_bg) })
        .on_click(cx.listener(move |this, _, _, cx| {
            if mounted {
                this.navigate(Entry::Folder(path.clone()), cx);
            } else {
                this.navigate(Entry::Settings("folders"), cx);
            }
        }))
        .child(icons::icon(
            glyph,
            18.0,
            if !mounted {
                theme.text_4
            } else if active {
                theme.brand
            } else {
                theme.text_3
            },
        ))
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(14.0))
                .text_color(if !mounted {
                    theme.text_4
                } else if active {
                    theme.brand
                } else {
                    theme.text_2
                })
                .child(SharedString::from(label.to_string())),
        )
        .children(if mounted {
            None
        } else {
            Some(
                div()
                    .text_size(font::tsize(font::CAPTION))
                    .text_color(theme.warn_text)
                    .child("未挂载"),
            )
        })
        .tooltip(widgets::tip(tip, theme))
}

/// 侧栏"＋ 添加"行
fn add_row(
    label: &'static str,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_click: impl Fn(&mut RootView, &mut Window, &mut Context<RootView>) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("add-{label}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(font::s(30.0)))
        .px(px(8.0))
        .rounded(px(radius::SM))
        .text_size(font::tsize(font::SMALL))
        .text_color(theme.text_3)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover).text_color(theme.brand))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx)
        }))
        .child(icons::icon(icons::g::ADD, 13.0, theme.text_3))
        .child(label)
}

/// 侧栏页头里的小号「+」按钮（指定目录加范围 / 自定义分类新建）
fn add_icon_button(
    id: &'static str,
    tip: &'static str,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(20.0))
        .h(px(font::s(20.0)))
        .rounded(px(radius::SM))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .tooltip(widgets::tip(SharedString::from(tip), theme))
        .on_click(on_click)
        .child(icons::icon(icons::g::ADD, 13.0, theme.text_3))
}

fn root_row(
    name: String,
    path: String,
    enabled: bool,
    active: bool,
    theme: Theme,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let path_for_nav = path.clone();
    let path_for_menu = path.clone();
    let name_for_menu = name.clone();
    div()
        .id(SharedString::from(format!("root-{path}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(font::s(32.0)))
        .px(px(8.0))
        .rounded(px(radius::SM))
        .bg(if active { theme.tint_brand } else { theme.surface_2 })
        .cursor_pointer()
        .hover(move |s| if active { s } else { s.bg(theme.surface_hover) })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.navigate(Entry::Folder(path_for_nav.clone()), cx)
        }))
        // 右键：移除这个扫描范围（会二次确认，不动磁盘文件）
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                let x: f32 = ev.position.x.into();
                let y: f32 = ev.position.y.into();
                this.open_root_menu(path_for_menu.clone(), name_for_menu.clone(), x, y, cx);
            }),
        )
        .child(icons::icon(
            icons::g::FOLDER,
            15.0,
            if active { theme.brand } else { theme.text_3 },
        ))
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(font::tsize(font::BODY))
                .text_color(if active { theme.brand } else { theme.text_2 })
                .child(name),
        )
        // 启用状态用小圆点，停用是空心灰点
        .child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(if enabled { theme.ok } else { theme.text_4 }),
        )
}

/// 预热环：形状与扫描环一致，多一个 hover 回调——鼠标停上来要显示分项小框（popover）。
fn warm_ring_item(
    id: &'static str,
    percent: f32,
    label: &'static str,
    theme: Theme,
    tip: String,
    on_hover: impl Fn(&bool, &mut Window, &mut gpui::App) + 'static,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let accent = ring_color(percent, theme);
    let dia = font::s(34.0).min(40.0);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .w(px(dia))
                .h(px(dia))
                .rounded(px(dia / 2.0))
                .when(!theme.dark, |s| s.bg(widgets::tint(accent, 0.10)))
                .border_2()
                .border_color(accent)
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .tooltip(widgets::tip(SharedString::from(tip), theme))
                .on_hover(on_hover)
                .on_click(on_click)
                .child(
                    div()
                        .text_size(font::tsize(9.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent)
                        .child(format!("{:.0}", percent)),
                ),
        )
        .child(
            div()
                .text_size(font::tsize(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(label),
        )
}

/// 把剩余秒数说成人话：「40 秒」「12 分钟」「1 小时 8 分」
fn fmt_left(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        format!("{} 秒", s.max(1))
    } else if s < 3600 {
        format!("{} 分钟", s / 60)
    } else {
        format!("{} 小时 {} 分", s / 3600, (s % 3600) / 60)
    }
}

/// 扫描环的剩余时间：拿 started_at 与已用时长按进度线性外推。
/// 扫描进度按目录数走，不是严格线性，所以只当"大约"看，前面加「约剩」。
fn scan_eta_text(scan: &crate::data::models::ScanStatus) -> String {
    if scan.status != "running" || scan.progress == 0 {
        return String::new();
    }
    let Some(start) = scan.started_at.as_deref() else {
        return String::new();
    };
    let Ok(start) = chrono::NaiveDateTime::parse_from_str(start, "%Y-%m-%d %H:%M:%S") else {
        return String::new();
    };
    let elapsed = chrono::Local::now()
        .naive_local()
        .signed_duration_since(start)
        .num_seconds();
    if elapsed < 5 {
        return String::new();
    }
    let p = scan.progress as f64 / 100.0;
    if p <= 0.0 {
        return String::new();
    }
    let left = (elapsed as f64 * (1.0 - p) / p).max(0.0) as i64;
    format!(" · 约剩 {}", fmt_left(left))
}

/// 状态环 + 下方文字标签（扫描 / 预热），环与标签之间 4px；颜色只由完成度决定。
fn ring_item(
    id: &'static str,
    percent: f32,
    label: &'static str,
    theme: Theme,
    tip: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(progress_ring(id, percent, theme, tip, on_click))
        .child(
            div()
                .text_size(font::tsize(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ring_color(percent, theme))
                .child(label),
        )
}

/// 状态环配色：未到 100% 是红，满 100% 是绿（两个环同一套语义，按显示出来的整数判定）。
/// 具体色值分浅色/暗色两套，浅色模式的绿不能直接用亮绿，否则在浅底上发白看不清。
fn ring_color(percent: f32, theme: Theme) -> gpui::Rgba {
    if percent.round() >= 100.0 {
        theme.ring_done
    } else {
        theme.ring_todo
    }
}

/// 活动栏底部的状态环：直径 34，只显示百分比数字。
/// 颜色只由完成度决定（<100% 艳红 / =100% 亮绿），上环=扫描，下环=当前目录索引预热。
fn progress_ring(
    id: &'static str,
    percent: f32,
    theme: Theme,
    tip: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let accent = ring_color(percent, theme);
    // 直径宽高必须同一个值再取半做圆角：以前宽写死 34、高跟着字号缩放，字一变大就成了椭圆。
    // 上限 40 是因为活动栏只有 48 宽，环再大就压到栏外了。
    let dia = font::s(34.0).min(40.0);
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .w(px(dia))
        .h(px(dia))
        .rounded(px(dia / 2.0))
        // 浅色模式下光靠描边在浅灰底上不够跳，加一层同色的极淡底把环衬出来
        .when(!theme.dark, |s| s.bg(widgets::tint(accent, 0.10)))
        .border_2()
        .border_color(accent)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .tooltip(widgets::tip(tip, theme))
        .on_click(on_click)
        .child(
            div()
                .text_size(font::tsize(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent)
                .child(format!("{:.0}", percent)),
        )
}

fn section_title(label: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .pt(px(6.0))
        .text_size(font::tsize(font::BODY))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_2)
        .child(label)
}

/// 瀑布流虚拟滚动的一行（4.0.9）：分组标题 / 一行卡片 / 末尾「加载更多」
#[derive(Clone)]
enum WfRow {
    /// 分组标题（今天 / 昨天 / …）与该组文件数
    Head(&'static str, usize),
    /// 一行卡片：存的是 items 的下标，渲染时才去取，避免复制整条记录
    Cards(Vec<usize>),
    /// 「加载更多」
    More,
}

/// 卡片宽度：瀑布与网格各一档；媒体区高度由宽度推出（2:1），所以比例恒定
/// 200 → 150：整体缩小 25%，一屏能看到更多卡片，缩略图区不显空旷
const CARD_W_WATERFALL: f32 = 150.0;
const CARD_W_GRID: f32 = 150.0;
/// 图标模式格子的最小宽度（3.2 起网格不再画卡片框，格子可以更窄更密）
const ICON_CELL_W: f32 = 132.0;
/// 活动栏宽度（56），侧栏/目录树的拖拽按它算左边界
const RAIL_W: f32 = 56.0;
/// 侧栏出厂宽度（也就是可拖范围的下限），上限是它的 3 倍
const SIDEBAR_W: f32 = 236.0;
const SIDEBAR_W_MAX: f32 = SIDEBAR_W * 3.0;
/// 目录树出厂宽度，同样下限是它本身、上限 3 倍
const TREE_W: f32 = 232.0;
const TREE_W_MAX: f32 = TREE_W * 3.0;

/// 启动动画总时长：前 1.15 秒完整展示，最后 0.55 秒淡出。
/// 调试用 MWDC_SPLASH_MS 可改写总时长（截图核对启动页时用），MWDC_NO_SPLASH 直接跳过。
const SPLASH_TOTAL: std::time::Duration = std::time::Duration::from_millis(1700);
const SPLASH_HOLD: std::time::Duration = std::time::Duration::from_millis(1150);
/// 启动页标语
const SPLASH_SLOGAN: &str = "文档管理就是效率";

fn splash_total() -> std::time::Duration {
    std::env::var("MWDC_SPLASH_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(SPLASH_TOTAL)
}

fn splash_hold(total: std::time::Duration) -> std::time::Duration {
    total.saturating_sub(std::time::Duration::from_millis(550))
}

/// 面板右边界上的宽度拖拽条：按住左右拖就改宽度。
/// gpui 0.3 里这类小触点同样拿不稳自己的 hitbox，所以宽度改由 on_drag + on_drag_move
/// 这条"拖拽"链路驱动——拖起来之后事件不受元素命中限制，全程都能收到。
fn panel_resize_handle<T: Clone + 'static>(
    id: &'static str,
    payload: T,
    on_move: impl Fn(&gpui::DragMoveEvent<T>, &mut Window, &mut gpui::App) + 'static,
    theme: Theme,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .absolute()
        .top(px(0.0))
        .right(px(-3.0))
        .bottom(px(0.0))
        .w(px(7.0))
        .cursor(CursorStyle::ResizeLeftRight)
        .hover(move |s| s.bg(theme.brand_line))
        .on_drag(payload, |_, _, _, cx| cx.new(|_| ResizeGhost))
        .on_drag_move::<T>(on_move)
        .into_any_element()
}

/// 分段控件（Win11）：槽底 + 选中段白底描边。选项键是 &'static str，回调把它带回去。
fn segmented(
    options: Vec<(&'static str, &'static str)>,
    active: &str,
    theme: Theme,
    cx: &mut Context<RootView>,
    on_pick: impl Fn(&mut RootView, &'static str, &mut Context<RootView>) + 'static,
) -> AnyElement {
    let on_pick = std::rc::Rc::new(on_pick);
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(radius::MD))
        .bg(theme.surface_4)
        .children(options.into_iter().map(|(key, label)| {
            let is_active = key == active;
            let pick = on_pick.clone();
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(font::s(26.0)))
                .px(px(12.0))
                .rounded(px(radius::SM))
                .bg(if is_active { theme.surface } else { theme.surface_4 })
                .when(is_active, |s| s.border_1().border_color(theme.line))
                .text_size(font::tsize(font::SMALL))
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_active { theme.text_1 } else { theme.text_3 })
                .cursor_pointer()
                .hover(move |s| {
                    if is_active {
                        s
                    } else {
                        s.bg(theme.surface_hover).text_color(theme.text_1)
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| pick(this, key, cx)))
                .child(label)
        }))
        .into_any_element()
}

fn type_label(code: &str) -> &'static str {
    match code {
        "doc" => "文档",
        "xls" => "表格",
        "ppt" => "演示",
        "pdf" => "PDF",
        "img" => "图片",
        "vid" => "视频",
        "aud" => "音频",
        "zip" => "压缩包",
        _ => "代码",
    }
}

/// 受管文件类型页里的分组名：内置类型压成两三个字，自定义分类沿用用户起的名字。
fn type_group_label(code: &str, fallback: &str) -> String {
    match code {
        "word" => "文档".into(),
        "excel" => "表格".into(),
        "powerpoint" => "演示".into(),
        "pdf" => "PDF".into(),
        "document" => "文本".into(),
        "image" => "图片".into(),
        "video" => "视频".into(),
        "audio" => "音频".into(),
        "drawing" => "工程图纸".into(),
        "design" => "设计创作".into(),
        "code" => "代码".into(),
        "data" => "数据".into(),
        "archive" => "压缩包".into(),
        "program" => "程序".into(),
        "shortcut" => "快捷方式".into(),
        "other" => "其他".into(),
        _ => fallback.to_string(),
    }
}

