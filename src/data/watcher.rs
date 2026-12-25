use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::mpsc::{channel, Sender},
    thread,
    time::{Duration, Instant},
};

use crate::scanner;

const DEBOUNCE: Duration = Duration::from_millis(600);

/// 创建文件监听。
///
/// 监听回调只负责把路径塞进队列，真正的事件合并、数据库写入放在独立线程里完成：
/// 一次保存动作往往会触发多轮修改事件，必须去抖合并，不能每条事件都打一次完整事务。
pub fn create(
    db_path: String,
    roots: &[String],
) -> Result<RecommendedWatcher, String> {
    let (tx, rx) = channel::<Vec<String>>();
    let sender: Sender<Vec<String>> = tx;

    let worker_db = db_path.clone();
    thread::spawn(move || {
        let mut pending: BTreeSet<String> = BTreeSet::new();
        let mut deadline: Option<Instant> = None;
        loop {
            let timeout = deadline
                .map(|d| d.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_millis(500));
            match rx.recv_timeout(timeout) {
                Ok(paths) => {
                    for p in paths {
                        pending.insert(p);
                    }
                    deadline = Some(Instant::now() + DEBOUNCE);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(d) = deadline {
                        if Instant::now() >= d && !pending.is_empty() {
                            let batch: Vec<String> = pending.iter().cloned().collect();
                            pending.clear();
                            deadline = None;
                            if scanner::refresh_paths(&worker_db, &batch, true).is_ok() {
                                crate::bus::emit(crate::bus::Event::FsChange {
                                    paths: batch.clone(),
                                    count: batch.len(),
                                });
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    let mut watcher = RecommendedWatcher::new(
        move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                let paths: Vec<String> = event
                    .paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                if !paths.is_empty() {
                    let _ = sender.send(paths);
                }
            }
        },
        Config::default(),
    )
    .map_err(|e| e.to_string())?;

    for root in roots {
        let path = Path::new(root);
        if path.exists() {
            watcher
                .watch(path, RecursiveMode::Recursive)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(watcher)
}

