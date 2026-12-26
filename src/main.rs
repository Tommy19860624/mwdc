//! MWDC 3.0 入口：Rust + GPUI。
//!
//! 与原 Tauri 版相比，启动流程一一对应，只是不再有 Builder / 插件 / 事件系统：
//! 1. 初始化用户数据目录与数据库（老库原样打开）
//! 2. 把受管类型、类型映射、过滤规则、隐藏开关读进内存
//! 3. 清理历史脏数据、探测微信 / QQ、补齐来源扫描范围
//! 4. 建监听、热起来同名索引、后台跑哈希与正文预热
//! 5. 打开 GPUI 窗口

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bus;
mod data;
mod services;
mod shell;
mod state;
mod theme;
mod ui;

pub use data::{
    config, db, fileops, fulltext, models, scanner, software, thumbnail, versions, watcher,
};
pub use state::AppState;

use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let argv: Vec<String> = std::env::args().collect();

    // 诊断入口：mwdc.exe --probe-warm [目录]
    // 打印预热分项（文本文档 / PDF / 图片 OCR）与速度、剩余时间，核对左下角小框的数据来源
    if argv.len() >= 2 && argv[1] == "--probe-warm" {
        let scope = argv.get(2).cloned();
        match config::init() {
            Ok(paths) => {
                let _ = db::initialize(&paths.db);
                let state = AppState::new(paths);
                match services::warm_detail(&state, scope.as_deref()) {
                    Ok(d) => {
                        println!("paused={} total={} done={} percent={} rate={}/min eta={:?}",
                            d.paused, d.total, d.done, d.percent, d.rate_per_min, d.eta_secs);
                        for p in &d.parts {
                            println!("  {:<8} enabled={} {} / {} ({}%)", p.label, p.enabled, p.done, p.total, p.percent);
                        }
                    }
                    Err(e) => println!("查询失败：{e}"),
                }
            }
            Err(e) => println!("数据目录初始化失败：{e}"),
        }
        return;
    }

    // 诊断入口：mwdc.exe --probe-ocr <文件路径>
    // 直接跑一遍 PDF/图片抽取，把结果前 400 字打出来，便于核对 OCR 是否可用
    if argv.len() >= 3 && argv[1] == "--probe-ocr" {
        let path = argv[2].clone();
        println!("ocr_available={}", data::pdf_ocr::ocr_available());
        let ext = std::path::Path::new(&path)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let text = data::fulltext::extract(&path, &ext);
        match text {
            Some(t) => {
                let chars = t.chars().count();
                let head: String = t.chars().take(400).collect();
                println!("ext={ext} chars={chars}\n---\n{head}");
            }
            None => println!("ext={ext} 抽取不到正文（OCR 语言包缺失或文件损坏）"),
        }
        return;
    }

    // 诊断入口：mwdc.exe --probe-versions <id>
    if argv.len() >= 3 && argv[1] == "--probe-versions" {        let id: i64 = argv[2].parse().unwrap_or(0);
        let Ok(paths) = config::init() else { return };
        let rows = db::version_candidate_rows(&paths.db, 200000).expect("candidate rows");
        println!("rows={}", rows.len());
        let groups = versions::group(rows, 1000);
        println!("groups={}", groups.len());
        let hit = groups.into_iter().find(|g| g.items.iter().any(|e| e.item.id == id));
        match hit {
            Some(g) => {
                println!("hit items={}", g.items.len());
                for e in g.items.iter() {
                    println!("  id={} ver={} name={}", e.item.id, e.version, e.item.file_name);
                }
            }
            None => println!("hit none"),
        }
        let same = db::files_with_same_name(&paths.db, id, 200).expect("same name");
        println!("same={}", same.len());
        return;
    }

    // 单实例：第二个进程把已有窗口叫到前台然后退出，
    // 避免两个进程共用一个索引库、托盘出现两个图标。放在诊断入口之后、初始化之前。
    if !shell::single_instance::acquire() {
        return;
    }
    // 已有进程收到了"再来一次"的通知后走这条路：等命名事件，收到就显示并置前
    shell::single_instance::spawn_activation_listener();

    let paths = match config::init() {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("[mwdc] 数据目录初始化失败：{e}");
            return;
        }
    };
    if let Err(e) = db::initialize(&paths.db) {
        eprintln!("[mwdc] 数据库初始化失败：{e}");
        return;
    }
    let _ = db::set_config_value(&paths.db, "data_dir", &paths.root.to_string_lossy());

    // 老配置里的单击动作（仅选中 / 直接打开）合并成新的 singleClickAction
    config::migrate_interaction(&paths);
    // 受管文件类型的默认勾选预设（office + txt + pdf），用户已自选的保留
    config::migrate_type_preset(&paths);

    // 受管类型 / 类型映射 / 过滤 / 排除后缀进内存，扫描与监听共用
    scanner::set_managed_types(config::managed_types(&paths));
    scanner::set_kind_map(config::kind_pairs(&paths));
    db::set_excluded_types(config::filtered_types(&paths));
    scanner::set_excluded_exts(config::excluded_exts(&paths));
    db::set_excluded_exts(config::excluded_exts(&paths));
    let _ = config::file_types(&paths);
    scanner::set_hidden_options(config::include_hidden(&paths), config::skip_system_dirs(&paths));
    let _ = scanner::purge_hidden(&paths.db);
    let _ = software::retire_defaults(&paths.db);
    // 软件来源页不预置任何默认软件：启动时不再跑自动探测写库（设计文档 9.5）。
    // 需要某个软件的文件目录，用「添加软件」自己登记；detect_and_sync 只刷新库里已有的行。
    let _ = software::detect_and_sync(&paths.db);
    let _ = software::ensure_roots(&paths.db);

    // 界面字号全局倍率：配置里读一次就定下来（设置页改动时即时重设）
    let font_scale = config::load_app_config(&paths)
        .get("fontScale")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0) as f32;
    theme::font::set_scale(font_scale);

    let state = AppState::new(paths);

    // 六个常用目录（桌面/文档/图片/视频/音频/下载）：启动即自动挂载，
    // 只补"空"和"已失效"的条目，用户手动配过且仍然有效的路径原样保留
    services::known::mount(&state);

    // 同名 / 版本索引在后台热起来，第一次右键就是内存查询（设计文档 6.11.3）
    services::refresh_siblings_async(&state);

    // 启动即恢复监听，用户不需要每次手动开
    if let Ok(roots) = db::active_roots(&state.db_path) {
        if !roots.is_empty() {
            if let Ok(created) = watcher::create(state.db_path.clone(), &roots) {
                if let Ok(mut guard) = state.watcher.lock() {
                    *guard = Some(created);
                }
            }
        }
    }

    // 全局热键：注册成功才记进状态，失败按候选降级，不阻断启动
    shell::hotkey::start_listener();
    shell::hotkey::restore(&state);

    // 托盘：关窗后留在后台，右键菜单里能真正退出
    shell::create_tray();

    // 后台两条队列：内容哈希与正文预热（设计文档 6.10 / 6.12）
    spawn_warmers(state.clone());

    // 调试用：MWDC_QUIT_AFTER=<毫秒> 时到点走一遍"托盘退出"的界面侧链路，
    // 用来验证 bus::Event::Quit 确实能结束事件循环（不影响正常运行）
    if let Ok(ms) = std::env::var("MWDC_QUIT_AFTER") {
        if let Ok(ms) = ms.parse::<u64>() {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                crate::bus::emit(crate::bus::Event::Quit);
            });
        }
    }

    ui::run(state);
}

/// 后台预热线程：4.0.8 起改成"流水线"——只要还有待预热的文件就一小批接一小批地做，
/// 不再像以前那样做完一批歇 25 秒（那 25 秒才是真正的吞吐瓶颈：6 个文件/25 秒）。
/// 队列见底后退避到 20 秒一探，空闲时不占 CPU。
fn spawn_warmers(state: Arc<AppState>) {
    std::thread::spawn(move || {
        let mut was_scanning = true;
        let mut last_hash = Instant::now() - Duration::from_secs(60);
        let mut idle_rounds = 0u32;
        loop {
            // 有活时 1.2 秒一轮（给 UI 让出时间片），无活时退避到 20 秒
            let nap = if idle_rounds >= 3 {
                Duration::from_secs(20)
            } else {
                Duration::from_millis(1200)
            };
            std::thread::sleep(nap);
            let scanning = state
                .control
                .running
                .load(std::sync::atomic::Ordering::SeqCst);
            if scanning {
                was_scanning = true;
                continue;
            }
            let just_finished = was_scanning;
            was_scanning = false;

            // 哈希/同名索引：扫完立刻来一轮大的，平时 25 秒一小轮（这条不需要高频）
            if just_finished || last_hash.elapsed() >= Duration::from_secs(25) {
                last_hash = Instant::now();
                if let Ok(batch) = services::hash_sweep_impl(&state, None) {
                    if batch.quick > 0 || batch.full > 0 {
                        bus::emit(bus::Event::HashProgress(serde_json::json!({
                            "quick": batch.quick,
                            "full": batch.full
                        })));
                    }
                }
            }

            // 正文预热：一轮做完看队列，见底才退避
            let warm_batch = if just_finished { Some(60) } else { None };
            match services::fulltext_sweep_impl(&state, warm_batch) {
                Ok(status) => {
                    bus::emit(bus::Event::FulltextProgress(serde_json::json!({
                        "total": status.total,
                        "done": status.done
                    })));
                    if status.done >= status.total {
                        idle_rounds += 1;
                    } else {
                        idle_rounds = 0;
                    }
                }
                Err(e) => {
                    eprintln!("[mwdc] 正文预热失败：{e}");
                    idle_rounds += 1;
                }
            }
        }
    });
}
