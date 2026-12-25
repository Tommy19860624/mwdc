//! 应用状态。
//!
//! 与 Tauri 版相比只做减法：去掉 AppHandle、hotkey 的类型从 tauri Shortcut 换成
//! global_hotkey::hotkey::HotKey，其余字段与语义一一对应，业务代码不需要改。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::config;
use crate::models::RootScanState;
use crate::scanner::ScanControl;
use crate::versions::SiblingIndex;

pub struct AppState {
    pub db_path: String,
    pub paths: config::Paths,
    pub control: Arc<ScanControl>,
    pub watcher: Mutex<Option<notify::RecommendedWatcher>>,
    /// 当前生效的全局快速搜索快捷键（设计文档 3.7）
    pub hotkey: Mutex<Option<global_hotkey::hotkey::HotKey>>,
    /// 当前浏览的目录：预热队列按它做优先级（设计文档 6.12.2）
    pub current_dir: Mutex<String>,
    /// 每个扫描根自己的扫描状态（设计文档 7.2.3）
    pub root_scans: Arc<Mutex<HashMap<String, RootScanState>>>,
    /// 同名 / 历史版本的内存索引（设计文档 6.11.3）
    pub siblings: Arc<Mutex<Option<SiblingIndex>>>,
}

impl AppState {
    pub fn new(paths: config::Paths) -> Arc<AppState> {
        Arc::new(AppState {
            db_path: paths.db.clone(),
            paths,
            control: ScanControl::new(),
            watcher: Mutex::new(None),
            hotkey: Mutex::new(None),
            current_dir: Mutex::new(String::new()),
            root_scans: Arc::new(Mutex::new(HashMap::new())),
            siblings: Arc::new(Mutex::new(None)),
        })
    }
}
