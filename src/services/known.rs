//! 六个常用目录（桌面 / 文档 / 图片 / 视频 / 音频 / 下载）的自动挂载与独立配置。
//!
//! 口径：
//! - 每个目录都是独立配置项，配置写进 app.json 的 `knownFolders` 对象，一项目一个 path；
//! - 启动时自动挂载：配置里没路径、或路径已经不存在（被删 / 换了机器 / OneDrive 改向），
//!   就用注册表 `User Shell Folders` 重新解析一次，解析到就写回配置；
//! - 解析不到就留空，界面显示"未挂载"，由用户在「设置 → 常用目录」里手动选一个目录。

use crate::AppState;

/// 让这个目录真正进入索引：挂上扫描范围；用户显式操作时顺手跑一次索引。
///
/// 这一步以前漏掉了——常用目录只写进 app.json 当"展示路径"，没有进 `Scan_Root`，
/// 于是在侧栏点「桌面」「下载」看不到东西，用户看到的就是"这个目录加不进来"。
fn ensure_indexed(state: &AppState, path: &str, scan_now: bool) {
    let trimmed = path.trim();
    if trimmed.is_empty() || !std::path::Path::new(trimmed).is_dir() {
        return;
    }
    let _ = crate::db::add_root_with_origin(&state.db_path, trimmed, "auto");
    if scan_now && crate::scanner::managed_types().is_some() {
        let _ = crate::scanner::refresh_paths(&state.db_path, &[trimmed.to_string()], true);
        let _ = crate::db::touch_root(
            &state.db_path,
            trimmed,
            &chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        );
    }
}

/// 一个常用目录的定义：键、界面标题、注册表值名、默认子目录名
pub struct KnownFolderDef {
    pub key: &'static str,
    pub label: &'static str,
    /// HKCU\...\Explorer\User Shell Folders 里的值名
    pub reg: &'static str,
    /// 注册表读不到时的兜底：%USERPROFILE% 下的子目录名
    pub default_dir: &'static str,
}

pub const KNOWN_FOLDERS: [KnownFolderDef; 6] = [
    KnownFolderDef {
        key: "desktop",
        label: "桌面",
        reg: "Desktop",
        default_dir: "Desktop",
    },
    KnownFolderDef {
        key: "documents",
        label: "文档",
        reg: "Personal",
        default_dir: "Documents",
    },
    KnownFolderDef {
        key: "pictures",
        label: "图片",
        reg: "My Pictures",
        default_dir: "Pictures",
    },
    KnownFolderDef {
        key: "videos",
        label: "视频",
        reg: "My Video",
        default_dir: "Videos",
    },
    KnownFolderDef {
        key: "music",
        label: "音频",
        reg: "My Music",
        default_dir: "Music",
    },
    KnownFolderDef {
        key: "downloads",
        label: "下载",
        // 下载没有旧式值名，只有 KNOWNFOLDERID
        reg: "{374DE290-123F-4565-9164-39C4925E467B}",
        default_dir: "Downloads",
    },
];

pub fn label_of(key: &str) -> &'static str {
    KNOWN_FOLDERS
        .iter()
        .find(|d| d.key == key)
        .map(|d| d.label)
        .unwrap_or("目录")
}

fn expand_env(raw: &str) -> String {
    // 注册表里存的是 REG_EXPAND_SZ，例如 %USERPROFILE%\Desktop；直接读出来是未展开的原样
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        match tail.find('%') {
            Some(end) => {
                let name = &tail[..end];
                let value = std::env::var(name).unwrap_or_default();
                if value.is_empty() {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                } else {
                    out.push_str(&value);
                }
                rest = &tail[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// 从注册表解析一个常用目录的真实路径。
/// Windows 允许用户把桌面 / 文档改到 OneDrive 或其它盘，所以必须读注册表，不能只拼 %USERPROFILE%。
fn resolve_from_registry(def: &KnownFolderDef) -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .ok()?;
    let raw: String = key.get_value(def.reg).ok()?;
    let expanded = expand_env(raw.trim());
    let path = std::path::PathBuf::from(expanded);
    if path.is_dir() {
        Some(path.to_string_lossy().to_string())
    } else {
        None
    }
}

fn resolve_default(def: &KnownFolderDef) -> Option<String> {
    let profile = std::env::var("USERPROFILE").ok()?;
    let path = std::path::PathBuf::from(profile).join(def.default_dir);
    if path.is_dir() {
        Some(path.to_string_lossy().to_string())
    } else {
        None
    }
}

/// 自动解析一个常用目录：先注册表（含 OneDrive 改向），再退回 %USERPROFILE%\<默认名>
pub fn resolve(key: &str) -> Option<String> {
    let def = KNOWN_FOLDERS.iter().find(|d| d.key == key)?;
    resolve_from_registry(def).or_else(|| resolve_default(def))
}

fn entry_path(cfg: &serde_json::Value, key: &str) -> String {
    cfg.get("knownFolders")
        .and_then(|v| v.get(key))
        .and_then(|v| v.get("path"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 供界面读取：六个目录的当前状态（key、标题、路径、是否可以点进去、这条是不是自动解析来的）
pub fn current(state: &AppState) -> Vec<(String, String, String, bool, bool)> {
    let cfg = crate::config::load_app_config(&state.paths);
    KNOWN_FOLDERS
        .iter()
        .map(|d| {
            let path = entry_path(&cfg, d.key);
            let ok = !path.is_empty() && std::path::Path::new(&path).is_dir();
            let auto = cfg
                .get("knownFolders")
                .and_then(|v| v.get(d.key))
                .and_then(|v| v.get("auto"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            (
                d.key.to_string(),
                d.label.to_string(),
                path,
                ok,
                auto,
            )
        })
        .collect()
}

/// 启动时自动挂载：只补「空」和「已经失效」的路径，用户手动改过且有效的条目一律不动。
/// 挂上的目录同时进扫描范围（启动阶段只登记范围，不在启动瞬间跑全量索引）。
pub fn mount(state: &AppState) -> serde_json::Value {
    let mut cfg = crate::config::load_app_config(&state.paths);
    mount_into(&mut cfg, false);
    let _ = crate::config::save_app_config(&state.paths, &cfg);
    for def in KNOWN_FOLDERS.iter() {
        let path = entry_path(&cfg, def.key);
        ensure_indexed(state, &path, false);
    }
    cfg
}

/// 手动重挂一个目录（设置页「重新检测」按钮）：不管配置里有没有，重新按注册表解析一次。
pub fn remount_one(state: &AppState, key: &str) -> Result<String, String> {
    let Some(path) = resolve(key) else {
        return Err(format!("没有找到{}目录，请手动选择", label_of(key)));
    };
    set_path(state, key, &path, true)?;
    Ok(path)
}

/// 手动指定一个目录：写进这个键自己的配置里，auto 标记为 false（下次启动不再被自动值覆盖），
/// 并立刻把它加入扫描范围、跑一次索引——指定完就能在侧栏点进去看到文件。
pub fn set_path(state: &AppState, key: &str, path: &str, auto: bool) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("路径不能为空".into());
    }
    if !std::path::Path::new(trimmed).is_dir() {
        return Err("这个目录不存在或不可访问".into());
    }
    let mut cfg = crate::config::load_app_config(&state.paths);
    let node = cfg
        .as_object_mut()
        .ok_or_else(|| "配置格式异常".to_string())?
        .entry("knownFolders")
        .or_insert_with(|| serde_json::json!({}));
    if !node.is_object() {
        *node = serde_json::json!({});
    }
    node[key] = serde_json::json!({ "path": trimmed, "auto": auto });
    crate::config::save_app_config(&state.paths, &cfg)?;
    ensure_indexed(state, trimmed, true);
    Ok(())
}

/// 清掉一个目录的路径（界面上的「移除」），下次启动会重新自动解析
pub fn clear_path(state: &AppState, key: &str) -> Result<(), String> {
    let mut cfg = crate::config::load_app_config(&state.paths);
    if let Some(node) = cfg.get_mut("knownFolders").and_then(|v| v.as_object_mut()) {
        node.remove(key);
    }
    crate::config::save_app_config(&state.paths, &cfg)
}

fn mount_into(cfg: &mut serde_json::Value, force: bool) {
    if !cfg.is_object() {
        return;
    }
    if !cfg.get("knownFolders").map(|v| v.is_object()).unwrap_or(false) {
        cfg["knownFolders"] = serde_json::json!({});
    }
    for def in KNOWN_FOLDERS.iter() {
        let cur = entry_path(cfg, def.key);
        let valid = !cur.is_empty() && std::path::Path::new(&cur).is_dir();
        if valid && !force {
            continue;
        }
        // 手动配过、但目录已经没了：先试自动解析，解析不到就保留原值（界面会标成未挂载，等用户手动改）
        match resolve(def.key) {
            Some(path) => {
                cfg["knownFolders"][def.key] = serde_json::json!({ "path": path, "auto": true });
            }
            None => {
                if !cfg["knownFolders"].get(def.key).is_some() {
                    cfg["knownFolders"][def.key] = serde_json::json!({ "path": "", "auto": false });
                }
            }
        }
    }
}
