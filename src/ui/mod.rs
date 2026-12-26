//! 界面层入口：窗口、根视图、公共枚举与格式化工具。

pub mod icons;
pub mod root;
pub mod shell_icons;
pub mod type_tiles;
pub mod text_input;
pub mod widgets;

use std::sync::Arc;

use gpui::{
    App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px,
    size,
};
use gpui_platform::application;

use crate::state::AppState;
use root::RootView;

pub fn run(state: Arc<AppState>) {
    application().run(move |cx: &mut App| {
        text_input::bind_keys(cx);

        // 启动窗体固定 1500×780，并在主屏可见区域内居中。
        // 实测（本机 125% / 2560×1600）：cx.primary_display().visible_bounds() 给的是**逻辑像素**
        // （2048×1280），WindowOptions 的 bounds 也按逻辑像素生效，所以两头都用逻辑值算即可；
        // 外框比客户区多出约 14×8 的逻辑像素边框，居中时按外框尺寸扣减、再补回边框偏移。
        const WIN_W: f32 = 1600.0;
        const WIN_H: f32 = 840.0;
        const BORDER_W: f32 = 14.0;
        const BORDER_H: f32 = 8.0;
        let win_size = size(px(WIN_W), px(WIN_H));
        let bounds = match cx.primary_display() {
            Some(display) => {
                let area = display.visible_bounds();
                let area_w = f32::from(area.size.width);
                let area_h = f32::from(area.size.height);
                let area_x = f32::from(area.origin.x);
                let area_y = f32::from(area.origin.y);
                let x = area_x + ((area_w - WIN_W - BORDER_W) / 2.0).max(0.0) + BORDER_W / 2.0;
                let y = area_y + ((area_h - WIN_H - BORDER_H) / 2.0).max(0.0) + BORDER_H / 2.0;
                Bounds::new(point(px(x), px(y)), win_size)
            }
            // 拿不到显示器信息时退回一个保守的左上加边位置，至少保证窗口在屏内
            None => Bounds::new(point(px(36.0), px(28.0)), win_size),
        };
        let app_state = state.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("MWDC - My Work Disk Control")),
                    // 自绘标题栏（VS Code 那种）：系统标题栏隐藏，导航/搜索/窗口按钮全在
                    // 我们自己的第一行里。窗口拖动、双击最大化、边缘缩放仍由系统处理
                    // （靠 window_control_area 把命中区域标成 HTCAPTION / HTMINBUTTON…）。
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| RootView::new(app_state, window, cx)),
        )
        .detach_and_log_err(cx);

        cx.activate(true);
    });
}

/// 设置页的七个平级页面（键、标题、图标）。设计文档 6.9：不塞进"设置"一个页再左侧分类，
/// 每项配置各自成页，与同级功能平齐。
pub const SETTINGS_PAGES: [(&str, &str, &str); 9] = [
    ("views", "视图与交互", icons::g::VIEW),
    ("font", "界面字号", icons::g::FONT),
    ("types", "文件类型", icons::g::TAG),
    ("folders", "常用目录", icons::g::FOLDER),
    ("sources", "软件注册", icons::g::DEVICE),
    ("scan", "扫描与索引", icons::g::SYNC),
    ("system", "系统与性能", icons::g::SETTINGS),
    ("guide", "使用说明", icons::g::CHAT),
    ("about", "关于", icons::g::INFO),
];

/// 设置页标题（含"快捷键"这一页）
pub fn settings_title(section: &str) -> &'static str {
    for (key, title, _) in SETTINGS_PAGES {
        if key == section {
            return title;
        }
    }
    if section == "hotkeys" {
        "快捷键"
    } else {
        "设置"
    }
}

/// 设置页图标
pub fn settings_glyph(section: &str) -> &'static str {
    for (key, _, glyph) in SETTINGS_PAGES {
        if key == section {
            return glyph;
        }
    }
    icons::g::KEYBOARD
}

/// 左侧活动栏的六个分区（设计文档 3.13.1）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Activity {
    Recent,
    Roots,
    Software,
    Categories,
    Organize,
    Settings,
}

impl Activity {
    pub fn all() -> [Activity; 6] {
        [
            Activity::Recent,
            Activity::Roots,
            Activity::Software,
            Activity::Categories,
            Activity::Organize,
            Activity::Settings,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Activity::Recent => "最近访问",
            Activity::Roots => "指定目录",
            Activity::Software => "软件来源",
            Activity::Categories => "自定义分类",
            Activity::Organize => "整理",
            Activity::Settings => "设置",
        }
    }

    pub fn glyph(self) -> &'static str {
        // Fluent 图标字体码点（设计文档 3.13：时钟、标签、对话气泡、目录加号、复制文档、齿轮）
        match self {
            Activity::Recent => icons::g::HISTORY,
            Activity::Roots => icons::g::FOLDER,
            Activity::Software => icons::g::CHAT,
            Activity::Categories => icons::g::TAG,
            Activity::Organize => icons::g::COPY,
            Activity::Settings => icons::g::SETTINGS,
        }
    }

    /// 活动栏那一列很窄，标签必须能一行放下，否则会折行挤成两排
    pub fn short_label(self) -> &'static str {
        match self {
            Activity::Recent => "最近",
            Activity::Roots => "目录",
            Activity::Software => "软件",
            Activity::Categories => "分类",
            Activity::Organize => "整理",
            Activity::Settings => "设置",
        }
    }

    pub fn index(self) -> usize {
        Activity::all().iter().position(|a| *a == self).unwrap_or(0)
    }
}

/// 内容区当前入口。原前端的 entry.kind 在这里落成枚举，避免到处比字符串。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Entry {
    Home,
    Recent,
    All,
    /// 4.0.14：搜索结果页（顶部搜索框回车或两个搜索按钮进入），左右两栏。
    Search,
    Type(String),
    Folder(String),
    Drive(String),
    Software(String),
    Category(String),
    OrganizeDuplicates,
    OrganizeVersions,
    Settings(&'static str),
    Hotkeys,
}

impl Entry {
    pub fn kind_key(&self) -> String {
        match self {
            Entry::Home => "home".into(),
            Entry::Recent => "recent".into(),
            Entry::All => "all".into(),
            Entry::Search => "search".into(),
            Entry::Type(t) => format!("type:{t}"),
            Entry::Folder(p) => format!("folder:{p}"),
            Entry::Drive(d) => format!("drive:{d}"),
            Entry::Software(c) => format!("software:{c}"),
            Entry::Category(c) => format!("category:{c}"),
            Entry::OrganizeDuplicates => "organize:duplicates".into(),
            Entry::OrganizeVersions => "organize:versions".into(),
            Entry::Settings(s) => format!("settings:{s}"),
            Entry::Hotkeys => "hotkeys".into(),
        }
    }

    pub fn is_panel(&self) -> bool {
        matches!(self, Entry::Settings(_) | Entry::Hotkeys)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    Waterfall,
    List,
    Grid,
}

impl ViewMode {
    pub fn all() -> [ViewMode; 3] {
        [ViewMode::Waterfall, ViewMode::List, ViewMode::Grid]
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Waterfall => "瀑布",
            ViewMode::List => "列表",
            ViewMode::Grid => "图标",
        }
    }

    /// 分段控件里只放图标，文字靠 tooltip（Win11 顶部视图切换的形态）
    pub fn glyph(self) -> &'static str {
        match self {
            ViewMode::Waterfall => icons::g::WATERFALL,
            ViewMode::List => icons::g::LIST,
            ViewMode::Grid => icons::g::GRID,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ViewMode::Waterfall => "waterfall",
            ViewMode::List => "list",
            ViewMode::Grid => "grid",
        }
    }
}

/// 界面上的类型编码（doc / xls / img …）映射到索引里的 FileType 编码（word / excel / image …）。
/// 之前直接把界面编码丢给查询，db 侧一个都认不出来，于是"点了类型但列表没变"。
pub fn type_kind(code: &str) -> String {
    match code {
        "doc" => "word",
        "xls" => "excel",
        "ppt" => "powerpoint",
        "pdf" => "pdf",
        "img" => "image",
        "vid" => "video",
        "aud" => "audio",
        "zip" => "archive",
        "dev" => "code",
        // 已经是索引侧编码时原样透传
        other => other,
    }
    .to_string()
}

/// 字节数格式化：1520 B / 15.2 KB / 1.5 MB / 3.4 GB
pub fn human_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "—".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else if value >= 100.0 {
        format!("{:.0} {}", value, units[unit])
    } else {
        format!("{:.1} {}", value, units[unit])
    }
}

/// 时间显示：今天 / 昨天 / 03-12 / 2025-11-04
pub fn human_time(raw: Option<&str>) -> String {
    let Some(raw) = raw else { return "—".into() };
    let raw = raw.trim();
    if raw.is_empty() {
        return "—".into();
    }
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let yesterday = (chrono::Local::now() - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let date = raw.split(' ').next().unwrap_or(raw);
    let time = raw.split(' ').nth(1).unwrap_or("");
    if date == today {
        format!("今天 {}", &time[..time.len().min(5)])
    } else if date == yesterday {
        format!("昨天 {}", &time[..time.len().min(5)])
    } else if date.starts_with(&today[..4]) {
        date[5..].to_string()
    } else {
        date.to_string()
    }
}

/// 正文命中片段切分：保留关键字前后各 20 个字（整段 42 字上下，既不少于 40 字又能在 600 宽弹框里整行放下），
/// 返回「前文 / 命中关键字 / 后文」，供搜索结果把关键字单独染色高亮。
/// 关键字在片段里找不到时退化为「前 60 字 + 省略号」，第二段留空。
pub fn split_snippet(text: &str, keyword: &str) -> (String, String, String) {
    const RADIUS: usize = 20;
    let chars: Vec<char> = text.chars().collect();
    let kw: Vec<char> = keyword.chars().collect();
    let lowered: Vec<String> = chars.iter().map(|c| c.to_lowercase().to_string()).collect();
    let kw_lower: Vec<String> = kw.iter().map(|c| c.to_lowercase().to_string()).collect();

    let found = if kw.is_empty() || kw.len() > chars.len() {
        None
    } else {
        (0..=chars.len() - kw.len()).find(|&i| (0..kw.len()).all(|k| lowered[i + k] == kw_lower[k]))
    };

    let Some(at) = found else {
        let head: String = chars.iter().take(RADIUS * 2).collect();
        let suffix = if chars.len() > RADIUS * 2 { "…" } else { "" };
        return (format!("{head}{suffix}"), String::new(), String::new());
    };

    // 关键字之外至少要显示 BUDGET 个字（用户要求「至少 40 字」）。
    // 关键字紧贴段首/段尾时一侧凑不够，就从另一侧补，保证整段不少于 44 字。
    const BUDGET: usize = 44;
    let mut start = at.saturating_sub(RADIUS);
    let mut end = (at + kw.len() + RADIUS).min(chars.len());
    let mut shown = (at - start) + (end - at - kw.len());
    if shown < BUDGET {
        let grow = (BUDGET - shown).min(chars.len() - end);
        end += grow;
        shown += grow;
        if shown < BUDGET {
            start -= (BUDGET - shown).min(start);
        }
    }
    let mut before = String::new();
    if start > 0 {
        before.push('…');
    }
    before.extend(&chars[start..at]);
    let hit: String = chars[at..at + kw.len()].iter().collect();
    let mut after: String = chars[at + kw.len()..end].iter().collect();
    if end < chars.len() {
        after.push('…');
    }
    (before, hit, after)
}

/// 打开文件 / 打开所在位置
///
/// 以前是 `Command::new("explorer").arg(path)`：每点一次就多起一个 explorer 进程，
/// 路径里带逗号还会被 explorer 当参数拆开。改用 ShellExecuteW 直接交给外壳，
/// 不产生额外进程、路径原样传递，也不会把界面线程卡在 DDE 上（放到短线程里执行）。
pub fn open_path(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    let target = path.to_string();
    std::thread::spawn(move || shell_execute(&target, None));
}

pub fn reveal_path(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    let target = path.to_string();
    std::thread::spawn(move || shell_execute("explorer.exe", Some(&target)));
}

#[cfg(windows)]
fn shell_execute(target: &str, select: Option<&str>) {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    let params = select
        .map(|p| HSTRING::from(format!("/select,\"{}\"", p)))
        .unwrap_or_default();
    let params_ptr = if params.is_empty() {
        windows::core::PCWSTR::null()
    } else {
        windows::core::PCWSTR(params.as_ptr())
    };
    unsafe {
        ShellExecuteW(
            None,
            &verb,
            &file,
            params_ptr,
            windows::core::PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(not(windows))]
fn shell_execute(target: &str, _select: Option<&str>) {
    let _ = std::process::Command::new("explorer").arg(target).spawn();
}

pub fn now_point() -> gpui::Point<gpui::Pixels> {
    point(px(0.), px(0.))
}
