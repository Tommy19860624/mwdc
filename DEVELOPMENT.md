# MWDC — My Work Disk Control

Windows 本地文件索引管理器。Rust + GPUI 0.3 全直绘界面，无 WebView、无前端工程，单个 exe 运行。

- 版本：4.0.0
- 平台：Windows 10/11 x64（MSVC 工具链）
- 作者：Yangming &lt;ym_aspnet@outlook.com&gt;

## 零、项目结构与编译环境

项目根目录 `D:\Ai-Project\MWDC4-Project` 采用固定结构，工程、资料、产物、环境、资源各归其位，任何新任务都按此结构存放：

| 位置 | 用途 |
| --- | --- |
| `Project\` | 源码工程（Cargo 工程、`.vscode`、`.cargo`） |
| `Publish\` | 对外交付的可执行程序，`MWDC.exe` 始终是最新可运行版本 |
| `Target\` | 编译产物与编译环境，全部落在项目内，不往盘符根目录乱放 |
| `Target\env\rust\` | 便携 Rust 工具链 1.100.1（`bin\cargo.exe`、`bin\rustc.exe`） |
| `Target\env\vsbt\` | VS Build Tools（MSVC 14.44 + Windows SDK），提供 `link.exe`、`rc.exe` |
| `Target\env\cargo\` | `CARGO_HOME`：依赖缓存（registry）、镜像配置 |
| `Target\setup\` | 安装包与安装脚本（`env.ps1`、`fetch_crates.ps1`） |
| `Target\logs\` | 构建与环境安装日志 |
| `Target\debug\`、`Target\release\` | 编译产物（由 `.cargo/config.toml` 的 `target-dir` 指定） |
| `Doubao-Agent\` | 协作文档：需求迭代记录、验收截图、工具脚本 |
| `MWDC-Design.docx` | 设计文档（全流程全范围） |

环境变量（当前机器已写入用户级，新进程自动生效）：

```powershell
$env:CARGO_HOME   = 'D:\Ai-Project\MWDC4-Project\Target\env\cargo'
$env:PATH         = 'D:\Ai-Project\MWDC4-Project\Target\env\rust\bin;' + $env:PATH
```

等价的一键加载脚本：`Target\setup\env.ps1`（点源执行即可）。`.vscode\tasks.json` 里也已用绝对路径 `Target/env/rust/bin/cargo.exe` 并显式传 `CARGO_HOME`，不依赖系统 PATH。

依赖下载慢可用镜像：已在 `Target\env\cargo\config.toml` 配置过 rsproxy，网络极差时也可用 `Target\setup\fetch_crates.ps1`（从 USTC 镜像按 `Cargo.lock` 批量补齐 `.crate` 到本地缓存）。

## 一、能力概览

| 能力 | 说明 |
| --- | --- |
| 多范围扫描 | 手动添加扫描根目录，递归建立文件名索引，支持移出范围 |
| 三种视图 | 图标（仿资源管理器）、列表、瀑布（按日期分组） |
| 日期分组 | 今天 / 昨天 / 本周内 / 本月内 / 更早，标题放大 1.5 倍 |
| 快速搜索 | 全局热键 `Ctrl+F1` 唤出浮层，600px 宽，名称命中 / 正文命中分页签，正文命中紫色高亮 |
| 全文检索 | 可选开启，抓取纯文本入库（可设单文件体积上限） |
| 目录树 | 指定目录视图左侧只列文件夹的树形结构 |
| 常用目录 | 桌面、文档、图片、视频、音频、下载六个系统目录独立配置，启动自动挂载 |
| 文件类型 | 文档 / 表格 / 演示 / PDF / 图片 / 视频 / 音频 / 压缩包 / 代码，按扩展名归类 |
| 缩略图 | 图片、视频抽帧，缩略图写入索引 |
| 重复与版本 | 同名、同内容、多版本文件的归组与对比 |
| 软件注册 | 读取注册表已安装程序清单 |
| 许可 | Ed25519 签名授权码，离线校验 |
| 托盘与热键 | 关闭窗口退到托盘；全局热键唤起 |
| 单实例 | 命名互斥体锁会话，重复启动只把已有窗口叫到前台 |
| 主题 | 浅色 / 暗色两套令牌，进度环按主题取色 |

## 二、目录结构

```
Project/
├─ .cargo/config.toml        # target-dir 指到 D:/Ai-Project/MWDC4-Project/Target，避开 link.exe 260 字符上限
├─ .vscode/                  # 任务、调试、rust-analyzer 配置
├─ assets/
│  ├─ app.ico                # 多尺寸应用图标（编进 exe 作为 1 号资源）
│  ├─ logo.png               # 256×256 品牌图（标题栏、托盘解码用）
│  ├─ logo_raw.png           # 设计原稿 1254×1254
│  └─ types/*.png            # 内置类型图标
├─ src/
│  ├─ main.rs                # 入口：日志、数据库、配置、主窗口、托盘、热键
│  ├─ bus.rs                 # 进程内事件总线
│  ├─ state.rs               # 全局状态
│  ├─ theme.rs               # 主题令牌（色板、圆角、字号）
│  ├─ data/                  # 数据层
│  │  ├─ config.rs           # app.json 配置读写
│  │  ├─ db.rs               # SQLite（rusqlite）与全部查询
│  │  ├─ scanner.rs          # 递归扫描、进度汇报
│  │  ├─ watcher.rs          # notify 目录变更监听
│  │  ├─ fulltext.rs         # 正文抽取
│  │  ├─ thumbnail.rs        # 缩略图生成
│  │  ├─ file_icons.rs       # Windows Shell 真实图标 + 空白纸判定
│  │  ├─ fileops.rs          # 打开、定位、删除（回收站）
│  │  ├─ license.rs          # 授权校验
│  │  ├─ versions.rs         # 版本归组
│  │  └─ software.rs         # 已装软件读取
│  ├─ services/              # 业务编排（搜索、分组、预热、范围管理）
│  ├─ shell/                 # 原生外壳
│  │  ├─ mod.rs              # 托盘、关窗钩子、消息泵
│  │  ├─ icon.rs             # ICO 解析、WM_SETICON、托盘位图
│  │  └─ hotkey.rs           # 全局热键
│  └─ ui/                    # 界面层（GPUI 直绘）
│     ├─ mod.rs              # 窗口创建、尺寸居中、视图模式枚举
│     ├─ root.rs             # 主界面：标题栏、活动栏、侧栏、内容区、详情栏、弹框
│     ├─ widgets.rs          # 通用控件与悬浮提示
│     ├─ text_input.rs       # 自绘输入框
│     ├─ icons.rs            # 线性图标字形
│     ├─ shell_icons.rs      # Shell 图标加载
│     └─ type_tiles.rs       # 文件类型磁贴
├─ app.rc                    # 图标资源 + 版本信息
├─ build.rs                  # 构建期调 rc.exe 编译 app.rc 并链进 exe
├─ Cargo.toml
└─ README.md
```

`src-tauri/` 是 Vue/Tauri 旧壳的遗留目录，MWDC 4.0 已不再使用，未纳入本工程。

## 三、在 VS Code 里启动

1. 编译环境已经便携安装在项目内（`Target\env\rust` + `Target\env\vsbt`），无需再装 rustup 或 Visual Studio。
2. VS Code 打开 `D:\Ai-Project\MWDC4-Project\Project`（扩展 `rust-analyzer` 已装，`.vscode\settings.json` 已把 `CARGO_HOME` 与工具链路径喂给它）。
3. 启动方式（三选一）：
   - `Ctrl+Shift+B`：执行默认构建任务 `build (debug)`；
   - 菜单 `终端 → 运行任务 → run (debug)`：`cargo run` 直接编译并启动；
   - `终端 → 运行任务 → start app (run exe)`：不编译，直接拉起已构建的 exe。
4. 调试：按 `F5`，走 `MWDC (debug, MSVC)` 配置，先构建再用 MSVC 调试器挂载 `D:/Ai-Project/MWDC4-Project/Target/debug/mwdc.exe`。

本工程的 `.vscode/tasks.json` 全部使用 `type: "process"`，不依赖集成终端（ConPTY 异常时也能构建运行）。

命令行等价操作：

```powershell
cd D:\Ai-Project\MWDC4-Project\Project
. ..\Target\setup\env.ps1          # 加载项目内工具链（CARGO_HOME + PATH）
cargo build                        # 调试版
cargo build --release              # 发布版（约 2~3 分钟，冷依赖首次编译约 10 分钟）
cargo run                          # 编译并启动
copy ..\Target\release\mwdc.exe ..\Publish\MWDC.exe -Force   # 发布到 Publish
```


## 四、打包与发布

```powershell
cd D:\Ai-Project\MWDC4-Project\Project
. ..\Target\setup\env.ps1     # 项目内工具链
cargo build --release
Get-Process mwdc,MWDC -ErrorAction SilentlyContinue | Stop-Process -Force
Copy-Item ..\Target\release\mwdc.exe ..\Publish\MWDC.exe -Force
```

产物为单文件：`D:\Ai-Project\MWDC4-Project\Target\release\mwdc.exe`，发布目录 `..\Publish\MWDC.exe` 始终复制一份最新版（约 20 MB，无外部依赖、无需安装运行时）。

- 图标与版本信息由 `build.rs` 在构建期通过 `rc.exe` 编入 exe 的 1 号资源，任务栏、Alt+Tab、托盘、资源管理器均显示该图标（本机产物已验证：`FileVersion 4.0.0.0`、`CompanyName MWDC`、内嵌 373 KB 图标/版本资源）。
- `rc.exe` 由 `build.rs` 先查 PATH、再查 `C:\Program Files (x86)\Windows Kits\10\bin\<版本>\x64\rc.exe`（取版本号最大的）。本机系统 SDK 已存在，故无需额外配置；机器上没有 SDK 时构建脚本只打警告并跳过图标资源，运行期仍会 `WM_SETICON` 兜底，不影响编译。
- 编译前若程序正在运行，先结束进程，否则链接会报 LNK1104：

```powershell
Get-Process mwdc -ErrorAction SilentlyContinue | Stop-Process -Force
```

## 五、运行时数据

| 内容 | 路径 |
| --- | --- |
| 配置 | `%LOCALAPPDATA%\MWDC\config\app.json` |
| 数据库 | `%LOCALAPPDATA%\MWDC\database\mwdc.db` |
| Shell 图标缓存 | `%LOCALAPPDATA%\MWDC\shellicons` |

配置项要点：`theme`（light/dark）、`defaultView`（waterfall/list/grid）、`pageSize`、`fulltextEnabled`、`fulltextMaxMb`、六个常用目录路径、扫描范围列表、自定义分类。

## 六、调试用环境变量

| 变量 | 取值 | 用途 |
| --- | --- | --- |
| `MWDC_START` | home / recent / dirs / software / category / organize / settings | 启动时定位侧栏入口 |
| `MWDC_VIEW` | list / grid / waterfall | 启动视图模式 |
| `MWDC_SET_PAGE` | views / types / folders / sources / scan / system / about / hotkeys | 设置页分页 |
| `MWDC_QUICK` | 关键词 | 启动即打开快速搜索并带词 |
| `MWDC_OPEN_DIR` | 绝对路径 | 直接进入某目录 |
| `MWDC_ICON_TEST` | 1 | 图标取样模式 |
| `MWDC_DEBUG_CLICK` | 1 | 点击调试输出 |
| `MWDC_QUIT_AFTER` | 毫秒 | 到点走一遍托盘"退出"的界面侧链路，用于验证退出能结束进程 |

示例：

```powershell
$env:MWDC_START='settings'; $env:MWDC_SET_PAGE='about'; cargo run
```

## 七、快捷键

| 快捷键 | 作用 |
| --- | --- |
| `Ctrl+F1` | 唤出快速搜索 |
| `Ctrl+F` | 侧栏搜索框聚焦 |
| `Esc` | 关闭弹层 / 退出搜索 |
| `F5` | 重新扫描当前范围 |
| `Ctrl+,` | 打开设置 |

（热键可在设置页 `快捷键` 中查看与修改。）
