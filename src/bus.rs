//! 进程内事件总线。
//!
//! 原来扫描 / 监听 / 预热三条后台链路通过 Tauri 的 emit 把事件推给 WebView。
//! 转向 GPUI 后界面与后台在同一进程，但后台线程不能直接碰界面实体，
//! 所以保留一层无锁队列：后台只管入队，界面每 300ms 取一次。
//! 这样既保留“扫描进度、文件有变化”的原交互，也不用在每一个进度变化上唤醒渲染。

use crate::models::ScanStatus;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
pub enum Event {
    /// 扫描状态变化（对应原 scan-progress 事件）
    ScanStatus(ScanStatus),
    /// 监听到的文件变化（对应原 fs-change 事件）
    FsChange { paths: Vec<String>, count: usize },
    /// 内容哈希一轮的进度（对应原 hash-progress）
    HashProgress(serde_json::Value),
    /// 正文预热一轮的进度（对应原 fulltext-progress）
    FulltextProgress(serde_json::Value),
    /// 某个扫描根自己跑完了，需要刷新列表
    RootScanDone { root: String },
    /// 窗口被隐藏到托盘（原 window-hidden）
    WindowHidden,
    /// 全局热键 / 托盘左键：把主界面叫回前台
    ShowMainWindow,
    /// 托盘菜单里的“退出 MWDC”
    Quit,
    /// 全局热键触发的快速搜索（原 open-quick-search）
    OpenQuickSearch,
}

fn queue() -> &'static Mutex<VecDeque<Event>> {
    static Q: OnceLock<Mutex<VecDeque<Event>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn emit(event: Event) {
    if let Ok(mut q) = queue().lock() {
        // 界面卡住时不能无限堆积
        if q.len() >= 512 {
            q.pop_front();
        }
        q.push_back(event);
    }
}

pub fn drain() -> Vec<Event> {
    match queue().lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}
